//! Windows system proxy takeover: points WinINet at the local mixed port and restores the
//! previous settings when turned off, when the core stops, or when the app exits.

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::store;
use crate::winutil;

const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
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

fn save_snapshot(snapshot: &Snapshot) {
    let path = snapshot_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let value = json!({
        "enable": snapshot.enable,
        "server": snapshot.server,
        "override": snapshot.override_list,
    });
    if let Ok(text) = serde_json::to_string(&value) {
        let _ = fs::write(path, text);
    }
}

pub struct SystemProxy {
    applied_port: Option<u16>,
    applied_bypass: Option<String>,
    snapshot: Option<Snapshot>,
    failed_port: Option<u16>,
    failed_bypass: Option<String>,
    restore_failed: bool,
}

impl SystemProxy {
    pub fn new() -> SystemProxy {
        SystemProxy {
            applied_port: None,
            applied_bypass: None,
            snapshot: load_snapshot(),
            failed_port: None,
            failed_bypass: None,
            restore_failed: false,
        }
    }

    #[cfg(test)]
    pub fn inert() -> SystemProxy {
        SystemProxy {
            applied_port: None,
            applied_bypass: None,
            snapshot: None,
            failed_port: None,
            failed_bypass: None,
            restore_failed: false,
        }
    }

    /// Keeps the Windows proxy pointed at `127.0.0.1:{port}` with `bypass` while `enabled`,
    /// restoring the previous settings otherwise.
    pub fn sync(
        &mut self,
        enabled: bool,
        port: u16,
        bypass: &str,
    ) -> Result<SyncOutcome, String> {
        if !cfg!(windows) {
            return Ok(SyncOutcome::Unchanged);
        }
        if enabled {
            self.restore_failed = false;
            if self.applied_port == Some(port) && self.applied_bypass.as_deref() == Some(bypass) {
                return Ok(SyncOutcome::Unchanged);
            }
            if self.failed_port == Some(port) && self.failed_bypass.as_deref() == Some(bypass) {
                return Ok(SyncOutcome::Unchanged);
            }
            let first = self.snapshot.is_none();
            if first {
                self.snapshot = Some(Snapshot {
                    enable: winutil::reg_get_u32(INTERNET_SETTINGS, "ProxyEnable"),
                    server: winutil::reg_get_str(INTERNET_SETTINGS, "ProxyServer"),
                    override_list: winutil::reg_get_str(INTERNET_SETTINGS, "ProxyOverride"),
                });
            }
            if let Some(snapshot) = &self.snapshot {
                save_snapshot(snapshot);
            }
            match apply(port, bypass) {
                Ok(()) => {
                    self.applied_port = Some(port);
                    self.applied_bypass = Some(bypass.to_string());
                    self.failed_port = None;
                    self.failed_bypass = None;
                    Ok(if first {
                        SyncOutcome::Applied
                    } else {
                        SyncOutcome::Updated
                    })
                }
                Err(e) => {
                    self.failed_port = Some(port);
                    self.failed_bypass = Some(bypass.to_string());
                    Err(format!("设置系统代理失败：{e}"))
                }
            }
        } else {
            if self.applied_port.is_none() && self.snapshot.is_none() {
                return Ok(SyncOutcome::Unchanged);
            }
            if self.restore_failed {
                return Ok(SyncOutcome::Unchanged);
            }
            let had_snapshot = self.snapshot.is_some();
            let result = match &self.snapshot {
                Some(snapshot) => restore(snapshot),
                None => Ok(()),
            };
            self.applied_port = None;
            self.applied_bypass = None;
            self.failed_port = None;
            self.failed_bypass = None;
            match result {
                Ok(()) => {
                    self.snapshot = None;
                    self.restore_failed = false;
                    let _ = fs::remove_file(snapshot_path());
                    Ok(if had_snapshot {
                        SyncOutcome::Restored
                    } else {
                        SyncOutcome::Unchanged
                    })
                }
                Err(e) => {
                    self.restore_failed = true;
                    Err(format!("恢复系统代理失败：{e}"))
                }
            }
        }
    }

    pub fn restore(&mut self) {
        if cfg!(windows) {
            let _ = self.sync(false, 0, "");
        }
    }
}

impl Drop for SystemProxy {
    fn drop(&mut self) {
        self.restore();
    }
}

fn apply(port: u16, bypass: &str) -> Result<(), String> {
    winutil::reg_set_str(INTERNET_SETTINGS, "ProxyServer", &format!("127.0.0.1:{port}"))?;
    winutil::reg_set_str(INTERNET_SETTINGS, "ProxyOverride", bypass)?;
    winutil::reg_set_u32(INTERNET_SETTINGS, "ProxyEnable", 1)?;
    winutil::refresh_internet();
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
    Ok(())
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
