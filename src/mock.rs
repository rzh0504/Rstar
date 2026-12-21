//! Mock data and a small simulation engine, so the GUI can be built and tuned before the
//! Concord core is wired in.

use std::time::{Duration, Instant};

/// Number of samples kept for the traffic chart (one per second).
pub const HISTORY: usize = 90;

#[derive(Clone, Copy, PartialEq, Eq)]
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    Selector,
    UrlTest,
    Fallback,
    Smart,
}

impl GroupKind {
    pub fn label(self) -> &'static str {
        match self {
            GroupKind::Selector => "手动选择",
            GroupKind::UrlTest => "自动测速",
            GroupKind::Fallback => "故障转移",
            GroupKind::Smart => "智能选择",
        }
    }
}

pub struct ProxyNode {
    pub name: String,
    pub proto: &'static str,
    pub delay: Option<u32>,
}

pub struct ProxyGroup {
    pub name: String,
    pub kind: GroupKind,
    pub nodes: Vec<ProxyNode>,
    pub selected: usize,
    pub test_done: Option<Instant>,
}

impl ProxyGroup {
    pub fn testing(&self, now: Instant) -> bool {
        self.test_done.is_some_and(|done| now < done)
    }

    pub fn current(&self) -> &ProxyNode {
        &self.nodes[self.selected.min(self.nodes.len().saturating_sub(1))]
    }
}

fn node(name: &str, proto: &'static str, delay: u32) -> ProxyNode {
    ProxyNode {
        name: name.into(),
        proto,
        delay: Some(delay),
    }
}

fn pseudo(name: &str, proto: &'static str) -> ProxyNode {
    ProxyNode {
        name: name.into(),
        proto,
        delay: None,
    }
}

pub struct Profile {
    pub id: u64,
    pub name: String,
    pub url: String,
    pub updated: String,
    pub nodes: u32,
    pub used_gb: f64,
    pub total_gb: f64,
    pub interval: &'static str,
    pub active: bool,
    pub update_done: Option<Instant>,
}

impl Profile {
    pub fn updating(&self, now: Instant) -> bool {
        self.update_done.is_some_and(|done| now < done)
    }

    pub fn unlimited(&self) -> bool {
        self.total_gb <= 0.0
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
}

#[derive(Clone)]
pub struct Connection {
    pub id: u64,
    pub host: String,
    pub dest: String,
    pub net: Net,
    pub rule: String,
    pub chain: String,
    pub process: &'static str,
    pub up: u64,
    pub down: u64,
    pub base_secs: u64,
    pub since: Instant,
}

impl Connection {
    pub fn duration(&self) -> u64 {
        self.base_secs + self.since.elapsed().as_secs()
    }
}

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
}

pub struct CoreState {
    pub running: bool,
    pub mode: Mode,
    pub version: &'static str,
    pub mixed_port: u32,
    pub system_proxy: bool,
    pub tun: bool,
    pub allow_lan: bool,
}

pub enum DemoEvent {
    TestDone(String),
    ProfileUpdated(String),
}

pub struct Demo {
    pub core: CoreState,
    pub groups: Vec<ProxyGroup>,
    pub profiles: Vec<Profile>,
    pub connections: Vec<Connection>,
    pub rules: Vec<RuleEntry>,
    pub logs: Vec<LogLine>,
    pub down_hist: Vec<f32>,
    pub up_hist: Vec<f32>,
    /// KB/s.
    pub down_speed: f32,
    pub up_speed: f32,
    /// Totals for today, in MB.
    pub today_down_mb: f64,
    pub today_up_mb: f64,
    /// Simulated footprint of the GUI shell.
    pub memory_mb: f32,
    pub tick_count: u32,
    clock_secs: u32,
    rng: u64,
    next_id: u64,
    started: Instant,
}

fn next_rand(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state >> 16
}

fn rand_range(state: &mut u64, lo: u64, hi: u64) -> u64 {
    lo + next_rand(state) % (hi - lo).max(1)
}

impl Demo {
    pub fn new() -> Demo {
        let now = Instant::now();
        let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next_id: u64 = 1;

        let groups = vec![
            ProxyGroup {
                name: "节点选择".into(),
                kind: GroupKind::Selector,
                selected: 0,
                test_done: None,
                nodes: vec![
                    node("香港 01 · IEPL", "VLESS", 42),
                    node("香港 02 · BGP", "Trojan", 68),
                    node("日本 01 · BGP", "VLESS", 53),
                    node("日本 02 · SoftBank", "Trojan", 77),
                    node("新加坡 01 · IEPL", "Hysteria2", 61),
                    node("台湾 01 · HiNet", "VMess", 74),
                    node("美国 01 · 洛杉矶", "AnyTLS", 148),
                    node("韩国 01 · KT", "VLESS", 65),
                ],
            },
            ProxyGroup {
                name: "自动选择".into(),
                kind: GroupKind::UrlTest,
                selected: 1,
                test_done: None,
                nodes: vec![
                    node("香港 01 · IEPL", "VLESS", 42),
                    node("日本 01 · BGP", "VLESS", 53),
                    node("新加坡 01 · IEPL", "Hysteria2", 61),
                    node("台湾 01 · HiNet", "VMess", 74),
                    node("美国 01 · 洛杉矶", "AnyTLS", 148),
                    node("韩国 01 · KT", "VLESS", 65),
                ],
            },
            ProxyGroup {
                name: "流媒体".into(),
                kind: GroupKind::Selector,
                selected: 2,
                test_done: None,
                nodes: vec![
                    node("香港 02 · BGP", "Trojan", 68),
                    node("日本 02 · SoftBank", "Trojan", 77),
                    node("新加坡 01 · IEPL", "Hysteria2", 61),
                    node("美国 02 · 家宽", "Trojan", 172),
                ],
            },
            ProxyGroup {
                name: "AI 服务".into(),
                kind: GroupKind::Fallback,
                selected: 0,
                test_done: None,
                nodes: vec![
                    node("美国 01 · 洛杉矶", "AnyTLS", 148),
                    node("日本 01 · BGP", "VLESS", 53),
                    node("新加坡 01 · IEPL", "Hysteria2", 61),
                    node("香港 01 · IEPL", "VLESS", 42),
                ],
            },
            ProxyGroup {
                name: "智能选择".into(),
                kind: GroupKind::Smart,
                selected: 2,
                test_done: None,
                nodes: vec![
                    node("新加坡 01 · IEPL", "Hysteria2", 61),
                    node("日本 01 · BGP", "VLESS", 53),
                    node("香港 01 · IEPL", "VLESS", 42),
                    node("美国 01 · 洛杉矶", "AnyTLS", 148),
                ],
            },
            ProxyGroup {
                name: "广告拦截".into(),
                kind: GroupKind::Selector,
                selected: 0,
                test_done: None,
                nodes: vec![pseudo("REJECT", "REJECT"), pseudo("DIRECT", "DIRECT")],
            },
        ];

        let profiles = vec![
            Profile {
                id: 1,
                name: "个人订阅".into(),
                url: "https://sub.example.com/api/v1/client/subscribe?token=8f3a…c21".into(),
                updated: "12 分钟前".into(),
                nodes: 36,
                used_gb: 128.4,
                total_gb: 500.0,
                interval: "每 24 小时",
                active: true,
                update_done: None,
            },
            Profile {
                id: 2,
                name: "备用机场 · IEPL".into(),
                url: "https://sub.backup.example.net/link/Ab3dE9fG?clash=1".into(),
                updated: "3 小时前".into(),
                nodes: 18,
                used_gb: 45.2,
                total_gb: 200.0,
                interval: "每 12 小时",
                active: false,
                update_done: None,
            },
            Profile {
                id: 3,
                name: "自建节点".into(),
                url: "本地文件 · ~/.config/rstar/nodes.yaml".into(),
                updated: "昨天".into(),
                nodes: 6,
                used_gb: 12.6,
                total_gb: 0.0,
                interval: "仅手动更新",
                active: false,
                update_done: None,
            },
        ];

        let connections = make_connections(&mut rng, &mut next_id, now);
        let rules = make_rules(&mut rng);

        let mut demo = Demo {
            core: CoreState {
                running: true,
                mode: Mode::Rule,
                version: "0.1.0",
                mixed_port: 7890,
                system_proxy: true,
                tun: false,
                allow_lan: false,
            },
            groups,
            profiles,
            connections,
            rules,
            logs: Vec::new(),
            down_hist: Vec::with_capacity(HISTORY),
            up_hist: Vec::with_capacity(HISTORY),
            down_speed: 0.0,
            up_speed: 0.0,
            today_down_mb: 3520.0,
            today_up_mb: 412.0,
            memory_mb: 21.8,
            tick_count: 0,
            clock_secs: 20 * 3600 + 12 * 60,
            rng,
            next_id,
            started: now,
        };

        for i in 0..HISTORY {
            let tt = i as f32 - HISTORY as f32;
            let down = 1650.0 + 820.0 * (tt * 0.032).sin() + 380.0 * (tt * 0.083 + 1.1).sin();
            let up = 190.0 + 85.0 * (tt * 0.047 + 0.6).sin() + 40.0 * (tt * 0.13).sin();
            demo.down_hist.push(down.max(120.0));
            demo.up_hist.push(up.max(24.0));
        }
        demo.down_speed = *demo.down_hist.last().unwrap_or(&0.0);
        demo.up_speed = *demo.up_hist.last().unwrap_or(&0.0);

        for (level, message) in SEED_LOGS {
            demo.clock_secs += 2;
            demo.logs.push(LogLine {
                time: clock_text(demo.clock_secs),
                level: *level,
                message: (*message).into(),
            });
        }
        demo
    }

    /// Advances the simulation; call about once per second.
    pub fn tick(&mut self, now: Instant) -> Vec<DemoEvent> {
        let mut events = Vec::new();
        let mut rng = self.rng;
        self.tick_count = self.tick_count.wrapping_add(1);
        self.clock_secs += 1;

        for group in &mut self.groups {
            if let Some(done) = group.test_done
                && now >= done
            {
                group.test_done = None;
                for n in &mut group.nodes {
                    if n.proto == "DIRECT" || n.proto == "REJECT" {
                        continue;
                    }
                    let r = next_rand(&mut rng) % 100;
                    n.delay = if r < 5 {
                        None
                    } else {
                        Some(rand_range(&mut rng, 26, 236) as u32)
                    };
                }
                events.push(DemoEvent::TestDone(group.name.clone()));
            }
        }

        for profile in &mut self.profiles {
            if let Some(done) = profile.update_done
                && now >= done
            {
                profile.update_done = None;
                profile.updated = "刚刚".into();
                let nodes = rand_range(&mut rng, 12, 48) as u32;
                profile.nodes = nodes;
                events.push(DemoEvent::ProfileUpdated(profile.name.clone()));
            }
        }

        let t = self.started.elapsed().as_secs_f32();
        if self.core.running {
            let jitter_d = rand_range(&mut rng, 0, 400) as f32 - 200.0;
            let jitter_u = rand_range(&mut rng, 0, 80) as f32 - 40.0;
            let down = 1650.0
                + 820.0 * (t * 0.32).sin()
                + 380.0 * (t * 0.83 + 1.1).sin()
                + jitter_d;
            let up = 190.0
                + 85.0 * (t * 0.47 + 0.6).sin()
                + 40.0 * (t * 1.3).sin()
                + jitter_u;
            self.down_speed = down.max(120.0);
            self.up_speed = up.max(24.0);
            self.today_down_mb += f64::from(self.down_speed) / 1024.0;
            self.today_up_mb += f64::from(self.up_speed) / 1024.0;
            self.memory_mb = 21.6 + 0.7 * (t * 0.07).sin() + (next_rand(&mut rng) % 30) as f32 / 100.0;

            if self.tick_count % 23 == 0 {
                self.push_log(LogLevel::Warning, "节点 德国 01 · 法兰克福 延迟较高（201 ms）");
            } else if self.tick_count % 37 == 0 {
                self.push_log(LogLevel::Error, "dial 英国 01 · 伦敦: i/o timeout");
            } else {
                let (level, message) = LOG_SCRIPTS[self.tick_count as usize % LOG_SCRIPTS.len()];
                self.push_log(level, message);
            }
        } else {
            self.down_speed = 0.0;
            self.up_speed = 0.0;
        }

        self.down_hist.push(self.down_speed);
        self.up_hist.push(self.up_speed);
        if self.down_hist.len() > HISTORY {
            self.down_hist.remove(0);
            self.up_hist.remove(0);
        }

        self.rng = rng;
        events
    }

    pub fn push_log(&mut self, level: LogLevel, message: impl Into<String>) {
        self.logs.push(LogLine {
            time: clock_text(self.clock_secs),
            level,
            message: message.into(),
        });
        if self.logs.len() > 2000 {
            self.logs.remove(0);
        }
    }

    pub fn any_testing(&self, now: Instant) -> bool {
        self.groups.iter().any(|g| g.testing(now))
    }

    pub fn any_updating(&self, now: Instant) -> bool {
        self.profiles.iter().any(|p| p.updating(now))
    }

    /// Whether a simulated timed operation is still running, so frames should come faster.
    pub fn busy(&self, now: Instant) -> bool {
        self.any_testing(now) || self.any_updating(now)
    }

    pub fn test_group(&mut self, idx: usize, now: Instant) {
        if let Some(group) = self.groups.get_mut(idx) {
            group.test_done = Some(now + Duration::from_millis(1400));
        }
    }

    pub fn test_all(&mut self, now: Instant) {
        let done = now + Duration::from_millis(1400);
        for group in &mut self.groups {
            group.test_done = Some(done);
        }
    }

    pub fn update_profile(&mut self, id: u64, now: Instant) {
        if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) {
            profile.update_done = Some(now + Duration::from_millis(1500));
        }
    }

    pub fn update_all_profiles(&mut self, now: Instant) {
        let done = now + Duration::from_millis(1500);
        for profile in &mut self.profiles {
            profile.update_done = Some(done);
        }
    }

    pub fn add_profile(&mut self, name: String, url: String) {
        self.next_id += 1;
        let id = self.next_id;
        self.profiles.push(Profile {
            id,
            name,
            url,
            updated: "刚刚".into(),
            nodes: 24,
            used_gb: 0.0,
            total_gb: 100.0,
            interval: "每 24 小时",
            active: false,
            update_done: None,
        });
    }

    pub fn delete_profile(&mut self, id: u64) {
        let was_active = self
            .profiles
            .iter()
            .find(|p| p.id == id)
            .is_some_and(|p| p.active);
        self.profiles.retain(|p| p.id != id);
        if was_active && let Some(first) = self.profiles.first_mut() {
            first.active = true;
        }
    }

    pub fn activate_profile(&mut self, id: u64) {
        for profile in &mut self.profiles {
            profile.active = profile.id == id;
        }
    }

    pub fn close_connection(&mut self, id: u64) {
        self.connections.retain(|c| c.id != id);
    }

    pub fn close_all_connections(&mut self) {
        self.connections.clear();
    }

    pub fn reset_connections(&mut self) {
        self.connections = make_connections(&mut self.rng, &mut self.next_id, Instant::now());
    }
}

fn clock_text(secs: u32) -> String {
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

const SEED_LOGS: &[(LogLevel, &str)] = &[
    (LogLevel::Info, "configuration loaded: 个人订阅 · 36 proxies · 458 rules"),
    (LogLevel::Info, "mixed listener started at 127.0.0.1:7890"),
    (LogLevel::Debug, "dns: nameserver 223.5.5.5, 119.29.29.29 (udp)"),
    (LogLevel::Debug, "tun: disabled (not configured)"),
    (LogLevel::Info, "proxy \"节点选择\" selected 香港 01 · IEPL"),
    (LogLevel::Info, "proxy \"自动选择\" selected 日本 01 · BGP"),
    (LogLevel::Info, "rule match: www.google.com → 节点选择"),
    (LogLevel::Debug, "dial VLESS 香港 01 · IEPL via tcp:443"),
    (LogLevel::Info, "dns query: api.github.com A → 140.82.112.6"),
    (LogLevel::Debug, "tcp connection to 140.82.112.6:443 established"),
    (LogLevel::Info, "rule match: api.openai.com → AI 服务"),
    (LogLevel::Info, "rule match: upos-sz-mirror.bilivideo.com → DIRECT"),
    (LogLevel::Debug, "sniffer: tls sni=api.anthropic.com"),
    (LogLevel::Info, "health check ok: 新加坡 01 · IEPL 61 ms"),
];

const LOG_SCRIPTS: &[(LogLevel, &str)] = &[
    (LogLevel::Info, "rule match: www.google.com → 节点选择"),
    (LogLevel::Debug, "dial VLESS 香港 01 · IEPL via tcp:443"),
    (LogLevel::Debug, "tcp connection to 142.250.72.14:443 established"),
    (LogLevel::Info, "dns query: i.ytimg.com A → 142.250.72.22"),
    (LogLevel::Info, "rule match: api.openai.com → AI 服务"),
    (LogLevel::Debug, "sniffer: tls sni=claude.ai"),
    (LogLevel::Info, "health check ok: 香港 01 · IEPL 42 ms"),
    (LogLevel::Debug, "udp association to 1.1.1.1:53 established"),
    (LogLevel::Info, "rule match: upos-sz-mirror.bilivideo.com → DIRECT"),
    (LogLevel::Debug, "tcp connection closed: 151.101.1.229:443"),
    (LogLevel::Info, "dns cache hit: cdn.jsdelivr.net"),
    (LogLevel::Debug, "dial Trojan 新加坡 01 · IEPL via tcp:443"),
];

fn make_connections(rng: &mut u64, next_id: &mut u64, now: Instant) -> Vec<Connection> {
    let pool: [(&str, &str, &str, Net); 40] = [
        ("api.github.com", "DOMAIN-SUFFIX,github.com", "节点选择 → 香港 01 · IEPL", Net::Tcp),
        ("github.com", "DOMAIN-SUFFIX,github.com", "节点选择 → 香港 01 · IEPL", Net::Tcp),
        ("objects.githubusercontent.com", "DOMAIN-SUFFIX,githubusercontent.com", "节点选择 → 日本 01 · BGP", Net::Tcp),
        ("api.openai.com", "DOMAIN,api.openai.com", "AI 服务 → 美国 01 · 洛杉矶", Net::Tcp),
        ("chatgpt.com", "DOMAIN-SUFFIX,openai.com", "AI 服务 → 美国 01 · 洛杉矶", Net::Tcp),
        ("claude.ai", "DOMAIN-SUFFIX,claude.ai", "AI 服务 → 美国 01 · 洛杉矶", Net::Tcp),
        ("api.anthropic.com", "DOMAIN-SUFFIX,anthropic.com", "AI 服务 → 美国 01 · 洛杉矶", Net::Tcp),
        ("www.youtube.com", "DOMAIN-SUFFIX,youtube.com", "流媒体 → 新加坡 01 · IEPL", Net::Tcp),
        ("rr1.googlevideo.com", "DOMAIN-SUFFIX,googlevideo.com", "流媒体 → 新加坡 01 · IEPL", Net::Udp),
        ("i.ytimg.com", "DOMAIN-SUFFIX,ytimg.com", "流媒体 → 新加坡 01 · IEPL", Net::Tcp),
        ("x.com", "DOMAIN-SUFFIX,x.com", "节点选择 → 日本 01 · BGP", Net::Tcp),
        ("api.x.com", "DOMAIN-SUFFIX,x.com", "节点选择 → 日本 01 · BGP", Net::Tcp),
        ("api.telegram.org", "DOMAIN-KEYWORD,telegram", "节点选择 → 香港 02 · BGP", Net::Tcp),
        ("cdn.jsdelivr.net", "DOMAIN-SUFFIX,jsdelivr.net", "节点选择 → 香港 01 · IEPL", Net::Tcp),
        ("fonts.googleapis.com", "DOMAIN-SUFFIX,googleapis.com", "节点选择 → 香港 01 · IEPL", Net::Tcp),
        ("www.google.com", "DOMAIN-SUFFIX,google.com", "节点选择 → 香港 01 · IEPL", Net::Tcp),
        ("store.steampowered.com", "DOMAIN-SUFFIX,steampowered.com", "节点选择 → 台湾 01 · HiNet", Net::Tcp),
        ("api.steampowered.com", "DOMAIN-SUFFIX,steampowered.com", "节点选择 → 台湾 01 · HiNet", Net::Tcp),
        ("discord.com", "DOMAIN-SUFFIX,discord.com", "节点选择 → 日本 01 · BGP", Net::Tcp),
        ("gateway.discord.gg", "DOMAIN-SUFFIX,discord.gg", "节点选择 → 日本 01 · BGP", Net::Tcp),
        ("open.spotify.com", "DOMAIN-SUFFIX,spotify.com", "流媒体 → 新加坡 01 · IEPL", Net::Tcp),
        ("spclient.wg.spotify.com", "DOMAIN-SUFFIX,spotify.com", "流媒体 → 新加坡 01 · IEPL", Net::Udp),
        ("api.bilibili.com", "DOMAIN-SUFFIX,bilibili.com", "DIRECT", Net::Tcp),
        ("upos-sz-mirror.bilivideo.com", "DOMAIN-SUFFIX,bilivideo.com", "DIRECT", Net::Tcp),
        ("www.zhihu.com", "DOMAIN-SUFFIX,zhihu.com", "DIRECT", Net::Tcp),
        ("api.weixin.qq.com", "DOMAIN-SUFFIX,weixin.qq.com", "DIRECT", Net::Tcp),
        ("www.netflix.com", "DOMAIN-SUFFIX,netflix.com", "流媒体 → 美国 02 · 家宽", Net::Tcp),
        ("ipv4-c001.nflxvideo.net", "DOMAIN-SUFFIX,nflxvideo.net", "流媒体 → 美国 02 · 家宽", Net::Udp),
        ("registry.npmjs.org", "DOMAIN-SUFFIX,npmjs.org", "节点选择 → 新加坡 01 · IEPL", Net::Tcp),
        ("static.crates.io", "DOMAIN-SUFFIX,crates.io", "节点选择 → 新加坡 01 · IEPL", Net::Tcp),
        ("docs.rs", "DOMAIN-SUFFIX,docs.rs", "节点选择 → 香港 01 · IEPL", Net::Tcp),
        ("pypi.org", "DOMAIN-SUFFIX,pypi.org", "节点选择 → 香港 01 · IEPL", Net::Tcp),
        ("files.pythonhosted.org", "DOMAIN-SUFFIX,pythonhosted.org", "节点选择 → 香港 01 · IEPL", Net::Tcp),
        ("huggingface.co", "DOMAIN-SUFFIX,huggingface.co", "AI 服务 → 美国 01 · 洛杉矶", Net::Tcp),
        ("cdn-lfs.huggingface.co", "DOMAIN-SUFFIX,huggingface.co", "AI 服务 → 美国 01 · 洛杉矶", Net::Tcp),
        ("www.cloudflare.com", "DOMAIN-SUFFIX,cloudflare.com", "节点选择 → 香港 02 · BGP", Net::Tcp),
        ("1.1.1.1", "IP-CIDR,1.1.1.0/24", "节点选择 → 香港 02 · BGP", Net::Udp),
        ("steamcommunity.com", "DOMAIN-SUFFIX,steamcommunity.com", "节点选择 → 台湾 01 · HiNet", Net::Tcp),
        ("store.epicgames.com", "DOMAIN-SUFFIX,epicgames.com", "节点选择 → 美国 01 · 洛杉矶", Net::Tcp),
        ("www.reddit.com", "DOMAIN-SUFFIX,reddit.com", "节点选择 → 日本 01 · BGP", Net::Tcp),
    ];
    let apps = [
        "chrome.exe",
        "msedge.exe",
        "Code.exe",
        "Spotify.exe",
        "Telegram.exe",
        "steam.exe",
        "Discord.exe",
        "WeChat.exe",
        "WindowsTerminal.exe",
        "firefox.exe",
    ];

    let mut list = Vec::with_capacity(54);
    for (i, (host, rule, chain, net)) in (0..54usize).zip(pool.iter().cycle()) {
        *next_id += 1;
        let id = *next_id;
        let port = [443, 443, 443, 80, 5222, 8443, 443, 3478][i % 8];
        let dest = format!(
            "{}.{}.{}.{}:{port}",
            [23, 104, 140, 142, 151, 172][next_rand(rng) as usize % 6],
            rand_range(rng, 1, 250),
            rand_range(rng, 1, 250),
            rand_range(rng, 1, 250)
        );
        let up = rand_range(rng, 900, 900_000);
        let down = if i % 9 == 0 {
            rand_range(rng, 20_000_000, 180_000_000)
        } else {
            rand_range(rng, 30_000, 3_000_000)
        };
        list.push(Connection {
            id,
            host: (*host).into(),
            dest,
            net: *net,
            rule: (*rule).into(),
            chain: (*chain).into(),
            process: apps[next_rand(rng) as usize % apps.len()],
            up,
            down,
            base_secs: rand_range(rng, 4, 5400),
            since: now,
        });
    }
    list.sort_by(|a, b| b.down.cmp(&a.down));
    list
}

fn make_rules(rng: &mut u64) -> Vec<RuleEntry> {
    let mut rules = Vec::with_capacity(470);

    let seeds: [(&str, &str, &str, u32); 17] = [
        ("DOMAIN-SUFFIX", "openai.com", "AI 服务", 2841),
        ("DOMAIN-SUFFIX", "anthropic.com", "AI 服务", 963),
        ("DOMAIN-SUFFIX", "claude.ai", "AI 服务", 1420),
        ("DOMAIN-SUFFIX", "youtube.com", "流媒体", 5120),
        ("DOMAIN-SUFFIX", "googlevideo.com", "流媒体", 3894),
        ("DOMAIN-SUFFIX", "netflix.com", "流媒体", 2210),
        ("DOMAIN-KEYWORD", "telegram", "节点选择", 1670),
        ("DOMAIN-SUFFIX", "github.com", "节点选择", 3490),
        ("DOMAIN-SUFFIX", "githubusercontent.com", "节点选择", 1120),
        ("DOMAIN-SUFFIX", "google.com", "节点选择", 6610),
        ("RULE-SET", "geosite-cn", "DIRECT", 18420),
        ("RULE-SET", "geoip-cn", "DIRECT", 9310),
        ("IP-CIDR", "192.168.0.0/16", "DIRECT", 2210),
        ("IP-CIDR", "10.0.0.0/8", "DIRECT", 870),
        ("DOMAIN-SUFFIX", "doubleclick.net", "广告拦截", 312),
        ("DOMAIN-SUFFIX", "googlesyndication.com", "广告拦截", 288),
        ("MATCH", "—", "节点选择", 4120),
    ];
    for (kind, payload, target, hits) in seeds {
        rules.push(RuleEntry {
            kind: kind.into(),
            payload: payload.into(),
            target: target.into(),
            hits,
        });
    }

    let domains = [
        "googleapis", "gstatic", "githubassets", "cloudflare", "amazonaws", "azure", "akamai",
        "fastly", "cloudfront", "discordapp", "twitch", "spotifycdn", "scdn", "steamstatic",
        "steamcdn", "epicgames", "ea", "ubisoft", "roblox", "minecraft", "mojang", "adobe",
        "dropbox", "notion", "figma", "slack", "zoom", "telegram", "whatsapp", "instagram",
        "facebook", "twitter", "redditmedia", "pinterest", "tumblr", "linkedin", "medium",
        "wikipedia", "archive", "imgur", "giphy", "vimeo", "dailymotion", "soundcloud",
        "bandcamp", "deezer", "tidal", "pixiv", "nicovideo", "bilibili",
    ];
    let tlds = ["com", "net", "org", "io", "dev", "tv", "co", "app", "me", "cn", "jp", "gg"];
    let prefixes = ["api.", "cdn.", "static.", "img.", "edge.", "assets."];

    for i in 0..430usize {
        let base = domains[next_rand(rng) as usize % domains.len()];
        let tld = tlds[next_rand(rng) as usize % tlds.len()];
        let (kind, payload) = if i % 9 == 0 {
            (
                "PROCESS-NAME",
                format!("{base}.exe"),
            )
        } else {
            match i % 5 {
                0 => ("DOMAIN-SUFFIX", format!("{base}.{tld}")),
                1 => ("DOMAIN", format!("{}{base}.{tld}", prefixes[i % prefixes.len()])),
                2 => ("DOMAIN-KEYWORD", format!("{base}-cdn")),
                3 => {
                    let a = rand_range(rng, 1, 220);
                    let b = rand_range(rng, 1, 220);
                    (
                        "IP-CIDR",
                        format!("{}.{}.{}.0/24", [31, 45, 91, 103, 104][i % 5], a, b),
                    )
                }
                _ => ("DOMAIN-SUFFIX", format!("{base}.{tld}")),
            }
        };
        let target = match i % 13 {
            0 | 1 => "广告拦截",
            2 => "流媒体",
            3 | 4 => "AI 服务",
            5 => "DIRECT",
            _ => "节点选择",
        };
        let hits = if i % 7 == 0 {
            rand_range(rng, 40, 420) as u32
        } else {
            rand_range(rng, 0, 46) as u32
        };
        rules.push(RuleEntry {
            kind: kind.into(),
            payload,
            target: target.into(),
            hits,
        });
    }
    rules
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
