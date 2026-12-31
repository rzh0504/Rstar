//! Windows system proxy takeover: points WinINet at the local mixed port and restores the
//! previous settings when turned off, when the core stops, or when the app exits.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::store;
use crate::winutil;

const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
/// Failed registry writes are retried at this interval instead of every sync call, so a
/// transient failure neither spams errors nor sticks forever.
const RETRY_INTERVAL: Duration = Duration::from_secs(30);
pub const DEFAULT_BYPASS: &str = "localhost;127.*;<local>;*.local;10.*;172.16.*;172.17.*;172.18.*;172.19.*;172.20.*;172.21.*;172.22.*;172.23.*;172.24.*;172.25.*;172.26.*;172.27.*;172.28.*;172.29.*;172.30.*;172.31.*;192.168.*";

/// Normalizes a bypass list typed as one entry per line or semicolon-separated.
pub fn normalize_bypass(text: &str) -> String {
    let mut entries: Vec<&str> = Vec::new();
    for part in text.split([';', '\n', '\r']) {
        let part = part.trim();
        if part.is_empty() || entries.contains(&part) {
            continue;
        }
        entries.push(part);
    }
    entries.join(";")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncOutcome {
    Unchanged,
    Applied,
    Updated,
    Restored,
}

#[derive(Clone)]
struct Snapshot {
    enable: Option<u32>,
    server: Option<String>,
    override_list: Option<String>,
}

fn snapshot_path() -> PathBuf {
    store::config_dir().join("system_proxy.json")
}

fn load_snapshot() -> Option<Snapshot> {
    let text = fs::read_to_string(snapshot_path()).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    Some(Snapshot {
        enable: value
            .get("enable")
            .and_then(Value::as_u64)
            .map(|v| v as u32),
        server: value
            .get("server")
            .and_then(Value::as_str)
            .map(str::to_string),
        override_list: value
            .get("override")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn save_snapshot(snapshot: &Snapshot) -> Result<(), String> {
    let path = snapshot_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("创建代理快照目录失败：{e}"))?;
    }
    let value = json!({
        "enable": snapshot.enable,
        "server": snapshot.server,
        "override": snapshot.override_list,
    });
    store::write_atomic(&path, &value.to_string())
        .map_err(|e| format!("保存系统代理快照失败：{e}"))
}

struct GuardState {
    enabled: bool,
    port: u16,
    bypass: String,
    stop: bool,
}

struct Guard {
    shared: Arc<(Mutex<GuardState>, Condvar)>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Guard {
    fn spawn() -> Option<Guard> {
        if !cfg!(windows) {
            return None;
        }
        let shared = Arc::new((
            Mutex::new(GuardState {
                enabled: false,
                port: 0,
                bypass: String::new(),
                stop: false,
            }),
            Condvar::new(),
        ));
        let loop_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("rstar-proxy-guard".into())
            .stack_size(128 * 1024)
            .spawn(move || guard_loop(loop_shared))
            .ok()?;
        Some(Guard {
            shared,
            thread: Some(thread),
        })
    }

    fn update(&self, enabled: bool, port: u16, bypass: &str) {
        let (lock, ready) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.enabled = enabled;
            state.port = port;
            state.bypass.clear();
            state.bypass.push_str(bypass);
            ready.notify_all();
        }
    }

    fn disable(&self) {
        let (lock, ready) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.enabled = false;
            ready.notify_all();
        }
    }

    fn stop(mut self) {
        let (lock, ready) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.enabled = false;
            state.stop = true;
            ready.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn guard_loop(shared: Arc<(Mutex<GuardState>, Condvar)>) {
    let (lock, ready) = &*shared;
    let mut state = match lock.lock() {
        Ok(state) => state,
        Err(_) => return,
    };
    loop {
        if state.stop {
            return;
        }
        if !state.enabled {
            state = match ready.wait(state) {
                Ok(state) => state,
                Err(_) => return,
            };
            continue;
        }
        let (next, _) = match ready.wait_timeout(state, Duration::from_secs(30)) {
            Ok(result) => result,
            Err(_) => return,
        };
        state = next;
        if state.stop {
            return;
        }
        if !state.enabled {
            continue;
        }
        let server = format!("127.0.0.1:{}", state.port);
        let intact = winutil::reg_get_u32(INTERNET_SETTINGS, "ProxyEnable") == Some(1)
            && winutil::reg_get_str(INTERNET_SETTINGS, "ProxyServer").as_deref()
                == Some(server.as_str())
            && winutil::reg_get_str(INTERNET_SETTINGS, "ProxyOverride").as_deref()
                == Some(state.bypass.as_str());
        if !intact {
            let _ = apply(state.port, &state.bypass);
        }
    }
}

pub struct SystemProxy {
    applied_port: Option<u16>,
    applied_bypass: Option<String>,
    applied_guard: bool,
    snapshot: Option<Snapshot>,
    failed_port: Option<u16>,
    failed_bypass: Option<String>,
    failed_at: Option<Instant>,
    restore_failed_at: Option<Instant>,
    guard: Option<Guard>,
}

impl SystemProxy {
    pub fn new() -> SystemProxy {
        SystemProxy {
            applied_port: None,
            applied_bypass: None,
            applied_guard: false,
            snapshot: load_snapshot(),
            failed_port: None,
            failed_bypass: None,
            failed_at: None,
            restore_failed_at: None,
            guard: Guard::spawn(),
        }
    }

    #[cfg(test)]
    pub fn inert() -> SystemProxy {
        SystemProxy {
            applied_port: None,
            applied_bypass: None,
            applied_guard: false,
            snapshot: None,
            failed_port: None,
            failed_bypass: None,
            failed_at: None,
            restore_failed_at: None,
            guard: None,
        }
    }

    fn ensure_snapshot(&mut self) -> Result<(), String> {
        if let Some(snapshot) = &self.snapshot {
            return save_snapshot(snapshot);
        }
        let snapshot = Snapshot {
            enable: winutil::reg_get_u32(INTERNET_SETTINGS, "ProxyEnable"),
            server: winutil::reg_get_str(INTERNET_SETTINGS, "ProxyServer"),
            override_list: winutil::reg_get_str(INTERNET_SETTINGS, "ProxyOverride"),
        };
        // A failed first save must not trigger a registry restore on shutdown.
        save_snapshot(&snapshot)?;
        self.snapshot = Some(snapshot);
        Ok(())
    }

    /// Keeps the Windows proxy pointed at `127.0.0.1:{port}` with `bypass` while `enabled`,
    /// restoring the previous settings otherwise.
    pub fn sync(
        &mut self,
        enabled: bool,
        port: u16,
        bypass: &str,
        guard_enabled: bool,
    ) -> Result<SyncOutcome, String> {
        if !cfg!(windows) {
            return Ok(SyncOutcome::Unchanged);
        }
        if enabled {
            self.restore_failed_at = None;
            if self.applied_port == Some(port) && self.applied_bypass.as_deref() == Some(bypass) {
                if self.applied_guard != guard_enabled {
                    self.applied_guard = guard_enabled;
                    if let Some(guard) = &self.guard {
                        guard.update(guard_enabled, port, bypass);
                    }
                }
                return Ok(SyncOutcome::Unchanged);
            }
            if self.failed_port == Some(port)
                && self.failed_bypass.as_deref() == Some(bypass)
                && self.failed_at.is_some_and(|at| at.elapsed() < RETRY_INTERVAL)
            {
                return Ok(SyncOutcome::Unchanged);
            }
            let first = self.snapshot.is_none();
            match self.ensure_snapshot().and_then(|()| apply(port, bypass)) {
                Ok(()) => {
                    self.applied_port = Some(port);
                    self.applied_bypass = Some(bypass.to_string());
                    self.applied_guard = guard_enabled;
                    self.failed_port = None;
                    self.failed_bypass = None;
                    self.failed_at = None;
                    if let Some(guard) = &self.guard {
                        guard.update(guard_enabled, port, bypass);
                    }
                    Ok(if first {
                        SyncOutcome::Applied
                    } else {
                        SyncOutcome::Updated
                    })
                }
                Err(e) => {
                    self.failed_port = Some(port);
                    self.failed_bypass = Some(bypass.to_string());
                    self.failed_at = Some(Instant::now());
                    Err(format!("设置系统代理失败：{e}"))
                }
            }
        } else {
            if let Some(guard) = &self.guard {
                guard.disable();
            }
            if self.applied_port.is_none() && self.snapshot.is_none() {
                self.failed_at = None;
                return Ok(SyncOutcome::Unchanged);
            }
            if self.restore_failed_at.is_some_and(|at| at.elapsed() < RETRY_INTERVAL) {
                return Ok(SyncOutcome::Unchanged);
            }
            let had_snapshot = self.snapshot.is_some();
            let result = match &self.snapshot {
                Some(snapshot) => restore(snapshot),
                None => Ok(()),
            };
            self.applied_port = None;
            self.applied_bypass = None;
            self.applied_guard = false;
            self.failed_port = None;
            self.failed_bypass = None;
            self.failed_at = None;
            match result {
                Ok(()) => {
                    self.snapshot = None;
                    self.restore_failed_at = None;
                    let _ = fs::remove_file(snapshot_path());
                    Ok(if had_snapshot {
                        SyncOutcome::Restored
                    } else {
                        SyncOutcome::Unchanged
                    })
                }
                Err(e) => {
                    self.restore_failed_at = Some(Instant::now());
                    Err(format!("恢复系统代理失败：{e}"))
                }
            }
        }
    }

    pub fn restore(&mut self) {
        if cfg!(windows) {
            let _ = self.sync(false, 0, "", false);
        }
    }
}

impl Drop for SystemProxy {
    fn drop(&mut self) {
        self.restore_failed_at = None;
        self.restore();
        if let Some(guard) = self.guard.take() {
            guard.stop();
        }
    }
}

fn apply(port: u16, bypass: &str) -> Result<(), String> {
    winutil::reg_set_str(INTERNET_SETTINGS, "ProxyServer", &format!("127.0.0.1:{port}"))?;
    winutil::reg_set_str(INTERNET_SETTINGS, "ProxyOverride", bypass)?;
    winutil::reg_set_u32(INTERNET_SETTINGS, "ProxyEnable", 1)?;
    winutil::refresh_internet();
    PROXY_APPLIED.store(true, Ordering::SeqCst);
    Ok(())
}

fn restore(snapshot: &Snapshot) -> Result<(), String> {
    match &snapshot.server {
        Some(value) => winutil::reg_set_str(INTERNET_SETTINGS, "ProxyServer", value)?,
        None => winutil::reg_delete(INTERNET_SETTINGS, "ProxyServer")?,
    }
    match &snapshot.override_list {
        Some(value) => winutil::reg_set_str(INTERNET_SETTINGS, "ProxyOverride", value)?,
        None => winutil::reg_delete(INTERNET_SETTINGS, "ProxyOverride")?,
    }
    match snapshot.enable {
        Some(value) => winutil::reg_set_u32(INTERNET_SETTINGS, "ProxyEnable", value)?,
        None => winutil::reg_delete(INTERNET_SETTINGS, "ProxyEnable")?,
    }
    winutil::refresh_internet();
    PROXY_APPLIED.store(false, Ordering::SeqCst);
    Ok(())
}

static PROXY_APPLIED: AtomicBool = AtomicBool::new(false);

/// With `panic = "abort"` a panic skips every Drop, leaving the system proxy pointing at a
/// kernel that the job object already killed. Restore it from the panic hook instead.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if PROXY_APPLIED.swap(false, Ordering::SeqCst) {
            match load_snapshot() {
                Some(snapshot) => {
                    let _ = restore(&snapshot);
                }
                None => {
                    let _ = winutil::reg_set_u32(INTERNET_SETTINGS, "ProxyEnable", 0);
                    winutil::refresh_internet();
                }
            }
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::normalize_bypass;

    #[test]
    fn normalizes_bypass_lines_and_semicolons() {
        assert_eq!(
            normalize_bypass(" localhost \n\n*.local; 127.* ;; localhost \r\n"),
            "localhost;*.local;127.*"
        );
        assert_eq!(normalize_bypass("   \n "), "");
        assert_eq!(normalize_bypass("a;b"), "a;b");
    }
}
