//! Persists user preferences to a small key=value file, without external dependencies.

use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cpui::Appearance;

use crate::app::{ProxySort, Rstar};
use crate::theme;

pub fn config_dir() -> PathBuf {
    if cfg!(windows)
        && let Ok(appdata) = std::env::var("APPDATA")
        && !appdata.is_empty()
    {
        return PathBuf::from(appdata).join("Rstar");
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("rstar");
    }
    if cfg!(target_os = "macos")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join("Library/Application Support/Rstar");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config/rstar");
    }
    PathBuf::from(".rstar")
}

pub fn config_path() -> PathBuf {
    config_dir().join("settings.conf")
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// A cheap hash of every persisted preference, used to skip per-frame serialization.
pub fn fingerprint(app: &Rstar) -> u64 {
    let appearance = match app.appearance {
        Appearance::System => "system",
        Appearance::Light => "light",
        Appearance::Dark => "dark",
    };
    let light = theme::LIGHT_SCHEMES
        .get(app.light_scheme)
        .map_or("winc-day", |s| s.id);
    let dark = theme::DARK_SCHEMES
        .get(app.dark_scheme)
        .map_or("winc-night", |s| s.id);
    let core = &app.core.status;
    let s = &app.settings;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    appearance.hash(&mut hasher);
    light.hash(&mut hasher);
    dark.hash(&mut hasher);
    s.ui_font.trim().hash(&mut hasher);
    s.ui_font_size.to_bits().hash(&mut hasher);
    core.mixed_port.hash(&mut hasher);
    core.allow_lan.hash(&mut hasher);
    core.system_proxy.hash(&mut hasher);
    s.proxy_bypass.trim().hash(&mut hasher);
    s.proxy_sort.hash(&mut hasher);
    s.proxy_guard.hash(&mut hasher);
    s.auto_switch_group.hash(&mut hasher);
    core.tun.hash(&mut hasher);
    s.watchdog.hash(&mut hasher);
    s.unified_delay.hash(&mut hasher);
    s.memory_limit.hash(&mut hasher);
    s.autostart.hash(&mut hasher);
    s.start_minimized.hash(&mut hasher);
    s.close_to_tray.hash(&mut hasher);
    s.global_hotkey.hash(&mut hasher);
    let ts = &s.tailscale;
    ts.enabled.hash(&mut hasher);
    ts.auth_key.trim().hash(&mut hasher);
    ts.hostname.trim().hash(&mut hasher);
    ts.control_url.trim().hash(&mut hasher);
    ts.accept_routes.hash(&mut hasher);
    ts.exit_node.trim().hash(&mut hasher);
    ts.exit_node_allow_lan_access.hash(&mut hasher);
    ts.ephemeral.hash(&mut hasher);
    ts.dialer_proxy.trim().hash(&mut hasher);
    ts.inbound_tcp.trim().hash(&mut hasher);
    ts.inbound_udp.trim().hash(&mut hasher);
    hasher.finish()
}

pub fn serialize(app: &Rstar) -> String {
    let appearance = match app.appearance {
        Appearance::System => "system",
        Appearance::Light => "light",
        Appearance::Dark => "dark",
    };
    let light = theme::LIGHT_SCHEMES
        .get(app.light_scheme)
        .map_or("winc-day", |s| s.id);
    let dark = theme::DARK_SCHEMES
        .get(app.dark_scheme)
        .map_or("winc-night", |s| s.id);
    let core = &app.core.status;
    let s = &app.settings;
    let proxy_sort = match s.proxy_sort {
        ProxySort::Default => "default",
        ProxySort::Delay => "delay",
        ProxySort::Name => "name",
    };
    format!(
        "appearance={appearance}\n\
         light_scheme={light}\n\
         dark_scheme={dark}\n\
         ui_font={}\n\
         ui_font_size={}\n\
         mixed_port={}\n\
         allow_lan={}\n\
         system_proxy={}\n\
         proxy_bypass={}\n\
         proxy_sort={proxy_sort}\n\
         proxy_guard={}\n\
         auto_switch_group={}\n\
         tun={}\n\
         watchdog={}\n\
         unified_delay={}\n\
         memory_limit={}\n\
         autostart={}\n\
         start_minimized={}\n\
         close_to_tray={}\n\
         global_hotkey={}\n\
         tailscale={}\n\
         tailscale_auth_key={}\n\
         tailscale_hostname={}\n\
         tailscale_control_url={}\n\
         tailscale_accept_routes={}\n\
         tailscale_exit_node={}\n\
         tailscale_exit_node_allow_lan_access={}\n\
         tailscale_ephemeral={}\n\
         tailscale_dialer_proxy={}\n\
         tailscale_inbound_tcp={}\n\
         tailscale_inbound_udp={}\n",
        s.ui_font.trim(),
        s.ui_font_size,
        core.mixed_port,
        core.allow_lan,
        core.system_proxy,
        s.proxy_bypass.trim(),
        s.proxy_guard,
        s.auto_switch_group,
        core.tun,
        s.watchdog,
        s.unified_delay,
        s.memory_limit,
        s.autostart,
        s.start_minimized,
        s.close_to_tray,
        s.global_hotkey,
        s.tailscale.enabled,
        s.tailscale.auth_key.trim(),
        s.tailscale.hostname.trim(),
        s.tailscale.control_url.trim(),
        s.tailscale.accept_routes,
        s.tailscale.exit_node.trim(),
        s.tailscale.exit_node_allow_lan_access,
        s.tailscale.ephemeral,
        s.tailscale.dialer_proxy.trim(),
        s.tailscale.inbound_tcp.trim(),
        s.tailscale.inbound_udp.trim()
    )
}

pub fn apply(app: &mut Rstar, text: &str) {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "appearance" => match value {
                "system" => app.appearance = Appearance::System,
                "light" => app.appearance = Appearance::Light,
                "dark" => app.appearance = Appearance::Dark,
                _ => {}
            },
            "light_scheme" => {
                if let Some(i) = theme::LIGHT_SCHEMES.iter().position(|s| s.id == value) {
                    app.light_scheme = i;
                }
            }
            "dark_scheme" => {
                if let Some(i) = theme::DARK_SCHEMES.iter().position(|s| s.id == value) {
                    app.dark_scheme = i;
                }
            }
            "ui_font" => {
                app.settings.ui_font = value.to_string();
            }
            "ui_font_size" => {
                if let Ok(v) = value.parse::<f32>()
                    && (12.0..=18.0).contains(&v)
                {
                    app.settings.ui_font_size = v.round();
                }
            }
            "mixed_port" => {
                if let Ok(v) = value.parse::<u32>()
                    && (1024..=65535).contains(&v)
                {
                    app.core.status.mixed_port = v;
                }
            }
            "allow_lan" => {
                if let Some(v) = parse_bool(value) {
                    app.core.status.allow_lan = v;
                }
            }
            "system_proxy" => {
                if let Some(v) = parse_bool(value) {
                    app.core.status.system_proxy = v;
                }
            }
            "proxy_bypass" => {
                app.settings.proxy_bypass = crate::sysproxy::normalize_bypass(value);
            }
            "proxy_sort" => match value {
                "default" => app.settings.proxy_sort = ProxySort::Default,
                "delay" => app.settings.proxy_sort = ProxySort::Delay,
                "name" => app.settings.proxy_sort = ProxySort::Name,
                _ => {}
            },
            "proxy_guard" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.proxy_guard = v;
                }
            }
            "auto_switch_group" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.auto_switch_group = v;
                }
            }
            "tun" => {
                if let Some(v) = parse_bool(value) {
                    app.core.status.tun = v;
                }
            }
            "watchdog" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.watchdog = v;
                }
            }
            "unified_delay" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.unified_delay = v;
                }
            }
            "memory_limit" => {
                if let Ok(v) = value.parse::<u32>()
                    && (crate::app::MIN_MEMORY_LIMIT..=crate::app::MAX_MEMORY_LIMIT).contains(&v)
                {
                    app.settings.memory_limit = v;
                }
            }
            "autostart" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.autostart = v;
                }
            }
            "start_minimized" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.start_minimized = v;
                }
            }
            "close_to_tray" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.close_to_tray = v;
                }
            }
            "global_hotkey" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.global_hotkey = v;
                }
            }
            "tailscale" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.tailscale.enabled = v;
                }
            }
            "tailscale_auth_key" => {
                app.settings.tailscale.auth_key = value.to_string();
            }
            "tailscale_hostname" => {
                app.settings.tailscale.hostname = value.to_string();
            }
            "tailscale_control_url" => {
                app.settings.tailscale.control_url = value.to_string();
            }
            "tailscale_accept_routes" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.tailscale.accept_routes = v;
                }
            }
            "tailscale_exit_node" => {
                app.settings.tailscale.exit_node = value.to_string();
            }
            "tailscale_exit_node_allow_lan_access" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.tailscale.exit_node_allow_lan_access = v;
                }
            }
            "tailscale_ephemeral" => {
                if let Some(v) = parse_bool(value) {
                    app.settings.tailscale.ephemeral = v;
                }
            }
            "tailscale_dialer_proxy" => {
                app.settings.tailscale.dialer_proxy = value.to_string();
            }
            "tailscale_inbound_tcp" => {
                app.settings.tailscale.inbound_tcp = value.to_string();
            }
            "tailscale_inbound_udp" => {
                app.settings.tailscale.inbound_udp = value.to_string();
            }
            _ => {}
        }
    }
}

/// Applies the saved preferences to a freshly built app.
pub fn load(app: &mut Rstar) {
    if let Ok(text) = fs::read_to_string(config_path()) {
        apply(app, &text);
    }
}

pub fn save(text: &str) -> Result<(), String> {
    let path = config_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("创建配置目录失败：{e}"))?;
    }
    write_atomic(&path, text)
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Writes `text` next to `path` and atomically replaces the target file.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".into());
    let tmp = dir.join(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(e) = fs::write(&tmp, text) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入配置失败：{e}"));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入配置失败：{e}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_content_without_leftovers() {
        let dir = std::env::temp_dir().join(format!("rstar-atomic-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("meta.json");
        write_atomic(&path, "first").unwrap();
        write_atomic(&path, "second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trips_preferences() {
        let mut source = Rstar::new_for_test();
        source.appearance = Appearance::Dark;
        source.light_scheme = 2;
        source.dark_scheme = 1;
        source.settings.ui_font = "Microsoft YaHei UI".into();
        source.settings.ui_font_size = 16.0;
        source.settings.memory_limit = 192;
        source.settings.autostart = true;
        source.settings.global_hotkey = true;
        source.settings.unified_delay = false;
        source.settings.proxy_bypass = "localhost;*.local;10.*".into();
        source.settings.proxy_sort = ProxySort::Name;
        source.settings.proxy_guard = true;
        source.settings.auto_switch_group = false;
        source.core.status.mixed_port = 7899;
        source.core.status.tun = true;
        source.core.status.allow_lan = true;
        source.core.status.system_proxy = false;
        source.settings.tailscale.enabled = true;
        source.settings.tailscale.auth_key = "tskey-auth-test".into();
        source.settings.tailscale.hostname = "rstar".into();
        source.settings.tailscale.control_url = "https://control.example.com".into();
        source.settings.tailscale.accept_routes = true;
        source.settings.tailscale.exit_node = "node-1".into();
        source.settings.tailscale.exit_node_allow_lan_access = true;
        source.settings.tailscale.ephemeral = true;
        source.settings.tailscale.dialer_proxy = "节点选择".into();
        source.settings.tailscale.inbound_tcp = "7890".into();
        source.settings.tailscale.inbound_udp = "7891".into();
        let text = serialize(&source);

        let mut target = Rstar::new_for_test();
        target.light_scheme = 0;
        target.dark_scheme = 0;
        target.settings.ui_font.clear();
        target.settings.ui_font_size = 14.0;
        target.settings.memory_limit = 64;
        target.core.status.mixed_port = 7890;
        apply(&mut target, &text);

        assert_eq!(target.appearance, Appearance::Dark);
        assert_eq!(target.light_scheme, 2);
        assert_eq!(target.dark_scheme, 1);
        assert_eq!(target.settings.ui_font, "Microsoft YaHei UI");
        assert_eq!(target.settings.ui_font_size, 16.0);
        assert_eq!(target.settings.memory_limit, 192);
        assert!(target.settings.autostart);
        assert!(target.settings.global_hotkey);
        assert!(!target.settings.unified_delay);
        assert_eq!(target.settings.proxy_bypass, "localhost;*.local;10.*");
        assert_eq!(target.settings.proxy_sort, ProxySort::Name);
        assert!(target.settings.proxy_guard);
        assert!(!target.settings.auto_switch_group);
        assert_eq!(target.core.status.mixed_port, 7899);
        assert!(target.core.status.tun);
        assert!(target.core.status.allow_lan);
        assert!(!target.core.status.system_proxy);
        assert!(target.settings.tailscale.enabled);
        assert_eq!(target.settings.tailscale.auth_key, "tskey-auth-test");
        assert_eq!(target.settings.tailscale.hostname, "rstar");
        assert_eq!(target.settings.tailscale.control_url, "https://control.example.com");
        assert!(target.settings.tailscale.accept_routes);
        assert_eq!(target.settings.tailscale.exit_node, "node-1");
        assert!(target.settings.tailscale.exit_node_allow_lan_access);
        assert!(target.settings.tailscale.ephemeral);
        assert_eq!(target.settings.tailscale.dialer_proxy, "节点选择");
        assert_eq!(target.settings.tailscale.inbound_tcp, "7890");
        assert_eq!(target.settings.tailscale.inbound_udp, "7891");
    }

    #[test]
    fn round_trips_light_appearance() {
        let mut source = Rstar::new_for_test();
        source.appearance = Appearance::Light;
        source.light_scheme = 2;
        let text = serialize(&source);
        let mut target = Rstar::new_for_test();
        target.appearance = Appearance::Dark;
        target.light_scheme = 0;
        apply(&mut target, &text);
        assert_eq!(target.appearance, Appearance::Light);
        assert_eq!(target.light_scheme, 2);
    }

    #[test]
    fn ignores_unknown_or_invalid_lines() {
        let mut app = Rstar::new_for_test();
        app.light_scheme = 1;
        app.core.status.mixed_port = 7890;
        app.core.status.tun = false;
        app.settings.ui_font_size = crate::app::DEFAULT_UI_FONT_SIZE;
        apply(
            &mut app,
            "# comment\nlight_scheme=missing\nmixed_port=70000\ntun=maybe\nui_font_size=99\nmemory_limit=60\nproxy_sort=unknown\nproxy_guard=maybe\nauto_switch_group=maybe\nunknown=1\n",
        );
        assert_eq!(app.light_scheme, 1);
        assert_eq!(app.core.status.mixed_port, 7890);
        assert!(!app.core.status.tun);
        assert_eq!(app.settings.ui_font_size, crate::app::DEFAULT_UI_FONT_SIZE);
        assert_eq!(app.settings.memory_limit, crate::app::MIN_MEMORY_LIMIT);
        assert_eq!(app.settings.proxy_sort, ProxySort::Default);
        assert!(!app.settings.proxy_guard);
        assert!(app.settings.auto_switch_group);
    }
}
