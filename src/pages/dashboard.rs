use std::collections::HashSet;

use cpui::{IconName, Ui};

use super::proxies;

use crate::app::{Page, Rstar};
use crate::model::{Delay, Mode, ProxyGroup, fmt_traffic};
use crate::widgets;

const MODES: [(Mode, &str); 3] = [
    (Mode::Rule, "规则"),
    (Mode::Global, "全局"),
    (Mode::Direct, "直连"),
];

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let t = ui.theme();
    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(16.0).children(|ui| {
            widgets::page_header(ui, "仪表盘", "核心状态与代理概览", |_ui| {});

            let total_conns = app.core.connections.len();
            let running = app.core.status.running;
            let status_color = if running { t.success } else { t.muted_foreground };
            let memory = app.core.memory_mb;
            let today_total = app.core.today_down_mb + app.core.today_up_mb;
            let today_down = app.core.today_down_mb;
            let today_up = app.core.today_up_mb;
            let version = app.core.status.version.clone();
            let state_line = if running {
                format!("Concord {version}")
            } else {
                "Concord 未连接".to_string()
            };

            ui.row()
                .w_fill()
                .gap(12.0)
                .items_stretch()
                .children(|ui| {
                    stat_card(
                        ui,
                        "核心状态",
                        Some(&state_line),
                        |ui| {
                            ui.row().items_center().gap(8.0).children(|ui| {
                                widgets::status_dot(ui, status_color, 8.5);
                                ui.text(if running { "运行中" } else { "已停止" })
                                    .text_size(21.0)
                                    .font_semibold();
                            });
                        },
                    );
                    stat_card(ui, "活跃连接", None, |ui| {
                        ui.text(format!("{total_conns}"))
                            .text_size(21.0)
                            .font_semibold()
                            .tabular_nums(true);
                    });
                    let today_sub = format!(
                        "↓ {} · ↑ {}",
                        fmt_traffic(today_down),
                        fmt_traffic(today_up)
                    );
                    stat_card(ui, "今日流量", Some(&today_sub), |ui| {
                        ui.text(fmt_traffic(today_total))
                            .text_size(21.0)
                            .font_semibold()
                            .tabular_nums(true);
                    });
                    stat_card(ui, "内核内存", None, |ui| {
                        let memory_text = if running {
                            format!("{memory:.1} MB")
                        } else {
                            "—".to_string()
                        };
                        ui.text(memory_text)
                            .text_size(21.0)
                            .font_semibold()
                            .tabular_nums(true);
                    });
                });

            ui.row()
                .w_fill()
                .gap(16.0)
                .items_stretch()
                .children(|ui| {
                    ui.column().w_fill().children(|ui| {
                        mode_card(app, ui);
                    });
                    ui.column().w_fill().children(|ui| {
                        node_card(app, ui);
                    });
                });
        });
    });
}

fn stat_card(
    ui: &mut Ui<'_>,
    label: &str,
    subline: Option<&str>,
    value: impl FnOnce(&mut Ui<'_>),
) {
    let t = ui.theme();
    let style = cpui::Style::column()
        .w_fill()
        .h(104.0)
        .p(t.spacing * 2.0)
        .bg(widgets::soft_bg(&t))
        .rounded(t.radius_lg + 2.0);
    ui.container(style).children(|ui| {
        ui.column().w_fill().h_fill().gap(5.0).children(|ui| {
            ui.text(label).text_sm().muted();
            value(ui);
            if let Some(subline) = subline {
                ui.spacer();
                ui.text(subline).text_sm().muted().tabular_nums(true).truncate();
            }
        });
    });
}

fn mode_card(app: &mut Rstar, ui: &mut Ui<'_>) {
    widgets::card_flat(ui, None, |ui| {
        ui.text("代理模式").font_semibold().text_size(15.0);

        let mut mode = app.core.status.mode;
        let changed = ui.segmented(&mut mode).w_fill().children(|group| {
            for (value, label) in MODES {
                group.item(value, label);
            }
        });
        let description = mode.description();
        if changed {
            app.core.set_mode(mode);
        }
        ui.text(description).text_sm().muted();
        ui.separator();

        switch_line(ui, "系统代理", |ui| {
            ui.switch(&mut app.core.status.system_proxy, "")
                .aria_label("系统代理");
        });

        let mut tun = app.core.status.tun;
        let mut tun_changed = false;
        switch_line(ui, "TUN 模式", |ui| {
            tun_changed = ui.switch(&mut tun, "").aria_label("TUN 模式").changed();
        });
        if tun_changed {
            app.core.set_tun(tun);
        }
    });
}

fn switch_line(ui: &mut Ui<'_>, title: &str, control: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .gap(8.0)
        .items_center()
        .justify_between()
        .children(|ui| {
            ui.text(title);
            ui.row().gap(8.0).items_center().children(control);
        });
}

fn node_card(app: &mut Rstar, ui: &mut Ui<'_>) {
    let mode = app.core.status.mode;
    let t = ui.theme();
    widgets::card_flat(ui, None, |ui| {
        ui.row()
            .w_fill()
            .items_center()
            .justify_between()
            .children(|ui| {
                let title = match mode {
                    Mode::Direct => "当前出口",
                    Mode::Global => "全局节点",
                    Mode::Rule => "规则分组",
                };
                ui.text(title).font_semibold().text_size(15.0);
                if ui.button("管理").small().link().clicked() {
                    app.page = Page::Proxies;
                }
            });
        let core = &app.core;
        if !core.status.running {
            ui.text("内核未连接").text_sm().muted();
            return;
        }
        if mode == Mode::Direct {
            ui.row().items_center().gap(8.0).py(4.0).children(|ui| {
                ui.icon(IconName::Globe).text_color(t.success);
                ui.text("直连").font_medium();
                widgets::tag(ui, "DIRECT", widgets::TagTone::Neutral);
            });
            return;
        }
        let groups = &core.groups;
        if mode == Mode::Global {
            if let Some(global) = groups.iter().find(|g| g.name == "GLOBAL") {
                show_route(ui, app, global);
            } else {
                ui.text("暂无全局节点").text_sm().muted();
            }
            return;
        }
        if groups.is_empty() {
            ui.text("暂无代理组，导入订阅后显示").text_sm().muted();
            return;
        }
        // Build the target set only when the rule list changes.
        let visible = ui.local_mut(
            ("dashboard-targets", core.rules_version),
            || {
                core.rules
                    .iter()
                    .map(|rule| rule.target.clone())
                    .collect::<HashSet<_>>()
            },
            |targets| {
                groups
                    .iter()
                    .filter(|g| g.name != "GLOBAL" && targets.contains(&g.name))
                    .take(3)
                    .collect::<Vec<_>>()
            },
        );
        if visible.is_empty() {
            ui.text("暂无规则引用的代理组").text_sm().muted();
        }
        for (i, group) in visible.into_iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            show_route(ui, app, group);
        }
    });
}

fn show_route(ui: &mut Ui<'_>, app: &Rstar, group: &ProxyGroup) {
    let core = &app.core;
    let mut path = vec![group.name.as_str()];
    let mut hop = group;
    let endpoint = loop {
        let Some(node) = proxies::current_index(hop).and_then(|i| hop.nodes.get(i)) else {
            break hop.kind.label();
        };
        if node.proto != "分组" || path.len() >= 8 || path.contains(&node.name.as_str()) {
            break node.name.as_str();
        }
        let Some(next) = core.groups.iter().find(|g| g.name == node.name) else {
            break node.name.as_str();
        };
        path.push(next.name.as_str());
        hop = next;
    };
    let (delay, testing) = proxies::group_delay(&core.groups, &group.name, &core.testing_nodes, 0)
        .unwrap_or((Delay::Untested, false));
    ui.row()
        .w_fill()
        .items_center()
        .gap(12.0)
        .py(4.0)
        .children(|ui| {
            ui.column().w_fill().gap(3.0).children(|ui| {
                ui.text(path.join(" → ")).text_sm().muted().truncate();
                ui.text(endpoint).font_medium().truncate();
            });
            if testing {
                ui.text("测速中…").text_sm().muted();
            } else {
                let color = widgets::delay_color(&ui.theme(), delay);
                ui.text(delay.label())
                    .text_sm()
                    .font_medium()
                    .text_color(color)
                    .tabular_nums(true);
            }
        });
}
