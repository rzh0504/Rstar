//! Local profiles (Clash YAML configs), subscription downloads and core config assembly.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rquickjs::{CatchResultExt, Context, Runtime};
use serde_json::{Map, Value, json};

use crate::model::{Profile, now_unix};
use crate::store;

use super::http::decode_component;

pub const DEFAULT_PROFILE_YAML: &str = "mode: rule\nlog-level: info\nrules:\n  - MATCH,DIRECT\n";
pub const DEFAULT_PROFILE_NAME: &str = "默认配置";

#[derive(Clone)]
pub struct Paths {
    pub app_dir: PathBuf,
    pub core_home: PathBuf,
    pub profiles_dir: PathBuf,
}

impl Paths {
    pub fn new() -> Paths {
        let app_dir = store::config_dir();
        let core_home = app_dir.join("core");
        let profiles_dir = core_home.join("profiles");
        Paths {
            app_dir,
            core_home,
            profiles_dir,
        }
    }

    pub fn meta_path(&self) -> PathBuf {
        self.app_dir.join("profiles.json")
    }

    pub fn profile_file(&self, id: u64) -> PathBuf {
        self.profiles_dir.join(format!("{id}.yaml"))
    }

    pub fn override_file(&self, id: u64) -> PathBuf {
        self.profiles_dir.join(format!("{id}.override.yaml"))
    }

    pub fn script_file(&self, id: u64) -> PathBuf {
        self.profiles_dir.join(format!("{id}.js"))
    }

    pub fn core_config(&self) -> PathBuf {
        self.core_home.join("config.yaml")
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct TailscaleConfig {
    pub enabled: bool,
    pub auth_key: String,
    pub hostname: String,
    pub control_url: String,
    pub accept_routes: bool,
    pub exit_node: String,
    pub exit_node_allow_lan_access: bool,
    pub ephemeral: bool,
    pub dialer_proxy: String,
    pub inbound_tcp: String,
    pub inbound_udp: String,
}

/// Settings injected into the profile YAML each time the core config is written.
#[derive(Clone)]
pub struct RuntimeConfig {
    pub mixed_port: u32,
    pub allow_lan: bool,
    pub watchdog: bool,
    pub memory_limit_mb: u32,
    pub unified_delay: bool,
    pub controller_port: u16,
    pub secret: String,
    pub active_id: u64,
    pub tun: bool,
    pub tailscale: TailscaleConfig,
}

pub fn ensure_loaded(paths: &Paths) -> Vec<Profile> {
    let mut profiles = read_meta(paths);
    if profiles.is_empty() {
        let id = 1;
        let file = paths.profile_file(id);
        if !file.exists() {
            let _ = fs::create_dir_all(&paths.profiles_dir);
            let _ = fs::write(&file, DEFAULT_PROFILE_YAML);
        }
        profiles.push(Profile {
            id,
            name: DEFAULT_PROFILE_NAME.into(),
            url: String::new(),
            updated_secs: now_unix(),
            nodes: 0,
            used_bytes: 0,
            total_bytes: 0,
            has_usage: false,
            interval_hours: 0,
            active: true,
            updating: false,
            has_override: false,
            has_script: false,
        });
        save(paths, &profiles);
    }
    if !profiles.iter().any(|p| p.active)
        && let Some(first) = profiles.first_mut()
    {
        first.active = true;
        save(paths, &profiles);
    }
    if let Some(active) = profiles.iter().find(|p| p.active) {
        let file = paths.profile_file(active.id);
        if !file.exists() {
            let _ = fs::create_dir_all(&paths.profiles_dir);
            let _ = fs::write(&file, DEFAULT_PROFILE_YAML);
        }
    }
    profiles
}

fn read_meta(paths: &Paths) -> Vec<Profile> {
    let Ok(text) = fs::read_to_string(paths.meta_path()) else {
        return Vec::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let id = item.get("id").and_then(Value::as_u64).unwrap_or(0);
        if id == 0 {
            continue;
        }
        let used_bytes = item.get("used_bytes").and_then(Value::as_u64).unwrap_or(0);
        let total_bytes = item.get("total_bytes").and_then(Value::as_u64).unwrap_or(0);
        let has_usage = item
            .get("has_usage")
            .and_then(Value::as_bool)
            .unwrap_or(used_bytes > 0 || total_bytes > 0);
        out.push(Profile {
            id,
            name: item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            url: item
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            updated_secs: item.get("updated").and_then(Value::as_u64).unwrap_or(0),
            nodes: item.get("nodes").and_then(Value::as_u64).unwrap_or(0) as u32,
            used_bytes,
            total_bytes,
            has_usage,
            interval_hours: item
                .get("interval_hours")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32,
            active: item.get("active").and_then(Value::as_bool).unwrap_or(false),
            updating: false,
            has_override: paths.override_file(id).is_file(),
            has_script: paths.script_file(id).is_file(),
        });
    }
    out
}

pub fn save(paths: &Paths, profiles: &[Profile]) {
    let items: Vec<Value> = profiles
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "url": p.url,
                "updated": p.updated_secs,
                "nodes": p.nodes,
                "used_bytes": p.used_bytes,
                "total_bytes": p.total_bytes,
                "has_usage": p.has_usage,
                "interval_hours": p.interval_hours,
                "active": p.active,
            })
        })
        .collect();
    let path = paths.meta_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&Value::Array(items)) {
        let _ = store::write_atomic(&path, &text);
    }
}

/// Moves the profile `id` beside `target_id`; returns whether the order changed.
pub fn move_profile(profiles: &mut Vec<Profile>, id: u64, target_id: u64, after: bool) -> bool {
    if id == target_id {
        return false;
    }
    let Some(from) = profiles.iter().position(|p| p.id == id) else {
        return false;
    };
    let Some(target) = profiles.iter().position(|p| p.id == target_id) else {
        return false;
    };
    let mut to = if after { target + 1 } else { target };
    if from < to {
        to -= 1;
    }
    if from == to {
        return false;
    }
    let profile = profiles.remove(from);
    profiles.insert(to, profile);
    true
}

/// Builds the core config YAML: the profile with Rstar-managed top-level keys injected.
pub fn build_core_config(profile_yaml: &str, cfg: &RuntimeConfig) -> String {
    let tun = managed_tun_block(profile_yaml, cfg.tun);
    let managed = [
        ("mixed-port", cfg.mixed_port.to_string()),
        ("allow-lan", cfg.allow_lan.to_string()),
        (
            "external-controller",
            format!("127.0.0.1:{}", cfg.controller_port),
        ),
        ("secret", format!("\"{}\"", cfg.secret)),
        ("unified-delay", cfg.unified_delay.to_string()),
        ("memory-watchdog", cfg.watchdog.to_string()),
        (
            "memory-limit",
            if cfg.watchdog {
                (u64::from(cfg.memory_limit_mb) * 1024 * 1024).to_string()
            } else {
                "0".into()
            },
        ),
        ("tun", tun),
        ("mesh", managed_mesh_block(&cfg.tailscale)),
    ];
    inject_managed(profile_yaml, &managed)
}

fn managed_tun_block(yaml: &str, enabled: bool) -> String {
    let mut body = Vec::new();
    let mut indent = 2usize;
    let mut lines = yaml.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("tun:")
            && rest.trim().is_empty()
        {
            let mut child_indent = None;
            while let Some(&next) = lines.peek() {
                let next_trimmed = next.trim_start();
                if !next.starts_with(' ') && !next.starts_with('\t') {
                    break;
                }
                let line = lines.next().unwrap_or_default();
                if next_trimmed.is_empty() {
                    body.push(line.to_string());
                    continue;
                }
                let leading = line.len() - next_trimmed.len();
                let at_child = *child_indent.get_or_insert(leading) == leading;
                if at_child && next_trimmed.starts_with("enable:") {
                    continue;
                }
                indent = leading.min(indent).max(2);
                body.push(line.to_string());
            }
            break;
        }
    }
    if body.iter().all(|line| line.trim().is_empty()) {
        body = vec![
            "  auto-detect-interface: true".into(),
            "  auto-route: true".into(),
            "  dns-hijack:".into(),
            "  - any:53".into(),
            "  stack: gvisor".into(),
        ];
        indent = 2;
    }
    let mut out = vec![format!("{}enable: {enabled}", " ".repeat(indent))];
    out.extend(body);
    out.join("\n")
}

fn yaml_scalar(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
}

/// Parses a comma- or whitespace-separated list of TCP/UDP ports.
pub fn parse_port_list(text: &str) -> Vec<u16> {
    let mut out = Vec::new();
    for part in text.split(|c: char| c == ',' || c.is_whitespace()) {
        let Ok(port) = part.trim().parse::<u16>() else {
            continue;
        };
        if port != 0 && !out.contains(&port) {
            out.push(port);
        }
    }
    out
}

fn managed_mesh_block(ts: &TailscaleConfig) -> String {
    let mut out = vec!["  tailscale:".to_string()];
    if !ts.enabled {
        out.push("    enable: false".into());
        return out.join("\n");
    }
    out.push("    enable: true".into());
    for (key, value) in [
        ("auth-key", &ts.auth_key),
        ("hostname", &ts.hostname),
        ("control-url", &ts.control_url),
    ] {
        let value = value.trim();
        if !value.is_empty() {
            out.push(format!("    {key}: {}", yaml_scalar(value)));
        }
    }
    if ts.accept_routes {
        out.push("    accept-routes: true".into());
    }
    let exit_node = ts.exit_node.trim();
    if !exit_node.is_empty() {
        out.push(format!("    exit-node: {}", yaml_scalar(exit_node)));
    }
    if ts.exit_node_allow_lan_access {
        out.push("    exit-node-allow-lan-access: true".into());
    }
    if ts.ephemeral {
        out.push("    ephemeral: true".into());
    }
    let dialer = ts.dialer_proxy.trim();
    if !dialer.is_empty() {
        out.push(format!("    dialer-proxy: {}", yaml_scalar(dialer)));
    }
    let tcp = parse_port_list(&ts.inbound_tcp);
    let udp = parse_port_list(&ts.inbound_udp);
    if !tcp.is_empty() || !udp.is_empty() {
        out.push("    inbound:".into());
        let list = |ports: &[u16]| {
            ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !tcp.is_empty() {
            out.push(format!("      tcp: [{}]", list(&tcp)));
        }
        if !udp.is_empty() {
            out.push(format!("      udp: [{}]", list(&udp)));
        }
    }
    out.join("\n")
}

/// Builds the core config after applying the profile's override YAML and JS script.
pub fn build_core_config_with(
    profile_yaml: &str,
    override_yaml: &str,
    script: &str,
    cfg: &RuntimeConfig,
) -> Result<String, String> {
    let prepared = prepare_profile_yaml(profile_yaml, override_yaml, script)?;
    Ok(build_core_config(&prepared, cfg))
}

const SCRIPT_TIMEOUT: Duration = Duration::from_millis(2000);
const SCRIPT_MEMORY_LIMIT: usize = 64 * 1024 * 1024;
// Workers run on 256KB native stacks; keep the JS stack well below that.
const SCRIPT_STACK_LIMIT: usize = 128 * 1024;

fn parse_yaml_value(text: &str, label: &str) -> Result<Value, String> {
    serde_saphyr::from_str::<Value>(text).map_err(|e| format!("{label}解析失败：{e}"))
}

/// Parses and validates a profile YAML document.
pub fn validate_profile_yaml(yaml: &str) -> Result<(), String> {
    if yaml.trim().is_empty() {
        return Err("配置内容不能为空".into());
    }
    let doc = parse_yaml_value(yaml, "配置")?;
    if !doc.is_object() {
        return Err("配置顶层必须是 YAML 映射".into());
    }
    Ok(())
}

/// Parses and validates an override YAML document.
pub fn validate_override_yaml(override_yaml: &str) -> Result<(), String> {
    if override_yaml.trim().is_empty() {
        return Ok(());
    }
    let patch = parse_yaml_value(override_yaml, "覆写配置")?;
    let Some(patch) = patch.as_object() else {
        return Err("覆写配置顶层必须是 YAML 映射".into());
    };
    for (key, value) in patch {
        if key.starts_with("prepend-") || key.starts_with("append-") {
            if key.len() <= "prepend-".len() {
                return Err(format!("覆写配置：{key} 缺少目标字段名"));
            }
            if !value.is_array() {
                return Err(format!("覆写配置：{key} 必须是列表"));
            }
        }
    }
    Ok(())
}

/// Checks that a script parses without running its body.
pub fn validate_script_syntax(script: &str) -> Result<(), String> {
    if script.trim().is_empty() {
        return Ok(());
    }
    let runtime = Runtime::new().map_err(|e| format!("扩展脚本初始化失败：{e}"))?;
    let context = Context::full(&runtime).map_err(|e| format!("扩展脚本初始化失败：{e}"))?;
    context.with(|ctx| {
        ctx.compile(script.to_string(), "profile.js", false)
            .catch(&ctx)
            .map_err(|e| format!("扩展脚本语法错误：{e}"))
    })
}

/// Applies override YAML and the JS script to a profile YAML document, returning YAML text.
pub fn prepare_profile_yaml(
    profile_yaml: &str,
    override_yaml: &str,
    script: &str,
) -> Result<String, String> {
    let has_override = !override_yaml.trim().is_empty();
    let has_script = !script.trim().is_empty();
    if !has_override && !has_script {
        return Ok(profile_yaml.to_string());
    }
    let base = parse_yaml_value(profile_yaml, "订阅配置")?;
    let Some(base) = base.as_object() else {
        return Err("订阅配置顶层必须是 YAML 映射".into());
    };
    let mut config = base.clone();
    if has_override {
        let patch = parse_yaml_value(override_yaml, "覆写配置")?;
        let Some(patch) = patch.as_object() else {
            return Err("覆写配置顶层必须是 YAML 映射".into());
        };
        merge_override(&mut config, patch)?;
    }
    let mut merged = Value::Object(config);
    if has_script {
        let input = serde_json::to_string(&merged)
            .map_err(|e| format!("序列化订阅配置失败：{e}"))?;
        let output = run_script(&input, script)?;
        let value: Value = serde_json::from_str(&output)
            .map_err(|e| format!("扩展脚本返回值无法解析：{e}"))?;
        if !value.is_object() {
            return Err("扩展脚本必须返回配置对象".into());
        }
        merged = value;
    }
    serde_saphyr::to_string(&merged).map_err(|e| format!("生成 YAML 失败：{e}"))
}

fn merge_override(base: &mut Map<String, Value>, patch: &Map<String, Value>) -> Result<(), String> {
    for (key, value) in patch {
        if !key.starts_with("prepend-") && !key.starts_with("append-") {
            base.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in patch {
        if let Some(target) = key.strip_prefix("prepend-") {
            let Some(items) = value.as_array() else {
                return Err(format!("覆写配置：{key} 必须是列表"));
            };
            merge_list(base, target, items, true)?;
        }
    }
    for (key, value) in patch {
        if let Some(target) = key.strip_prefix("append-") {
            let Some(items) = value.as_array() else {
                return Err(format!("覆写配置：{key} 必须是列表"));
            };
            merge_list(base, target, items, false)?;
        }
    }
    Ok(())
}

fn merge_list(
    base: &mut Map<String, Value>,
    target: &str,
    items: &[Value],
    prepend: bool,
) -> Result<(), String> {
    let entry = base
        .entry(target.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(existing) = entry.as_array_mut() else {
        return Err(format!("覆写配置：{target} 不是列表，无法前插/追加"));
    };
    if prepend {
        let mut merged = items.to_vec();
        merged.append(existing);
        *existing = merged;
    } else {
        existing.extend(items.iter().cloned());
    }
    Ok(())
}

fn run_script(config_json: &str, script: &str) -> Result<String, String> {
    let runtime = Runtime::new().map_err(|e| format!("扩展脚本初始化失败：{e}"))?;
    runtime.set_memory_limit(SCRIPT_MEMORY_LIMIT);
    runtime.set_max_stack_size(SCRIPT_STACK_LIMIT);
    let deadline = Instant::now() + SCRIPT_TIMEOUT;
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).map_err(|e| format!("扩展脚本初始化失败：{e}"))?;
    context.with(|ctx| {
        ctx.globals()
            .set("__rstar_config", config_json.to_string())
            .map_err(|e| format!("扩展脚本初始化失败：{e}"))?;
        let code = format!(
            "(function() {{\n{script}\nconst config = JSON.parse(__rstar_config);\nif (typeof main === 'function') {{\nconst result = main(config);\nreturn JSON.stringify(result === undefined || result === null ? config : result);\n}}\nreturn JSON.stringify(config);\n}})()"
        );
        match ctx.eval::<String, _>(code).catch(&ctx) {
            Ok(out) => Ok(out),
            Err(e) => {
                let message = e.to_string();
                if message.to_ascii_lowercase().contains("interrupt") {
                    Err("扩展脚本执行超时（超过 2 秒）".into())
                } else {
                    Err(format!("扩展脚本执行失败：{message}"))
                }
            }
        }
    })
}

/// Replaces or prepends the given top-level scalar keys, leaving the rest of the YAML intact.
pub fn inject_managed(yaml: &str, managed: &[(&str, String)]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut lines = yaml.lines().peekable();
    if lines.peek().is_some_and(|line| line.trim_end() == "---") {
        out.push(lines.next().unwrap_or_default().to_string());
    }
    for (key, value) in managed {
        if value.contains('\n') {
            out.push(format!("{key}:"));
            out.extend(value.lines().map(str::to_string));
        } else {
            out.push(format!("{key}: {value}"));
        }
    }
    while let Some(line) = lines.next() {
        let trimmed_start = line.trim_start();
        let is_top = !line.starts_with(' ')
            && !line.starts_with('\t')
            && !trimmed_start.is_empty()
            && !trimmed_start.starts_with('#');
        if is_top
            && let Some(idx) = line.find(':')
        {
            let key = line[..idx].trim().trim_matches('"').trim_matches('\'');
            if managed.iter().any(|(managed_key, _)| *managed_key == key) {
                while let Some(next) = lines.peek() {
                    if next.starts_with(' ') || next.starts_with('\t') {
                        lines.next();
                    } else {
                        break;
                    }
                }
                continue;
            }
        }
        out.push(line.to_string());
    }
    let mut text = out.join("\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

pub fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit('@').next().unwrap_or(host);
    host.to_string()
}

pub fn count_proxies(yaml: &str) -> u32 {
    let mut in_section = false;
    let mut item_indent: Option<usize> = None;
    let mut count = 0u32;
    for line in yaml.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let leading = line.len() - line.trim_start().len();
        if leading == 0 {
            in_section = trimmed.starts_with("proxies:");
            item_indent = None;
            continue;
        }
        if in_section
            && let Some(rest) = trimmed.strip_prefix('-')
            && (rest.is_empty() || rest.starts_with(' '))
        {
            if item_indent.is_none() {
                item_indent = Some(leading);
            }
            if Some(leading) == item_indent {
                count += 1;
            }
        }
    }
    count
}

pub struct Download {
    pub body: String,
    pub name: Option<String>,
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub has_usage: bool,
    pub interval_hours: Option<u32>,
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Downloads a subscription with the system `curl`, reading the Clash-style metadata headers.
pub fn download(url: &str, tmp_dir: &Path) -> Result<Download, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("订阅链接需以 http:// 或 https:// 开头".into());
    }
    let _ = fs::create_dir_all(tmp_dir);
    let stamp = format!(
        "{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let hdr = tmp_dir.join(format!("dl-{stamp}.hdr"));
    let body_path = tmp_dir.join(format!("dl-{stamp}.body"));
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args([
        "-sS",
        "-L",
        "--max-time",
        "30",
        "--connect-timeout",
        "10",
        "-A",
        "clash.meta",
        "-D",
    ])
    .arg(&hdr)
    .arg("-o")
    .arg(&body_path)
    .arg("-w")
    .arg("%{http_code}")
    .arg("--proto")
    .arg("=http,https")
    .arg("--proto-redir")
    .arg("=http,https")
    .arg("--")
    .arg(url)
    .stdin(Stdio::null());
    quiet(&mut cmd);
    let output = cmd
        .output()
        .map_err(|e| format!("无法运行 curl 下载订阅：{e}"))?;
    let code = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let headers = fs::read_to_string(&hdr).unwrap_or_default();
    let body_bytes = fs::read(&body_path).unwrap_or_default();
    let _ = fs::remove_file(&hdr);
    let _ = fs::remove_file(&body_path);
    if !output.status.success() || !code.starts_with('2') {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if code.is_empty() {
            format!("下载订阅失败：{}", crate::model::redact_links(stderr.trim()))
        } else {
            format!("下载订阅失败：HTTP {code}")
        });
    }
    let body = String::from_utf8_lossy(&body_bytes)
        .trim_start_matches('\u{feff}')
        .to_string();
    if body.trim().is_empty() {
        return Err("订阅内容为空".into());
    }
    let (name, used_bytes, total_bytes, has_usage, interval_hours) =
        parse_download_headers(&headers);
    Ok(Download {
        body,
        name,
        used_bytes,
        total_bytes,
        has_usage,
        interval_hours,
    })
}

fn parse_download_headers(text: &str) -> (Option<String>, u64, u64, bool, Option<u32>) {
    let mut title: Option<String> = None;
    let mut disposition_name: Option<String> = None;
    let mut used = 0u64;
    let mut total = 0u64;
    let mut has_usage = false;
    let mut interval: Option<u32> = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "subscription-userinfo" => {
                has_usage = true;
                let mut upload = 0u64;
                let mut download_bytes = 0u64;
                for part in value.split(';') {
                    let Some((k, v)) = part.trim().split_once('=') else {
                        continue;
                    };
                    let n = v.trim().parse::<u64>().unwrap_or(0);
                    match k.trim().to_ascii_lowercase().as_str() {
                        "upload" => upload = n,
                        "download" => download_bytes = n,
                        "total" => total = n,
                        _ => {}
                    }
                }
                used = upload.saturating_add(download_bytes);
            }
            "profile-update-interval" => {
                if let Ok(hours) = value.parse::<f64>()
                    && hours > 0.0
                {
                    interval = Some(hours.round() as u32);
                }
            }
            "profile-title" => {
                let decoded = if let Some(encoded) = value.strip_prefix("base64:") {
                    b64_decode(encoded).unwrap_or_default()
                } else {
                    value.to_string()
                };
                let decoded = decoded.trim().to_string();
                if !decoded.is_empty() {
                    title = Some(decoded);
                }
            }
            "content-disposition" => {
                disposition_name = parse_disposition(value);
            }
            _ => {}
        }
    }
    (title.or(disposition_name), used, total, has_usage, interval)
}

fn parse_disposition(value: &str) -> Option<String> {
    for part in value.split(';') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("filename*=") {
            let raw = rest.trim_matches('"');
            let encoded = raw.split("''").nth(1).unwrap_or(raw);
            let name = decode_component(encoded);
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    for part in value.split(';') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("filename=") {
            let name = rest.trim_matches('"').trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn b64_decode(text: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for ch in text.bytes() {
        let val = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a' + 26,
            b'0'..=b'9' => ch - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    String::from_utf8(out).ok()
}

/// Checks a profile with `concord -t` and returns the error message on failure.
pub fn validate_profile(bin: &Path, file: &Path) -> Result<(), String> {
    let mut cmd = Command::new(bin);
    cmd.arg("-t")
        .arg("-c")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    quiet(&mut cmd);
    let output = cmd
        .output()
        .map_err(|e| format!("无法启动 Concord：{e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = if let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) {
        value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string)
    } else {
        None
    };
    Err(message.unwrap_or_else(|| {
        let text = format!("{} {}", stdout.trim(), stderr.trim());
        let text = text.trim().to_string();
        if text.is_empty() {
            "配置校验失败".into()
        } else {
            text
        }
    }))
}

fn quiet(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_profile(id: u64) -> Profile {
        Profile {
            id,
            name: format!("p{id}"),
            url: String::new(),
            updated_secs: 0,
            nodes: 0,
            used_bytes: 0,
            total_bytes: 0,
            has_usage: false,
            interval_hours: 0,
            active: false,
            updating: false,
            has_override: false,
            has_script: false,
        }
    }

    #[test]
    fn moves_profiles_before_after_and_across_rows() {
        let mut profiles = vec![test_profile(1), test_profile(2), test_profile(3), test_profile(4)];
        assert!(move_profile(&mut profiles, 1, 3, true));
        let ids: Vec<u64> = profiles.iter().map(|p| p.id).collect();
        assert_eq!(ids, [2, 3, 1, 4]);
        assert!(move_profile(&mut profiles, 4, 2, false));
        let ids: Vec<u64> = profiles.iter().map(|p| p.id).collect();
        assert_eq!(ids, [4, 2, 3, 1]);
        assert!(!move_profile(&mut profiles, 4, 2, false));
        assert!(move_profile(&mut profiles, 4, 2, true));
        let ids: Vec<u64> = profiles.iter().map(|p| p.id).collect();
        assert_eq!(ids, [2, 4, 3, 1]);
        assert!(!move_profile(&mut profiles, 4, 4, false));
        assert!(!move_profile(&mut profiles, 99, 2, false));
    }

    #[test]
    fn injects_managed_keys_and_drops_profile_copies() {
        let yaml = "mixed-port: 1234\nproxies:\n  - name: a\n    type: ss\nallow-lan: true\n# keep me\nexternal-controller: 0.0.0.0:9090\nrules:\n  - MATCH,DIRECT\n";
        let cfg = RuntimeConfig {
            mixed_port: 7890,
            allow_lan: false,
            watchdog: true,
            memory_limit_mb: 48,
            unified_delay: true,
            controller_port: 19090,
            secret: "s3cret".into(),
            active_id: 1,
            tun: false,
            tailscale: TailscaleConfig::default(),
        };
        let out = build_core_config(yaml, &cfg);
        assert!(out.starts_with("mixed-port: 7890\n"));
        assert!(out.contains("allow-lan: false\n"));
        assert!(out.contains("external-controller: 127.0.0.1:19090\n"));
        assert!(out.contains("secret: \"s3cret\"\n"));
        assert!(out.contains("unified-delay: true\n"));
        assert!(out.contains("memory-watchdog: true\n"));
        assert!(out.contains("memory-limit: 50331648\n"));
        assert!(!out.contains("mixed-port: 1234"));
        assert!(!out.contains("allow-lan: true"));
        assert!(!out.contains("0.0.0.0:9090"));
        assert!(out.contains("  - name: a\n    type: ss\n"));
        assert!(out.contains("# keep me\n"));
        assert!(out.contains("rules:\n  - MATCH,DIRECT\n"));
    }

    #[test]
    fn manages_tun_enable_and_keeps_profile_options() {
        let yaml = "tun:\n  enable: true\n  stack: gvisor\n  auto-route: true\nproxies:\n  - name: a\n    type: ss\n";
        let cfg = RuntimeConfig {
            mixed_port: 7890,
            allow_lan: false,
            watchdog: true,
            memory_limit_mb: 48,
            unified_delay: true,
            controller_port: 19090,
            secret: "s3cret".into(),
            active_id: 1,
            tun: false,
            tailscale: TailscaleConfig::default(),
        };
        let out = build_core_config(yaml, &cfg);
        assert!(out.contains("tun:\n  enable: false\n  stack: gvisor\n  auto-route: true\n"));
        assert!(!out.contains("enable: true"));
    }

    #[test]
    fn injects_tailscale_mesh_block() {
        let yaml = "mesh:\n  tailscale:\n    enable: false\nproxies:\n  - name: a\n    type: ss\n";
        let mut cfg = RuntimeConfig {
            mixed_port: 7890,
            allow_lan: false,
            watchdog: true,
            memory_limit_mb: 48,
            unified_delay: true,
            controller_port: 19090,
            secret: "s".into(),
            active_id: 1,
            tun: false,
            tailscale: TailscaleConfig::default(),
        };
        let disabled = build_core_config(yaml, &cfg);
        assert!(disabled.contains("mesh:\n  tailscale:\n    enable: false\nproxies:\n"));

        cfg.tailscale = TailscaleConfig {
            enabled: true,
            auth_key: "tskey-auth-abc".into(),
            hostname: "rstar-laptop".into(),
            control_url: "https://control.example.com".into(),
            accept_routes: true,
            exit_node: "100.64.0.1".into(),
            exit_node_allow_lan_access: true,
            ephemeral: true,
            dialer_proxy: "节点 选择".into(),
            inbound_tcp: "7890, 7890 8080".into(),
            inbound_udp: "7891".into(),
        };
        let enabled = build_core_config(yaml, &cfg);
        let value: Value = serde_saphyr::from_str(&enabled).unwrap();
        let ts = &value["mesh"]["tailscale"];
        assert_eq!(ts["enable"], true);
        assert_eq!(ts["auth-key"], "tskey-auth-abc");
        assert_eq!(ts["hostname"], "rstar-laptop");
        assert_eq!(ts["control-url"], "https://control.example.com");
        assert_eq!(ts["accept-routes"], true);
        assert_eq!(ts["exit-node"], "100.64.0.1");
        assert_eq!(ts["exit-node-allow-lan-access"], true);
        assert_eq!(ts["ephemeral"], true);
        assert_eq!(ts["dialer-proxy"], "节点 选择");
        assert_eq!(ts["inbound"]["tcp"], json!([7890, 8080]));
        assert_eq!(ts["inbound"]["udp"], json!([7891]));
        assert_eq!(parse_port_list("80, 443 abc 80 0 65536"), [80, 443]);
    }

    #[test]
    fn keeps_document_start_before_managed_keys() {        let yaml = "---\nproxies:\n  - name: a\n    type: ss\n";
        let out = inject_managed(yaml, &[("mixed-port", "7890".into())]);
        assert!(out.starts_with("---\nmixed-port: 7890\nproxies:\n"));
    }

    #[test]
    fn counts_proxies_in_block_sequence() {
        let yaml = "mixed-port: 7890\nproxies:\n  - name: a\n    type: ss\n  - name: b\n    type: vmess\nrules:\n  - MATCH,DIRECT\n";
        assert_eq!(count_proxies(yaml), 2);
        assert_eq!(count_proxies("rules:\n  - MATCH,DIRECT\n"), 0);
    }

    #[test]
    fn merges_override_and_runs_script() {
        let profile = "proxies:\n  - name: a\n    type: ss\nrules:\n  - MATCH,DIRECT\ndns:\n  enable: false\n";
        let override_yaml = "dns:\n  enable: true\nprepend-rules:\n  - DOMAIN-SUFFIX,example.com,DIRECT\nappend-proxies:\n  - name: b\n    type: ss\n";
        let script = "function main(config) { config['mode'] = 'global'; config.rules.push('MATCH,REJECT'); return config; }";
        let out = prepare_profile_yaml(profile, override_yaml, script).unwrap();
        let value: Value = serde_saphyr::from_str(&out).unwrap();
        assert_eq!(value["dns"]["enable"], true);
        assert_eq!(value["mode"], "global");
        let rules = value["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0], "DOMAIN-SUFFIX,example.com,DIRECT");
        assert_eq!(rules[1], "MATCH,DIRECT");
        assert_eq!(rules[2], "MATCH,REJECT");
        assert_eq!(value["proxies"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn validates_profile_yaml_document() {
        assert!(validate_profile_yaml("mode: rule\nrules:\n  - MATCH,DIRECT\n").is_ok());
        assert!(validate_profile_yaml("  \n").is_err());
        assert!(validate_profile_yaml("- a\n- b\n").is_err());
        assert!(validate_profile_yaml("proxies: [\n").is_err());
    }

    #[test]
    fn validates_override_and_script_errors() {
        assert!(validate_override_yaml("rules:\n  - MATCH,DIRECT\n").is_ok());
        assert!(validate_override_yaml("- a\n- b\n").is_err());
        assert!(validate_override_yaml("prepend-rules: not-a-list\n").is_err());
        assert!(validate_override_yaml("append-proxies:\n  name: a\n").is_err());
        assert!(validate_script_syntax("function main(config {").is_err());
        let err = prepare_profile_yaml(
            "rules:\n  - MATCH,DIRECT\n",
            "",
            "function main(config) { throw new Error('boom'); }",
        )
        .unwrap_err();
        assert!(err.contains("boom"), "{err}");
    }

    #[test]
    fn bounds_script_recursion_and_memory() {
        let base = "rules:\n  - MATCH,DIRECT\n";
        let err = prepare_profile_yaml(
            base,
            "",
            "function main(config) { function f() { return f(); } return f(); }",
        )
        .unwrap_err();
        assert!(err.contains("扩展脚本执行失败"), "{err}");
        let err = prepare_profile_yaml(
            base,
            "",
            "function main(config) { const a = []; for (;;) { a.push(new Array(1024)); } return config; }",
        )
        .unwrap_err();
        assert!(err.contains("扩展脚本"), "{err}");
    }

    #[test]
    fn parses_subscription_headers() {
        let headers = "HTTP/1.1 302 Found\r\nLocation: /x\r\n\r\nHTTP/1.1 200 OK\r\nContent-Disposition: attachment; filename*=UTF-8''%E6%B5%8B%E8%AF%95.yaml\r\nprofile-update-interval: 12\r\nprofile-title: base64:5rWL6K+V6K6i6ZiF\r\nsubscription-userinfo: upload=1048576; download=2097152; total=1073741824\r\n\r\n";
        let (name, used, total, has_usage, interval) = parse_download_headers(headers);
        assert_eq!(name.as_deref(), Some("测试订阅"));
        assert_eq!(used, 3 * 1024 * 1024);
        assert_eq!(total, 1024 * 1024 * 1024);
        assert!(has_usage);
        assert_eq!(interval, Some(12));
    }

    #[test]
    fn keeps_userinfo_from_redirect_response() {
        let headers = "HTTP/1.1 302 Found\r\nsubscription-userinfo: upload=100; download=200; total=1000000\r\nLocation: /x\r\n\r\nHTTP/1.1 200 OK\r\ncontent-type: text/yaml\r\n\r\n";
        let (_, used, total, has_usage, _) = parse_download_headers(headers);
        assert_eq!(used, 300);
        assert_eq!(total, 1000000);
        assert!(has_usage);
    }

    #[test]
    fn detects_missing_userinfo() {
        let headers = "HTTP/1.1 200 OK\r\ncontent-type: text/yaml\r\n\r\n";
        let (_, used, total, has_usage, _) = parse_download_headers(headers);
        assert_eq!(used, 0);
        assert_eq!(total, 0);
        assert!(!has_usage);
    }

    #[test]
    fn downloads_subscription_with_curl() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
        if Command::new(curl).arg("--version").output().is_err() {
            return;
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let body = "proxies:\n  - name: a\n    type: ss\nrules:\n  - MATCH,DIRECT\n";
        let server_body = body.to_string();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/yaml\r\nContent-Disposition: attachment; filename=\"test.yaml\"\r\nprofile-update-interval: 6\r\nsubscription-userinfo: upload=100; download=200; total=1000000\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    server_body.len(),
                    server_body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let tmp = std::env::temp_dir().join(format!("rstar-dl-test-{}", std::process::id()));
        let result = download(&format!("http://{addr}/sub.yaml"), &tmp);
        let _ = handle.join();
        let _ = fs::remove_dir_all(&tmp);
        let dl = result.expect("download should succeed");
        assert_eq!(dl.body, body);
        assert_eq!(dl.name.as_deref(), Some("test.yaml"));
        assert_eq!(dl.used_bytes, 300);
        assert_eq!(dl.total_bytes, 1_000_000);
        assert!(dl.has_usage);
        assert_eq!(dl.interval_hours, Some(6));
    }
}
