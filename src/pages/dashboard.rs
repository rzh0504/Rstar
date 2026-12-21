use cpui::{IconName, Ui};

use crate::app::{Page, Rstar};
use crate::model::{HISTORY, Mode, Net, fmt_speed, fmt_traffic};
use crate::widgets;

const MODES: [(Mode, &str); 3] = [
    (Mode::Rule, "规则"),
    (Mode::Global, "全局"),
    (Mode::Direct, "直连"),
];

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let t = ui.theme();
    let accent_line = app.accent_line(&t);
    let mut restart_core = false;
    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(16.0).children(|ui| {
            widgets::page_header(ui, "仪表盘", "核心状态与实时流量概览", |ui| {
                let label = if app.core.status.running {
                    format!("实时数据 · Concord {}", app.core.status.version)
                } else {
                    "内核未连接".to_string()
                };
                ui.text(label).text_sm().muted();
            });

            let total_conns = app.core.connections.len();
            let tcp = app
                .core
                .connections
                .iter()
                .filter(|c| c.net == Net::Tcp)
                .count();
            let udp = total_conns - tcp;
            let running = app.core.status.running;
            let status_color = if running { t.success } else { t.muted_foreground };
            let memory = app.core.memory_mb;
            let today_total = app.core.today_down_mb + app.core.today_up_mb;
            let today_down = app.core.today_down_mb;
            let today_up = app.core.today_up_mb;
            let version = app.core.status.version.clone();
            let mode = app.core.status.mode;
            let state_line = if running {
                format!("Concord {version} · {}模式", mode.label())
            } else {
                "Concord 未连接".to_string()
            };

            ui.row()
                .w_fill()
                .gap(12.0)
                .items_stretch()
                .children(|ui| {
                    widgets::card_flat(ui, None, |ui| {
                        ui.text("核心状态").text_sm().muted();
                        ui.row().items_center().gap(8.0).children(|ui| {
                            widgets::status_dot(ui, status_color, 9.0);
                            ui.text(if running { "运行中" } else { "已停止" })
                                .text_size(20.0)
                                .font_semibold();
                        });
                        ui.text(&state_line).text_sm().muted();
                        if !running
                            && ui
                                .button("重启内核")
                                .icon(IconName::Refresh)
                                .outline()
                                .small()
                                .clicked()
                        {
                            restart_core = true;
                        }
                    });
                    widgets::card_flat(ui, None, |ui| {
                        ui.text("活跃连接").text_sm().muted();
                        ui.text(format!("{total_conns}"))
                            .text_size(20.0)
                            .font_semibold()
                            .tabular_nums(true);
                        ui.text(format!("TCP {tcp} · UDP {udp}")).text_sm().muted();
                    });
                    widgets::card_flat(ui, None, |ui| {
                        ui.text("今日流量").text_sm().muted();
                        ui.text(fmt_traffic(today_total))
                            .text_size(20.0)
                            .font_semibold()
                            .tabular_nums(true);
                        ui.text(format!(
                            "↓ {} · ↑ {}",
                            fmt_traffic(today_down),
                            fmt_traffic(today_up)
                        ))
                        .text_sm()
                        .muted();
                    });
                    widgets::card_flat(ui, None, |ui| {
                        ui.text("内核内存").text_sm().muted();
                        let memory_text = if running {
                            format!("{memory:.1} MB")
                        } else {
                            "—".to_string()
                        };
                        ui.text(memory_text)
                            .text_size(20.0)
                            .font_semibold()
                            .tabular_nums(true);
                        ui.text("Concord 进程实时占用").text_sm().muted();
                    });
                });

            ui.row()
                .w_fill()
                .gap(16.0)
                .items_start()
                .children(|ui| {
                    widgets::card_flat(ui, None, |ui| {
                        ui.row()
                            .w_fill()
                            .justify_between()
                            .items_center()
                            .children(|ui| {
                                ui.column().gap(2.0).children(|ui| {
                                    ui.text("实时流量").font_semibold().text_size(15.0);
                                    ui.text(format!("最近 {HISTORY} 秒")).text_sm().muted();
                                });
                                ui.row().gap(16.0).items_center().children(|ui| {
                                    ui.row().gap(6.0).items_center().children(|ui| {
                                        widgets::status_dot(ui, accent_line, 7.0);
                                        ui.text(format!(
                                            "下载 {}",
                                            fmt_speed(app.core.down_speed)
                                        ))
                                        .text_sm();
                                    });
                                    ui.row().gap(6.0).items_center().children(|ui| {
                                        widgets::status_dot(ui, t.warning, 7.0);
                                        ui.text(format!(
                                            "上传 {}",
                                            fmt_speed(app.core.up_speed)
                                        ))
                                        .text_sm();
                                    });
                                });
                            });
                        widgets::traffic_chart(
                            ui,
                            &app.core.down_hist,
                            &app.core.up_hist,
                            accent_line,
                        );
                        ui.row().w_fill().gap(16.0).items_center().children(|ui| {
                            ui.text(format!(
                                "今日下载 {}",
                                fmt_traffic(app.core.today_down_mb)
                            ))
                            .text_sm()
                            .muted();
                            ui.text(format!(
                                "今日上传 {}",
                                fmt_traffic(app.core.today_up_mb)
                            ))
                            .text_sm()
                            .muted();
                            ui.spacer();
                            ui.text(if running {
                                "每秒刷新"
                            } else {
                                "内核已停止"
                            })
                            .text_sm()
                            .muted();
                        });
                    });

                    ui.column().w(304.0).gap(16.0).children(|ui| {
                        mode_card(app, ui);
                        node_card(app, ui);
                    });
                });
        });
    });
    if restart_core {
        app.restart_core();
        ui.toast("正在重启内核…");
    }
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
            ui.toast(format!("已切换为{}模式", mode.label()));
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
        }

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
        for (idx, group) in app.core.groups.iter().take(3).enumerate() {
            let Some(current) = group.current() else {
                continue;
            };
            if idx > 0 {
                ui.separator();
            }
            let delay_label = current.delay.label();
            let delay_color = widgets::delay_color(&t, current.delay);
            ui.row()
                .w_fill()
                .items_center()
                .justify_between()
                .gap(12.0)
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
    });
}
