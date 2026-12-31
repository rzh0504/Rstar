//! Concord core sidecar and the live data bridge (Clash REST + WebSocket).

mod config;
mod events;
pub mod http;
mod latency;
mod parser;
pub mod profiles;
mod runtime;
mod subscription;
mod ws;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use cpui::Waker;
use serde_json::Value;

use self::config::{ConfigTask, refresh_configs};
use self::events::Event;
pub use self::events::{Notice, NoticeKind};
use self::http::Api;
use self::parser::{parse_connections, parse_proxies, parse_rule_providers, parse_rules};
use crate::downloads::DownloadQueue;
use crate::logfile::LogFile;
use crate::model::*;

const MAX_CLOSED_CONNECTIONS: usize = 500;
const DEFAULT_INTERVAL_HOURS: u32 = 24;
const BUILTIN_PROXIES: [&str; 6] = [
    "DIRECT",
    "REJECT",
    "REJECT-DROP",
    "COMPATIBLE",
    "PASS",
    "PASS-RULE",
];

pub struct CoreOptions {
    pub mixed_port: u32,
    pub allow_lan: bool,
    pub watchdog: bool,
    pub memory_limit_mb: u32,
    pub unified_delay: bool,
    pub tun: bool,
    pub tailscale: profiles::TailscaleConfig,
}

struct Shared {
    api: Api,
    bin: PathBuf,
    paths: profiles::Paths,
    tx: Sender<Event>,
    waker: Mutex<Option<Waker>>,
    stop: Arc<AtomicBool>,
    runtime: Mutex<profiles::RuntimeConfig>,
    child: Mutex<Option<Child>>,
    _job: Option<crate::winutil::KillOnClose>,
    config_lock: Mutex<()>,
    file_lock: Arc<Mutex<()>>,
    removed: Mutex<HashSet<u64>>,
    profile_urls: Mutex<HashMap<u64, String>>,
    poll_active: Arc<AtomicBool>,
    traffic_up_bytes: AtomicU64,
    traffic_down_bytes: AtomicU64,
}

impl Shared {
    fn emit(&self, event: Event) {
        let _ = self.tx.send(event);
        if let Ok(guard) = self.waker.lock()
            && let Some(waker) = guard.as_ref()
        {
            waker.wake();
        }
    }

    // A stop flag belongs to exactly one runtime and is never reset. Only hold the
    // cross-runtime lock for the final file operation, never for validation or HTTP.
    fn commit_file(&self, profile_id: Option<u64>, content: &str) -> Result<(), String> {
        let _guard = self.file_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure_running()?;
        let path = match profile_id {
            Some(id) if self.is_removed(id) => return Err("订阅已删除".into()),
            Some(id) => self.paths.profile_file(id),
            None => self.paths.core_config(),
        };
        crate::store::write_atomic(&path, content)
    }

    fn ensure_running(&self) -> Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err("内核已停止，任务已取消".into());
        }
        Ok(())
    }

    fn runtime(&self) -> profiles::RuntimeConfig {
        match self.runtime.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    fn update_runtime(&self, f: impl FnOnce(&mut profiles::RuntimeConfig)) {
        match self.runtime.lock() {
            Ok(mut guard) => f(&mut guard),
            Err(poisoned) => f(&mut poisoned.into_inner()),
        }
    }

    fn mark_removed(&self, id: u64) {
        let _guard = self.file_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(mut guard) = self.removed.lock() {
            guard.insert(id);
        }
    }

    fn unmark_removed(&self, id: u64) {
        if let Ok(mut guard) = self.removed.lock() {
            guard.remove(&id);
        }
    }

    fn is_removed(&self, id: u64) -> bool {
        self.removed
            .lock()
            .map(|guard| guard.contains(&id))
            .unwrap_or(false)
    }

    fn lock_urls(&self) -> std::sync::MutexGuard<'_, HashMap<u64, String>> {
        self.profile_urls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_profile_url(&self, id: u64, url: &str) {
        self.lock_urls().insert(id, url.to_string());
    }

    fn url_matches(&self, id: u64, url: &str) -> bool {
        self.lock_urls()
            .get(&id)
            .is_some_and(|current| current == url)
    }
}

struct ConfigView {
    mode: Mode,
    mixed_port: u32,
    allow_lan: bool,
    tun: bool,
}

#[derive(Default)]
struct ProfileUpdate {
    name_override: Option<String>,
    updated_secs: u64,
    nodes: u32,
    used_bytes: u64,
    total_bytes: Option<u64>,
    has_usage: bool,
    interval_hours: Option<u32>,
    apply_error: Option<String>,
    stale: bool,
}

pub struct LocalSave {
    pub id: u64,
    pub snapshot: Arc<str>,
    pub result: Result<u32, String>,
}

pub struct Core {
    pub status: CoreStatus,
    pub groups: Vec<ProxyGroup>,
    pub profiles: Vec<Profile>,
    pub connections: Vec<Connection>,
    pub closed_connections: VecDeque<ClosedConnection>,
    pub rules: Vec<RuleEntry>,
    pub rule_providers: Vec<RuleProvider>,
    pub tailscale_login_url: String,
    pub rules_version: u64,
    pub logs: VecDeque<LogLine>,
    logfile: Option<LogFile>,
    today_day: u32,
    pub today_down_mb: f64,
    pub today_up_mb: f64,
    traffic_dirty: bool,
    traffic_saved_at: Option<Instant>,
    pub memory_mb: f32,
    pub testing: HashSet<String>,
    pub testing_nodes: HashSet<String>,
    pub local_saves: Vec<LocalSave>,
    shared: Option<Arc<Shared>>,
    file_lock: Arc<Mutex<()>>,
    config_tx: Option<Sender<ConfigTask>>,
    pending_ports: VecDeque<u32>,
    downloads: DownloadQueue,
    schedule_tx: Option<Sender<u64>>,
    auto_retry: HashMap<u64, (u32, u64)>,
    rx: Option<Receiver<Event>>,
    paths: profiles::Paths,
    next_id: u64,
    waker_set: bool,
    poll_active: Arc<AtomicBool>,
}

impl Default for Core {
    fn default() -> Self {
        Core::new()
    }
}

impl Core {
    pub fn new() -> Core {
        let today_day = local_day_key();
        let (today_up_mb, today_down_mb) = load_traffic(today_day);
        let mut core = Core::with_traffic(today_day, today_up_mb, today_down_mb);
        core.logfile = Some(LogFile::new(crate::logfile::default_path()));
        core
    }

    #[cfg(test)]
    pub(crate) fn new_for_test() -> Core {
        Core::with_traffic(local_day_key(), 0.0, 0.0)
    }

    fn with_traffic(today_day: u32, today_up_mb: f64, today_down_mb: f64) -> Core {
        Core {
            status: CoreStatus::default(),
            groups: Vec::new(),
            profiles: Vec::new(),
            connections: Vec::new(),
            closed_connections: VecDeque::new(),
            rules: Vec::new(),
            rule_providers: Vec::new(),
            tailscale_login_url: String::new(),
            rules_version: 0,
            logs: VecDeque::new(),
            logfile: None,
            today_day,
            today_down_mb,
            today_up_mb,
            traffic_dirty: false,
            traffic_saved_at: None,
            memory_mb: 0.0,
            testing: HashSet::new(),
            testing_nodes: HashSet::new(),
            local_saves: Vec::new(),
            shared: None,
            file_lock: Arc::new(Mutex::new(())),
            config_tx: None,
            pending_ports: VecDeque::new(),
            downloads: DownloadQueue::default(),
            schedule_tx: None,
            auto_retry: HashMap::new(),
            rx: None,
            paths: profiles::Paths::new(),
            next_id: 1,
            waker_set: false,
            poll_active: Arc::new(AtomicBool::new(true)),
        }
    }

    fn new_shared(
        &self,
        bin: PathBuf,
        tx: Sender<Event>,
        runtime: profiles::RuntimeConfig,
        child: Option<Child>,
    ) -> Arc<Shared> {
        let job = child
            .as_ref()
            .and_then(|child| crate::winutil::KillOnClose::new().filter(|job| job.assign(child)));
        Arc::new(Shared {
            api: Api {
                port: runtime.controller_port,
                secret: runtime.secret.clone(),
            },
            bin,
            paths: self.paths.clone(),
            tx,
            waker: Mutex::new(None),
            stop: Arc::new(AtomicBool::new(false)),
            runtime: Mutex::new(runtime),
            child: Mutex::new(child),
            _job: job,
            config_lock: Mutex::new(()),
            file_lock: self.file_lock.clone(),
            removed: Mutex::new(HashSet::new()),
            profile_urls: Mutex::new(
                self.profiles
                    .iter()
                    .map(|p| (p.id, p.url.clone()))
                    .collect(),
            ),
            poll_active: self.poll_active.clone(),
            traffic_up_bytes: AtomicU64::new(0),
            traffic_down_bytes: AtomicU64::new(0),
        })
    }

    pub fn attach_waker(&mut self, waker: Waker) {
        if self.waker_set {
            return;
        }
        if let Some(shared) = &self.shared {
            if let Ok(mut guard) = shared.waker.lock() {
                *guard = Some(waker);
            }
            self.waker_set = true;
        }
    }

    pub fn set_poll_active(&mut self, active: bool) {
        let was = self.poll_active.swap(active, Ordering::Relaxed);
        if active && !was && self.status.running {
            self.spawn(|shared| {
                if !refresh_configs(&shared) {
                    return;
                }
                match shared.api.get("/connections") {
                    Ok(value) => {
                        let (items, memory) = parse_connections(&value);
                        shared.emit(Event::Connections {
                            items,
                            memory_bytes: memory,
                        });
                    }
                    Err(e) => {
                        shared.emit(Event::Toast {
                            message: format!("读取连接列表失败：{e}"),
                            kind: NoticeKind::Error,
                        });
                        return;
                    }
                }
                refresh_proxies(&shared);
            });
        }
    }

    pub fn refresh_rules_now(&mut self) {
        self.spawn(|shared| refresh_rules(&shared));
    }

    pub fn refresh_proxies_now(&mut self) {
        self.spawn(|shared| refresh_proxies(&shared));
    }

    pub fn refresh_configs_now(&mut self) {
        self.spawn(|shared| {
            refresh_configs(&shared);
        });
    }

    fn save_traffic(&mut self) {
        save_traffic_file(self.today_day, self.today_up_mb, self.today_down_mb);
        self.traffic_dirty = false;
        self.traffic_saved_at = Some(Instant::now());
    }

    fn drain_shared_traffic(&mut self) {
        let Some(shared) = &self.shared else {
            return;
        };
        let up = shared.traffic_up_bytes.swap(0, Ordering::Relaxed);
        let down = shared.traffic_down_bytes.swap(0, Ordering::Relaxed);
        if up == 0 && down == 0 {
            return;
        }
        let day = local_day_key();
        if day != self.today_day {
            self.today_day = day;
            self.today_up_mb = 0.0;
            self.today_down_mb = 0.0;
            self.save_traffic();
        }
        self.today_up_mb += up as f64 / (1024.0 * 1024.0);
        self.today_down_mb += down as f64 / (1024.0 * 1024.0);
        self.traffic_dirty = true;
    }

    fn spawn(&self, f: impl FnOnce(Arc<Shared>) + Send + 'static) {
        if let Some(shared) = &self.shared {
            let shared = shared.clone();
            spawn_worker(move || f(shared));
        }
    }

    pub fn select_proxy(&mut self, group: &str, node: &str) {
        let group = group.to_string();
        let node = node.to_string();
        self.spawn(move |shared| match shared.api.select_proxy(&group, &node) {
            Ok(()) => refresh_proxies(&shared),
            Err(e) => {
                shared.emit(Event::Toast {
                    message: format!("切换节点失败：{e}"),
                    kind: NoticeKind::Error,
                });
                refresh_proxies_quiet(&shared);
            }
        });
    }

    pub fn unfix_proxy(&mut self, group: &str) {
        let group = group.to_string();
        self.spawn(move |shared| match shared.api.unfix_proxy(&group) {
            Ok(()) => refresh_proxies(&shared),
            Err(e) => {
                shared.emit(Event::Toast {
                    message: format!("取消固定失败：{e}"),
                    kind: NoticeKind::Error,
                });
                refresh_proxies_quiet(&shared);
            }
        });
    }

    fn archive_closed(&mut self, conns: impl IntoIterator<Item = Connection>, now: u64) {
        for conn in conns {
            self.closed_connections.push_back(ClosedConnection {
                conn,
                closed_secs: now,
            });
        }
        while self.closed_connections.len() > MAX_CLOSED_CONNECTIONS {
            self.closed_connections.pop_front();
        }
    }

    pub fn close_connection(&mut self, id: &str) {
        if let Some(pos) = self.connections.iter().position(|c| c.id == id) {
            let conn = self.connections.remove(pos);
            self.archive_closed(std::iter::once(conn), now_unix());
        }
        let id = id.to_string();
        self.spawn(move |shared| {
            if let Err(e) = shared.api.close_connection(&id) {
                shared.emit(Event::Toast {
                    message: format!("关闭连接失败：{e}"),
                    kind: NoticeKind::Error,
                });
            }
        });
    }

    pub fn close_all_connections(&mut self) {
        let conns = std::mem::take(&mut self.connections);
        self.archive_closed(conns, now_unix());
        self.spawn(move |shared| {
            if let Err(e) = shared.api.close_all_connections() {
                shared.emit(Event::Toast {
                    message: format!("关闭连接失败：{e}"),
                    kind: NoticeKind::Error,
                });
            }
        });
    }

    pub fn rules_reach_group(&self, group_name: &str) -> bool {
        for rule in &self.rules {
            let mut visited = HashSet::new();
            let mut hop = self.groups.iter().find(|group| group.name == rule.target);
            while let Some(group) = hop {
                if !visited.insert(group.name.as_str()) {
                    break;
                }
                if group.name == group_name {
                    return true;
                }
                let Some(current) = group.current() else {
                    break;
                };
                hop = self.groups.iter().find(|group| group.name == current.name);
            }
        }
        false
    }

    pub fn parent_selector_for(&self, group_name: &str) -> Option<String> {
        self.groups
            .iter()
            .find(|group| {
                group.kind == GroupKind::Selector
                    && group.name != "GLOBAL"
                    && group
                        .nodes
                        .iter()
                        .any(|node| node.proto == "分组" && node.name == group_name)
            })
            .map(|group| group.name.clone())
    }
}

/// Spawns a bridge/worker thread with a smaller stack to keep the shell's footprint low.
/// Returns false when the thread could not be created; one-shot callers must then report
/// failure themselves so pending UI state does not stick.
fn spawn_worker(f: impl FnOnce() + Send + 'static) -> bool {
    thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(f)
        .is_ok()
}

fn traffic_path() -> PathBuf {
    crate::store::config_dir().join("traffic.json")
}

fn load_traffic(day: u32) -> (f64, f64) {
    let Ok(text) = fs::read_to_string(traffic_path()) else {
        return (0.0, 0.0);
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return (0.0, 0.0);
    };
    if value.get("day").and_then(Value::as_u64) != Some(u64::from(day)) {
        return (0.0, 0.0);
    }
    (
        value.get("up_mb").and_then(Value::as_f64).unwrap_or(0.0),
        value.get("down_mb").and_then(Value::as_f64).unwrap_or(0.0),
    )
}

fn save_traffic_file(day: u32, up_mb: f64, down_mb: f64) {
    let path = traffic_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let value = serde_json::json!({
        "day": day,
        "up_mb": up_mb,
        "down_mb": down_mb,
    });
    if let Ok(text) = serde_json::to_string(&value) {
        let _ = crate::store::write_atomic(&path, &text);
    }
}

fn refresh_now(shared: &Shared) {
    if !refresh_configs(shared) {
        return;
    }
    refresh_proxies(shared);
    refresh_rules(shared);
}

fn refresh_proxies(shared: &Shared) {
    refresh_proxies_with(shared, true);
}

fn refresh_proxies_quiet(shared: &Shared) {
    refresh_proxies_with(shared, false);
}

fn refresh_proxies_with(shared: &Shared, report: bool) {
    match shared.api.get_proxies() {
        Ok(value) => {
            let (groups, nodes) = parse_proxies(&value);
            shared.emit(Event::Proxies { groups, nodes });
        }
        Err(e) => {
            if report {
                shared.emit(Event::Toast {
                    message: format!("读取代理列表失败：{e}"),
                    kind: NoticeKind::Error,
                });
            }
        }
    }
}

fn refresh_rules(shared: &Shared) {
    match shared.api.get_rules() {
        Ok(value) => shared.emit(Event::Rules(parse_rules(&value))),
        Err(e) => {
            shared.emit(Event::Toast {
                message: format!("读取规则失败：{e}"),
                kind: NoticeKind::Error,
            });
            return;
        }
    }
    match shared.api.get_providers_rules() {
        Ok(value) => shared.emit(Event::RuleProviders(parse_rule_providers(&value))),
        Err(e) => shared.emit(Event::Toast {
            message: format!("读取规则组失败：{e}"),
            kind: NoticeKind::Error,
        }),
    }
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_config_path(shared: &Shared, tag: &str) -> PathBuf {
    temp_path_in(&shared.paths.core_home, tag)
}

fn temp_path_in(dir: &Path, tag: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{tag}-{}-{seq}.yaml", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_node(name: &str, proto: &str) -> ProxyNode {
        ProxyNode {
            name: name.to_string(),
            proto: proto.to_string(),
            tags: Vec::new(),
            delay: Delay::Untested,
        }
    }

    #[test]
    fn follows_rule_chain_to_parent_selector() {
        let mut core = Core::new_for_test();
        core.groups = vec![
            ProxyGroup {
                name: "GLOBAL".into(),
                kind: GroupKind::Selector,
                nodes: vec![test_node("Main", "分组")],
                selected: 0,
                fixed: String::new(),
                icon: String::new(),
            },
            ProxyGroup {
                name: "Main".into(),
                kind: GroupKind::Selector,
                nodes: vec![test_node("Auto", "分组"), test_node("Manual", "分组")],
                selected: 0,
                fixed: String::new(),
                icon: String::new(),
            },
            ProxyGroup {
                name: "Auto".into(),
                kind: GroupKind::UrlTest,
                nodes: vec![test_node("hk", "Vless")],
                selected: 0,
                fixed: String::new(),
                icon: String::new(),
            },
            ProxyGroup {
                name: "Manual".into(),
                kind: GroupKind::Selector,
                nodes: vec![test_node("hk", "Vless")],
                selected: 0,
                fixed: String::new(),
                icon: String::new(),
            },
        ];
        core.rules = vec![RuleEntry {
            kind: "MATCH".into(),
            payload: "—".into(),
            target: "Main".into(),
        }];
        assert!(core.rules_reach_group("Main"));
        assert!(core.rules_reach_group("Auto"));
        assert!(!core.rules_reach_group("Manual"));
        assert_eq!(core.parent_selector_for("Manual").as_deref(), Some("Main"));
        assert_eq!(core.parent_selector_for("Auto").as_deref(), Some("Main"));
        assert_eq!(core.parent_selector_for("Main"), None);
    }

    fn test_connection(id: &str, start_secs: u64) -> Connection {
        Connection {
            id: id.to_string(),
            host: "example.com".into(),
            dest: "1.2.3.4:443".into(),
            net: Net::Tcp,
            rule: "MATCH".into(),
            chain: "Proxy".into(),
            process: String::new(),
            up: 0,
            down: 0,
            start_secs,
        }
    }

    #[test]
    fn archives_closed_connections_in_ring_buffer() {
        let mut core = Core::new_for_test();
        core.connections.push(test_connection("a", 100));
        core.close_connection("a");
        assert!(core.connections.is_empty());
        assert_eq!(core.closed_connections.len(), 1);
        let closed = &core.closed_connections[0];
        assert_eq!(closed.conn.id, "a");
        assert!(closed.closed_secs >= 100);

        let mut core = Core::new_for_test();
        let many: Vec<Connection> = (0..MAX_CLOSED_CONNECTIONS + 5)
            .map(|i| test_connection(&i.to_string(), 0))
            .collect();
        core.archive_closed(many, 10);
        assert_eq!(core.closed_connections.len(), MAX_CLOSED_CONNECTIONS);
        assert_eq!(core.closed_connections[0].conn.id, "5");
        assert_eq!(core.closed_connections[0].duration(), 10);
    }
}
