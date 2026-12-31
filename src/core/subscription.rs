//! Subscription management, local profile edits and scheduled updates.

use std::fs;
use std::path::PathBuf;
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
use crate::model::{Profile, now_unix};

#[derive(Default)]
struct Downloaded {
    updated_secs: u64,
    nodes: u32,
    used_bytes: u64,
    total_bytes: u64,
    has_usage: bool,
    interval_hours: Option<u32>,
    title: Option<String>,
    apply_error: Option<String>,
    stale: bool,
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
        let now = now_unix();
        let due: Vec<u64> = self
            .profiles
            .iter()
            .filter(|profile| {
                Self::due_for(profile, self.auto_retry.get(&profile.id)).is_some_and(|at| now >= at)
            })
            .map(|profile| profile.id)
            .collect();
        for id in due {
            let attempts = self.auto_retry.get(&id).map_or(0, |&(n, _)| n);
            self.auto_retry.insert(id, (attempts, now + 300));
            self.update_profile(id);
        }
    }

    pub fn import_profile(&mut self, name: String, url: String) {
        let Some(shared) = self.shared.clone() else {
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
        self.profiles.push(Profile {
            id,
            name: provisional,
            url: url.clone(),
            updated_secs: 0,
            nodes: 0,
            used_bytes: 0,
            total_bytes: 0,
            has_usage: false,
            interval_hours: DEFAULT_INTERVAL_HOURS,
            active: false,
            updating: true,
            has_override: false,
            has_script: false,
        });
        let fail_shared = shared.clone();
        if !spawn_worker(move || {
            let result = download_into_profile(&shared, id, &url, false).map(|d| {
                let name_override = if keep_name { None } else { d.title };
                (
                    ProfileUpdate {
                        updated_secs: d.updated_secs,
                        nodes: d.nodes,
                        used_bytes: d.used_bytes,
                        total_bytes: d.total_bytes,
                        has_usage: d.has_usage,
                        interval_hours: d.interval_hours,
                        apply_error: d.apply_error,
                        stale: d.stale,
                    },
                    name_override,
                )
            });
            let (result, name_override) = match result {
                Ok((update, name_override)) => (Ok(update), name_override),
                Err(e) => (Err(e), None),
            };
            shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                name_override,
                result,
            });
        }) {
            fail_shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                name_override: None,
                result: Err("系统资源不足，无法启动下载任务".into()),
            });
        }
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
        let nodes = profiles::count_proxies(&content);
        self.profiles.push(Profile {
            id,
            name,
            url: String::new(),
            updated_secs: now_unix(),
            nodes,
            used_bytes: 0,
            total_bytes: 0,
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
                    nodes,
                    used_bytes: 0,
                    total_bytes: 0,
                    has_usage: false,
                    interval_hours: Some(0),
                    apply_error: None,
                    stale: false,
                })
            })();
            shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                name_override: None,
                result,
            });
        }) {
            fail_shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                name_override: None,
                result: Err("系统资源不足，无法启动校验任务".into()),
            });
        }
        Ok(())
    }

    pub fn update_profile(&mut self, id: u64) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return;
        };
        if profile.url.trim().is_empty() || profile.updating {
            return;
        }
        profile.updating = true;
        let url = profile.url.clone();
        self.reschedule();
        let fail_shared = shared.clone();
        if !spawn_worker(move || {
            let result = download_into_profile(&shared, id, &url, true).map(|d| ProfileUpdate {
                updated_secs: d.updated_secs,
                nodes: d.nodes,
                used_bytes: d.used_bytes,
                total_bytes: d.total_bytes,
                has_usage: d.has_usage,
                interval_hours: d.interval_hours,
                apply_error: d.apply_error,
                stale: d.stale,
            });
            shared.emit(Event::ProfileUpdated {
                id,
                is_import: false,
                name_override: None,
                result,
            });
        }) {
            fail_shared.emit(Event::ProfileUpdated {
                id,
                is_import: false,
                name_override: None,
                result: Err("系统资源不足，无法启动下载任务".into()),
            });
        }
    }

    pub fn update_all_profiles(&mut self) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let mut tasks = Vec::new();
        for profile in &mut self.profiles {
            if !profile.url.trim().is_empty() && !profile.updating {
                profile.updating = true;
                tasks.push((profile.id, profile.url.clone()));
            }
        }
        self.reschedule();
        for (id, url) in tasks {
            let shared = shared.clone();
            let fail_shared = shared.clone();
            if !spawn_worker(move || {
                let result =
                    download_into_profile(&shared, id, &url, true).map(|d| ProfileUpdate {
                        updated_secs: d.updated_secs,
                        nodes: d.nodes,
                        used_bytes: d.used_bytes,
                        total_bytes: d.total_bytes,
                        has_usage: d.has_usage,
                        interval_hours: d.interval_hours,
                        apply_error: d.apply_error,
                        stale: d.stale,
                    });
                shared.emit(Event::ProfileUpdated {
                    id,
                    is_import: false,
                    name_override: None,
                    result,
                });
            }) {
                fail_shared.emit(Event::ProfileUpdated {
                    id,
                    is_import: false,
                    name_override: None,
                    result: Err("系统资源不足，无法启动下载任务".into()),
                });
            }
        }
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

    pub fn profile_text(&self, id: u64) -> String {
        fs::read_to_string(self.paths.profile_file(id)).unwrap_or_default()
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
            let result = (|| -> Result<u32, String> {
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
                shared.commit_file(Some(id), &content)?;
                Ok(profiles::count_proxies(&content))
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

    pub fn override_text(&self, id: u64) -> String {
        fs::read_to_string(self.paths.override_file(id)).unwrap_or_default()
    }

    pub fn script_text(&self, id: u64) -> String {
        fs::read_to_string(self.paths.script_file(id)).unwrap_or_default()
    }

    pub fn save_profile_override(&mut self, id: u64, content: String) -> Result<(), String> {
        if !self.profiles.iter().any(|p| p.id == id) {
            return Err("订阅不存在".into());
        }
        profiles::validate_override_yaml(&content)?;
        let empty = content.trim().is_empty();
        self.write_profile_extension(self.paths.override_file(id), &content, empty)?;
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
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

    pub fn save_profile_script(&mut self, id: u64, content: String) -> Result<(), String> {
        if !self.profiles.iter().any(|p| p.id == id) {
            return Err("订阅不存在".into());
        }
        profiles::validate_script_syntax(&content)?;
        let empty = content.trim().is_empty();
        self.write_profile_extension(self.paths.script_file(id), &content, empty)?;
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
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
        &self,
        file: PathBuf,
        content: &str,
        empty: bool,
    ) -> Result<(), String> {
        if empty {
            let _ = fs::remove_file(&file);
            return Ok(());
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

fn download_into_profile(
    shared: &Shared,
    id: u64,
    url: &str,
    apply_if_active: bool,
) -> Result<Downloaded, String> {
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
        return Ok(Downloaded {
            stale: true,
            ..Default::default()
        });
    }
    let mut apply_error = None;
    let mut applied = false;
    if apply_if_active {
        match apply_profile_if_active(shared, id, &dl.body, Some(url)) {
            Some(Ok(())) => applied = true,
            Some(Err(e)) => apply_error = Some(e),
            None => {}
        }
    }
    if applied {
        refresh_now(shared);
    }
    Ok(Downloaded {
        updated_secs: now_unix(),
        nodes: profiles::count_proxies(&dl.body),
        used_bytes: dl.used_bytes,
        total_bytes: dl.total_bytes,
        has_usage: dl.has_usage,
        interval_hours: dl.interval_hours,
        title: dl.name,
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
                name_override: None,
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
