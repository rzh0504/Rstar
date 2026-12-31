//! Subscription management, local profile edits and scheduled updates.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use serde_json::Value;

use super::config::{
    activate_profile_now, apply_profile_if_active, apply_profile_yaml, reload_active,
};
use super::{
    Core, DEFAULT_INTERVAL_HOURS, Event, LocalSave, NoticeKind, ProfileUpdate, Shared, profiles,
    refresh_now, spawn_worker, temp_config_path,
};
use crate::downloads::DownloadQueue;
use crate::model::{Profile, now_unix};

#[derive(Clone, Copy)]
enum DownloadKind {
    Import { keep_name: bool },
    Update,
}

fn read_extension(file: &Path) -> Result<String, String> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("读取 {} 失败：{e}", file.display())),
    }
}

impl Core {
    fn due_for(profile: &Profile, retry: Option<&(u32, u64)>) -> Option<u64> {
        if profile.url.trim().is_empty() || profile.interval_hours == 0 || profile.updating {
            return None;
        }
        let interval = u64::from(profile.interval_hours).saturating_mul(3600);
        let mut due = profile.updated_secs.saturating_add(interval);
        if let Some(&(_, retry_at)) = retry {
            due = due.max(retry_at);
        }
        Some(due)
    }

    fn next_auto_update(&self) -> Option<u64> {
        self.profiles
            .iter()
            .filter_map(|profile| Self::due_for(profile, self.auto_retry.get(&profile.id)))
            .min()
    }

    pub(super) fn reschedule(&self) {
        if let Some(tx) = &self.schedule_tx {
            let _ = tx.send(self.next_auto_update().unwrap_or(0));
        }
    }

    pub(super) fn update_due_profiles(&mut self) {
        let Some(shared) = &self.shared else { return };
        let now = now_unix();
        for profile in &mut self.profiles {
            let id = profile.id;
            if Self::due_for(profile, self.auto_retry.get(&id)).is_none_or(|at| at > now) {
                continue;
            }
            let attempts = self.auto_retry.get(&id).map_or(0, |&(n, _)| n);
            self.auto_retry.insert(id, (attempts, now + 300));
            queue_download(&mut self.downloads, shared, profile, DownloadKind::Update);
        }
    }

    pub fn import_profile(&mut self, name: String, url: String) {
        let Some(shared) = &self.shared else {
            return;
        };
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        shared.unmark_removed(id);
        shared.set_profile_url(id, &url);
        let provided = name.trim().to_string();
        let keep_name = !provided.is_empty();
        let provisional = if keep_name {
            provided
        } else {
            format!("{} 订阅", profiles::host_of(&url))
        };
        let mut profile = Profile {
            id,
            name: provisional,
            url,
            updated_secs: 0,
            used_bytes: 0,
            total_bytes: None,
            has_usage: false,
            interval_hours: DEFAULT_INTERVAL_HOURS,
            active: false,
            updating: false,
            has_override: false,
            has_script: false,
        };
        queue_download(
            &mut self.downloads,
            shared,
            &mut profile,
            DownloadKind::Import { keep_name },
        );
        self.profiles.push(profile);
    }

    pub fn import_local_profile(&mut self, name: String, content: String) -> Result<(), String> {
        let Some(shared) = self.shared.clone() else {
            return Err("内核未启动，无法校验配置文件".into());
        };
        let content = content.trim_start_matches('\u{feff}').to_string();
        if content.trim().is_empty() {
            return Err("配置文件内容为空".into());
        }
        serde_saphyr::from_str::<Value>(&content).map_err(|e| format!("YAML 解析失败：{e}"))?;
        let id = self.next_id;
        self.next_id += 1;
        shared.unmark_removed(id);
        let name = if name.trim().is_empty() {
            format!("本地配置 {id}")
        } else {
            name.trim().to_string()
        };
        self.profiles.push(Profile {
            id,
            name,
            url: String::new(),
            updated_secs: now_unix(),
            used_bytes: 0,
            total_bytes: None,
            has_usage: false,
            interval_hours: 0,
            active: false,
            updating: true,
            has_override: false,
            has_script: false,
        });
        profiles::save(&self.paths, &self.profiles);
        self.reschedule();
        let paths = self.paths.clone();
        let fail_shared = shared.clone();
        if !spawn_worker(move || {
            let result = (|| -> Result<ProfileUpdate, String> {
                let _ = fs::create_dir_all(&paths.core_home);
                let tmp = temp_config_path(&shared, &format!("pending-local-{id}"));
                fs::write(&tmp, &content).map_err(|e| format!("写入临时文件失败：{e}"))?;
                let valid = profiles::validate_profile(&shared.bin, &tmp);
                let _ = fs::remove_file(&tmp);
                valid?;
                let _ = fs::create_dir_all(&paths.profiles_dir);
                shared
                    .commit_file(Some(id), &content)
                    .map_err(|e| format!("保存配置文件失败：{e}"))?;
                Ok(ProfileUpdate {
                    updated_secs: now_unix(),
                    interval_hours: Some(0),
                    ..Default::default()
                })
            })();
            shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                result,
            });
        }) {
            fail_shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                result: Err("系统资源不足，无法启动校验任务".into()),
            });
        }
        Ok(())
    }

    pub fn update_profile(&mut self, id: u64) {
        let Some(shared) = &self.shared else { return };
        if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) {
            queue_download(&mut self.downloads, shared, profile, DownloadKind::Update);
            self.reschedule();
        }
    }

    pub fn update_all_profiles(&mut self) {
        let Some(shared) = &self.shared else { return };
        for profile in &mut self.profiles {
            queue_download(&mut self.downloads, shared, profile, DownloadKind::Update);
        }
        self.reschedule();
    }

    pub fn activate_profile(&mut self, id: u64) {
        self.enqueue_config(move |shared| {
            let result = activate_profile_now(&shared, id);
            let ok = result.is_ok();
            shared.emit(Event::ProfileActivated { id, result });
            if ok {
                refresh_now(&shared);
            }
        });
    }

    pub fn edit_profile_info(
        &mut self,
        id: u64,
        name: &str,
        url: &str,
        interval_hours: u32,
    ) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("订阅名称不能为空".into());
        }
        let url = url.trim();
        if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err("订阅链接需以 http:// 或 https:// 开头".into());
        }
        let Some(pos) = self.profiles.iter().position(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
        if let Some(shared) = &self.shared {
            shared.set_profile_url(id, url);
        }
        let profile = &mut self.profiles[pos];
        profile.name = name.to_string();
        profile.url = url.to_string();
        profile.interval_hours = interval_hours;
        self.auto_retry.remove(&id);
        profiles::save(&self.paths, &self.profiles);
        self.reschedule();
        Ok(())
    }

    pub fn move_profile(&mut self, id: u64, target_id: u64, after: bool) {
        if profiles::move_profile(&mut self.profiles, id, target_id, after) {
            profiles::save(&self.paths, &self.profiles);
        }
    }

    pub fn profile_text(&self, id: u64) -> Result<String, String> {
        fs::read_to_string(self.paths.profile_file(id))
            .map_err(|e| format!("读取订阅配置失败：{e}"))
    }

    pub fn save_profile_local(&mut self, id: u64, content: &str) -> Result<Arc<str>, String> {
        let Some(profile) = self.profiles.iter().find(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
        if !profile.url.trim().is_empty() {
            return Err("仅本地配置可直接编辑".into());
        }
        profiles::validate_profile_yaml(content)?;
        let Some(shared) = self.shared.clone() else {
            return Err("内核未启动，无法校验配置文件".into());
        };
        shared.ensure_running()?;
        let snapshot = Arc::<str>::from(content);
        let content = snapshot.clone();
        if !spawn_worker(move || {
            let result = (|| {
                let _ = fs::create_dir_all(&shared.paths.core_home);
                let pending = temp_config_path(&shared, &format!("pending-edit-{id}"));
                if let Err(e) = fs::write(&pending, content.as_bytes()) {
                    let _ = fs::remove_file(&pending);
                    return Err(format!("写入临时文件失败：{e}"));
                }
                let valid = profiles::validate_profile(&shared.bin, &pending);
                let _ = fs::remove_file(&pending);
                valid?;
                fs::create_dir_all(&shared.paths.profiles_dir)
                    .map_err(|e| format!("创建配置目录失败：{e}"))?;
                shared.commit_file(Some(id), &content)
            })();
            if result.is_ok() {
                match apply_profile_if_active(&shared, id, &content, None) {
                    Some(Ok(())) => refresh_now(&shared),
                    Some(Err(e)) => shared.emit(Event::Toast {
                        message: format!("配置已保存，但应用失败：{e}"),
                        kind: NoticeKind::Warning,
                    }),
                    None => {}
                }
            }
            shared.emit(Event::LocalProfileSaved(LocalSave {
                id,
                snapshot: content,
                result,
            }));
        }) {
            return Err("系统资源不足，无法启动校验任务".into());
        }
        Ok(snapshot)
    }

    pub fn override_text(&self, id: u64) -> Result<String, String> {
        read_extension(&self.paths.override_file(id))
    }

    pub fn script_text(&self, id: u64) -> Result<String, String> {
        read_extension(&self.paths.script_file(id))
    }

    pub fn save_profile_override(
        &mut self,
        id: u64,
        content: &str,
        original: &str,
    ) -> Result<(), String> {
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
        profiles::validate_override_yaml(content)?;
        let empty = content.trim().is_empty();
        Self::write_profile_extension(self.paths.override_file(id), content, original, empty)?;
        profile.has_override = !empty;
        let active = profile.active;
        profiles::save(&self.paths, &self.profiles);
        let saved = if empty {
            "覆写配置已清除"
        } else {
            "覆写配置已保存"
        };
        self.reload_extension_if_active(active, saved);
        Ok(())
    }

    pub fn save_profile_script(
        &mut self,
        id: u64,
        content: &str,
        original: &str,
    ) -> Result<(), String> {
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
        profiles::validate_script_syntax(content)?;
        let empty = content.trim().is_empty();
        Self::write_profile_extension(self.paths.script_file(id), content, original, empty)?;
        profile.has_script = !empty;
        let active = profile.active;
        profiles::save(&self.paths, &self.profiles);
        let saved = if empty {
            "扩展脚本已清除"
        } else {
            "扩展脚本已保存"
        };
        self.reload_extension_if_active(active, saved);
        Ok(())
    }

    fn write_profile_extension(
        file: PathBuf,
        content: &str,
        original: &str,
        empty: bool,
    ) -> Result<(), String> {
        if read_extension(&file)?.replace("\r\n", "\n") != original {
            return Err("文件已在外部更改，请复制当前修改后重新打开文件".into());
        }
        if empty {
            return match fs::remove_file(&file) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("清除 {} 失败：{e}", file.display())),
            };
        }
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("创建配置目录失败：{e}"))?;
        }
        crate::store::write_atomic(&file, content)
    }

    fn reload_extension_if_active(&mut self, active: bool, saved: &'static str) {
        if active && self.status.running && self.shared.is_some() {
            self.enqueue_config(move |shared| match reload_active(&shared) {
                Ok(()) => refresh_now(&shared),
                Err(e) => shared.emit(Event::Toast {
                    message: format!("{saved}，但应用失败：{e}"),
                    kind: NoticeKind::Warning,
                }),
            });
        }
    }

    pub fn delete_profile(&mut self, id: u64) {
        let Some(pos) = self.profiles.iter().position(|p| p.id == id) else {
            return;
        };
        let was_active = self.profiles[pos].active;
        self.profiles.remove(pos);
        if let Some(shared) = &self.shared {
            shared.mark_removed(id);
        }
        let _ = fs::remove_file(self.paths.profile_file(id));
        let _ = fs::remove_file(self.paths.override_file(id));
        let _ = fs::remove_file(self.paths.script_file(id));
        let next_active = if was_active {
            self.profiles.first().map(|p| p.id)
        } else {
            None
        };
        self.auto_retry.remove(&id);
        profiles::save(&self.paths, &self.profiles);
        self.reschedule();
        if was_active {
            match next_active {
                Some(next_id) => {
                    self.enqueue_config(move |shared| {
                        let result = activate_profile_now(&shared, next_id);
                        let ok = result.is_ok();
                        if !ok {
                            match apply_profile_yaml(&shared, profiles::DEFAULT_PROFILE_YAML) {
                                Ok(()) => shared.update_runtime(|rt| rt.active_id = 0),
                                Err(e) => shared.emit(Event::Toast {
                                    message: format!("恢复默认配置失败：{e}"),
                                    kind: NoticeKind::Error,
                                }),
                            }
                        }
                        shared.emit(Event::ProfileActivated {
                            id: next_id,
                            result,
                        });
                        refresh_now(&shared);
                    });
                }
                None => {
                    self.enqueue_config(move |shared| {
                        match apply_profile_yaml(&shared, profiles::DEFAULT_PROFILE_YAML) {
                            Ok(()) => {
                                shared.update_runtime(|rt| rt.active_id = 0);
                                refresh_now(&shared);
                            }
                            Err(e) => shared.emit(Event::Toast {
                                message: format!("重置内核配置失败：{e}"),
                                kind: NoticeKind::Error,
                            }),
                        }
                    });
                }
            }
        }
    }
}

/// Waits for the next scheduled subscription update and wakes the core when it is due.
pub(super) fn spawn_scheduler(shared: Arc<Shared>, rx: Receiver<u64>) {
    spawn_worker(move || {
        let mut due: Option<u64> = None;
        loop {
            loop {
                match rx.try_recv() {
                    Ok(0) => due = None,
                    Ok(at) => due = Some(at),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if shared.stop.load(Ordering::Relaxed) {
                return;
            }
            let now = now_unix();
            match due {
                Some(at) if now >= at => {
                    shared.emit(Event::AutoUpdateTick);
                    match rx.recv() {
                        Ok(0) => due = None,
                        Ok(next) => due = Some(next),
                        Err(_) => return,
                    }
                }
                Some(at) => {
                    let wait = (at - now).clamp(1, 60);
                    match rx.recv_timeout(Duration::from_secs(wait)) {
                        Ok(0) => due = None,
                        Ok(next) => due = Some(next),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                None => match rx.recv() {
                    Ok(0) => due = None,
                    Ok(next) => due = Some(next),
                    Err(_) => return,
                },
            }
        }
    });
}

fn queue_download(
    downloads: &mut DownloadQueue,
    shared: &Arc<Shared>,
    profile: &mut Profile,
    kind: DownloadKind,
) {
    if profile.updating || profile.url.trim().is_empty() {
        return;
    }
    profile.updating = true;
    let id = profile.id;
    let url = profile.url.clone();
    let is_import = matches!(kind, DownloadKind::Import { .. });
    let runtime = shared.clone();
    if !downloads.submit(move || {
        let result = download_into_profile(&runtime, id, &url, kind);
        runtime.emit(Event::ProfileUpdated {
            id,
            is_import,
            result,
        });
    }) {
        shared.emit(Event::ProfileUpdated {
            id,
            is_import,
            result: Err("系统资源不足，无法启动下载任务".into()),
        });
    }
}

fn download_into_profile(
    shared: &Shared,
    id: u64,
    url: &str,
    kind: DownloadKind,
) -> Result<ProfileUpdate, String> {
    // A queued request can outlive its runtime, profile or URL.
    shared.ensure_running()?;
    if shared.is_removed(id) || !shared.url_matches(id, url) {
        return Ok(ProfileUpdate {
            stale: true,
            ..Default::default()
        });
    }
    let dl = profiles::download(url, &shared.paths.core_home)?;
    shared.ensure_running()?;
    let _ = fs::create_dir_all(&shared.paths.profiles_dir);
    let pending = temp_config_path(shared, &format!("pending-{id}"));
    fs::write(&pending, &dl.body).map_err(|e| format!("写入临时文件失败：{e}"))?;
    let valid = profiles::validate_profile(&shared.bin, &pending);
    let _ = fs::remove_file(&pending);
    valid?;
    let committed = {
        let urls = shared.lock_urls();
        if shared.is_removed(id) || urls.get(&id).is_none_or(|current| current != url) {
            false
        } else {
            shared
                .commit_file(Some(id), &dl.body)
                .map_err(|e| format!("保存订阅文件失败：{e}"))?;
            true
        }
    };
    if !committed {
        return Ok(ProfileUpdate {
            stale: true,
            ..Default::default()
        });
    }
    let mut apply_error = None;
    let mut applied = false;
    if matches!(kind, DownloadKind::Update) {
        match apply_profile_if_active(shared, id, &dl.body, Some(url)) {
            Some(Ok(())) => applied = true,
            Some(Err(e)) => apply_error = Some(e),
            None => {}
        }
    }
    if applied {
        refresh_now(shared);
    }
    Ok(ProfileUpdate {
        updated_secs: now_unix(),
        used_bytes: dl.used_bytes,
        total_bytes: dl.total_bytes,
        has_usage: dl.has_usage,
        interval_hours: dl.interval_hours,
        name_override: match kind {
            DownloadKind::Import { keep_name: false } => dl.name,
            _ => None,
        },
        apply_error,
        stale: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::temp_path_in;
    use std::sync::mpsc::channel;

    #[test]
    fn extension_save_checks_disk_before_overwriting_or_clearing() {
        let dir = temp_path_in(&std::env::temp_dir(), "rstar-extension");
        fs::create_dir(&dir).unwrap();
        let mut core = Core::new_for_test();
        core.paths.app_dir = dir.clone();
        core.paths.profiles_dir = dir.join("profiles");
        core.profiles = profiles::ensure_loaded(&core.paths);
        assert_eq!(core.script_text(1).unwrap(), "");
        let script = "function main(c) { return c; }";
        core.save_profile_script(1, script, "").unwrap();
        assert!(core.profiles[0].has_script);
        fs::write(core.paths.script_file(1), "// external").unwrap();
        assert!(core.save_profile_script(1, "", script).is_err());
        assert_eq!(core.script_text(1).unwrap(), "// external");
        assert!(core.profiles[0].has_script);
        core.save_profile_script(1, "", "// external").unwrap();
        assert!(!core.profiles[0].has_script);
        assert!(!core.paths.script_file(1).exists());
        fs::write(core.paths.override_file(1), [0xff]).unwrap();
        assert!(core.override_text(1).is_err());
        assert!(core.save_profile_override(1, "rules: []", "").is_err());
        assert_eq!(fs::read(core.paths.override_file(1)).unwrap(), [0xff]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn subscription_interval_is_only_initialized_on_import() {
        let dir = temp_path_in(&std::env::temp_dir(), "rstar-interval");
        fs::create_dir(&dir).unwrap();
        let mut core = Core::new_for_test();
        core.paths.app_dir = dir.clone();
        core.paths.profiles_dir = dir.join("profiles");
        core.profiles = profiles::ensure_loaded(&core.paths);
        core.profiles[0].url = "https://example.org/sub".into();
        let (tx, rx) = channel();
        core.rx = Some(rx);
        for (is_import, current, expected) in [(true, 24, 6), (false, 0, 0), (false, 24, 24)] {
            core.profiles[0].interval_hours = current;
            tx.send(Event::ProfileUpdated {
                id: 1,
                is_import,
                result: Ok(ProfileUpdate {
                    interval_hours: Some(6),
                    ..Default::default()
                }),
            })
            .unwrap();
            core.process();
            assert_eq!(core.profiles[0].interval_hours, expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
