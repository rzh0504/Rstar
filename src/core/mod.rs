//! Concord core sidecar and the live data bridge (Clash REST + WebSocket).

pub mod http;
pub mod profiles;
mod ws;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cpui::Waker;
use serde_json::Value;

use self::http::Api;
use crate::logfile::LogFile;
use crate::model::*;

const TEST_URL: &str = "http://www.gstatic.com/generate_204";
const TEST_TIMEOUT_MS: u32 = 5000;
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoticeKind {
    Info,
    Success,
    Warning,
    Error,
}

pub struct Notice {
    pub message: String,
    pub kind: NoticeKind,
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

#[derive(Default)]
struct Downloaded {
    updated_secs: u64,
    nodes: u32,
    used_bytes: u64,
    total_bytes: u64,
    has_usage: bool,
    interval_hours: Option<u32>,
    title: Option<String>,
    apply_error: Option<String>,
    stale: bool,
}

pub struct LocalSave {
    pub id: u64,
    pub snapshot: Arc<str>,
    pub result: Result<u32, String>,
}

enum Event {
    Online {
        version: String,
    },
    Offline {
        reason: String,
    },
    Configs(ConfigView),
    PortSettled,
    PortUnconfirmed,
    Proxies {
        groups: Vec<ProxyGroup>,
        nodes: u32,
    },
    Rules(Vec<RuleEntry>),
    RuleProviders(Vec<RuleProvider>),
    TailscaleLogin(String),
    Connections {
        items: Vec<Connection>,
        memory_bytes: u64,
    },
    Traffic,
    Log(LogLine),
    Toast {
        message: String,
        kind: NoticeKind,
    },
    TestNode {
        node: String,
        delay: Delay,
    },
    TestDone {
        groups: Vec<String>,
        nodes: Vec<String>,
        error: Option<String>,
    },
    ProfileUpdated {
        id: u64,
        is_import: bool,
        name_override: Option<String>,
        result: Result<ProfileUpdate, String>,
    },
    ProfileActivated {
        id: u64,
        result: Result<(), String>,
    },
    LocalProfileSaved(LocalSave),
    AutoUpdateTick,
}

type ConfigTask = Box<dyn FnOnce(Arc<Shared>) + Send>;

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

    /// Applies queued events from the core bridge and returns user-facing notices.
    pub fn process(&mut self) -> Vec<Notice> {
        let mut notices = Vec::new();
        self.drain_shared_traffic();
        let Some(rx) = &self.rx else {
            return notices;
        };
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        let mut profiles_dirty = false;
        for event in events {
            match event {
                Event::Online { version } => {
                    if self
                        .shared
                        .as_ref()
                        .is_some_and(|s| s.stop.load(Ordering::Acquire))
                    {
                        continue;
                    }
                    self.status.running = true;
                    self.status.version = version;
                }
                Event::Offline { reason } => {
                    self.status.running = false;
                    self.status.version.clear();
                    self.pending_ports.clear();
                    self.testing.clear();
                    self.testing_nodes.clear();
                    let old = std::mem::take(&mut self.connections);
                    self.archive_closed(old, now_unix());
                    if !reason.is_empty() {
                        notices.push(Notice {
                            message: reason,
                            kind: NoticeKind::Error,
                        });
                    }
                }
                Event::PortUnconfirmed => {
                    // Suspend the system proxy until the controller and listener agree again.
                    if self.status.running
                        && let Some(shared) = &self.shared
                    {
                        self.status.running = false;
                        self.status.version.clear();
                        spawn_poller(shared.clone());
                    }
                }
                Event::PortSettled => {
                    self.pending_ports.pop_front();
                }
                Event::Configs(cfg) => {
                    self.status.mode = cfg.mode;
                    self.status.mixed_port = cfg.mixed_port;
                    self.status.allow_lan = cfg.allow_lan;
                    self.status.tun = cfg.tun;
                }
                Event::Proxies { groups, nodes } => {
                    self.groups = groups;
                    if let Some(active) = self.profiles.iter_mut().find(|p| p.active)
                        && active.nodes != nodes
                    {
                        active.nodes = nodes;
                        profiles_dirty = true;
                    }
                }
                Event::Rules(rules) => {
                    if self.rules != rules {
                        self.rules = rules;
                        self.rules_version = self.rules_version.wrapping_add(1);
                    }
                }
                Event::RuleProviders(providers) => {
                    self.rule_providers = providers;
                }
                Event::TailscaleLogin(url) => {
                    if url.is_empty() {
                        self.tailscale_login_url.clear();
                    } else if self.tailscale_login_url != url {
                        self.tailscale_login_url = url;
                        notices.push(Notice {
                            message: "Tailscale 需要登录，可在设置中打开登录链接".into(),
                            kind: NoticeKind::Warning,
                        });
                    }
                }
                Event::Connections {
                    items,
                    memory_bytes,
                } => {
                    let now = now_unix();
                    let old = std::mem::take(&mut self.connections);
                    let closed: Vec<Connection> = {
                        let active: HashSet<&str> = items.iter().map(|c| c.id.as_str()).collect();
                        old.into_iter()
                            .filter(|c| !active.contains(c.id.as_str()))
                            .collect()
                    };
                    self.archive_closed(closed, now);
                    self.connections = items;
                    if memory_bytes > 0 {
                        self.memory_mb = memory_bytes as f32 / (1024.0 * 1024.0);
                    }
                }
                Event::Traffic => {}
                Event::Log(line) => {
                    if let Some(log) = &mut self.logfile {
                        log.write_line(
                            &local_date(),
                            &line.time,
                            line.level.label(),
                            &line.message,
                        );
                    }
                    self.logs.push_back(line);
                    if self.logs.len() > 2000 {
                        self.logs.pop_front();
                    }
                }
                Event::Toast { message, kind } => notices.push(Notice { message, kind }),
                Event::AutoUpdateTick => {
                    let now = now_unix();
                    let due: Vec<u64> = self
                        .profiles
                        .iter()
                        .filter(|profile| {
                            Self::due_for(profile, self.auto_retry.get(&profile.id))
                                .is_some_and(|at| now >= at)
                        })
                        .map(|profile| profile.id)
                        .collect();
                    for id in due {
                        let attempts = self.auto_retry.get(&id).map_or(0, |&(n, _)| n);
                        self.auto_retry.insert(id, (attempts, now + 300));
                        self.update_profile(id);
                    }
                }
                Event::TestNode { node, delay } => {
                    self.testing_nodes.remove(&node);
                    for group in &mut self.groups {
                        for entry in &mut group.nodes {
                            if entry.name == node {
                                entry.delay = delay;
                            }
                        }
                    }
                }
                Event::TestDone {
                    groups,
                    nodes,
                    error,
                } => {
                    for group in &groups {
                        self.testing.remove(group);
                    }
                    for node in &nodes {
                        self.testing_nodes.remove(node);
                    }
                    if let Some(message) = error {
                        let message = if groups.len() == 1 {
                            format!("「{}」测速失败：{message}", groups[0])
                        } else {
                            format!("测速失败：{message}")
                        };
                        notices.push(Notice {
                            message,
                            kind: NoticeKind::Error,
                        });
                    }
                }
                Event::ProfileUpdated {
                    id,
                    is_import,
                    name_override,
                    result,
                } => {
                    if !self.profiles.iter().any(|p| p.id == id) {
                        let _ = fs::remove_file(self.paths.profile_file(id));
                        continue;
                    }
                    match result {
                        Ok(upd) => {
                            if upd.stale {
                                if let Some(profile) =
                                    self.profiles.iter_mut().find(|p| p.id == id)
                                {
                                    profile.updating = false;
                                    profiles_dirty = true;
                                }
                                continue;
                            }
                            if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) {
                                profile.updating = false;
                                profile.updated_secs = upd.updated_secs;
                                profile.nodes = upd.nodes;
                                profile.used_bytes = upd.used_bytes;
                                profile.total_bytes = upd.total_bytes;
                                profile.has_usage = upd.has_usage;
                                // The server suggests a default only on first import.
                                if is_import
                                    && !profile.url.is_empty()
                                    && profile.interval_hours == DEFAULT_INTERVAL_HOURS
                                    && let Some(hours) = upd.interval_hours
                                {
                                    profile.interval_hours = hours;
                                }
                                if let Some(name) = name_override
                                    && !name.trim().is_empty()
                                {
                                    profile.name = name.trim().to_string();
                                }
                                profiles_dirty = true;
                                if let Some(err) = upd.apply_error {
                                    notices.push(Notice {
                                        message: format!(
                                            "订阅「{}」已保存，但应用失败：{err}",
                                            profile.name
                                        ),
                                        kind: NoticeKind::Warning,
                                    });
                                } else if is_import {
                                    notices.push(Notice {
                                        message: format!("订阅「{}」已导入", profile.name),
                                        kind: NoticeKind::Success,
                                    });
                                }
                            }
                            self.auto_retry.remove(&id);
                        }
                        Err(message) => {
                            let mut removed_name = None;
                            let mut retry_delay = None;
                            if is_import {
                                if let Some(pos) = self.profiles.iter().position(|p| p.id == id) {
                                    removed_name = Some(self.profiles.remove(pos).name);
                                    profiles_dirty = true;
                                }
                                self.auto_retry.remove(&id);
                            } else if let Some(profile) =
                                self.profiles.iter_mut().find(|p| p.id == id)
                            {
                                profile.updating = false;
                                profiles_dirty = true;
                                if profile.interval_hours > 0 && !profile.url.trim().is_empty() {
                                    let (failures, _) =
                                        self.auto_retry.get(&id).copied().unwrap_or((0, 0));
                                    let next = failures + 1;
                                    let delay = 300u64
                                        .saturating_mul(1u64 << (next - 1).min(6))
                                        .min(6 * 3600);
                                    self.auto_retry
                                        .insert(id, (next, now_unix() + delay));
                                    retry_delay = Some(delay);
                                }
                            }
                            let text = match removed_name {
                                Some(name) => format!("导入订阅「{name}」失败：{message}"),
                                None => match retry_delay {
                                    Some(delay) => format!(
                                        "更新订阅失败：{message}（{} 分钟后自动重试）",
                                        delay.div_ceil(60).max(1)
                                    ),
                                    None => format!("更新订阅失败：{message}"),
                                },
                            };
                            notices.push(Notice {
                                message: text,
                                kind: NoticeKind::Error,
                            });
                        }
                    }
                }
                Event::ProfileActivated { id, result } => match result {
                    Ok(()) => {
                        if self.profiles.iter().any(|p| p.id == id) {
                            for profile in &mut self.profiles {
                                profile.active = profile.id == id;
                            }
                            profiles_dirty = true;
                        }
                    }
                    Err(message) => notices.push(Notice {
                        message: format!("切换订阅失败：{message}"),
                        kind: NoticeKind::Error,
                    }),
                },
                Event::LocalProfileSaved(mut save) => {
                    if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == save.id) {
                        if let Ok(nodes) = save.result {
                            profile.nodes = nodes;
                            profile.updated_secs = now_unix();
                            profiles_dirty = true;
                        }
                    } else {
                        save.result = Err("订阅已删除".into());
                    }
                    self.local_saves.push(save);
                }
            }
        }
        if profiles_dirty {
            profiles::save(&self.paths, &self.profiles);
        }
        self.reschedule();
        if self.traffic_dirty
            && self
                .traffic_saved_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
        {
            self.save_traffic();
        }
        notices
    }

    fn due_for(profile: &Profile, retry: Option<&(u32, u64)>) -> Option<u64> {
        if profile.url.trim().is_empty() || profile.interval_hours == 0 || profile.updating {
            return None;
        }
        let interval = u64::from(profile.interval_hours).saturating_mul(3600);
        let mut due = profile.updated_secs.saturating_add(interval);
        if let Some(&(_, retry_at)) = retry {
            due = due.max(retry_at);
        }
        Some(due)
    }

    fn next_auto_update(&self) -> Option<u64> {
        self.profiles
            .iter()
            .filter_map(|profile| Self::due_for(profile, self.auto_retry.get(&profile.id)))
            .min()
    }

    fn reschedule(&self) {
        if let Some(tx) = &self.schedule_tx {
            let _ = tx.send(self.next_auto_update().unwrap_or(0));
        }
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

    /// Queues a config mutation on the dedicated FIFO worker so rapid edits never interleave.
    fn enqueue_config(&self, f: impl FnOnce(Arc<Shared>) + Send + 'static) {
        if let Some(tx) = &self.config_tx {
            let _ = tx.send(Box::new(f));
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.status.mode = mode;
        self.enqueue_config(move |shared| {
            let body = serde_json::json!({ "mode": mode.api() }).to_string();
            match shared.api.patch_configs(&body) {
                Ok(()) => refresh_now(&shared),
                Err(e) => {
                    shared.emit(Event::Toast {
                        message: format!("切换模式失败：{e}"),
                        kind: NoticeKind::Error,
                    });
                    refresh_configs_quiet(&shared);
                }
            }
        });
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

    pub fn test_group(&mut self, group: &str) {
        if self.testing.contains(group) {
            return;
        }
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let Some(entry) = self.groups.iter().find(|g| g.name == group) else {
            return;
        };
        let nodes = testable_nodes(entry);
        if nodes.is_empty() {
            return;
        }
        self.testing.insert(group.to_string());
        for node in &nodes {
            self.testing_nodes.insert(node.clone());
        }
        spawn_test_task(shared, vec![group.to_string()], nodes);
    }

    pub fn test_all(&mut self) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let mut groups = Vec::new();
        let mut nodes = Vec::new();
        let mut seen = HashSet::new();
        for entry in &self.groups {
            if self.testing.contains(&entry.name) {
                continue;
            }
            groups.push(entry.name.clone());
            for node in testable_nodes(entry) {
                if seen.insert(node.clone()) {
                    nodes.push(node);
                }
            }
        }
        if groups.is_empty() || nodes.is_empty() {
            return;
        }
        for group in &groups {
            self.testing.insert(group.clone());
        }
        for node in &nodes {
            self.testing_nodes.insert(node.clone());
        }
        spawn_test_task(shared, groups, nodes);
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

    /// Settings can show a pending edit while the system proxy keeps the confirmed port.
    pub fn requested_mixed_port(&self) -> u32 {
        self.pending_ports
            .back()
            .copied()
            .unwrap_or(self.status.mixed_port)
    }

    pub fn set_mixed_port(&mut self, port: u32) {
        if port == self.requested_mixed_port() {
            return;
        }
        if !self.status.running
            && self
                .shared
                .as_ref()
                .is_none_or(|s| s.stop.load(Ordering::Acquire))
        {
            self.status.mixed_port = port;
            return;
        }
        let Some(tx) = &self.config_tx else { return };
        let task: ConfigTask = Box::new(move |shared| {
            if let Err(e) = change_mixed_port(&shared, port) {
                shared.emit(Event::Toast {
                    message: format!("修改混合端口失败：{e}"),
                    kind: NoticeKind::Error,
                });
            }
            shared.emit(Event::PortSettled);
        });
        if tx.send(task).is_ok() {
            self.pending_ports.push_back(port);
        }
    }

    pub fn set_allow_lan(&mut self, on: bool) {
        self.status.allow_lan = on;
        self.enqueue_config(move |shared| {
            let body = serde_json::json!({ "allow-lan": on }).to_string();
            match shared.api.patch_configs(&body) {
                Ok(()) => {
                    shared.update_runtime(|rt| rt.allow_lan = on);
                    refresh_configs(&shared);
                }
                Err(e) => {
                    shared.emit(Event::Toast {
                        message: format!("修改局域网设置失败：{e}"),
                        kind: NoticeKind::Error,
                    });
                    refresh_configs_quiet(&shared);
                }
            }
        });
    }

    pub fn set_tun(&mut self, on: bool) {
        self.status.tun = on;
        self.enqueue_config(move |shared| match set_tun_enabled(&shared, on) {
            Ok(()) => {
                shared.update_runtime(|rt| rt.tun = on);
                refresh_configs_quiet(&shared);
            }
            Err(message) => {
                shared.emit(Event::Toast {
                    message,
                    kind: NoticeKind::Error,
                });
                refresh_configs_quiet(&shared);
            }
        });
    }

    pub fn set_unified_delay(&mut self, enabled: bool) {
        self.enqueue_config(move |shared| {
            shared.update_runtime(|rt| rt.unified_delay = enabled);
            match reload_active(&shared) {
                Ok(()) => refresh_now(&shared),
                Err(e) => shared.emit(Event::Toast {
                    message: format!("应用内核设置失败：{e}"),
                    kind: NoticeKind::Error,
                }),
            }
        });
    }

    pub fn set_tailscale(&mut self, config: profiles::TailscaleConfig) {
        self.tailscale_login_url.clear();
        self.enqueue_config(move |shared| {
            let previous = shared.runtime().tailscale;
            shared.update_runtime(|rt| rt.tailscale = config.clone());
            if let Err(e) = reload_active(&shared) {
                shared.update_runtime(|rt| rt.tailscale = previous);
                shared.emit(Event::Toast {
                    message: format!("应用 Tailscale 设置失败：{e}"),
                    kind: NoticeKind::Error,
                });
                return;
            }
            refresh_now(&shared);
        });
    }

    pub fn set_watchdog(&mut self, enabled: bool, limit_mb: u32) {
        self.enqueue_config(move |shared| {
            shared.update_runtime(|rt| {
                rt.watchdog = enabled;
                rt.memory_limit_mb = limit_mb;
            });
            match reload_active(&shared) {
                Ok(()) => refresh_now(&shared),
                Err(e) => shared.emit(Event::Toast {
                    message: format!("应用内核设置失败：{e}"),
                    kind: NoticeKind::Error,
                }),
            }
        });
    }

    pub fn reload(&mut self) {
        self.enqueue_config(move |shared| match reload_active(&shared) {
            Ok(()) => {
                shared.emit(Event::Toast {
                    message: "配置已重新加载".into(),
                    kind: NoticeKind::Info,
                });
                refresh_now(&shared);
            }
            Err(e) => shared.emit(Event::Toast {
                message: format!("重新加载失败：{e}"),
                kind: NoticeKind::Error,
            }),
        });
    }

    pub fn import_profile(&mut self, name: String, url: String) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        shared.unmark_removed(id);
        shared.set_profile_url(id, &url);
        let provided = name.trim().to_string();
        let keep_name = !provided.is_empty();
        let provisional = if keep_name {
            provided
        } else {
            format!("{} 订阅", profiles::host_of(&url))
        };
        self.profiles.push(Profile {
            id,
            name: provisional,
            url: url.clone(),
            updated_secs: 0,
            nodes: 0,
            used_bytes: 0,
            total_bytes: 0,
            has_usage: false,
            interval_hours: DEFAULT_INTERVAL_HOURS,
            active: false,
            updating: true,
            has_override: false,
            has_script: false,
        });
        let fail_shared = shared.clone();
        if !spawn_worker(move || {
            let result = download_into_profile(&shared, id, &url, false).map(|d| {
                let name_override = if keep_name { None } else { d.title };
                (
                    ProfileUpdate {
                        updated_secs: d.updated_secs,
                        nodes: d.nodes,
                        used_bytes: d.used_bytes,
                        total_bytes: d.total_bytes,
                        has_usage: d.has_usage,
                        interval_hours: d.interval_hours,
                        apply_error: d.apply_error,
                        stale: d.stale,
                    },
                    name_override,
                )
            });
            let (result, name_override) = match result {
                Ok((update, name_override)) => (Ok(update), name_override),
                Err(e) => (Err(e), None),
            };
            shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                name_override,
                result,
            });
        }) {
            fail_shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                name_override: None,
                result: Err("系统资源不足，无法启动下载任务".into()),
            });
        }
    }

    pub fn import_local_profile(&mut self, name: String, content: String) -> Result<(), String> {
        let Some(shared) = self.shared.clone() else {
            return Err("内核未启动，无法校验配置文件".into());
        };
        let content = content.trim_start_matches('\u{feff}').to_string();
        if content.trim().is_empty() {
            return Err("配置文件内容为空".into());
        }
        serde_saphyr::from_str::<Value>(&content).map_err(|e| format!("YAML 解析失败：{e}"))?;
        let id = self.next_id;
        self.next_id += 1;
        shared.unmark_removed(id);
        let name = if name.trim().is_empty() {
            format!("本地配置 {id}")
        } else {
            name.trim().to_string()
        };
        let nodes = profiles::count_proxies(&content);
        self.profiles.push(Profile {
            id,
            name,
            url: String::new(),
            updated_secs: now_unix(),
            nodes,
            used_bytes: 0,
            total_bytes: 0,
            has_usage: false,
            interval_hours: 0,
            active: false,
            updating: true,
            has_override: false,
            has_script: false,
        });
        profiles::save(&self.paths, &self.profiles);
        self.reschedule();
        let paths = self.paths.clone();
        let fail_shared = shared.clone();
        if !spawn_worker(move || {
            let result = (|| -> Result<ProfileUpdate, String> {
                let _ = fs::create_dir_all(&paths.core_home);
                let tmp = temp_config_path(&shared, &format!("pending-local-{id}"));
                fs::write(&tmp, &content).map_err(|e| format!("写入临时文件失败：{e}"))?;
                let valid = profiles::validate_profile(&shared.bin, &tmp);
                let _ = fs::remove_file(&tmp);
                valid?;
                let _ = fs::create_dir_all(&paths.profiles_dir);
                shared
                    .commit_file(Some(id), &content)
                    .map_err(|e| format!("保存配置文件失败：{e}"))?;
                Ok(ProfileUpdate {
                    updated_secs: now_unix(),
                    nodes,
                    used_bytes: 0,
                    total_bytes: 0,
                    has_usage: false,
                    interval_hours: Some(0),
                    apply_error: None,
                    stale: false,
                })
            })();
            shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                name_override: None,
                result,
            });
        }) {
            fail_shared.emit(Event::ProfileUpdated {
                id,
                is_import: true,
                name_override: None,
                result: Err("系统资源不足，无法启动校验任务".into()),
            });
        }
        Ok(())
    }

    pub fn update_profile(&mut self, id: u64) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return;
        };
        if profile.url.trim().is_empty() || profile.updating {
            return;
        }
        profile.updating = true;
        let url = profile.url.clone();
        self.reschedule();
        let fail_shared = shared.clone();
        if !spawn_worker(move || {
            let result = download_into_profile(&shared, id, &url, true).map(|d| ProfileUpdate {
                updated_secs: d.updated_secs,
                nodes: d.nodes,
                used_bytes: d.used_bytes,
                total_bytes: d.total_bytes,
                has_usage: d.has_usage,
                interval_hours: d.interval_hours,
                apply_error: d.apply_error,
                stale: d.stale,
            });
            shared.emit(Event::ProfileUpdated {
                id,
                is_import: false,
                name_override: None,
                result,
            });
        }) {
            fail_shared.emit(Event::ProfileUpdated {
                id,
                is_import: false,
                name_override: None,
                result: Err("系统资源不足，无法启动下载任务".into()),
            });
        }
    }

    pub fn update_all_profiles(&mut self) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let mut tasks = Vec::new();
        for profile in &mut self.profiles {
            if !profile.url.trim().is_empty() && !profile.updating {
                profile.updating = true;
                tasks.push((profile.id, profile.url.clone()));
            }
        }
        self.reschedule();
        for (id, url) in tasks {
            let shared = shared.clone();
            let fail_shared = shared.clone();
            if !spawn_worker(move || {
                let result =
                    download_into_profile(&shared, id, &url, true).map(|d| ProfileUpdate {
                        updated_secs: d.updated_secs,
                        nodes: d.nodes,
                        used_bytes: d.used_bytes,
                        total_bytes: d.total_bytes,
                        has_usage: d.has_usage,
                        interval_hours: d.interval_hours,
                        apply_error: d.apply_error,
                        stale: d.stale,
                    });
                shared.emit(Event::ProfileUpdated {
                    id,
                    is_import: false,
                    name_override: None,
                    result,
                });
            }) {
                fail_shared.emit(Event::ProfileUpdated {
                    id,
                    is_import: false,
                    name_override: None,
                    result: Err("系统资源不足，无法启动下载任务".into()),
                });
            }
        }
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

    pub fn activate_profile(&mut self, id: u64) {
        self.enqueue_config(move |shared| {
            let result = activate_profile_now(&shared, id);
            let ok = result.is_ok();
            shared.emit(Event::ProfileActivated { id, result });
            if ok {
                refresh_now(&shared);
            }
        });
    }

    pub fn edit_profile_info(
        &mut self,
        id: u64,
        name: &str,
        url: &str,
        interval_hours: u32,
    ) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("订阅名称不能为空".into());
        }
        let url = url.trim();
        if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err("订阅链接需以 http:// 或 https:// 开头".into());
        }
        let Some(pos) = self.profiles.iter().position(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
        if let Some(shared) = &self.shared {
            shared.set_profile_url(id, url);
        }
        let profile = &mut self.profiles[pos];
        profile.name = name.to_string();
        profile.url = url.to_string();
        profile.interval_hours = interval_hours;
        self.auto_retry.remove(&id);
        profiles::save(&self.paths, &self.profiles);
        self.reschedule();
        Ok(())
    }

    pub fn move_profile(&mut self, id: u64, target_id: u64, after: bool) {
        if profiles::move_profile(&mut self.profiles, id, target_id, after) {
            profiles::save(&self.paths, &self.profiles);
        }
    }

    pub fn profile_text(&self, id: u64) -> String {
        fs::read_to_string(self.paths.profile_file(id)).unwrap_or_default()
    }

    pub fn save_profile_local(&mut self, id: u64, content: &str) -> Result<Arc<str>, String> {
        let Some(profile) = self.profiles.iter().find(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
        if !profile.url.trim().is_empty() {
            return Err("仅本地配置可直接编辑".into());
        }
        profiles::validate_profile_yaml(content)?;
        let Some(shared) = self.shared.clone() else {
            return Err("内核未启动，无法校验配置文件".into());
        };
        shared.ensure_running()?;
        let snapshot = Arc::<str>::from(content);
        let content = snapshot.clone();
        if !spawn_worker(move || {
            let result = (|| -> Result<u32, String> {
                let _ = fs::create_dir_all(&shared.paths.core_home);
                let pending = temp_config_path(&shared, &format!("pending-edit-{id}"));
                if let Err(e) = fs::write(&pending, content.as_bytes()) {
                    let _ = fs::remove_file(&pending);
                    return Err(format!("写入临时文件失败：{e}"));
                }
                let valid = profiles::validate_profile(&shared.bin, &pending);
                let _ = fs::remove_file(&pending);
                valid?;
                fs::create_dir_all(&shared.paths.profiles_dir)
                    .map_err(|e| format!("创建配置目录失败：{e}"))?;
                shared.commit_file(Some(id), &content)?;
                Ok(profiles::count_proxies(&content))
            })();
            if result.is_ok() {
                match apply_profile_if_active(&shared, id, &content, None) {
                    Some(Ok(())) => refresh_now(&shared),
                    Some(Err(e)) => shared.emit(Event::Toast {
                        message: format!("配置已保存，但应用失败：{e}"),
                        kind: NoticeKind::Warning,
                    }),
                    None => {}
                }
            }
            shared.emit(Event::LocalProfileSaved(LocalSave {
                id,
                snapshot: content,
                result,
            }));
        }) {
            return Err("系统资源不足，无法启动校验任务".into());
        }
        Ok(snapshot)
    }

    pub fn override_text(&self, id: u64) -> String {
        fs::read_to_string(self.paths.override_file(id)).unwrap_or_default()
    }

    pub fn script_text(&self, id: u64) -> String {
        fs::read_to_string(self.paths.script_file(id)).unwrap_or_default()
    }

    pub fn save_profile_override(&mut self, id: u64, content: String) -> Result<(), String> {
        if !self.profiles.iter().any(|p| p.id == id) {
            return Err("订阅不存在".into());
        }
        profiles::validate_override_yaml(&content)?;
        let empty = content.trim().is_empty();
        self.write_profile_extension(self.paths.override_file(id), &content, empty)?;
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
        profile.has_override = !empty;
        let active = profile.active;
        profiles::save(&self.paths, &self.profiles);
        let saved = if empty {
            "覆写配置已清除"
        } else {
            "覆写配置已保存"
        };
        self.reload_extension_if_active(active, saved);
        Ok(())
    }

    pub fn save_profile_script(&mut self, id: u64, content: String) -> Result<(), String> {
        if !self.profiles.iter().any(|p| p.id == id) {
            return Err("订阅不存在".into());
        }
        profiles::validate_script_syntax(&content)?;
        let empty = content.trim().is_empty();
        self.write_profile_extension(self.paths.script_file(id), &content, empty)?;
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Err("订阅不存在".into());
        };
        profile.has_script = !empty;
        let active = profile.active;
        profiles::save(&self.paths, &self.profiles);
        let saved = if empty {
            "扩展脚本已清除"
        } else {
            "扩展脚本已保存"
        };
        self.reload_extension_if_active(active, saved);
        Ok(())
    }

    fn write_profile_extension(
        &self,
        file: PathBuf,
        content: &str,
        empty: bool,
    ) -> Result<(), String> {
        if empty {
            let _ = fs::remove_file(&file);
            return Ok(());
        }
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("创建配置目录失败：{e}"))?;
        }
        crate::store::write_atomic(&file, content)
    }

    fn reload_extension_if_active(&mut self, active: bool, saved: &'static str) {
        if active && self.status.running && self.shared.is_some() {
            self.enqueue_config(move |shared| match reload_active(&shared) {
                Ok(()) => refresh_now(&shared),
                Err(e) => shared.emit(Event::Toast {
                    message: format!("{saved}，但应用失败：{e}"),
                    kind: NoticeKind::Warning,
                }),
            });
        }
    }

    pub fn delete_profile(&mut self, id: u64) {
        let Some(pos) = self.profiles.iter().position(|p| p.id == id) else {
            return;
        };
        let was_active = self.profiles[pos].active;
        self.profiles.remove(pos);
        if let Some(shared) = &self.shared {
            shared.mark_removed(id);
        }
        let _ = fs::remove_file(self.paths.profile_file(id));
        let _ = fs::remove_file(self.paths.override_file(id));
        let _ = fs::remove_file(self.paths.script_file(id));
        let next_active = if was_active {
            self.profiles.first().map(|p| p.id)
        } else {
            None
        };
        self.auto_retry.remove(&id);
        profiles::save(&self.paths, &self.profiles);
        self.reschedule();
        if was_active {
            match next_active {
                Some(next_id) => {
                    self.enqueue_config(move |shared| {
                        let result = activate_profile_now(&shared, next_id);
                        let ok = result.is_ok();
                        if !ok {
                            match apply_profile_yaml(&shared, profiles::DEFAULT_PROFILE_YAML) {
                                Ok(()) => shared.update_runtime(|rt| rt.active_id = 0),
                                Err(e) => shared.emit(Event::Toast {
                                    message: format!("恢复默认配置失败：{e}"),
                                    kind: NoticeKind::Error,
                                }),
                            }
                        }
                        shared.emit(Event::ProfileActivated {
                            id: next_id,
                            result,
                        });
                        refresh_now(&shared);
                    });
                }
                None => {
                    self.enqueue_config(move |shared| {
                        match apply_profile_yaml(&shared, profiles::DEFAULT_PROFILE_YAML) {
                            Ok(()) => {
                                shared.update_runtime(|rt| rt.active_id = 0);
                                refresh_now(&shared);
                            }
                            Err(e) => shared.emit(Event::Toast {
                                message: format!("重置内核配置失败：{e}"),
                                kind: NoticeKind::Error,
                            }),
                        }
                    });
                }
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

/// Spawns a bridge/worker thread with a smaller stack to keep the shell's footprint low.
/// Returns false when the thread could not be created; one-shot callers must then report
/// failure themselves so pending UI state does not stick.
fn spawn_worker(f: impl FnOnce() + Send + 'static) -> bool {
    thread::Builder::new().stack_size(256 * 1024).spawn(f).is_ok()
}

/// Waits for the next scheduled subscription update and wakes the core when it is due.
fn spawn_scheduler(shared: Arc<Shared>, rx: Receiver<u64>) {
    spawn_worker(move || {
        let mut due: Option<u64> = None;
        loop {
            loop {
                match rx.try_recv() {
                    Ok(0) => due = None,
                    Ok(at) => due = Some(at),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if shared.stop.load(Ordering::Relaxed) {
                return;
            }
            let now = now_unix();
            match due {
                Some(at) if now >= at => {
                    shared.emit(Event::AutoUpdateTick);
                    match rx.recv() {
                        Ok(0) => due = None,
                        Ok(next) => due = Some(next),
                        Err(_) => return,
                    }
                }
                Some(at) => {
                    let wait = (at - now).clamp(1, 60);
                    match rx.recv_timeout(Duration::from_secs(wait)) {
                        Ok(0) => due = None,
                        Ok(next) => due = Some(next),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                None => match rx.recv() {
                    Ok(0) => due = None,
                    Ok(next) => due = Some(next),
                    Err(_) => return,
                },
            }
        }
    });
}

/// Runs config mutations sequentially so overlapping UI actions cannot reorder API calls.
fn spawn_config_worker(shared: Arc<Shared>) -> Sender<ConfigTask> {
    let (tx, rx) = channel::<ConfigTask>();
    spawn_worker(move || {
        while let Ok(task) = rx.recv() {
            if shared.stop.load(Ordering::Relaxed) {
                break;
            }
            task(shared.clone());
        }
    });
    tx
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

fn port_available(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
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

fn refresh_configs(shared: &Shared) -> bool {
    refresh_configs_with(shared, true)
}

fn refresh_configs_quiet(shared: &Shared) -> bool {
    refresh_configs_with(shared, false)
}

fn change_mixed_port(shared: &Shared, port: u32) -> Result<(), String> {
    let _guard = lock_config(shared);
    shared.ensure_running()?;
    let previous = shared.runtime().mixed_port;
    if previous == port {
        return Ok(());
    }
    // Concord can return 204 and echo a port even if it could not bind it.
    if !(1..=65535).contains(&port) || !port_available(port as u16) {
        return Err(format!("端口 {port} 已占用或不可用"));
    }
    let patch = |port| {
        shared
            .api
            .patch_configs(&serde_json::json!({ "mixed-port": port }).to_string())
    };
    patch(port)?;
    match get_configs(shared) {
        Ok(cfg) if cfg.mixed_port == port => {
            shared.update_runtime(|rt| rt.mixed_port = port);
            shared.emit(Event::Configs(cfg));
            Ok(())
        }
        result => {
            shared.ensure_running()?;
            let reason = result
                .err()
                .unwrap_or_else(|| format!("端口 {port} 未生效"));
            if let Err(e) = patch(previous).and_then(|_| read_configs_locked(shared)) {
                shared.emit(Event::PortUnconfirmed);
                return Err(format!("{reason}，恢复端口 {previous} 失败：{e}"));
            }
            Err(reason)
        }
    }
}

// Publish readbacks in the same order as port changes and profile reloads.
fn read_configs_locked(shared: &Shared) -> Result<(), String> {
    let cfg = get_configs(shared)?;
    shared.update_runtime(|rt| rt.mixed_port = cfg.mixed_port);
    shared.emit(Event::Configs(cfg));
    Ok(())
}

fn refresh_configs_with(shared: &Shared, report: bool) -> bool {
    let _guard = lock_config(shared);
    match read_configs_locked(shared) {
        Ok(()) => true,
        Err(e) => {
            if report {
                shared.emit(Event::Toast {
                    message: format!("读取内核配置失败：{e}"),
                    kind: NoticeKind::Error,
                });
            }
            false
        }
    }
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

fn get_configs(shared: &Shared) -> Result<ConfigView, String> {
    shared.ensure_running()?;
    let cfg = parse_configs(&shared.api.get("/configs")?)?;
    #[cfg(windows)]
    {
        let pid = shared
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(Child::id);
        if let Some(pid) = pid {
            for _ in 0..10 {
                shared.ensure_running()?;
                if crate::winutil::port_owner_pid(cfg.mixed_port as u16) == Some(pid) {
                    return Ok(cfg);
                }
                thread::sleep(Duration::from_millis(25));
            }
            return Err(format!("Concord 未监听端口 {}", cfg.mixed_port));
        }
    }
    Ok(cfg)
}

fn parse_configs(value: &Value) -> Result<ConfigView, String> {
    let mixed_port = value
        .get("mixed-port")
        .and_then(Value::as_u64)
        .filter(|p| (1..=65535).contains(p))
        .ok_or_else(|| "内核未返回有效的混合端口".to_string())?;
    Ok(ConfigView {
        mode: value
            .get("mode")
            .and_then(Value::as_str)
            .and_then(Mode::from_api)
            .unwrap_or(Mode::Rule),
        mixed_port: mixed_port as u32,
        allow_lan: value.get("allow-lan").and_then(Value::as_bool).unwrap_or(false),
        tun: value
            .pointer("/tun/enable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_proxies(value: &Value) -> (Vec<ProxyGroup>, u32) {
    let Some(map) = value.get("proxies").and_then(Value::as_object) else {
        return (Vec::new(), 0);
    };
    let history_delay = |name: &str| -> Delay {
        let Some(history) = map
            .get(name)
            .and_then(|entry| entry.get("history"))
            .and_then(Value::as_array)
        else {
            return Delay::Untested;
        };
        let Some(delay) = history
            .last()
            .and_then(|entry| entry.get("delay"))
            .and_then(Value::as_u64)
        else {
            return Delay::Untested;
        };
        Delay::from_ms(delay)
    };
    let mut groups = Vec::new();
    let mut nodes = HashSet::new();
    for (name, entry) in map {
        if let Some(all) = entry.get("all").and_then(Value::as_array) {
            let hidden = entry.get("hidden").and_then(Value::as_bool).unwrap_or(false);
            if hidden && name != "GLOBAL" {
                continue;
            }
            let now = entry.get("now").and_then(Value::as_str).unwrap_or("");
            let mut members = Vec::new();
            let mut selected = 0usize;
            for member in all.iter().filter_map(Value::as_str) {
                let member_entry = map.get(member);
                let proto = if member_entry.is_some_and(|m| m.get("all").is_some()) {
                    "分组".to_string()
                } else {
                    proto_label(
                        member_entry
                            .and_then(|m| m.get("type"))
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    )
                };
                let flag = |key: &str| {
                    member_entry
                        .and_then(|m| m.get(key))
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                };
                let mut tags = Vec::new();
                for (key, label) in [
                    ("udp", "UDP"),
                    ("xudp", "XUDP"),
                    ("tfo", "TFO"),
                    ("mptcp", "MPTCP"),
                    ("smux", "SMUX"),
                ] {
                    if flag(key) {
                        tags.push(label);
                    }
                }
                members.push(ProxyNode {
                    name: member.to_string(),
                    proto,
                    tags,
                    delay: history_delay(member),
                });
                if member == now {
                    selected = members.len() - 1;
                }
            }
            if members.is_empty() {
                continue;
            }
            let kind = entry.get("type").and_then(Value::as_str).unwrap_or("");
            let fixed = entry
                .get("fixed")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let icon = entry
                .get("icon")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            groups.push(ProxyGroup {
                name: name.clone(),
                kind: GroupKind::from_api(kind),
                nodes: members,
                selected,
                fixed,
                icon,
            });
        } else if !BUILTIN_PROXIES.contains(&name.as_str()) {
            nodes.insert(name.clone());
        }
    }
    (groups, nodes.len() as u32)
}

fn parse_rules(value: &Value) -> Vec<RuleEntry> {
    let mut out = Vec::new();
    let Some(items) = value.get("rules").and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let kind = rule_kind_label(item.get("type").and_then(Value::as_str).unwrap_or(""));
        let payload = item.get("payload").and_then(Value::as_str).unwrap_or("");
        let target = item.get("proxy").and_then(Value::as_str).unwrap_or("");
        out.push(RuleEntry {
            kind,
            payload: if payload.is_empty() {
                "—".into()
            } else {
                payload.to_string()
            },
            target: target.to_string(),
        });
    }
    out
}

fn parse_rule_providers(value: &Value) -> Vec<RuleProvider> {
    let Some(map) = value.get("providers").and_then(Value::as_object) else {
        return Vec::new();
    };
    map.iter()
        .map(|(name, item)| RuleProvider {
            name: name.clone(),
            behavior: item
                .get("behavior")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            vehicle_type: item
                .get("vehicleType")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            rule_count: item
                .get("ruleCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32,
            updated_secs: item
                .get("updatedAt")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_secs)
                .unwrap_or(0),
        })
        .collect()
}

fn rule_kind_label(api: &str) -> String {
    match api {
        "Domain" => "DOMAIN".into(),
        "DomainSuffix" => "DOMAIN-SUFFIX".into(),
        "DomainKeyword" => "DOMAIN-KEYWORD".into(),
        "DomainRegex" => "DOMAIN-REGEX".into(),
        "GeoSite" => "GEOSITE".into(),
        "GeoIP" => "GEOIP".into(),
        "IPCIDR" => "IP-CIDR".into(),
        "SrcIPCIDR" => "SRC-IP-CIDR".into(),
        "ProcessName" | "Process" => "PROCESS-NAME".into(),
        "Match" => "MATCH".into(),
        "RuleSet" => "RULE-SET".into(),
        other => {
            let mut out = String::new();
            for (i, ch) in other.chars().enumerate() {
                if ch.is_ascii_uppercase() && i > 0 {
                    out.push('-');
                }
                out.push(ch.to_ascii_uppercase());
            }
            out
        }
    }
}

fn parse_connections(value: &Value) -> (Vec<Connection>, u64) {
    let memory = value.get("memory").and_then(Value::as_u64).unwrap_or(0);
    let mut out = Vec::new();
    let Some(items) = value.get("connections").and_then(Value::as_array) else {
        return (out, memory);
    };
    for item in items {
        let id = match item.get("id") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(num)) => num.to_string(),
            _ => continue,
        };
        let meta = item.get("metadata").cloned().unwrap_or(Value::Null);
        let get = |key: &str| meta.get(key).and_then(Value::as_str).unwrap_or("");
        let host_raw = get("host");
        let sniff = get("sniffHost");
        let dest_ip = get("destinationIP");
        let dest_port = get("destinationPort");
        let host = if !host_raw.is_empty() {
            host_raw.to_string()
        } else if !sniff.is_empty() {
            sniff.to_string()
        } else {
            dest_ip.to_string()
        };
        let dest = if dest_port.is_empty() {
            dest_ip.to_string()
        } else {
            format!("{dest_ip}:{dest_port}")
        };
        let net = Net::from_api(get("network"));
        let rule_kind = rule_kind_label(item.get("rule").and_then(Value::as_str).unwrap_or(""));
        let rule_payload = item.get("rulePayload").and_then(Value::as_str).unwrap_or("");
        let rule = if rule_payload.is_empty() {
            rule_kind
        } else {
            format!("{rule_kind},{rule_payload}")
        };
        let chains: Vec<&str> = item
            .get("chains")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let chain = if chains.is_empty() {
            "—".into()
        } else {
            chains.iter().rev().copied().collect::<Vec<_>>().join(" → ")
        };
        let process = {
            let name = get("process");
            if !name.is_empty() {
                name.to_string()
            } else {
                let path = get("processPath");
                if path.is_empty() {
                    "—".into()
                } else {
                    Path::new(path)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.to_string())
                }
            }
        };
        let up = item.get("upload").and_then(Value::as_u64).unwrap_or(0);
        let down = item.get("download").and_then(Value::as_u64).unwrap_or(0);
        let start_secs = item
            .get("start")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_secs)
            .unwrap_or_else(now_unix);
        out.push(Connection {
            id,
            host,
            dest,
            net,
            rule,
            chain,
            process,
            up,
            down,
            start_secs,
        });
    }
    (out, memory)
}

fn testable_nodes(group: &ProxyGroup) -> Vec<String> {
    group
        .nodes
        .iter()
        .filter(|node| {
            node.proto != "分组"
                && (!BUILTIN_PROXIES.contains(&node.name.as_str()) || node.name == "DIRECT")
        })
        .map(|node| node.name.clone())
        .collect()
}

const TEST_CONCURRENCY: usize = 16;

fn spawn_test_task(shared: Arc<Shared>, groups: Vec<String>, nodes: Vec<String>) {
    let cleanup_nodes = nodes.clone();
    let fail_shared = shared.clone();
    let fail_groups = groups.clone();
    let fail_nodes = cleanup_nodes.clone();
    if !spawn_worker(move || {
        let queue = Arc::new(Mutex::new(VecDeque::from(nodes)));
        let fatal = Arc::new(Mutex::new(None::<String>));
        let aborted = Arc::new(AtomicBool::new(false));
        let workers = queue
            .lock()
            .map(|q| q.len())
            .unwrap_or(0)
            .min(TEST_CONCURRENCY);
        let mut handles = Vec::new();
        for _ in 0..workers {
            let shared = shared.clone();
            let queue = queue.clone();
            let fatal = fatal.clone();
            let aborted = aborted.clone();
            if let Ok(handle) = thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn(move || {
                    loop {
                        if shared.stop.load(Ordering::Relaxed) || aborted.load(Ordering::Relaxed) {
                            break;
                        }
                        let next = queue.lock().ok().and_then(|mut q| q.pop_front());
                        let Some(node) = next else {
                            break;
                        };
                        match probe_node_delay(&shared.api, &node) {
                            Ok(delay) => shared.emit(Event::TestNode { node, delay }),
                            Err(message) => {
                                if let Ok(mut guard) = fatal.lock()
                                    && guard.is_none()
                                {
                                    *guard = Some(message);
                                }
                                aborted.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                })
            {
                handles.push(handle);
            }
        }
        for handle in handles {
            let _ = handle.join();
        }
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let error = fatal.lock().ok().and_then(|mut guard| guard.take());
        shared.emit(Event::TestDone {
            groups,
            nodes: cleanup_nodes,
            error,
        });
    }) {
        fail_shared.emit(Event::TestDone {
            groups: fail_groups,
            nodes: fail_nodes,
            error: Some("系统资源不足，无法启动测速任务".into()),
        });
    }
}

fn probe_node_delay(api: &Api, node: &str) -> Result<Delay, String> {
    retry_timeout(|| match api.proxy_delay(node, TEST_TIMEOUT_MS, TEST_URL) {
        Ok(value) => parse_node_delay(&value),
        Err(message) => {
            if is_transport_error(&message) {
                Err(message)
            } else {
                Ok(Delay::Timeout)
            }
        }
    })
}

fn retry_timeout(mut probe: impl FnMut() -> Result<Delay, String>) -> Result<Delay, String> {
    match probe()? {
        Delay::Timeout => probe(),
        delay => Ok(delay),
    }
}

fn parse_node_delay(value: &Value) -> Result<Delay, String> {
    if value.get("message").and_then(Value::as_str).is_some() {
        return Ok(Delay::Timeout);
    }
    let delay = value
        .get("delay")
        .and_then(Value::as_u64)
        .ok_or_else(|| "测速响应格式异常".to_string())?;
    Ok(Delay::from_ms(delay))
}

fn is_transport_error(message: &str) -> bool {
    message.starts_with("无法连接内核 API")
        || message.starts_with("发送请求失败")
        || message.starts_with("读取响应失败")
        || message.starts_with("无效的 HTTP")
        || message.starts_with("分块响应被截断")
        || message.starts_with("无效的分块长度")
        || message.starts_with("解析响应失败")
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_config_path(shared: &Shared, tag: &str) -> PathBuf {
    temp_path_in(&shared.paths.core_home, tag)
}

fn temp_path_in(dir: &Path, tag: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{tag}-{}-{seq}.yaml", std::process::id()))
}

fn lock_config(shared: &Shared) -> std::sync::MutexGuard<'_, ()> {
    match shared.config_lock.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn activate_profile_now(shared: &Shared, id: u64) -> Result<(), String> {
    let _guard = lock_config(shared);
    let file = shared.paths.profile_file(id);
    let yaml = fs::read_to_string(&file).map_err(|_| "订阅配置文件不存在".to_string())?;
    let previous = shared.runtime().active_id;
    shared.update_runtime(|rt| rt.active_id = id);
    if let Err(e) = apply_profile_yaml_locked(shared, Some(id), &yaml) {
        shared.update_runtime(|rt| rt.active_id = previous);
        return Err(e);
    }
    Ok(())
}

fn reload_active(shared: &Shared) -> Result<(), String> {
    let _guard = lock_config(shared);
    let rt = shared.runtime();
    let id = rt.active_id;
    let yaml = fs::read_to_string(shared.paths.profile_file(id));
    match yaml {
        Ok(yaml) => apply_profile_yaml_locked(shared, Some(id), &yaml),
        Err(_) => apply_profile_yaml_locked(
            shared,
            None,
            profiles::DEFAULT_PROFILE_YAML,
        ),
    }
}

fn apply_profile_yaml(shared: &Shared, yaml: &str) -> Result<(), String> {
    let _guard = lock_config(shared);
    apply_profile_yaml_locked(shared, None, yaml)
}

fn apply_profile_if_active(
    shared: &Shared,
    id: u64,
    yaml: &str,
    expected_url: Option<&str>,
) -> Option<Result<(), String>> {
    let _guard = lock_config(shared);
    if shared.is_removed(id)
        || expected_url.is_some_and(|url| !shared.url_matches(id, url))
        || shared.runtime().active_id != id
    {
        return None;
    }
    Some(apply_profile_yaml_locked(shared, Some(id), yaml))
}

fn build_profile_config(
    shared: &Shared,
    id: Option<u64>,
    yaml: &str,
    rt: &profiles::RuntimeConfig,
) -> Result<String, String> {
    let Some(id) = id else {
        return profiles::build_core_config(yaml, rt);
    };
    let override_yaml = fs::read_to_string(shared.paths.override_file(id)).unwrap_or_default();
    let script = fs::read_to_string(shared.paths.script_file(id)).unwrap_or_default();
    profiles::build_core_config_with(yaml, &override_yaml, &script, rt)
}

fn apply_profile_yaml_locked(
    shared: &Shared,
    id: Option<u64>,
    yaml: &str,
) -> Result<(), String> {
    let rt = shared.runtime();
    shared.ensure_running()?;
    let config = build_profile_config(shared, id, yaml, &rt)?;
    let _ = fs::create_dir_all(&shared.paths.core_home);
    let pending = temp_config_path(shared, "pending");
    if let Err(e) = fs::write(&pending, &config) {
        let _ = fs::remove_file(&pending);
        return Err(format!("写入配置失败：{e}"));
    }
    if let Err(e) = profiles::validate_profile(&shared.bin, &pending) {
        let _ = fs::remove_file(&pending);
        return Err(e);
    }
    let _ = fs::remove_file(&pending);
    shared.commit_file(None, &config)?;
    let path_text = shared.paths.core_config().to_string_lossy().replace('\\', "/");
    let body = serde_json::json!({ "path": path_text }).to_string();
    shared.ensure_running()?;
    shared.api.put_configs(&body)?;
    if rt.tun && let Err(message) = set_tun_enabled(shared, true) {
        shared.emit(Event::Toast {
            message,
            kind: NoticeKind::Warning,
        });
    }
    Ok(())
}

// Keep shutdown bounded even if the API accepts a connection but never replies.
fn disable_tun_before_exit(api: Api, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    let (tx, rx) = channel();
    if spawn_worker(move || {
        let _ = request_tun(&api, false, Some(deadline));
        let _ = tx.send(());
    }) {
        let _ = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

fn set_tun_enabled(shared: &Shared, enable: bool) -> Result<(), String> {
    request_tun(&shared.api, enable, None)
}

fn request_tun(api: &Api, enable: bool, deadline: Option<Instant>) -> Result<(), String> {
    let body = serde_json::json!({ "tun": { "enable": enable } }).to_string();
    api.patch_configs(&body)?;
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(25));
        if deadline.is_some_and(|end| Instant::now() >= end) {
            break;
        }
        if let Ok(value) = api.get("/configs")
            && value.pointer("/tun/enable").and_then(Value::as_bool) == Some(enable)
        {
            return Ok(());
        }
    }
    Err(if enable {
        "TUN 模式启动失败，可能需要管理员权限".into()
    } else {
        "TUN 模式关闭失败".into()
    })
}

fn download_into_profile(
    shared: &Shared,
    id: u64,
    url: &str,
    apply_if_active: bool,
) -> Result<Downloaded, String> {
    let dl = profiles::download(url, &shared.paths.core_home)?;
    shared.ensure_running()?;
    let _ = fs::create_dir_all(&shared.paths.profiles_dir);
    let pending = temp_config_path(shared, &format!("pending-{id}"));
    fs::write(&pending, &dl.body).map_err(|e| format!("写入临时文件失败：{e}"))?;
    let valid = profiles::validate_profile(&shared.bin, &pending);
    let _ = fs::remove_file(&pending);
    valid?;
    let committed = {
        let urls = shared.lock_urls();
        if shared.is_removed(id) || urls.get(&id).is_none_or(|current| current != url) {
            false
        } else {
            shared
                .commit_file(Some(id), &dl.body)
                .map_err(|e| format!("保存订阅文件失败：{e}"))?;
            true
        }
    };
    if !committed {
        return Ok(Downloaded {
            stale: true,
            ..Default::default()
        });
    }
    let mut apply_error = None;
    let mut applied = false;
    if apply_if_active {
        match apply_profile_if_active(shared, id, &dl.body, Some(url)) {
            Some(Ok(())) => applied = true,
            Some(Err(e)) => apply_error = Some(e),
            None => {}
        }
    }
    if applied {
        refresh_now(shared);
    }
    Ok(Downloaded {
        updated_secs: now_unix(),
        nodes: profiles::count_proxies(&dl.body),
        used_bytes: dl.used_bytes,
        total_bytes: dl.total_bytes,
        has_usage: dl.has_usage,
        interval_hours: dl.interval_hours,
        title: dl.name,
        apply_error,
        stale: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_controller_cannot_block_tun_shutdown() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api = Api { port: listener.local_addr().unwrap().port(), secret: String::new() };
        // Leave the connection in the accept queue without sending a response.
        let start = Instant::now();
        disable_tun_before_exit(api, Duration::from_millis(80));
        assert!(start.elapsed() < Duration::from_secs(1));
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_ok());
    }

    #[test]
    fn subscription_interval_is_only_initialized_on_import() {
        let dir = temp_path_in(&std::env::temp_dir(), "rstar-interval");
        fs::create_dir(&dir).unwrap();
        let mut core = Core::new_for_test();
        core.paths.app_dir = dir.clone();
        core.paths.profiles_dir = dir.join("profiles");
        core.profiles = profiles::ensure_loaded(&core.paths);
        core.profiles[0].url = "https://example.org/sub".into();
        let (tx, rx) = channel();
        core.rx = Some(rx);
        for (is_import, current, expected) in [(true, 24, 6), (false, 0, 0), (false, 24, 24)] {
            core.profiles[0].interval_hours = current;
            tx.send(Event::ProfileUpdated {
                id: 1,
                is_import,
                name_override: None,
                result: Ok(ProfileUpdate {
                    interval_hours: Some(6),
                    ..Default::default()
                }),
            })
            .unwrap();
            core.process();
            assert_eq!(core.profiles[0].interval_hours, expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }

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

    #[test]
    fn port_changes_wait_for_readback_and_revert_rejected_edits() {
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut runtime = profiles::test_runtime();
        runtime.controller_port = listener.local_addr().unwrap().port();
        let mut core = Core::new_for_test();
        let (tx, rx) = channel();
        let shared = core.new_shared(PathBuf::new(), tx, runtime, None);
        core.shared = Some(shared.clone());
        core.status.running = true;
        core.rx = Some(rx);
        let (tx, tasks) = channel();
        core.config_tx = Some(tx);
        let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
        let retry = u32::from(reservation.local_addr().unwrap().port());
        let target = u32::from(free_port());
        let occupied = u32::from(shared.api.port);
        core.set_mixed_port(target);
        core.set_mixed_port(occupied);
        assert_eq!(core.status.mixed_port, 7890);
        assert_eq!(core.requested_mixed_port(), occupied);

        let server = thread::spawn(move || {
            let actual = serde_json::json!({"mixed-port": target}).to_string();
            for (method, status, body) in [
                ("PATCH", "204 No Content", ""),
                ("GET", "200 OK", actual.as_str()),
                ("PATCH", "204 No Content", ""),
                ("GET", "200 OK", "{}"),
                ("PATCH", "204 No Content", ""),
                ("GET", "200 OK", actual.as_str()),
                ("PATCH", "204 No Content", ""),
                ("GET", "200 OK", "{}"),
                ("PATCH", "500 Internal Server Error", "failed"),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = BufReader::new(&socket);
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                assert!(line.starts_with(&format!("{method} /configs ")));
                let mut length = 0;
                loop {
                    line.clear();
                    assert!(request.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("Content-Length: ") {
                        length = n.trim().parse().unwrap();
                    }
                }
                request.read_exact(&mut vec![0; length]).unwrap();
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        tasks.try_recv().unwrap()(shared.clone());
        assert!(core.process().is_empty());
        assert_eq!(core.status.mixed_port, target);
        assert_eq!(core.requested_mixed_port(), occupied);
        tasks.try_recv().unwrap()(shared.clone());
        assert!(core.process()[0].message.contains("已占用"));
        assert_eq!(core.requested_mixed_port(), target);

        drop(reservation);
        core.set_mixed_port(retry);
        tasks.try_recv().unwrap()(shared.clone());
        assert!(core.process()[0].message.contains("有效的混合端口"));
        assert_eq!(core.status.mixed_port, target);
        assert_eq!(core.requested_mixed_port(), target);
        assert_eq!(shared.runtime().mixed_port, target);
        assert!(core.status.running);

        core.set_mixed_port(retry);
        tasks.try_recv().unwrap()(shared.clone());
        server.join().unwrap();
        assert!(core.process()[0].message.contains("恢复端口"));
        assert!(!core.status.running);
        core.shutdown();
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
            change_mixed_port(&shared, target)?;
            assert_eq!(get_configs(&shared)?.mixed_port, target);
            let busy = TcpListener::bind("127.0.0.1:0").unwrap();
            let occupied = u32::from(busy.local_addr().unwrap().port());
            assert!(change_mixed_port(&shared, occupied).is_err());
            assert_eq!(get_configs(&shared)?.mixed_port, target);
            Ok(())
        })();
        core.shutdown();
        fs::remove_dir_all(dir).unwrap();
        result.unwrap();
    }

    #[test]
    fn missing_or_invalid_port_never_defaults_to_7890() {
        for value in [
            serde_json::json!({}),
            serde_json::json!({"mixed-port":0}),
            serde_json::json!({"mixed-port":65536}),
        ] {
            assert!(parse_configs(&value).is_err());
        }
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

    #[test]
    fn maps_proxy_groups_and_nodes() {
        let value: Value = serde_json::from_str(
            r#"{"proxies":{
                "DIRECT":{"name":"DIRECT","type":"Direct","history":[]},
                "hk":{"name":"hk","type":"Vless","udp":true,"xudp":true,"history":[{"time":"t","delay":42}]},
                "dead":{"name":"dead","type":"Shadowsocks","history":[{"time":"t","delay":0}]},
                "GLOBAL":{"name":"GLOBAL","type":"Selector","now":"hk","hidden":true,"all":["DIRECT","hk"]},
                "Proxy":{"name":"Proxy","type":"Selector","now":"hk","icon":"https://example.com/icon.png","all":["hk","dead","DIRECT"]}
            }}"#,
        )
        .unwrap();
        let (groups, nodes) = parse_proxies(&value);
        assert_eq!(nodes, 2);
        assert_eq!(groups.len(), 2);
        let global = groups.iter().find(|g| g.name == "GLOBAL").unwrap();
        assert_eq!(global.kind, GroupKind::Selector);
        assert_eq!(global.selected, 1);
        assert_eq!(global.nodes.len(), 2);
        let group = groups.iter().find(|g| g.name == "Proxy").unwrap();
        assert_eq!(group.selected, 0);
        assert_eq!(group.icon, "https://example.com/icon.png");
        assert_eq!(group.nodes[0].proto, "Vless");
        assert_eq!(group.nodes[0].tags, ["UDP", "XUDP"]);
        assert_eq!(group.nodes[0].delay, Delay::Ms(42));
        assert_eq!(group.nodes[1].proto, "SS");
        assert!(group.nodes[1].tags.is_empty());
        assert_eq!(group.nodes[1].delay, Delay::Timeout);
        assert_eq!(group.nodes[2].delay, Delay::Untested);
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

    #[test]
    fn parses_node_delay_result() {
        let ok: Value = serde_json::from_str(r#"{"delay":120}"#).unwrap();
        let zero: Value = serde_json::from_str(r#"{"delay":0}"#).unwrap();
        let err: Value = serde_json::from_str(r#"{"message":"timeout"}"#).unwrap();
        let malformed: Value = serde_json::from_str("{}").unwrap();
        assert_eq!(parse_node_delay(&ok).unwrap(), Delay::Ms(120));
        assert_eq!(parse_node_delay(&zero).unwrap(), Delay::Timeout);
        assert_eq!(parse_node_delay(&err).unwrap(), Delay::Timeout);
        assert!(parse_node_delay(&malformed).is_err());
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

    #[test]
    fn parses_rule_providers() {
        let value: Value = serde_json::from_str(
            r#"{"providers":{"test":{"behavior":"Classical","format":"YamlRule","name":"test","ruleCount":2,"type":"Rule","vehicleType":"File","updatedAt":"2026-12-24T15:59:47.309Z"}}}"#,
        )
        .unwrap();
        let providers = parse_rule_providers(&value);
        assert_eq!(providers.len(), 1);
        let p = &providers[0];
        assert_eq!(p.name, "test");
        assert_eq!(p.behavior, "Classical");
        assert_eq!(p.vehicle_type, "File");
        assert_eq!(p.rule_count, 2);
        assert_eq!(p.updated_secs, parse_rfc3339_secs("2026-12-24T15:59:47Z").unwrap());
    }

    #[test]
    fn parses_fixed_url_test_group() {
        let value: Value = serde_json::from_str(
            r#"{"proxies":{
                "hk":{"name":"hk","type":"Vless"},
                "Auto":{"name":"Auto","type":"URLTest","now":"hk","fixed":"hk","all":["hk"]}
            }}"#,
        )
        .unwrap();
        let (groups, _) = parse_proxies(&value);
        let auto = groups.iter().find(|g| g.name == "Auto").unwrap();
        assert_eq!(auto.kind, GroupKind::UrlTest);
        assert_eq!(auto.fixed, "hk");
    }

    #[test]
    fn retries_timeout_once() {
        let mut calls = 0;
        let delay = retry_timeout(|| {
            calls += 1;
            if calls == 1 {
                Ok(Delay::Timeout)
            } else {
                Ok(Delay::Ms(88))
            }
        })
        .unwrap();
        assert_eq!(delay, Delay::Ms(88));
        assert_eq!(calls, 2);

        let mut calls = 0;
        let delay = retry_timeout(|| {
            calls += 1;
            Ok(Delay::Timeout)
        })
        .unwrap();
        assert_eq!(delay, Delay::Timeout);
        assert_eq!(calls, 2);

        let mut calls = 0;
        let result: Result<Delay, String> = retry_timeout(|| {
            calls += 1;
            Err("fatal".into())
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
}
