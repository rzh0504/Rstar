//! Concord core sidecar and the live data bridge (Clash REST + WebSocket).

mod config;
mod events;
pub mod http;
mod latency;
mod parser;
pub mod profiles;
mod subscription;
mod ws;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cpui::Waker;
use serde_json::Value;

use self::config::{ConfigTask, disable_tun_before_exit, get_configs, lock_config, port_available, refresh_configs, set_tun_enabled, spawn_config_worker};
use self::events::Event;
pub use self::events::{Notice, NoticeKind};
use self::http::Api;
use self::parser::{parse_connections, parse_proxies, parse_rule_providers, parse_rules};
use self::subscription::spawn_scheduler;
use crate::logfile::LogFile;
use crate::model::*;

const MAX_CLOSED_CONNECTIONS: usize = 500;
const DEFAULT_INTERVAL_HOURS: u32 = 24;
const TUN_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(750);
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
        self.lock_urls().get(&id).is_some_and(|current| current == url)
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
    updated_secs: u64,
    nodes: u32,
    used_bytes: u64,
    total_bytes: u64,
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
                message: "未找到 Concord 内核（concord.exe），请将其放在程序同目录或 bin 目录".into(),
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
        let config_text =
            match profiles::build_core_config_with(&profile_yaml, &override_yaml, &script, &runtime)
            {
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

/// Spawns a bridge/worker thread with a smaller stack to keep the shell's footprint low.
/// Returns false when the thread could not be created; one-shot callers must then report
/// failure themselves so pending UI state does not stick.
fn spawn_worker(f: impl FnOnce() + Send + 'static) -> bool {
    thread::Builder::new().stack_size(256 * 1024).spawn(f).is_ok()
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

fn find_concord() -> Option<PathBuf> {    let exe_name = if cfg!(windows) { "concord.exe" } else { "concord" };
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

fn free_port() -> u16 {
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
                    emit.traffic_down_bytes
                        .fetch_add(down, Ordering::Relaxed);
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

fn spawn_poller(shared: Arc<Shared>) {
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
        assert_eq!(parse_tailscale_login_line("[WARNING] [Tailscale] login failed"), None);
    }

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
