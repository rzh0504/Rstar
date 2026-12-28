//! View-model types and formatting helpers shared by the UI and the core bridge.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Rule,
    Global,
    Direct,
}

impl Mode {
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
        "Tailscale" => "TS".into(),
        "Vless" => "Vless".into(),
        "Vmess" => "Vmess".into(),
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
    pub tags: Vec<&'static str>,
    pub delay: Delay,
}

pub struct ProxyGroup {
    pub name: String,
    pub kind: GroupKind,
    pub nodes: Vec<ProxyNode>,
    pub selected: usize,
    pub fixed: String,
    pub icon: String,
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
    pub has_usage: bool,
    pub interval_hours: u32,
    pub active: bool,
    pub updating: bool,
    pub has_override: bool,
    pub has_script: bool,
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

#[derive(Clone)]
pub struct ClosedConnection {
    pub conn: Connection,
    pub closed_secs: u64,
}

impl ClosedConnection {
    pub fn duration(&self) -> u64 {
        self.closed_secs.saturating_sub(self.conn.start_secs)
    }
}

#[derive(PartialEq, Eq)]
pub struct RuleEntry {
    pub kind: String,
    pub payload: String,
    pub target: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RuleProvider {
    pub name: String,
    pub behavior: String,
    pub vehicle_type: String,
    pub rule_count: u32,
    pub updated_secs: u64,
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

static NEXT_LOG_SEQ: AtomicU64 = AtomicU64::new(1);

pub struct LogLine {
    pub seq: u64,
    pub time: String,
    pub level: LogLevel,
    pub message: String,
    pub lower: String,
}

impl LogLine {
    pub fn new(time: String, level: LogLevel, message: String) -> LogLine {
        let lower = message.to_lowercase();
        LogLine {
            seq: NEXT_LOG_SEQ.fetch_add(1, Ordering::Relaxed),
            time,
            level,
            message,
            lower,
        }
    }
}

fn scheme_len_at(bytes: &[u8], index: usize) -> Option<usize> {
    for scheme in [b"https://".as_slice(), b"http://".as_slice()] {
        if bytes.len() >= index + scheme.len()
            && bytes[index..index + scheme.len()].eq_ignore_ascii_case(scheme)
        {
            return Some(scheme.len());
        }
    }
    None
}

fn is_url_end(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b'"' | b'\'' | b'<' | b'>' | b')' | b']' | b'}')
}

/// Masks credentials, paths and queries of http(s) URLs so subscription tokens stay out of logs.
pub fn redact_links(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(scheme_len) = scheme_len_at(bytes, i) else {
            i += 1;
            continue;
        };
        let mut end = i + scheme_len;
        while end < bytes.len() && !is_url_end(bytes[end]) {
            end += 1;
        }
        let url = &text[i..end];
        let rest = &url[scheme_len..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let mut authority = &rest[..authority_end];
        if let Some(at) = authority.rfind('@') {
            authority = &authority[at + 1..];
        }
        if !authority.is_empty() {
            out.push_str(&text[copied..i]);
            out.push_str(&url[..scheme_len]);
            out.push_str(authority);
            if authority_end < rest.len() {
                out.push_str("/***");
            }
            copied = end;
        }
        i = end;
    }
    out.push_str(&text[copied..]);
    out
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

#[cfg(windows)]
pub fn local_date() -> String {
    let (year, month, day, _, _, _) = local_parts();
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(not(windows))]
pub fn local_date() -> String {
    let z = (now_unix() / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}")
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

/// Formats a subscription traffic quota compactly (e.g. `186 GB`, `1 TB`, `1.5 TB`).
pub fn fmt_quota(bytes: u64) -> String {
    fn trim_decimal(text: String) -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text
        }
    }
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;
    let b = bytes as f64;
    if b >= TIB {
        format!("{} TB", trim_decimal(format!("{:.2}", b / TIB)))
    } else if b >= GIB {
        format!("{} GB", trim_decimal(format!("{:.1}", b / GIB)))
    } else if b >= MIB {
        format!("{:.0} MB", b / MIB)
    } else {
        fmt_bytes(bytes)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_subscription_quota_units() {
        const GIB: u64 = 1024 * 1024 * 1024;
        assert_eq!(fmt_quota(0), "0 B");
        assert_eq!(fmt_quota(512), "512 B");
        assert_eq!(fmt_quota(512 * 1024 * 1024), "512 MB");
        assert_eq!(fmt_quota(186 * GIB), "186 GB");
        assert_eq!(fmt_quota(GIB * 5 / 2), "2.5 GB");
        assert_eq!(fmt_quota(1024 * GIB), "1 TB");
        assert_eq!(fmt_quota(1536 * GIB), "1.5 TB");
    }

    #[test]
    fn parses_api_timestamps() {
        assert_eq!(parse_rfc3339_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_secs("2026-12-21T15:26:03.076Z"), Some(1_797_866_763));
        assert_eq!(parse_rfc3339_secs("2026-12-21T23:26:03+08:00"), Some(1_797_866_763));
        assert_eq!(parse_rfc3339_secs("garbage"), None);
    }

    #[test]
    fn redacts_urls_in_log_lines() {
        assert_eq!(
            redact_links("GET https://example.com/sub?token=abc&x=1 failed"),
            "GET https://example.com/*** failed"
        );
        assert_eq!(
            redact_links("via http://127.0.0.1:9090/api/v1 ok"),
            "via http://127.0.0.1:9090/*** ok"
        );
        assert_eq!(
            redact_links("https://user:pass@example.com/secret"),
            "https://example.com/***"
        );
        assert_eq!(
            redact_links("plain https://example.com text"),
            "plain https://example.com text"
        );
        assert_eq!(
            redact_links("\"https://a.com/x\", \"https://b.com/y?k=v\""),
            "\"https://a.com/***\", \"https://b.com/***\""
        );
    }
}
