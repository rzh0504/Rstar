//! Concord process lifecycle, monitoring and initial synchronization.

use std::fs;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::config::{
    disable_tun_before_exit, get_configs, lock_config, port_available, set_tun_enabled,
    spawn_config_worker,
};
use super::parser::{parse_connections, parse_proxies};
use super::subscription::spawn_scheduler;
use super::{
    ConfigView, Core, CoreOptions, Event, NoticeKind, Shared, profiles, refresh_rules,
    spawn_worker, ws,
};
use crate::model::*;

const TUN_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(750);

impl Core {
    /// Spawns the Concord sidecar and starts the API bridge threads.
    pub fn start(&mut self, opts: CoreOptions) {
        self.stop_runtime();
        self.testing.clear();
        self.testing_nodes.clear();
        self.tailscale_login_url.clear();
        let old = std::mem::take(&mut self.connections);
        self.archive_closed(old, now_unix());
        for profile in &mut self.profiles {
            profile.updating = false;
        }
        if self.profiles.is_empty() {
            self.paths = profiles::Paths::new();
            self.profiles = profiles::ensure_loaded(&self.paths);
            let max_id = self.profiles.iter().map(|p| p.id).max().unwrap_or(0);
            self.next_id = self.next_id.max(max_id + 1);
        }
        let (tx, rx) = channel::<Event>();
        self.status.mixed_port = opts.mixed_port;
        self.status.allow_lan = opts.allow_lan;
        self.status.tun = opts.tun;
        let mut tailscale = opts.tailscale;
        if let Err(error) = profiles::validate_tailscale_config(&tailscale) {
            tailscale.enabled = false;
            let _ = tx.send(Event::Toast {
                message: format!("{error}；本次启动已停用 Tailscale"),
                kind: NoticeKind::Warning,
            });
        }

        let Some(bin) = find_concord() else {
            let _ = tx.send(Event::Toast {
                message: "未找到 Concord 内核（concord.exe），请将其放在程序同目录或 bin 目录"
                    .into(),
                kind: NoticeKind::Error,
            });
            let _ = tx.send(Event::Offline {
                reason: String::new(),
            });
            self.rx = Some(rx);
            return;
        };

        let mut mixed_port = opts.mixed_port;
        if mixed_port <= u16::MAX as u32 && !port_available(mixed_port as u16) {
            let owner = crate::winutil::port_owner_name(mixed_port as u16);
            let owner_text = owner
                .map(|name| format!("（占用进程：{name}）"))
                .unwrap_or_default();
            match find_alternative_port(mixed_port) {
                Some(free) => {
                    let _ = tx.send(Event::Toast {
                        message: format!(
                            "混合端口 {mixed_port} 已被占用{owner_text}，已自动改用 {free}"
                        ),
                        kind: NoticeKind::Warning,
                    });
                    mixed_port = free;
                    self.status.mixed_port = free;
                }
                None => {
                    let _ = tx.send(Event::Toast {
                        message: format!(
                            "混合端口 {mixed_port} 已被占用{owner_text}，且未找到可用端口，请释放端口后重启内核"
                        ),
                        kind: NoticeKind::Error,
                    });
                    let _ = tx.send(Event::Offline {
                        reason: String::new(),
                    });
                    self.rx = Some(rx);
                    return;
                }
            }
        }

        let active_id = self
            .profiles
            .iter()
            .find(|p| p.active)
            .map(|p| p.id)
            .unwrap_or(1);
        let runtime = profiles::RuntimeConfig {
            mixed_port,
            allow_lan: opts.allow_lan,
            watchdog: opts.watchdog,
            memory_limit_mb: opts.memory_limit_mb,
            unified_delay: opts.unified_delay,
            controller_port: free_port(),
            secret: random_secret(),
            active_id,
            tun: opts.tun,
            tailscale,
        };
        let profile_yaml = fs::read_to_string(self.paths.profile_file(active_id))
            .unwrap_or_else(|_| profiles::DEFAULT_PROFILE_YAML.to_string());
        let override_yaml =
            fs::read_to_string(self.paths.override_file(active_id)).unwrap_or_default();
        let script = fs::read_to_string(self.paths.script_file(active_id)).unwrap_or_default();
        let config_text = match profiles::build_core_config_with(
            &profile_yaml,
            &override_yaml,
            &script,
            &runtime,
        ) {
            Ok(text) => text,
            Err(e) => {
                let _ = tx.send(Event::Toast {
                    message: format!("应用覆写配置失败，已回退为订阅原始配置：{e}"),
                    kind: NoticeKind::Warning,
                });
                match profiles::build_core_config(&profile_yaml, &runtime) {
                    Ok(text) => text,
                    Err(error) => {
                        let _ = tx.send(Event::Toast {
                            message: error,
                            kind: NoticeKind::Error,
                        });
                        let _ = tx.send(Event::Offline {
                            reason: String::new(),
                        });
                        self.rx = Some(rx);
                        return;
                    }
                }
            }
        };
        let _ = fs::create_dir_all(&self.paths.core_home);
        if let Err(e) = crate::store::write_atomic(&self.paths.core_config(), &config_text) {
            let _ = tx.send(Event::Toast {
                message: format!("写入内核配置失败：{e}"),
                kind: NoticeKind::Error,
            });
            let _ = tx.send(Event::Offline {
                reason: String::new(),
            });
            self.rx = Some(rx);
            return;
        }

        let mut cmd = Command::new(&bin);
        cmd.arg("run")
            .arg("-d")
            .arg(&self.paths.core_home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                let stderr = child.stderr.take();
                let shared = self.new_shared(bin, tx, runtime, Some(child));
                if let Some(stderr) = stderr {
                    spawn_stderr_thread(stderr, shared.clone());
                }
                spawn_ws_threads(&shared);
                spawn_poller(shared.clone());
                spawn_monitor(shared.clone());
                self.config_tx = Some(spawn_config_worker(shared.clone()));
                let (schedule_tx, schedule_rx) = channel::<u64>();
                spawn_scheduler(shared.clone(), schedule_rx);
                self.schedule_tx = Some(schedule_tx);
                self.shared = Some(shared);
                self.rx = Some(rx);
                self.reschedule();
            }
            Err(e) => {
                let _ = tx.send(Event::Toast {
                    message: format!("启动 Concord 内核失败：{e}"),
                    kind: NoticeKind::Error,
                });
                let _ = tx.send(Event::Offline {
                    reason: String::new(),
                });
                self.rx = Some(rx);
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.stop_runtime();
    }

    fn stop_runtime(&mut self) {
        self.config_tx = None;
        self.pending_ports.clear();
        self.schedule_tx = None;
        self.auto_retry.clear();
        if let Some(shared) = self.shared.take() {
            // Drain any write that passed its stop check before the next startup reads files.
            {
                let _guard = self.file_lock.lock().unwrap_or_else(|e| e.into_inner());
                shared.stop.store(true, Ordering::Release);
            }
            let tun_active = self.status.tun || shared.runtime().tun;
            if tun_active && self.status.running {
                disable_tun_before_exit(shared.api.clone(), TUN_SHUTDOWN_TIMEOUT);
            }
            let mut guard = match shared.child.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        self.status.running = false;
        self.status.version.clear();
        self.rx = None;
        self.waker_set = false;
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.drain_shared_traffic();
        self.stop_runtime();
        if self.traffic_dirty {
            self.save_traffic();
        }
    }
}

fn find_concord() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "concord.exe"
    } else {
        "concord"
    };
    if let Ok(path) = std::env::var("RSTAR_CONCORD") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join(exe_name);
        if beside.is_file() {
            return Some(beside);
        }
        if let Some(root) = dir.parent().and_then(Path::parent) {
            let candidate = root.join("bin").join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    #[cfg(debug_assertions)]
    {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("bin")
            .join(exe_name);
        if manifest.is_file() {
            return Some(manifest);
        }
    }
    None
}

pub(super) fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .unwrap_or(19090)
}

fn find_alternative_port(preferred: u32) -> Option<u32> {
    for offset in 1..=100u32 {
        let port = preferred.saturating_add(offset);
        if port > u32::from(u16::MAX) {
            break;
        }
        if port_available(port as u16) {
            return Some(port);
        }
    }
    TcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|listener| listener.local_addr().ok())
        .map(|addr| u32::from(addr.port()))
}

#[cfg(windows)]
#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptGenRandom(
        h_algorithm: *mut std::ffi::c_void,
        buffer: *mut u8,
        len: u32,
        flags: u32,
    ) -> i32;
}

fn fill_random(buf: &mut [u8]) -> bool {
    #[cfg(windows)]
    {
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        status == 0
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(buf))
            .is_ok()
    }
}

fn random_secret() -> String {
    let mut bytes = [0u8; 16];
    if !fill_random(&mut bytes) {
        let mut state = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            ^ ((std::process::id() as u64) << 17);
        for chunk in bytes.as_chunks_mut::<4>().0 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            chunk.copy_from_slice(&(state as u32).to_le_bytes());
        }
    }
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn spawn_stderr_thread(stderr: ChildStderr, shared: Arc<Shared>) {
    spawn_worker(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines() {
            let Ok(line) = line else {
                break;
            };
            if line.trim().is_empty() {
                continue;
            }
            if let Some(url) = parse_tailscale_login_line(&line) {
                shared.emit(Event::TailscaleLogin(url));
            } else if line.contains("[Tailscale]")
                && (line.contains("state: Running") || line.contains("state: NeedsLogin"))
            {
                shared.emit(Event::TailscaleLogin(String::new()));
            }
            let (level, message) = parse_log_line(&line);
            shared.emit(Event::Log(LogLine::new(
                local_hms(),
                level,
                redact_links(&message),
            )));
        }
    });
}

fn parse_tailscale_login_line(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("to authenticate, visit:")?;
    let url = rest.split_whitespace().next()?;
    (url.starts_with("http://") || url.starts_with("https://")).then(|| url.to_string())
}

fn parse_log_line(line: &str) -> (LogLevel, String) {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        let tag = rest[..end].trim();
        let message = rest[end + 1..].trim_start();
        let level = match tag.to_ascii_uppercase().as_str() {
            "DEBUG" | "TRACE" => Some(LogLevel::Debug),
            "INFO" => Some(LogLevel::Info),
            "WARN" | "WARNING" => Some(LogLevel::Warning),
            "ERROR" | "FATAL" => Some(LogLevel::Error),
            _ => None,
        };
        if let Some(level) = level {
            return (level, message.to_string());
        }
    }
    (LogLevel::Info, trimmed.to_string())
}

fn spawn_monitor(shared: Arc<Shared>) {
    spawn_worker(move || {
        loop {
            thread::sleep(Duration::from_millis(400));
            if shared.stop.load(Ordering::Relaxed) {
                break;
            }
            let exited = {
                let mut guard = match shared.child.lock() {
                    Ok(guard) => guard,
                    Err(_) => break,
                };
                match guard.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(status)) => Some(format!("内核进程已退出（{status}）")),
                        Ok(None) => None,
                        Err(e) => Some(format!("内核进程状态异常：{e}")),
                    },
                    None => None,
                }
            };
            if let Some(reason) = exited {
                shared.stop.store(true, Ordering::Relaxed);
                shared.emit(Event::Offline { reason });
                break;
            }
        }
    });
}

fn spawn_ws_threads(shared: &Arc<Shared>) {
    let traffic_shared = shared.clone();
    spawn_worker(move || {
        let emit = traffic_shared.clone();
        ws::stream(
            traffic_shared.api.clone(),
            "/traffic",
            traffic_shared.stop.clone(),
            move |text| {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    let up = value.get("up").and_then(Value::as_u64).unwrap_or(0);
                    let down = value.get("down").and_then(Value::as_u64).unwrap_or(0);
                    emit.traffic_up_bytes.fetch_add(up, Ordering::Relaxed);
                    emit.traffic_down_bytes.fetch_add(down, Ordering::Relaxed);
                    if emit.poll_active.load(Ordering::Relaxed) {
                        emit.emit(Event::Traffic);
                    }
                }
            },
        );
    });
    let conn_shared = shared.clone();
    spawn_worker(move || {
        let emit = conn_shared.clone();
        ws::stream(
            conn_shared.api.clone(),
            "/connections",
            conn_shared.stop.clone(),
            move |text| {
                if !emit.poll_active.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    let (items, memory) = parse_connections(&value);
                    emit.emit(Event::Connections {
                        items,
                        memory_bytes: memory,
                    });
                }
            },
        );
    });
}

pub(super) fn spawn_poller(shared: Arc<Shared>) {
    spawn_worker(move || {
        while !shared.stop.load(Ordering::Relaxed) {
            let guard = lock_config(&shared);
            match fetch_initial(&shared) {
                Ok(mut sync) => {
                    let rt = shared.runtime();
                    if rt.tun != sync.configs.tun {
                        if let Err(message) = set_tun_enabled(&shared, rt.tun)
                            && rt.tun
                        {
                            shared.emit(Event::Toast {
                                message,
                                kind: NoticeKind::Error,
                            });
                        }
                        if let Ok(cfg) = get_configs(&shared) {
                            sync.configs = cfg;
                        }
                    }
                    shared.update_runtime(|rt| rt.mixed_port = sync.configs.mixed_port);
                    shared.emit(Event::Configs(sync.configs));
                    shared.emit(Event::Online {
                        version: sync.version,
                    });
                    drop(guard);
                    shared.emit(Event::Proxies {
                        groups: sync.groups,
                        nodes: sync.nodes,
                    });
                    refresh_rules(&shared);
                    return;
                }
                Err(_) => {
                    drop(guard);
                    let active = shared.poll_active.load(Ordering::Relaxed);
                    let delay = if active {
                        Duration::from_millis(300)
                    } else {
                        Duration::from_millis(5000)
                    };
                    sleep_retry(&shared, delay, !active);
                }
            }
        }
    });
}

fn sleep_retry(shared: &Shared, total: Duration, wake_on_active: bool) {
    let step = Duration::from_millis(100);
    let mut elapsed = Duration::ZERO;
    while elapsed < total {
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        if wake_on_active && shared.poll_active.load(Ordering::Relaxed) {
            return;
        }
        thread::sleep(step);
        elapsed += step;
    }
}

struct InitialSync {
    version: String,
    configs: ConfigView,
    groups: Vec<ProxyGroup>,
    nodes: u32,
}

fn fetch_initial(shared: &Shared) -> Result<InitialSync, String> {
    let version = shared.api.version()?;
    let configs = get_configs(shared)?;
    let (groups, nodes) = parse_proxies(&shared.api.get_proxies()?);
    Ok(InitialSync {
        version,
        configs,
        groups,
        nodes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    use super::super::config;
    use super::super::temp_path_in;
    #[cfg(windows)]
    use std::time::Instant;

    #[test]
    fn restart_rejects_late_profile_and_runtime_commits() {
        let dir = temp_path_in(&std::env::temp_dir(), "rstar-restart");
        fs::create_dir(&dir).unwrap();
        let mut core = Core::new_for_test();
        core.paths = profiles::Paths {
            app_dir: dir.clone(),
            core_home: dir.clone(),
            profiles_dir: dir.join("profiles"),
        };
        fs::create_dir_all(&core.paths.profiles_dir).unwrap();
        let old = core.new_shared(PathBuf::new(), channel().0, profiles::test_runtime(), None);
        core.shared = Some(old.clone());
        core.status.running = true;
        core.status.version = "old".into();
        core.stop_runtime();
        assert!(!core.status.running);
        assert!(core.status.version.is_empty());

        let new = core.new_shared(PathBuf::new(), channel().0, profiles::test_runtime(), None);
        new.commit_file(None, "new config").unwrap();
        new.commit_file(Some(1), "new profile").unwrap();
        assert!(old.commit_file(None, "stale").is_err());
        assert!(old.commit_file(Some(1), "stale").is_err());
        assert_eq!(
            fs::read_to_string(core.paths.core_config()).unwrap(),
            "new config"
        );
        assert_eq!(core.profile_text(1), "new profile");
        new.mark_removed(1);
        assert!(new.commit_file(Some(1), "removed").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "starts the local Concord binary on temporary loopback ports"]
    fn concord_confirms_listener_before_switching_ports() {
        let bin = find_concord().unwrap();
        let dir = temp_path_in(&std::env::temp_dir(), "rstar-port");
        fs::create_dir(&dir).unwrap();
        let mut runtime = profiles::test_runtime();
        let controller = TcpListener::bind("127.0.0.1:0").unwrap();
        runtime.controller_port = controller.local_addr().unwrap().port();
        runtime.mixed_port = u32::from(free_port());
        drop(controller);
        runtime.secret = random_secret();
        runtime.watchdog = false;
        let config = profiles::build_core_config(profiles::DEFAULT_PROFILE_YAML, &runtime).unwrap();
        fs::write(dir.join("config.yaml"), config).unwrap();
        let child = Command::new(&bin)
            .arg("run")
            .arg("-d")
            .arg(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut core = Core::new_for_test();
        let shared = core.new_shared(bin, channel().0, runtime, Some(child));
        core.shared = Some(shared.clone());
        let result = (|| -> Result<(), String> {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                match get_configs(&shared) {
                    Ok(_) => break,
                    Err(e) if Instant::now() >= deadline => return Err(e),
                    Err(_) => thread::sleep(Duration::from_millis(100)),
                }
            }
            let target = u32::from(free_port());
            config::change_mixed_port(&shared, target)?;
            assert_eq!(get_configs(&shared)?.mixed_port, target);
            let busy = TcpListener::bind("127.0.0.1:0").unwrap();
            let occupied = u32::from(busy.local_addr().unwrap().port());
            assert!(config::change_mixed_port(&shared, occupied).is_err());
            assert_eq!(get_configs(&shared)?.mixed_port, target);
            Ok(())
        })();
        core.shutdown();
        fs::remove_dir_all(dir).unwrap();
        result.unwrap();
    }

    #[test]
    fn maps_stderr_log_levels() {
        let (level, msg) = parse_log_line("[INFO] Mixed proxy listening at: 127.0.0.1:7890");
        assert!(matches!(level, LogLevel::Info));
        assert_eq!(msg, "Mixed proxy listening at: 127.0.0.1:7890");
        let (level, _) = parse_log_line("[ERROR] Start TUN listening error");
        assert!(matches!(level, LogLevel::Error));
        let (level, msg) = parse_log_line("plain line");
        assert!(matches!(level, LogLevel::Info));
        assert_eq!(msg, "plain line");
        assert_eq!(
            parse_tailscale_login_line(
                "[WARNING] [Tailscale](TAILSCALE) to authenticate, visit: https://login.tailscale.com/a/abc"
            )
            .as_deref(),
            Some("https://login.tailscale.com/a/abc")
        );
        assert_eq!(
            parse_tailscale_login_line("[WARNING] [Tailscale] login failed"),
            None
        );
    }
}
