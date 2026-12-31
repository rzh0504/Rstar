//! Serialize runtime configuration changes and verify controller readbacks.

use std::fs;
use std::net::TcpListener;
#[cfg(windows)]
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::parser::parse_configs;
use super::{
    Api, ConfigView, Core, Event, NoticeKind, Shared, profiles, refresh_now, spawn_worker,
    temp_config_path,
};
use crate::model::Mode;

pub(super) type ConfigTask = Box<dyn FnOnce(Arc<Shared>) + Send>;

impl Core {
    /// Queues a config mutation on the dedicated FIFO worker so rapid edits never interleave.
    pub(super) fn enqueue_config(&self, f: impl FnOnce(Arc<Shared>) + Send + 'static) {
        if let Some(tx) = &self.config_tx {
            let _ = tx.send(Box::new(f));
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.status.mode = mode;
        self.enqueue_config(move |shared| {
            let body = serde_json::json!({ "mode": mode.api() }).to_string();
            match shared.api.patch_configs(&body) {
                Ok(()) => refresh_now(&shared),
                Err(e) => {
                    shared.emit(Event::Toast {
                        message: format!("切换模式失败：{e}"),
                        kind: NoticeKind::Error,
                    });
                    refresh_configs_quiet(&shared);
                }
            }
        });
    }

    /// Settings can show a pending edit while the system proxy keeps the confirmed port.
    pub fn requested_mixed_port(&self) -> u32 {
        self.pending_ports
            .back()
            .copied()
            .unwrap_or(self.status.mixed_port)
    }

    pub fn set_mixed_port(&mut self, port: u32) {
        if port == self.requested_mixed_port() {
            return;
        }
        if !self.status.running
            && self
                .shared
                .as_ref()
                .is_none_or(|s| s.stop.load(Ordering::Acquire))
        {
            self.status.mixed_port = port;
            return;
        }
        let Some(tx) = &self.config_tx else { return };
        let task: ConfigTask = Box::new(move |shared| {
            if let Err(e) = change_mixed_port(&shared, port) {
                shared.emit(Event::Toast {
                    message: format!("修改混合端口失败：{e}"),
                    kind: NoticeKind::Error,
                });
            }
            shared.emit(Event::PortSettled);
        });
        if tx.send(task).is_ok() {
            self.pending_ports.push_back(port);
        }
    }

    pub fn set_allow_lan(&mut self, on: bool) {
        self.status.allow_lan = on;
        self.enqueue_config(move |shared| {
            let body = serde_json::json!({ "allow-lan": on }).to_string();
            match shared.api.patch_configs(&body) {
                Ok(()) => {
                    shared.update_runtime(|rt| rt.allow_lan = on);
                    refresh_configs(&shared);
                }
                Err(e) => {
                    shared.emit(Event::Toast {
                        message: format!("修改局域网设置失败：{e}"),
                        kind: NoticeKind::Error,
                    });
                    refresh_configs_quiet(&shared);
                }
            }
        });
    }

    pub fn set_tun(&mut self, on: bool) {
        self.status.tun = on;
        self.enqueue_config(move |shared| match set_tun_enabled(&shared, on) {
            Ok(()) => {
                shared.update_runtime(|rt| rt.tun = on);
                refresh_configs_quiet(&shared);
            }
            Err(message) => {
                shared.emit(Event::Toast {
                    message,
                    kind: NoticeKind::Error,
                });
                refresh_configs_quiet(&shared);
            }
        });
    }

    pub fn set_unified_delay(&mut self, enabled: bool) {
        self.enqueue_config(move |shared| {
            shared.update_runtime(|rt| rt.unified_delay = enabled);
            match reload_active(&shared) {
                Ok(()) => refresh_now(&shared),
                Err(e) => shared.emit(Event::Toast {
                    message: format!("应用内核设置失败：{e}"),
                    kind: NoticeKind::Error,
                }),
            }
        });
    }

    pub fn set_tailscale(&mut self, config: profiles::TailscaleConfig) {
        self.tailscale_login_url.clear();
        self.enqueue_config(move |shared| {
            let previous = shared.runtime().tailscale;
            shared.update_runtime(|rt| rt.tailscale = config.clone());
            if let Err(e) = reload_active(&shared) {
                shared.update_runtime(|rt| rt.tailscale = previous);
                shared.emit(Event::Toast {
                    message: format!("应用 Tailscale 设置失败：{e}"),
                    kind: NoticeKind::Error,
                });
                return;
            }
            refresh_now(&shared);
        });
    }

    pub fn set_watchdog(&mut self, enabled: bool, limit_mb: u32) {
        self.enqueue_config(move |shared| {
            shared.update_runtime(|rt| {
                rt.watchdog = enabled;
                rt.memory_limit_mb = limit_mb;
            });
            match reload_active(&shared) {
                Ok(()) => refresh_now(&shared),
                Err(e) => shared.emit(Event::Toast {
                    message: format!("应用内核设置失败：{e}"),
                    kind: NoticeKind::Error,
                }),
            }
        });
    }

    pub fn reload(&mut self) {
        self.enqueue_config(move |shared| match reload_active(&shared) {
            Ok(()) => {
                shared.emit(Event::Toast {
                    message: "配置已重新加载".into(),
                    kind: NoticeKind::Info,
                });
                refresh_now(&shared);
            }
            Err(e) => shared.emit(Event::Toast {
                message: format!("重新加载失败：{e}"),
                kind: NoticeKind::Error,
            }),
        });
    }
}

/// Runs config mutations sequentially so overlapping UI actions cannot reorder API calls.
pub(super) fn spawn_config_worker(shared: Arc<Shared>) -> Sender<ConfigTask> {
    let (tx, rx) = channel::<ConfigTask>();
    spawn_worker(move || {
        while let Ok(task) = rx.recv() {
            if shared.stop.load(Ordering::Relaxed) {
                break;
            }
            task(shared.clone());
        }
    });
    tx
}

pub(super) fn port_available(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

pub(super) fn refresh_configs(shared: &Shared) -> bool {
    refresh_configs_with(shared, true)
}

fn refresh_configs_quiet(shared: &Shared) -> bool {
    refresh_configs_with(shared, false)
}

pub(super) fn change_mixed_port(shared: &Shared, port: u32) -> Result<(), String> {
    let _guard = lock_config(shared);
    shared.ensure_running()?;
    let previous = shared.runtime().mixed_port;
    if previous == port {
        return Ok(());
    }
    // Concord can return 204 and echo a port even if it could not bind it.
    if !(1..=65535).contains(&port) || !port_available(port as u16) {
        return Err(format!("端口 {port} 已占用或不可用"));
    }
    let patch = |port| {
        shared
            .api
            .patch_configs(&serde_json::json!({ "mixed-port": port }).to_string())
    };
    patch(port)?;
    match get_configs(shared) {
        Ok(cfg) if cfg.mixed_port == port => {
            shared.update_runtime(|rt| rt.mixed_port = port);
            shared.emit(Event::Configs(cfg));
            Ok(())
        }
        result => {
            shared.ensure_running()?;
            let reason = result
                .err()
                .unwrap_or_else(|| format!("端口 {port} 未生效"));
            if let Err(e) = patch(previous).and_then(|_| read_configs_locked(shared)) {
                shared.emit(Event::PortUnconfirmed);
                return Err(format!("{reason}，恢复端口 {previous} 失败：{e}"));
            }
            Err(reason)
        }
    }
}

// Publish readbacks in the same order as port changes and profile reloads.
fn read_configs_locked(shared: &Shared) -> Result<(), String> {
    let cfg = get_configs(shared)?;
    shared.update_runtime(|rt| rt.mixed_port = cfg.mixed_port);
    shared.emit(Event::Configs(cfg));
    Ok(())
}

fn refresh_configs_with(shared: &Shared, report: bool) -> bool {
    let _guard = lock_config(shared);
    match read_configs_locked(shared) {
        Ok(()) => true,
        Err(e) => {
            if report {
                shared.emit(Event::Toast {
                    message: format!("读取内核配置失败：{e}"),
                    kind: NoticeKind::Error,
                });
            }
            false
        }
    }
}

pub(super) fn get_configs(shared: &Shared) -> Result<ConfigView, String> {
    shared.ensure_running()?;
    let cfg = parse_configs(&shared.api.get("/configs")?)?;
    #[cfg(windows)]
    {
        let pid = shared
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(Child::id);
        if let Some(pid) = pid {
            for _ in 0..10 {
                shared.ensure_running()?;
                if crate::winutil::port_owner_pid(cfg.mixed_port as u16) == Some(pid) {
                    return Ok(cfg);
                }
                thread::sleep(Duration::from_millis(25));
            }
            return Err(format!("Concord 未监听端口 {}", cfg.mixed_port));
        }
    }
    Ok(cfg)
}

pub(super) fn lock_config(shared: &Shared) -> std::sync::MutexGuard<'_, ()> {
    match shared.config_lock.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub(super) fn activate_profile_now(shared: &Shared, id: u64) -> Result<(), String> {
    let _guard = lock_config(shared);
    let file = shared.paths.profile_file(id);
    let yaml = fs::read_to_string(&file).map_err(|_| "订阅配置文件不存在".to_string())?;
    let previous = shared.runtime().active_id;
    shared.update_runtime(|rt| rt.active_id = id);
    if let Err(e) = apply_profile_yaml_locked(shared, Some(id), &yaml) {
        shared.update_runtime(|rt| rt.active_id = previous);
        return Err(e);
    }
    Ok(())
}

pub(super) fn reload_active(shared: &Shared) -> Result<(), String> {
    let _guard = lock_config(shared);
    let rt = shared.runtime();
    let id = rt.active_id;
    let yaml = fs::read_to_string(shared.paths.profile_file(id));
    match yaml {
        Ok(yaml) => apply_profile_yaml_locked(shared, Some(id), &yaml),
        Err(_) => apply_profile_yaml_locked(shared, None, profiles::DEFAULT_PROFILE_YAML),
    }
}

pub(super) fn apply_profile_yaml(shared: &Shared, yaml: &str) -> Result<(), String> {
    let _guard = lock_config(shared);
    apply_profile_yaml_locked(shared, None, yaml)
}

pub(super) fn apply_profile_if_active(
    shared: &Shared,
    id: u64,
    yaml: &str,
    expected_url: Option<&str>,
) -> Option<Result<(), String>> {
    let _guard = lock_config(shared);
    if shared.is_removed(id)
        || expected_url.is_some_and(|url| !shared.url_matches(id, url))
        || shared.runtime().active_id != id
    {
        return None;
    }
    Some(apply_profile_yaml_locked(shared, Some(id), yaml))
}

fn build_profile_config(
    shared: &Shared,
    id: Option<u64>,
    yaml: &str,
    rt: &profiles::RuntimeConfig,
) -> Result<String, String> {
    let Some(id) = id else {
        return profiles::build_core_config(yaml, rt);
    };
    let override_yaml = fs::read_to_string(shared.paths.override_file(id)).unwrap_or_default();
    let script = fs::read_to_string(shared.paths.script_file(id)).unwrap_or_default();
    profiles::build_core_config_with(yaml, &override_yaml, &script, rt)
}

fn apply_profile_yaml_locked(shared: &Shared, id: Option<u64>, yaml: &str) -> Result<(), String> {
    let rt = shared.runtime();
    shared.ensure_running()?;
    let config = build_profile_config(shared, id, yaml, &rt)?;
    let _ = fs::create_dir_all(&shared.paths.core_home);
    let pending = temp_config_path(shared, "pending");
    if let Err(e) = fs::write(&pending, &config) {
        let _ = fs::remove_file(&pending);
        return Err(format!("写入配置失败：{e}"));
    }
    if let Err(e) = profiles::validate_profile(&shared.bin, &pending) {
        let _ = fs::remove_file(&pending);
        return Err(e);
    }
    let _ = fs::remove_file(&pending);
    shared.commit_file(None, &config)?;
    let path_text = shared
        .paths
        .core_config()
        .to_string_lossy()
        .replace('\\', "/");
    let body = serde_json::json!({ "path": path_text }).to_string();
    shared.ensure_running()?;
    shared.api.put_configs(&body)?;
    if rt.tun
        && let Err(message) = set_tun_enabled(shared, true)
    {
        shared.emit(Event::Toast {
            message,
            kind: NoticeKind::Warning,
        });
    }
    Ok(())
}

// Keep shutdown bounded even if the API accepts a connection but never replies.
pub(super) fn disable_tun_before_exit(api: Api, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    let (tx, rx) = channel();
    if spawn_worker(move || {
        let _ = request_tun(&api, false, Some(deadline));
        let _ = tx.send(());
    }) {
        let _ = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

pub(super) fn set_tun_enabled(shared: &Shared, enable: bool) -> Result<(), String> {
    request_tun(&shared.api, enable, None)
}

fn request_tun(api: &Api, enable: bool, deadline: Option<Instant>) -> Result<(), String> {
    let body = serde_json::json!({ "tun": { "enable": enable } }).to_string();
    api.patch_configs(&body)?;
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(25));
        if deadline.is_some_and(|end| Instant::now() >= end) {
            break;
        }
        if let Ok(value) = api.get("/configs")
            && value.pointer("/tun/enable").and_then(Value::as_bool) == Some(enable)
        {
            return Ok(());
        }
    }
    Err(if enable {
        "TUN 模式启动失败，可能需要管理员权限".into()
    } else {
        "TUN 模式关闭失败".into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::runtime::free_port;
    use std::io::{BufRead, BufReader};
    use std::path::PathBuf;

    #[test]
    fn stalled_controller_cannot_block_tun_shutdown() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api = Api {
            port: listener.local_addr().unwrap().port(),
            secret: String::new(),
        };
        // Leave the connection in the accept queue without sending a response.
        let start = Instant::now();
        disable_tun_before_exit(api, Duration::from_millis(80));
        assert!(start.elapsed() < Duration::from_secs(1));
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_ok());
    }

    #[test]
    fn port_changes_wait_for_readback_and_revert_rejected_edits() {
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut runtime = profiles::test_runtime();
        runtime.controller_port = listener.local_addr().unwrap().port();
        let mut core = Core::new_for_test();
        let (tx, rx) = channel();
        let shared = core.new_shared(PathBuf::new(), tx, runtime, None);
        core.shared = Some(shared.clone());
        core.status.running = true;
        core.rx = Some(rx);
        let (tx, tasks) = channel();
        core.config_tx = Some(tx);
        let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
        let retry = u32::from(reservation.local_addr().unwrap().port());
        let target = u32::from(free_port());
        let occupied = u32::from(shared.api.port);
        core.set_mixed_port(target);
        core.set_mixed_port(occupied);
        assert_eq!(core.status.mixed_port, 7890);
        assert_eq!(core.requested_mixed_port(), occupied);

        let server = thread::spawn(move || {
            let actual = serde_json::json!({"mixed-port": target}).to_string();
            for (method, status, body) in [
                ("PATCH", "204 No Content", ""),
                ("GET", "200 OK", actual.as_str()),
                ("PATCH", "204 No Content", ""),
                ("GET", "200 OK", "{}"),
                ("PATCH", "204 No Content", ""),
                ("GET", "200 OK", actual.as_str()),
                ("PATCH", "204 No Content", ""),
                ("GET", "200 OK", "{}"),
                ("PATCH", "500 Internal Server Error", "failed"),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = BufReader::new(&socket);
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                assert!(line.starts_with(&format!("{method} /configs ")));
                let mut length = 0;
                loop {
                    line.clear();
                    assert!(request.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("Content-Length: ") {
                        length = n.trim().parse().unwrap();
                    }
                }
                request.read_exact(&mut vec![0; length]).unwrap();
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        tasks.try_recv().unwrap()(shared.clone());
        assert!(core.process().is_empty());
        assert_eq!(core.status.mixed_port, target);
        assert_eq!(core.requested_mixed_port(), occupied);
        tasks.try_recv().unwrap()(shared.clone());
        assert!(core.process()[0].message.contains("已占用"));
        assert_eq!(core.requested_mixed_port(), target);

        drop(reservation);
        core.set_mixed_port(retry);
        tasks.try_recv().unwrap()(shared.clone());
        assert!(core.process()[0].message.contains("有效的混合端口"));
        assert_eq!(core.status.mixed_port, target);
        assert_eq!(core.requested_mixed_port(), target);
        assert_eq!(shared.runtime().mixed_port, target);
        assert!(core.status.running);

        core.set_mixed_port(retry);
        tasks.try_recv().unwrap()(shared.clone());
        server.join().unwrap();
        assert!(core.process()[0].message.contains("恢复端口"));
        assert!(!core.status.running);
        core.shutdown();
    }
}
