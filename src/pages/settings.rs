use cpui::{Appearance, Color, IconName, Shortcut, Ui};

use crate::app::{Page, Rstar};
use crate::mock::LogLevel;
use crate::theme;
use crate::widgets::{self, CardExt};

const APPEARANCES: [(Appearance, &str); 3] = [
    (Appearance::System, "跟随系统"),
    (Appearance::Light, "浅色"),
    (Appearance::Dark, "深色"),
];

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let accent_line = {
        let t = ui.theme();
        app.accent_line(&t)
    };
    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(16.0).children(|ui| {
            widgets::page_header(ui, "设置", "应用外观、代理行为与启动选项", |_ui| {});

            ui.card_flat().children(|ui| {
                card_title(ui, accent_line, "外观", IconName::Palette);

                widgets::setting_row(
                    ui,
                    "颜色模式",
                    "跟随系统的浅色 / 深色设置，或固定为其中一种",
                    |ui| {
                        let changed = ui
                            .segmented(&mut app.appearance)
                            .aria_label("颜色模式")
                            .children(|group| {
                                for (value, label) in APPEARANCES {
                                    group.item(value, label);
                                }
                            });
                        if changed {
                            ui.set_appearance(app.appearance);
                        }
                    },
                );

                scheme_section(ui, app, false, accent_line);
                scheme_section(ui, app, true, accent_line);

                if toggle_row(
                    ui,
                    &mut app.settings.compact,
                    "紧凑密度",
                    "降低控件高度与间距，一屏显示更多内容",
                ) {
                    let (light, dark) = app.themes();
                    ui.set_themes(light, dark);
                }
            });

            ui.card_flat().children(|ui| {
                card_title(ui, accent_line, "代理", IconName::Globe);

                widgets::setting_row(
                    ui,
                    "混合端口",
                    "HTTP 与 SOCKS5 共用端口，默认 7890",
                    |ui| {
                        ui.number_input(&mut app.demo.core.mixed_port, 1024u32..=65535)
                            .w(120.0)
                            .aria_label("混合端口");
                    },
                );

                toggle_row(
                    ui,
                    &mut app.demo.core.allow_lan,
                    "允许局域网连接",
                    "让同一网络下的其他设备使用本机代理",
                );

                if toggle_row(
                    ui,
                    &mut app.demo.core.system_proxy,
                    "系统代理",
                    "自动配置系统 HTTP 代理",
                ) {
                    ui.toast(if app.demo.core.system_proxy {
                        "系统代理已开启（演示）"
                    } else {
                        "系统代理已关闭（演示）"
                    });
                }

                if toggle_row(
                    ui,
                    &mut app.demo.core.tun,
                    "TUN 模式",
                    "接管全部流量，需要管理员权限",
                ) {
                    let on = app.demo.core.tun;
                    app.demo.push_log(
                        LogLevel::Info,
                        format!("tun mode {}", if on { "enabled" } else { "disabled" }),
                    );
                    ui.toast(if on {
                        "TUN 模式已开启（演示）"
                    } else {
                        "TUN 模式已关闭（演示）"
                    });
                }
            });

            ui.card_flat().children(|ui| {
                card_title(ui, accent_line, "内核", IconName::Cpu);

                widgets::setting_row(
                    ui,
                    "内核版本",
                    "Concord，由 Rust 编写的代理内核（演示数据）",
                    |ui| {
                        ui.badge("0.1.0 · Mock");
                    },
                );

                let watchdog = toggle_row(
                    ui,
                    &mut app.settings.watchdog,
                    "内存看门狗",
                    "内存吃紧时主动释放空闲连接与缓存",
                );
                let enabled = app.settings.watchdog;
                widgets::setting_row(
                    ui,
                    "内存上限",
                    "内核进程的内存预算，单位 MiB",
                    |ui| {
                        ui.number_input(&mut app.settings.memory_limit, 16u32..=512)
                            .w(120.0)
                            .aria_label("内存上限")
                            .disabled(!enabled);
                    },
                );
                let _ = watchdog;

                widgets::setting_row(
                    ui,
                    "运行日志",
                    "查看内核实时输出的路由与连接日志",
                    |ui| {
                        if ui
                            .button("打开日志")
                            .icon(IconName::Terminal)
                            .outline()
                            .small()
                            .clicked()
                        {
                            app.page = Page::Logs;
                        }
                    },
                );
            });

            ui.card_flat().children(|ui| {
                card_title(ui, accent_line, "启动与窗口", IconName::Monitor);

                toggle_row(
                    ui,
                    &mut app.settings.autostart,
                    "开机自启",
                    "登录系统后自动启动 Rstar",
                );
                toggle_row(
                    ui,
                    &mut app.settings.start_minimized,
                    "启动时最小化",
                    "启动后直接驻留在系统托盘，不显示主窗口",
                );
                toggle_row(
                    ui,
                    &mut app.settings.close_to_tray,
                    "关闭时最小化到托盘",
                    "关闭主窗口后代理继续在后台运行",
                );

                widgets::setting_row(
                    ui,
                    "显示主窗口",
                    "在任何应用中唤出或隐藏主窗口",
                    |ui| {
                        ui.kbd(Shortcut::parse("mod-shift-r").unwrap_or(Shortcut::command('r')));
                    },
                );
            });

            ui.card_flat().children(|ui| {
                card_title(ui, accent_line, "关于", IconName::Info);
                ui.row().gap(12.0).items_center().children(|ui| {
                    ui.add(widgets::BrandMark { size: 40.0 });
                    ui.column().gap(2.0).children(|ui| {
                        ui.text("Rstar").font_semibold().text_size(16.0);
                        ui.text("0.1.0 · Mock 预览").text_sm().muted();
                    });
                    ui.spacer();
                    if ui.button("检查更新").outline().small().clicked() {
                        ui.toast("当前已是最新版本（演示）").success();
                    }
                });
                ui.text(
                    "轻量级代理客户端。界面基于 cpui 即时模式框架，纯 CPU 渲染，不创建 GPU 上下文。",
                )
                .text_sm()
                .muted();
                ui.row().gap(8.0).children(|ui| {
                    ui.badge("CPU 渲染");
                    ui.badge("无 GPU 上下文");
                    ui.badge("目标 < 30 MB");
                });
            });
        });
    });
}

fn card_title(ui: &mut Ui<'_>, accent: Color, title: &str, icon: IconName) {
    ui.row().items_center().gap(8.0).children(|ui| {
        ui.icon(icon).size(16.0).text_color(accent);
        ui.text(title).font_semibold().text_size(15.0);
    });
}

fn scheme_section(ui: &mut Ui<'_>, app: &mut Rstar, dark: bool, accent_line: Color) {
    let (title, list) = if dark {
        ("深色配色", &theme::DARK_SCHEMES[..])
    } else {
        ("浅色配色", &theme::LIGHT_SCHEMES[..])
    };
    let current = if dark { app.dark_scheme } else { app.light_scheme };
    let mut picked: Option<usize> = None;
    ui.column().w_fill().gap(8.0).pt(2.0).children(|ui| {
        ui.row().gap(6.0).items_center().children(|ui| {
            ui.text(title).text_sm().muted().font_medium();
            if let Some(scheme) = list.get(current) {
                ui.text(format!("· {}", scheme.desc)).text_sm().muted();
            }
        });
        ui.flow().w_fill().gap(10.0).children(|ui| {
            for (i, scheme) in list.iter().enumerate() {
                let tile = widgets::SchemeTile {
                    scheme,
                    selected: current == i,
                    accent: accent_line,
                };
                if ui.add(tile).tooltip(scheme.desc).clicked() {
                    picked = Some(i);
                }
            }
        });
    });
    if let Some(i) = picked
        && i != current
    {
        if dark {
            app.dark_scheme = i;
        } else {
            app.light_scheme = i;
        }
        let (light, dark_theme) = app.themes();
        ui.set_themes(light, dark_theme);
    }
}

fn toggle_row(ui: &mut Ui<'_>, value: &mut bool, title: &str, description: &str) -> bool {
    let mut next = *value;
    let mut changed = false;
    let label = title.to_string();
    widgets::setting_row(ui, title, description, |ui| {
        changed = ui.switch(&mut next, "").aria_label(label).changed();
    });
    if changed {
        *value = next;
    }
    changed
}
