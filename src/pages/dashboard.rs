use cpui::Ui;

use crate::app::{Page, Rstar};
use crate::model::{GroupKind, Mode, fmt_traffic};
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

        let mut system_proxy = app.core.status.system_proxy;
        let mut sys_changed = false;
        switch_line(ui, "系统代理", |ui| {
            sys_changed = ui
                .switch(&mut system_proxy, "")
                .aria_label("系统代理")
                .changed();
        });
        if sys_changed {
            app.core.status.system_proxy = system_proxy;
            app.persist_prefs();
        }

        let mut tun = app.core.status.tun;
        let mut tun_changed = false;
        switch_line(ui, "TUN 模式", |ui| {
            tun_changed = ui.switch(&mut tun, "").aria_label("TUN 模式").changed();
        });
        if tun_changed {
            app.core.set_tun(tun);
            app.persist_prefs();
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
    let t = ui.theme();
    widgets::card_flat(ui, None, |ui| {
        ui.row()
            .w_fill()
            .items_center()
            .justify_between()
            .children(|ui| {
                ui.text("当前节点").font_semibold().text_size(15.0);
                if ui.button("管理").small().link().clicked() {
                    app.page = Page::Proxies;
                }
            });
        if app.core.groups.is_empty() {
            ui.text("暂无代理组，导入订阅后显示").text_sm().muted();
            return;
        }
        let mut shown = 0usize;
        for group in app
            .core
            .groups
            .iter()
            .filter(|group| group.kind == GroupKind::Selector && group.name != "GLOBAL")
            .take(3)
        {
            let Some(current) = group.current() else {
                continue;
            };
            if shown > 0 {
                ui.separator();
            }
            shown += 1;
            let delay_label = current.delay.label();
            let delay_color = widgets::delay_color(&t, current.delay);
            ui.row()
                .w_fill()
                .items_center()
                .justify_between()
                .gap(12.0)
                .py(4.0)
                .children(|ui| {
                    ui.column().gap(3.0).children(|ui| {
                        ui.text(&group.name).text_sm().muted();
                        ui.text(&current.name).font_medium().truncate();
                    });
                    ui.text(delay_label)
                        .text_sm()
                        .font_medium()
                        .text_color(delay_color)
                        .tabular_nums(true);
                });
        }
        if shown == 0 {
            ui.text("暂无手动选择分组").text_sm().muted();
        }
    });
}
