//! View-model types and formatting helpers shared by the UI and the core bridge.

use std::time::{SystemTime, UNIX_EPOCH};

/// Number of samples kept for the traffic chart (one per second).
pub const HISTORY: usize = 90;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Rule,
    Global,
    Direct,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Rule => "规则",
            Mode::Global => "全局",
            Mode::Direct => "直连",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Mode::Rule => "按规则分流，未匹配的流量走默认代理",
            Mode::Global => "所有流量都通过当前选中的节点",
            Mode::Direct => "不经过代理，所有连接直接发出",
        }
    }

    pub fn api(self) -> &'static str {
        match self {
            Mode::Rule => "rule",
            Mode::Global => "global",
            Mode::Direct => "direct",
        }
    }

    pub fn from_api(value: &str) -> Option<Mode> {
        match value.to_ascii_lowercase().as_str() {
            "rule" => Some(Mode::Rule),
            "global" => Some(Mode::Global),
            "direct" => Some(Mode::Direct),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupKind {
    Selector,
    UrlTest,
    Fallback,
    LoadBalance,
    Smart,
    Other,
}

impl GroupKind {
    pub fn label(self) -> &'static str {
        match self {
            GroupKind::Selector => "手动选择",
            GroupKind::UrlTest => "自动测速",
            GroupKind::Fallback => "故障转移",
            GroupKind::LoadBalance => "负载均衡",
            GroupKind::Smart => "智能选择",
            GroupKind::Other => "代理分组",
        }
    }

    pub fn from_api(value: &str) -> GroupKind {
        match value {
            "Selector" => GroupKind::Selector,
            "URLTest" => GroupKind::UrlTest,
            "Fallback" => GroupKind::Fallback,
            "LoadBalance" => GroupKind::LoadBalance,
            "Smart" => GroupKind::Smart,
            _ => GroupKind::Other,
        }
    }
}

/// Short protocol label shown next to a node name in the proxy list.
pub fn proto_label(api_type: &str) -> String {
    match api_type {
        "Shadowsocks" => "SS".into(),
        "ShadowsocksR" => "SSR".into(),
        "Socks5" => "SOCKS5".into(),
        "Direct" => "DIRECT".into(),
        "Reject" => "REJECT".into(),
        "RejectDrop" => "REJECT-DROP".into(),
        "Compatible" => "COMPATIBLE".into(),
        "Pass" => "PASS".into(),
        "PassRule" => "PASS-RULE".into(),
        "WireGuard" => "WG".into(),
        "Vless" => "VLESS".into(),
        "Vmess" => "VMess".into(),
        other => other.into(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Delay {
    #[default]
    Untested,
    Timeout,
    Ms(u32),
}

impl Delay {
    pub fn from_ms(delay: u64) -> Delay {
        if delay == 0 {
            Delay::Timeout
        } else {
            Delay::Ms(delay.min(u64::from(u32::MAX)) as u32)
        }
    }

    pub fn label(self) -> String {
        match self {
            Delay::Untested => "—".into(),
            Delay::Timeout => "超时".into(),
            Delay::Ms(ms) => format!("{ms} ms"),
        }
    }
}

pub struct ProxyNode {
    pub name: String,
    pub proto: String,
    pub delay: Delay,
}

pub struct ProxyGroup {
    pub name: String,
    pub kind: GroupKind,
    pub nodes: Vec<ProxyNode>,
    pub selected: usize,
}

impl ProxyGroup {
    pub fn current(&self) -> Option<&ProxyNode> {
        if self.nodes.is_empty() {
            return None;
        }
        Some(&self.nodes[self.selected.min(self.nodes.len() - 1)])
    }
}

pub struct Profile {
    pub id: u64,
    pub name: String,
    pub url: String,
    pub updated_secs: u64,
    pub nodes: u32,
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub interval_hours: u32,
    pub active: bool,
    pub updating: bool,
}

impl Profile {
    pub fn unlimited(&self) -> bool {
        self.total_bytes == 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Net {
    Tcp,
    Udp,
}

impl Net {
    pub fn label(self) -> &'static str {
        match self {
            Net::Tcp => "TCP",
            Net::Udp => "UDP",
        }
    }

    pub fn from_api(value: &str) -> Net {
        if value.eq_ignore_ascii_case("udp") {
            Net::Udp
        } else {
            Net::Tcp
        }
    }
}

#[derive(Clone)]
pub struct Connection {
    pub id: String,
    pub host: String,
    pub dest: String,
    pub net: Net,
    pub rule: String,
    pub chain: String,
    pub process: String,
    pub up: u64,
    pub down: u64,
    pub start_secs: u64,
}

impl Connection {
    pub fn duration(&self) -> u64 {
        now_unix().saturating_sub(self.start_secs)
    }
}

#[derive(PartialEq, Eq)]
pub struct RuleEntry {
    pub kind: String,
    pub payload: String,
    pub target: String,
    pub hits: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warning,
    Error,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warning => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

pub struct LogLine {
    pub time: String,
    pub level: LogLevel,
    pub message: String,
    pub lower: String,
}

impl LogLine {
    pub fn new(time: String, level: LogLevel, message: String) -> LogLine {
        let lower = message.to_lowercase();
        LogLine {
            time,
            level,
            message,
            lower,
        }
    }
}

pub struct CoreStatus {
    pub running: bool,
    pub mode: Mode,
    pub version: String,
    pub mixed_port: u32,
    pub system_proxy: bool,
    pub tun: bool,
    pub allow_lan: bool,
}

impl Default for CoreStatus {
    fn default() -> Self {
        CoreStatus {
            running: false,
            mode: Mode::Rule,
            version: String::new(),
            mixed_port: 7890,
            system_proxy: true,
            tun: false,
            allow_lan: false,
        }
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Parses an RFC 3339 UTC timestamp (as the core API reports them) to Unix seconds.
pub fn parse_rfc3339_secs(text: &str) -> Option<u64> {
    let num = |a: usize, b: usize| text.get(a..b)?.parse::<i64>().ok();
    if text.len() < 19 {
        return None;
    }
    let year = num(0, 4)?;
    let month = num(5, 7)? as u32;
    let day = num(8, 10)? as u32;
    let hour = num(11, 13)?;
    let minute = num(14, 16)?;
    let second = num(17, 19)?;
    let mut secs = days_from_civil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second;
    let mut rest = text.get(19..).unwrap_or("");
    if let Some(stripped) = rest.strip_prefix('.') {
        let len = stripped
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(stripped.len());
        rest = &stripped[len..];
    }
    if rest.starts_with('-') {
        let hh = rest.get(1..3)?.parse::<i64>().ok()?;
        let mm = rest.get(4..6)?.parse::<i64>().ok()?;
        secs += hh * 3600 + mm * 60;
    } else if rest.starts_with('+') {
        let hh = rest.get(1..3)?.parse::<i64>().ok()?;
        let mm = rest.get(4..6)?.parse::<i64>().ok()?;
        secs -= hh * 3600 + mm * 60;
    }
    (secs >= 0).then_some(secs as u64)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((month as i64) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Local wall-clock time as HH:MM:SS (UTC on platforms without a local-time binding).
#[cfg(windows)]
fn local_parts() -> (u16, u16, u16, u16, u16, u16) {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut SystemTime);
    }
    let mut st = SystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe { GetLocalTime(&mut st) };
    (st.year, st.month, st.day, st.hour, st.minute, st.second)
}

#[cfg(windows)]
pub fn local_hms() -> String {
    let (_, _, _, hour, minute, second) = local_parts();
    format!("{hour:02}:{minute:02}:{second:02}")
}

#[cfg(not(windows))]
pub fn local_hms() -> String {
    let secs = now_unix() % 86_400;
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}

/// Local calendar day key, used to reset and persist daily traffic totals.
pub fn local_day_key() -> u32 {
    #[cfg(windows)]
    {
        let (year, month, day, _, _, _) = local_parts();
        u32::from(year) * 10_000 + u32::from(month) * 100 + u32::from(day)
    }
    #[cfg(not(windows))]
    {
        (now_unix() / 86_400) as u32
    }
}

pub fn fmt_ago(secs: u64) -> String {
    if secs == 0 {
        return "从未".into();
    }
    let diff = now_unix().saturating_sub(secs);
    if diff < 60 {
        "刚刚".into()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86_400 {
        format!("{} 小时前", diff / 3600)
    } else {
        format!("{} 天前", diff / 86_400)
    }
}

pub fn fmt_interval(hours: u32) -> String {
    if hours == 0 {
        "仅手动更新".into()
    } else {
        format!("每 {hours} 小时")
    }
}

pub fn fmt_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    let n = n as f64;
    if n < KB {
        format!("{:.0} B", n)
    } else if n < KB * KB {
        format!("{:.1} KB", n / KB)
    } else if n < KB * KB * KB {
        format!("{:.1} MB", n / (KB * KB))
    } else {
        format!("{:.2} GB", n / (KB * KB * KB))
    }
}

/// Formats a speed given in KB/s.
pub fn fmt_speed(kb_s: f32) -> String {
    if kb_s >= 1024.0 {
        format!("{:.2} MB/s", kb_s / 1024.0)
    } else if kb_s < 1.0 {
        "0 KB/s".into()
    } else {
        format!("{:.0} KB/s", kb_s)
    }
}

/// Formats a size in MB.
pub fn fmt_traffic(mb: f64) -> String {
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else {
        format!("{:.1} MB", mb)
    }
}

pub fn fmt_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn fmt_hits(n: u32) -> String {
    if n >= 1000 {
        format!("{:.1}k", f64::from(n) / 1000.0)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_timestamps() {
        assert_eq!(parse_rfc3339_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_secs("2026-12-21T15:26:03.076Z"), Some(1_797_866_763));
        assert_eq!(parse_rfc3339_secs("2026-12-21T23:26:03+08:00"), Some(1_797_866_763));
        assert_eq!(parse_rfc3339_secs("garbage"), None);
    }
}
