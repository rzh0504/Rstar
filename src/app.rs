use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use cpui::{
    App, AppControl, Appearance, Color, Edges, FontSpec, IconName, Motion, Sort, Style, Theme,
    Ui, Waker, Window,
};

use crate::core::{Core, CoreOptions, Notice, NoticeKind};
use crate::model::{LogLevel, Net};
use crate::pages;
use crate::store;
use crate::sysproxy::{SyncOutcome, SystemProxy};
use crate::theme;
use crate::tray::{Tray, TrayAction};
use crate::update::UpdateInfo;
use crate::widgets;
use crate::winutil;

const PREFS_DEBOUNCE: Duration = Duration::from_millis(500);
const ROOT_TOP_PAD: f32 = 6.0;
const TITLEBAR_HEIGHT: f32 = 40.0;
const ISLAND_MARGIN: f32 = 6.0;
const ISLAND_GAP: f32 = 6.0;
const SIDEBAR_WIDTH: f32 = 212.0;
/// Windows 11 rounds top-level window corners at 8 effective pixels.
const WINDOW_CORNER: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Dashboard,
    Proxies,
    Profiles,
    Connections,
    Rules,
    Logs,
    Settings,
}

impl Page {
    pub fn icon(self) -> IconName {
        match self {
            Page::Dashboard => IconName::Home,
            Page::Proxies => IconName::Globe,
            Page::Profiles => IconName::FileConfig,
            Page::Connections => IconName::ArrowLeftRight,
            Page::Rules => IconName::ListOrdered,
            Page::Logs => IconName::Terminal,
            Page::Settings => IconName::Settings,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum NetFilter {
    #[default]
    All,
    Tcp,
    Udp,
}

impl NetFilter {
    pub fn accepts(self, net: Net) -> bool {
        match self {
            NetFilter::All => true,
            NetFilter::Tcp => net == Net::Tcp,
            NetFilter::Udp => net == Net::Udp,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum LevelFilter {
    #[default]
    All,
    Debug,
    Info,
    Warning,
    Error,
}

impl LevelFilter {
    pub fn accepts(self, level: LogLevel) -> bool {
        match self {
            LevelFilter::All => true,
            LevelFilter::Debug => level == LogLevel::Debug,
            LevelFilter::Info => level == LogLevel::Info,
            LevelFilter::Warning => level == LogLevel::Warning,
            LevelFilter::Error => level == LogLevel::Error,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Hash, Debug)]
pub enum ProxySort {
    #[default]
    Default,
    Delay,
    Name,
}

#[derive(Default)]
pub struct ProxyUi {
    /// Names of proxy groups the user expanded; groups start collapsed.
    pub expanded: HashSet<String>,
    pub mode_seen: Option<crate::model::Mode>,
    pub group_sort: HashMap<String, ProxySort>,
    pub hide_failed: HashSet<String>,
    pub locate_group: Option<String>,
    pub locate_wait: u8,
}

#[derive(Default)]
pub struct ProfileEditState {
    pub id: u64,
    pub local: bool,
    pub name: String,
    pub url: String,
    pub interval_hours: u32,
    pub tried: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct ProfileUi {
    pub import_name: String,
    pub import_url: String,
    pub import_tried: bool,
    pub deleting: Option<u64>,
    pub edit: Option<ProfileEditState>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    Profile,
    Override,
    Script,
}

pub struct EditorState {
    pub profile_id: u64,
    pub profile_name: String,
    pub kind: EditorKind,
    pub editor: crate::code_editor::CodeEditor,
    pub original: String,
    pub error: Option<String>,
    pub confirm_discard: bool,
    pub saving: Option<Arc<str>>,
}

impl EditorState {
    pub fn modified(&self) -> bool {
        self.saving.is_some() || self.editor.text != self.original
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnView {
    #[default]
    Active,
    Closed,
}

#[derive(Default)]
pub struct ConnUi {
    pub query: String,
    pub net: NetFilter,
    pub view: ConnView,
    pub sort: Option<Sort>,
    pub selected: Option<String>,
    pub detail: Option<String>,
}

#[derive(Default)]
pub struct RuleUi {
    pub query: String,
    pub sort: Option<Sort>,
    pub selected: Option<usize>,
    pub cache_key: Option<(u64, String, Option<Sort>)>,
    pub shown: Vec<usize>,
}

pub struct LogUi {
    pub query: String,
    pub level: LevelFilter,
    pub follow: bool,
    pub reverse: bool,
}

impl Default for LogUi {
    fn default() -> Self {
        LogUi {
            query: String::new(),
            level: LevelFilter::All,
            follow: true,
            reverse: false,
        }
    }
}

pub const DEFAULT_UI_FONT_SIZE: f32 = if cfg!(target_os = "macos") { 13.0 } else { 14.0 };
pub const MIN_MEMORY_LIMIT: u32 = 128;
pub const MAX_MEMORY_LIMIT: u32 = 512;

pub struct Settings {
    pub ui_font: String,
    pub ui_font_size: f32,
    pub watchdog: bool,
    pub memory_limit: u32,
    pub unified_delay: bool,
    pub proxy_bypass: String,
    pub proxy_sort: ProxySort,
    pub proxy_guard: bool,
    pub auto_switch_group: bool,
    pub autostart: bool,
    pub start_minimized: bool,
    pub close_to_tray: bool,
    pub global_hotkey: bool,
    pub tailscale: crate::core::profiles::TailscaleConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ui_font: String::new(),
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            watchdog: true,
            memory_limit: MIN_MEMORY_LIMIT,
            unified_delay: true,
            proxy_bypass: crate::sysproxy::DEFAULT_BYPASS.to_string(),
            proxy_sort: ProxySort::Default,
            proxy_guard: false,
            auto_switch_group: true,
            autostart: false,
            start_minimized: false,
            close_to_tray: true,
            global_hotkey: false,
            tailscale: crate::core::profiles::TailscaleConfig::default(),
        }
    }
}

/// Turns a stored font setting into a [`FontSpec`]: a font file path when it looks like one,
/// otherwise a family name.
pub fn font_spec(value: &str) -> Option<FontSpec> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let path_like = text.contains('/')
        || text.contains('\\')
        || lower.ends_with(".ttf")
        || lower.ends_with(".ttc")
        || lower.ends_with(".otf");
    Some(if path_like {
        FontSpec::Path(text.into())
    } else {
        FontSpec::Name(text.to_string())
    })
}

#[derive(Default)]
pub struct SettingsUi {
    pub pending_port: Option<(u32, Instant)>,
    pub pending_memory_limit: Option<(u32, Instant)>,
    pub bypass_draft: Option<String>,
}

pub struct Rstar {
    pub page: Page,
    last_page: Page,
    anim_page: Page,
    page_anim_epoch: u64,
    page_anim_seed: bool,
    appearance_synced: bool,
    pub core: Core,
    pub settings: Settings,
    pub settings_ui: SettingsUi,
    pub appearance: Appearance,
    pub light_scheme: usize,
    pub dark_scheme: usize,
    pub proxy_ui: ProxyUi,
    pub group_icons: crate::group_icons::GroupIcons,
    pub profile_ui: ProfileUi,
    pub editor: Option<EditorState>,
    pub conn_ui: ConnUi,
    pub rule_ui: RuleUi,
    pub log_ui: LogUi,
    pub font_families: Vec<String>,
    font_rx: Option<Receiver<Vec<String>>>,
    font_requested: bool,
    last_saved: u64,
    pending_prefs: Option<(u64, Instant)>,
    prefs_retry_at: Option<Instant>,
    settings_wake_at: Option<Instant>,
    sys_proxy: SystemProxy,
    tray: Option<Tray>,
    tray_started: bool,
    app_waker: Option<Waker>,
    pending_hide: bool,
    shutdown_done: bool,
    pending_notices: Vec<Notice>,
    pub hotkey_failed: bool,
    pub update_checking: bool,
    update_rx: Option<Receiver<Result<Option<UpdateInfo>, String>>>,
    pub update_info: Option<UpdateInfo>,
}

impl Rstar {
    fn base(core: Core, sys_proxy: SystemProxy) -> Rstar {
        Rstar {
            page: Page::Dashboard,
            last_page: Page::Dashboard,
            anim_page: Page::Dashboard,
            page_anim_epoch: 0,
            page_anim_seed: false,
            appearance_synced: false,
            core,
            settings: Settings::default(),
            settings_ui: SettingsUi::default(),
            appearance: Appearance::System,
            light_scheme: 0,
            dark_scheme: 0,
            proxy_ui: ProxyUi::default(),
            group_icons: crate::group_icons::GroupIcons::default(),
            profile_ui: ProfileUi::default(),
            editor: None,
            conn_ui: ConnUi::default(),
            rule_ui: RuleUi::default(),
            log_ui: LogUi::default(),
            font_families: Vec::new(),
            font_rx: None,
            font_requested: false,
            last_saved: 0,
            pending_prefs: None,
            prefs_retry_at: None,
            settings_wake_at: None,
            sys_proxy,
            tray: None,
            tray_started: false,
            app_waker: None,
            pending_hide: false,
            shutdown_done: false,
            pending_notices: Vec::new(),
            hotkey_failed: false,
            update_checking: false,
            update_rx: None,
            update_info: None,
        }
    }

    pub fn new() -> Rstar {
        let mut app = Rstar::base(Core::new(), SystemProxy::new());
        store::load(&mut app);
        app.last_saved = store::fingerprint(&app);
        app
    }

    #[cfg(test)]
    pub fn new_for_test() -> Rstar {
        let mut app = Rstar::base(Core::new_for_test(), SystemProxy::inert());
        app.last_saved = store::fingerprint(&app);
        app
    }

    fn commit_memory_limit(&mut self, limit: u32) {
        if limit != self.settings.memory_limit {
            self.settings.memory_limit = limit;
            self.core
                .set_watchdog(self.settings.watchdog, self.settings.memory_limit);
        }
    }

    // Hidden and minimized windows do not paint. A single app wake can service
    // all pending edits, even when typing moves their deadlines further out.
    fn wake_for_settings(&mut self, deadline: Instant) {
        let now = Instant::now();
        if self
            .settings_wake_at
            .is_some_and(|at| now < at && at <= deadline)
        {
            return;
        }
        let Some(waker) = self.app_waker.clone() else {
            return;
        };
        if std::thread::Builder::new()
            .spawn(move || {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                waker.wake();
            })
            .is_ok()
        {
            self.settings_wake_at = Some(deadline);
        }
    }

    fn flush_pending_settings(&mut self, force: bool) {
        let now = Instant::now();
        if let Some((port, deadline)) = self.settings_ui.pending_port {
            if force || now >= deadline {
                self.settings_ui.pending_port = None;
                self.core.set_mixed_port(port);
            } else {
                self.wake_for_settings(deadline);
            }
        }
        if let Some((limit, deadline)) = self.settings_ui.pending_memory_limit {
            if force || now >= deadline {
                self.settings_ui.pending_memory_limit = None;
                self.commit_memory_limit(limit);
            } else {
                self.wake_for_settings(deadline);
            }
        }
    }

    fn push_notice(&mut self, message: impl Into<String>, kind: NoticeKind) {
        let message = message.into();
        if self
            .pending_notices
            .iter()
            .any(|notice| notice.kind == kind && notice.message == message)
        {
            return;
        }
        self.pending_notices.push(Notice { message, kind });
        let len = self.pending_notices.len();
        if len > 16 {
            self.pending_notices.drain(..len - 16);
        }
    }

    pub fn notify_info(&mut self, message: impl Into<String>) {
        self.push_notice(message, NoticeKind::Info);
    }

    pub fn notify_success(&mut self, message: impl Into<String>) {
        self.push_notice(message, NoticeKind::Success);
    }

    pub fn notify_warning(&mut self, message: impl Into<String>) {
        self.push_notice(message, NoticeKind::Warning);
    }

    pub fn notify_error(&mut self, message: impl Into<String>) {
        self.push_notice(message, NoticeKind::Error);
    }

    fn show_notices(&mut self, ui: &mut Ui<'_>) {
        for notice in self.pending_notices.drain(..) {
            match notice.kind {
                NoticeKind::Info => {
                    ui.toast(notice.message);
                }
                NoticeKind::Success => {
                    ui.toast(notice.message).success();
                }
                NoticeKind::Warning => {
                    ui.toast(notice.message).warning();
                }
                NoticeKind::Error => {
                    ui.toast(notice.message).danger();
                }
            }
        }
    }

    fn drain_core(&mut self) {
        for notice in self.core.process() {
            self.push_notice(notice.message, notice.kind);
        }
        for save in std::mem::take(&mut self.core.local_saves) {
            let editor = self.editor.as_mut().filter(|editor| {
                editor.profile_id == save.id
                    && editor
                        .saving
                        .as_ref()
                        .is_some_and(|s| Arc::ptr_eq(s, &save.snapshot))
            });
            let Some(editor) = editor else {
                match save.result {
                    Ok(()) => self.notify_success("配置已保存"),
                    Err(e) => self.notify_error(format!("保存配置失败：{e}")),
                }
                continue;
            };
            editor.saving = None;
            match save.result {
                Ok(()) => {
                    editor.original = save.snapshot.replace("\r\n", "\n");
                    editor.error = None;
                    if !editor.modified() {
                        self.editor = None;
                    }
                }
                Err(e) => editor.error = Some(e),
            }
        }
    }

    fn persist_prefs(&mut self, force: bool) {
        let hash = store::fingerprint(self);
        if hash == self.last_saved {
            self.pending_prefs = None;
            self.prefs_retry_at = None;
            return;
        }
        let now = Instant::now();
        if !force {
            let deadline = match self.pending_prefs {
                Some((pending, at)) if pending == hash => at,
                _ => now + PREFS_DEBOUNCE,
            };
            let deadline = self.prefs_retry_at.map_or(deadline, |at| at.max(deadline));
            if now < deadline {
                self.pending_prefs = Some((hash, deadline));
                self.wake_for_settings(deadline);
                return;
            }
        }
        match store::save(&store::serialize(self)) {
            Ok(()) => {
                self.last_saved = hash;
                self.pending_prefs = None;
                self.prefs_retry_at = None;
            }
            Err(error) => {
                if self.prefs_retry_at.is_none() {
                    self.notify_error(format!("设置未保存，将自动重试。{error}"));
                }
                let retry = Instant::now() + Duration::from_secs(5);
                self.pending_prefs = Some((hash, retry));
                self.prefs_retry_at = Some(retry);
                if !self.shutdown_done {
                    self.wake_for_settings(retry);
                }
            }
        }
    }

    fn sync_system_proxy(&mut self) -> Result<SyncOutcome, String> {
        if self.shutdown_done {
            return Ok(SyncOutcome::Unchanged);
        }
        let enabled = self.core.status.system_proxy && self.core.status.running;
        let port = self.core.status.mixed_port.min(u16::MAX as u32) as u16;
        self.sys_proxy.sync(
            enabled,
            port,
            &self.settings.proxy_bypass,
            self.settings.proxy_guard,
        )
    }

    fn core_options(&self) -> CoreOptions {
        CoreOptions {
            mixed_port: self.core.requested_mixed_port(),
            allow_lan: self.core.status.allow_lan,
            watchdog: self.settings.watchdog,
            memory_limit_mb: self.settings.memory_limit,
            unified_delay: self.settings.unified_delay,
            tun: self.core.status.tun,
            tailscale: self.settings.tailscale.clone(),
        }
    }

    pub fn apply_tailscale_settings(&mut self) {
        if let Err(error) =
            crate::core::profiles::validate_tailscale_config(&self.settings.tailscale)
        {
            self.notify_error(error);
            return;
        }
        self.core.set_tailscale(self.settings.tailscale.clone());
    }

    /// Starts the Concord sidecar using the saved preferences.
    pub fn start_core(&mut self) {
        self.core.start(self.core_options());
        if let Some(waker) = self.app_waker.clone() {
            self.core.attach_waker(waker.clone());
            waker.wake();
        }
    }

    pub fn restart_core(&mut self) {
        if let Some(editor) = &mut self.editor
            && editor.saving.take().is_some()
        {
            editor.error = Some("内核已重启，请重新保存".into());
        }
        self.flush_pending_settings(true);
        self.sys_proxy.restore();
        self.start_core();
    }

    fn shutdown_services(&mut self) {
        if self.shutdown_done {
            return;
        }
        self.shutdown_done = true;
        self.drain_core();
        // Keep an unconfirmed edit for the next launch only, after releasing the proxy.
        let port = self
            .settings_ui
            .pending_port
            .take()
            .map_or_else(|| self.core.requested_mixed_port(), |(port, _)| port);
        if let Some((limit, _)) = self.settings_ui.pending_memory_limit.take() {
            self.settings.memory_limit = limit;
        }
        self.sys_proxy.restore();
        self.core.shutdown();
        self.core.status.mixed_port = port;
        self.persist_prefs(true);
    }

    pub fn check_update(&mut self, waker: Waker) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_info = None;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = crate::update::check();
            let _ = tx.send(result);
            waker.wake();
        });
        self.update_rx = Some(rx);
    }

    fn poll_update(&mut self) {
        let Some(rx) = &self.update_rx else {
            return;
        };
        let Ok(result) = rx.try_recv() else {
            return;
        };
        self.update_rx = None;
        self.update_checking = false;
        match result {
            Ok(Some(info)) => {
                self.update_info = Some(info);
            }
            Ok(None) => self.notify_success("当前已是最新版本"),
            Err(e) => self.notify_error(format!("检查更新失败：{e}")),
        }
    }

    pub fn open_editor(&mut self, id: u64, kind: EditorKind) -> bool {
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.modified())
        {
            self.notify_warning("请先保存或关闭当前编辑器窗口");
            return false;
        }
        let Some(profile) = self.core.profiles.iter().find(|p| p.id == id) else {
            return false;
        };
        let profile_name = profile.name.clone();
        let content = match kind {
            EditorKind::Profile => self.core.profile_text(id),
            EditorKind::Override => self.core.override_text(id),
            EditorKind::Script => self.core.script_text(id),
        };
        let editor = match content {
            Ok(text) => crate::code_editor::CodeEditor::new(text),
            Err(e) => {
                self.notify_error(e);
                return false;
            }
        };
        self.editor = Some(EditorState {
            profile_id: id,
            profile_name,
            kind,
            original: editor.text.clone(),
            editor,
            error: None,
            confirm_discard: false,
            saving: None,
        });
        true
    }

    /// Applies the global hotkey switch; returns false when no tray is available.
    pub fn set_global_hotkey(&mut self, enabled: bool) -> bool {
        self.settings.global_hotkey = enabled;
        self.hotkey_failed = false;
        if let Some(tray) = &self.tray {
            tray.set_hotkey(enabled);
            true
        } else {
            self.hotkey_failed = enabled;
            false
        }
    }

    pub fn light_theme(&self) -> Theme {
        let scheme = &theme::LIGHT_SCHEMES[self.light_scheme.min(theme::LIGHT_SCHEMES.len() - 1)];
        theme::cpui_theme(scheme, self.settings.ui_font_size)
    }

    pub fn dark_theme(&self) -> Theme {
        let scheme = &theme::DARK_SCHEMES[self.dark_scheme.min(theme::DARK_SCHEMES.len() - 1)];
        theme::cpui_theme(scheme, self.settings.ui_font_size)
    }

    pub fn themes(&self) -> (Theme, Theme) {
        (self.light_theme(), self.dark_theme())
    }

    /// The scheme currently in effect (light or dark, following the resolved theme).
    pub fn active_scheme(&self, t: &Theme) -> &'static theme::Scheme {
        if t.is_dark() {
            &theme::DARK_SCHEMES[self.dark_scheme.min(theme::DARK_SCHEMES.len() - 1)]
        } else {
            &theme::LIGHT_SCHEMES[self.light_scheme.min(theme::LIGHT_SCHEMES.len() - 1)]
        }
    }

    pub fn accent_line(&self, t: &Theme) -> Color {
        Color::hex(self.active_scheme(t).accent_line)
    }

    fn title_bar(&mut self, ui: &mut Ui<'_>) {
        let focused = ui.window_focused();
        let maximized = ui.window_maximized();
        ui.row()
            .w_fill()
            .h(TITLEBAR_HEIGHT)
            .items_center()
            .drag_window()
            .children(|ui| {
                ui.row()
                    .pl(23.0)
                    .gap(8.0)
                    .items_center()
                    .children(|ui| {
                        ui.image(&crate::icon::APP_ICON).size(18.0, 18.0);
                        let t = ui.theme();
                        ui.text("Rstar")
                            .font_semibold()
                            .text_size(13.5)
                            .text_color(if focused {
                                t.foreground
                            } else {
                                t.muted_foreground
                            });
                    });
                ui.spacer();
                let mut action = None;
                if ui
                    .add(widgets::CaptionButton::new(
                        widgets::Caption::Minimize,
                        maximized,
                        focused,
                    ))
                    .clicked()
                {
                    action = Some(0u8);
                }
                if ui
                    .add(widgets::CaptionButton::new(
                        widgets::Caption::Maximize,
                        maximized,
                        focused,
                    ))
                    .maximize_button()
                    .clicked()
                {
                    action = Some(1);
                }
                if ui
                    .add(widgets::CaptionButton::new(
                        widgets::Caption::Close,
                        maximized,
                        focused,
                    ))
                    .clicked()
                {
                    action = Some(2);
                }
                match action {
                    Some(0) => ui.minimize_window(),
                    Some(1) => ui.set_window_maximized(!maximized),
                    Some(2) => ui.request_close(),
                    _ => {}
                }
            });
    }

    fn sidebar(&mut self, ui: &mut Ui<'_>, radii: [f32; 4]) {
        let t = ui.theme();
        let scheme = self.active_scheme(&t);
        let local = theme::sidebar_theme(scheme, t);
        let mut requested = self.page;
        ui.with_theme(local, |ui| {
            let panel = Style::column()
                .w(SIDEBAR_WIDTH)
                .h_fill()
                .bg(t.background)
                .p(10.0)
                .gap(3.0)
                .rounded_tl(radii[0])
                .rounded_tr(radii[1])
                .rounded_br(radii[2])
                .rounded_bl(radii[3]);
            ui.container(panel).children(|ui| {
                sidebar_group_label(ui, "概览");
                ui.sidebar_item(&mut requested, Page::Dashboard, "仪表盘")
                    .icon(Page::Dashboard.icon());
                ui.sidebar_item(&mut requested, Page::Proxies, "代理")
                    .icon(Page::Proxies.icon());
                ui.sidebar_item(&mut requested, Page::Profiles, "订阅")
                    .icon(Page::Profiles.icon());

                sidebar_group_label(ui, "流量与规则");
                ui.sidebar_item(&mut requested, Page::Connections, "连接")
                    .icon(Page::Connections.icon());
                ui.sidebar_item(&mut requested, Page::Rules, "规则")
                    .icon(Page::Rules.icon());
                ui.sidebar_item(&mut requested, Page::Logs, "日志")
                    .icon(Page::Logs.icon());

                sidebar_group_label(ui, "其他");
                ui.sidebar_item(&mut requested, Page::Settings, "设置")
                    .icon(Page::Settings.icon());
                ui.spacer();
                self.sidebar_footer(ui);
            });
        });
        if requested != self.page {
            self.page = requested;
        }
    }

    fn sidebar_footer(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let running = self.core.status.running;
        let status_color = if running { t.success } else { t.muted_foreground };
        let label = if running {
            format!("Concord {}", self.core.status.version)
        } else {
            "Concord 未连接".to_string()
        };
        ui.column().w_fill().children(|ui| {
            ui.separator();
            ui.row()
                .w_fill()
                .items_center()
                .gap(8.0)
                .px(8.0)
                .pt(6.0)
                .children(|ui| {
                    widgets::status_dot(ui, status_color, 7.0);
                    ui.text(label).text_sm().muted();
                });
        });
    }
}

fn sidebar_group_label(ui: &mut Ui<'_>, text: &str) {
    let t = ui.theme();
    let size = (t.font_size_sm - 2.0).max(11.0);
    ui.row()
        .w_fill()
        .px(8.0)
        .pt(9.0)
        .pb(4.0)
        .children(|ui| {
            ui.text(text).text_size(size).font_medium().muted();
        });
}

impl App for Rstar {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.core.attach_waker(ui.waker());
        self.drain_core();
        self.group_icons.poll();
        if !self.appearance_synced {
            self.appearance_synced = true;
            let (light, dark) = self.themes();
            ui.set_themes(light, dark);
            ui.set_appearance(self.appearance);
        }
        if ui.window() == pages::editor::window() {
            pages::editor::show_window(self, ui);
            return;
        }
        self.show_notices(ui);
        if std::mem::take(&mut self.pending_hide) {
            ui.hide_window();
        }

        let t = ui.theme();
        let scheme = self.active_scheme(&t);
        let frame = theme::chrome_bg(scheme);

        if !self.font_requested {
            self.font_requested = true;
            let (tx, rx) = channel();
            let waker = ui.waker();
            std::thread::spawn(move || {
                let names: Vec<String> = cpui_render::installed_fonts()
                    .iter()
                    .map(|family| family.name.clone())
                    .collect();
                let _ = tx.send(names);
                waker.wake();
            });
            self.font_rx = Some(rx);
        }
        if let Some(rx) = &self.font_rx
            && let Ok(names) = rx.try_recv()
        {
            self.font_families = names;
            self.font_rx = None;
        }
        ui.set_toast_insets(Edges {
            top: 52.0,
            right: 10.0,
            bottom: 10.0,
            left: 10.0,
        });

        // Concentric corners: an island corner close to a rounded window corner (Windows 11 uses
        // 8px, and maximized windows have none) follows the window's radius, like Winc.
        let (win_w, _) = ui.window_size();
        let outer = if cfg!(windows) && !ui.window_maximized() {
            WINDOW_CORNER
        } else {
            0.0
        };
        let base = t.radius_lg;
        let concentric = |dx: f32, dy: f32| {
            if outer > 0.0 && (-0.5..outer).contains(&dx) && (-0.5..outer).contains(&dy) {
                (outer - dx.max(dy).max(0.0)).max(outer * 0.5)
            } else {
                base
            }
        };
        let island_top = ROOT_TOP_PAD + TITLEBAR_HEIGHT;
        let sidebar_right = ISLAND_MARGIN + SIDEBAR_WIDTH;
        let content_left = sidebar_right + ISLAND_GAP;
        let content_right = win_w - ISLAND_MARGIN;
        let sidebar_radii = [
            concentric(ISLAND_MARGIN, island_top),
            concentric(win_w - sidebar_right, island_top),
            concentric(win_w - sidebar_right, ISLAND_MARGIN),
            concentric(ISLAND_MARGIN, ISLAND_MARGIN),
        ];
        let content_radii = [
            concentric(content_left, island_top),
            concentric(win_w - content_right, island_top),
            concentric(win_w - content_right, ISLAND_MARGIN),
            concentric(content_left, ISLAND_MARGIN),
        ];

        ui.column()
            .fill()
            .bg(frame)
            .pt(ROOT_TOP_PAD)
            .children(|ui| {
                self.title_bar(ui);
                ui.row()
                    .fill()
                    .px(ISLAND_MARGIN)
                    .pb(ISLAND_MARGIN)
                    .gap(ISLAND_GAP)
                    .children(|ui| {
                        self.sidebar(ui, sidebar_radii);
                        if self.anim_page != self.page {
                            self.anim_page = self.page;
                            self.page_anim_epoch = self.page_anim_epoch.wrapping_add(1);
                            self.page_anim_seed = true;
                        }
                        let page_motion =
                            Motion::new(0.18).cubic_bezier(0.2, 0.0, 0.0, 1.0);
                        let page_t = if self.page_anim_seed {
                            self.page_anim_seed = false;
                            ui.request_repaint();
                            let _ =
                                ui.animate_with(("page-enter", self.page_anim_epoch), 0.0, page_motion);
                            0.0
                        } else {
                            ui.animate_with(("page-enter", self.page_anim_epoch), 1.0, page_motion)
                        };
                        let content = Style::column()
                            .fill()
                            .bg(t.background)
                            .overflow_hidden()
                            .rounded_tl(content_radii[0])
                            .rounded_tr(content_radii[1])
                            .rounded_br(content_radii[2])
                            .rounded_bl(content_radii[3]);
                        ui.container(content).children(|ui| {
                            let inner = Style::column()
                                .fill()
                                .opacity(page_t)
                                .offset(0.0, (1.0 - page_t) * 8.0);
                            ui.container(inner).children(|ui| match self.page {
                                Page::Dashboard => pages::dashboard::show(self, ui),
                                Page::Proxies => pages::proxies::show(self, ui),
                                Page::Profiles => pages::profiles::show(self, ui),
                                Page::Connections => pages::connections::show(self, ui),
                                Page::Rules => pages::rules::show(self, ui),
                                Page::Logs => pages::logs::show(self, ui),
                                Page::Settings => pages::settings::show(self, ui),
                            });
                        });
                    });
            });

        pages::profiles::dialogs(self, ui);
        pages::connections::dialogs(self, ui);
        pages::settings::dialogs(self, ui);

        if self.page != self.last_page {
            self.last_page = self.page;
            match self.page {
                Page::Rules => self.core.refresh_rules_now(),
                Page::Settings => self.core.refresh_configs_now(),
                Page::Proxies | Page::Dashboard => self.core.refresh_proxies_now(),
                _ => {}
            }
        }

        self.flush_pending_settings(self.page != Page::Settings);

        if let Err(message) = self.sync_system_proxy() {
            self.notify_error(message);
        }

        self.drain_core();
        self.persist_prefs(false);
        self.show_notices(ui);
    }

    fn close_requested(&mut self, window: Window) -> bool {
        if window == pages::editor::window() {
            if let Some(editor) = &mut self.editor
                && editor.modified()
            {
                editor.confirm_discard = true;
                if let Some(waker) = &self.app_waker {
                    waker.wake();
                }
                return false;
            }
            self.editor = None;
            return true;
        }
        if self.settings.close_to_tray && self.tray.is_some() {
            self.flush_pending_settings(true);
            self.persist_prefs(true);
            self.pending_hide = true;
            if let Some(waker) = &self.app_waker {
                waker.wake();
            }
            false
        } else {
            self.shutdown_services();
            true
        }
    }

    fn update(&mut self, app: &mut AppControl<'_>) {
        let waker = app.waker();
        self.app_waker = Some(waker.clone());
        self.core.attach_waker(waker.clone());
        if !self.tray_started {
            self.tray_started = true;
            self.tray = Tray::spawn();
            if let Some(tray) = &self.tray {
                tray.set_waker(waker);
                tray.set_hotkey(self.settings.global_hotkey);
            } else {
                if self.settings.global_hotkey {
                    self.hotkey_failed = true;
                }
                if self.settings.start_minimized && !app.is_window_visible(Window::MAIN) {
                    app.show_window(Window::MAIN);
                }
            }
            if self.settings.autostart {
                let _ = winutil::set_autostart(true);
            }
        }
        self.drain_core();
        self.poll_update();
        self.flush_pending_settings(false);
        if let Err(message) = self.sync_system_proxy() {
            self.push_notice(message, NoticeKind::Error);
        }
        let mut poll_active =
            app.is_window_visible(Window::MAIN) && !app.is_window_minimized(Window::MAIN);
        while let Some(action) = self.tray.as_ref().and_then(Tray::try_recv) {
            match action {
                TrayAction::Toggle => {
                    self.flush_pending_settings(true);
                    if app.is_window_visible(Window::MAIN)
                        && !app.is_window_minimized(Window::MAIN)
                    {
                        app.hide_window(Window::MAIN);
                        poll_active = false;
                    } else {
                        app.focus_window(Window::MAIN);
                        poll_active = true;
                    }
                }
                TrayAction::Quit | TrayAction::SystemShutdown => {
                    self.shutdown_services();
                    app.quit();
                    return;
                }
                TrayAction::HotkeyFailed => {
                    self.hotkey_failed = true;
                    self.notify_warning("全局快捷键注册失败，可能已被其他程序占用");
                }
            }
        }
        if std::mem::take(&mut self.pending_hide) && app.is_window_visible(Window::MAIN) {
            app.hide_window(Window::MAIN);
            poll_active = false;
        }
        self.core.set_poll_active(poll_active);
        if app.windows().is_empty() {
            self.shutdown_services();
            app.quit();
        } else if !self.shutdown_done
            && (!poll_active
                || self
                    .pending_prefs
                    .is_some_and(|(_, at)| Instant::now() >= at))
        {
            self.persist_prefs(false);
        }
    }
}

impl Drop for Rstar {
    fn drop(&mut self) {
        #[cfg(not(test))]
        self.shutdown_services();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::LocalSave;

    fn saving_editor() -> (Rstar, LocalSave) {
        let mut app = Rstar::new_for_test();
        let snapshot: Arc<str> = "mode: global".into();
        app.editor = Some(EditorState {
            profile_id: 1,
            profile_name: "local".into(),
            kind: EditorKind::Profile,
            original: "mode: rule".into(),
            editor: crate::code_editor::CodeEditor::new(snapshot.to_string()),
            error: None,
            confirm_discard: false,
            saving: Some(snapshot.clone()),
        });
        (
            app,
            LocalSave {
                id: 1,
                snapshot,
                result: Ok(()),
            },
        )
    }

    #[test]
    fn save_ack_preserves_edits_made_during_validation() {
        let (mut app, save) = saving_editor();
        app.editor.as_mut().unwrap().editor.text = "mode: direct".into();
        app.core.local_saves.push(save);
        app.drain_core();
        let editor = app.editor.as_ref().unwrap();
        assert_eq!(editor.original, "mode: global");
        assert_eq!(editor.editor.text, "mode: direct");
        assert!(editor.modified());
        assert!(editor.saving.is_none());
    }

    #[test]
    fn only_the_matching_save_can_close_the_editor() {
        let (mut app, save) = saving_editor();
        let (_, older_save) = saving_editor();
        app.core.local_saves.push(older_save);
        app.drain_core();
        assert!(app.editor.as_ref().unwrap().saving.is_some());
        app.core.local_saves.push(save);
        app.drain_core();
        assert!(app.editor.is_none());
    }

    #[test]
    fn failed_save_keeps_the_original_baseline_and_allows_retry() {
        let (mut app, mut save) = saving_editor();
        save.result = Err("validation failed".into());
        app.core.local_saves.push(save);
        app.drain_core();
        let editor = app.editor.as_ref().unwrap();
        assert_eq!(editor.original, "mode: rule");
        assert_eq!(editor.error.as_deref(), Some("validation failed"));
        assert!(editor.saving.is_none());
    }
}
