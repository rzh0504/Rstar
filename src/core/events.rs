//! Apply background events to the UI-owned core state.

use std::collections::HashSet;
use std::fs;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::{
    ConfigView, Core, DEFAULT_INTERVAL_HOURS, LocalSave, ProfileUpdate, profiles, spawn_poller,
};
use crate::model::*;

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

pub(super) enum Event {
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

impl Core {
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
                                if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id)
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
                                    self.auto_retry.insert(id, (next, now_unix() + delay));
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
}
