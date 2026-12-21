use cpui::{Appearance, Color, IconName, Shortcut, Ui};

use crate::app::{DEFAULT_UI_FONT_SIZE, Page, Rstar};
use crate::mock::LogLevel;
use crate::theme;
use crate::widgets;

const APPEARANCES: [(Appearance, &str); 3] = [
    (Appearance::System, "跟随系统"),
    (Appearance::Light, "浅色"),
    (Appearance::Dark, "深色"),
];

const DEFAULT_PORT: u32 = 7890;
const DEFAULT_MEMORY_LIMIT: u32 = 48;

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let accent_line = {
        let t = ui.theme();
        app.accent_line(&t)
    };
    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(18.0).children(|ui| {
            widgets::page_header(ui, "设置", "应用外观、代理行为与启动选项", |_ui| {});

            widgets::settings_group(ui, "外观", |ui| {
                if widgets::setting_row(
                    ui,
                    "颜色模式",
                    Some("跟随系统的浅色 / 深色设置，或固定为其中一种"),
                    app.appearance != Appearance::System,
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
                ) {
                    app.appearance = Appearance::System;
                    ui.set_appearance(Appearance::System);
                }
                widgets::row_divider(ui);
                scheme_block(ui, app, false, accent_line);
                widgets::row_divider(ui);
                scheme_block(ui, app, true, accent_line);
                widgets::row_divider(ui);
                if switch_row(
                    ui,
                    &mut app.settings.compact,
                    false,
                    "紧凑密度",
                    "降低控件高度与间距，一屏显示更多内容",
                ) {
                    let (light, dark) = app.themes();
                    ui.set_themes(light, dark);
                }
            });

            widgets::settings_group(ui, "字体", |ui| {
                font_row(app, ui);
                widgets::row_divider(ui);
                let mut size = app.settings.ui_font_size;
                let mut changed = false;
                let modified = (size - DEFAULT_UI_FONT_SIZE).abs() > 0.01;
                let reset = widgets::setting_row(
                    ui,
                    "界面字号",
                    Some("界面正文大小，12–18 px，立即生效"),
                    modified,
                    |ui| {
                        ui.row().gap(10.0).items_center().children(|ui| {
                            changed = ui
                                .slider(&mut size, 12.0f32..=18.0)
                                .step(1.0)
                                .w(150.0)
                                .aria_label("界面字号")
                                .changed();
                            ui.text(format!("{:.0} px", size))
                                .text_sm()
                                .muted()
                                .tabular_nums(true)
                                .w(44.0);
                        });
                    },
                );
                if reset || changed {
                    app.settings.ui_font_size = if reset {
                        DEFAULT_UI_FONT_SIZE
                    } else {
                        size.round().clamp(12.0, 18.0)
                    };
                    let (light, dark) = app.themes();
                    ui.set_themes(light, dark);
                }
            });

            widgets::settings_group(ui, "代理", |ui| {
                let mut port = app.demo.core.mixed_port;
                let mut changed = false;
                let reset = widgets::setting_row(
                    ui,
                    "混合端口",
                    Some("HTTP 与 SOCKS5 共用的本地端口，默认 7890"),
                    port != DEFAULT_PORT,
                    |ui| {
                        changed = ui
                            .number_input(&mut port, 1024u32..=65535)
                            .w(116.0)
                            .aria_label("混合端口")
                            .changed();
                    },
                );
                if reset {
                    app.demo.core.mixed_port = DEFAULT_PORT;
                } else if changed {
                    app.demo.core.mixed_port = port;
                }
                widgets::row_divider(ui);
                switch_row(
                    ui,
                    &mut app.demo.core.allow_lan,
                    false,
                    "允许局域网连接",
                    "让同一网络下的其他设备使用本机代理",
                );
                widgets::row_divider(ui);
                if switch_row(
                    ui,
                    &mut app.demo.core.system_proxy,
                    true,
                    "系统代理",
                    "自动配置系统 HTTP 代理",
                ) {
                    ui.toast(if app.demo.core.system_proxy {
                        "系统代理已开启（演示）"
                    } else {
                        "系统代理已关闭（演示）"
                    });
                }
                widgets::row_divider(ui);
                if switch_row(
                    ui,
                    &mut app.demo.core.tun,
                    false,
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

            widgets::settings_group(ui, "内核", |ui| {
                widgets::setting_row(
                    ui,
                    "内核版本",
                    Some("Concord，由 Rust 编写的代理内核"),
                    false,
                    |ui| {
                        ui.badge("0.1.0 · Mock");
                    },
                );
                widgets::row_divider(ui);
                switch_row(
                    ui,
                    &mut app.settings.watchdog,
                    true,
                    "内存看门狗",
                    "内存吃紧时主动释放空闲连接与缓存",
                );
                widgets::row_divider(ui);
                let watchdog_on = app.settings.watchdog;
                let mut limit = app.settings.memory_limit;
                let mut changed = false;
                let reset = widgets::setting_row(
                    ui,
                    "内存上限",
                    Some("内核进程的内存预算，单位 MiB"),
                    limit != DEFAULT_MEMORY_LIMIT,
                    |ui| {
                        ui.row().gap(6.0).items_center().children(|ui| {
                            changed = ui
                                .number_input(&mut limit, 16u32..=512)
                                .w(116.0)
                                .aria_label("内存上限")
                                .disabled(!watchdog_on)
                                .changed();
                            ui.text("MiB").text_sm().muted();
                        });
                    },
                );
                if reset {
                    app.settings.memory_limit = DEFAULT_MEMORY_LIMIT;
                } else if changed {
                    app.settings.memory_limit = limit;
                }
                widgets::row_divider(ui);
                widgets::setting_row(
                    ui,
                    "运行日志",
                    Some("查看内核实时输出的路由与连接日志"),
                    false,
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

            widgets::settings_group(ui, "启动与窗口", |ui| {
                switch_row(
                    ui,
                    &mut app.settings.autostart,
                    false,
                    "开机自启",
                    "登录系统后自动启动 Rstar",
                );
                widgets::row_divider(ui);
                switch_row(
                    ui,
                    &mut app.settings.start_minimized,
                    false,
                    "启动时最小化",
                    "启动后直接驻留在系统托盘",
                );
                widgets::row_divider(ui);
                switch_row(
                    ui,
                    &mut app.settings.close_to_tray,
                    true,
                    "关闭时最小化到托盘",
                    "关闭主窗口后代理继续在后台运行",
                );
                widgets::row_divider(ui);
                widgets::setting_row(
                    ui,
                    "显示主窗口",
                    Some("在任何应用中唤出或隐藏主窗口"),
                    false,
                    |ui| {
                        ui.kbd(Shortcut::parse("mod-shift-r").unwrap_or(Shortcut::command('r')));
                    },
                );
            });

            widgets::settings_group(ui, "关于", |ui| {
                ui.row()
                    .w_fill()
                    .px(12.0)
                    .py(10.0)
                    .gap(12.0)
                    .items_center()
                    .children(|ui| {
                        ui.add(widgets::BrandMark { size: 36.0 });
                        ui.column().gap(2.0).children(|ui| {
                            ui.text("Rstar").font_semibold().text_size(15.0);
                            ui.text("0.1.0 · Mock 预览").text_sm().muted();
                        });
                        ui.spacer();
                        if ui.button("检查更新").outline().small().clicked() {
                            ui.toast("当前已是最新版本（演示）").success();
                        }
                    });
                widgets::row_divider(ui);
                widgets::setting_row(
                    ui,
                    "运行方式",
                    Some("cpui 即时模式框架 · 纯 CPU 渲染，不创建 GPU 上下文"),
                    false,
                    |ui| {
                        ui.badge("目标 < 30 MB");
                    },
                );
            });
        });
    });
}

fn switch_row(
    ui: &mut Ui<'_>,
    value: &mut bool,
    default: bool,
    title: &str,
    desc: &str,
) -> bool {
    let current = *value;
    let mut next = current;
    let mut changed = false;
    let reset = widgets::setting_row(ui, title, Some(desc), current != default, |ui| {
        changed = ui.switch(&mut next, "").aria_label(title).changed();
    });
    if reset {
        *value = default;
        true
    } else if changed {
        *value = next;
        true
    } else {
        false
    }
}

fn scheme_block(ui: &mut Ui<'_>, app: &mut Rstar, dark: bool, accent_line: Color) {
    let (title, list) = if dark {
        ("深色配色", &theme::DARK_SCHEMES[..])
    } else {
        ("浅色配色", &theme::LIGHT_SCHEMES[..])
    };
    let current = if dark { app.dark_scheme } else { app.light_scheme };
    let mut picked: Option<usize> = None;
    let mut reset = false;
    ui.column().w_fill().px(12.0).py(10.0).gap(10.0).children(|ui| {
        ui.row().gap(6.0).items_center().children(|ui| {
            ui.text(title);
            if current != 0 && ui.button("恢复默认").link().small().clicked() {
                reset = true;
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
    let target = if reset { Some(0) } else { picked };
    if let Some(i) = target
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

fn is_path_like(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.contains('/')
        || text.contains('\\')
        || lower.ends_with(".ttf")
        || lower.ends_with(".ttc")
        || lower.ends_with(".otf")
}

fn font_row(app: &mut Rstar, ui: &mut Ui<'_>) {
    let mut options: Vec<(String, String)> = Vec::with_capacity(app.font_families.len() + 1);
    options.push(("系统默认".to_string(), "系统默认".to_string()));
    for name in &app.font_families {
        options.push((name.clone(), name.clone()));
    }
    let mut shown = if app.settings.ui_font.is_empty() {
        "系统默认".to_string()
    } else {
        app.settings.ui_font.clone()
    };
    if shown != "系统默认" && !options.iter().any(|(v, _)| v == &shown) {
        options.push((shown.clone(), shown.clone()));
    }
    let mut created: Option<String> = None;
    let mut picked: Option<String> = None;
    let reset = widgets::setting_row(
        ui,
        "界面字体",
        Some("重启后生效；可选择已安装字体或输入字体文件路径，留空使用系统默认"),
        !app.settings.ui_font.is_empty(),
        |ui| {
            let changed = ui
                .combobox(&mut shown, &options)
                .w(220.0)
                .placeholder("系统默认")
                .aria_label("界面字体")
                .creatable(&mut created)
                .changed();
            if changed {
                picked = Some(shown.clone());
            }
        },
    );
    if reset {
        app.settings.ui_font.clear();
        ui.toast("界面字体已恢复为系统默认，重启后生效");
        return;
    }
    let Some(choice) = created.or(picked) else {
        return;
    };
    let choice = choice.trim().to_string();
    if choice.is_empty() || choice == "系统默认" {
        if !app.settings.ui_font.is_empty() {
            app.settings.ui_font.clear();
            ui.toast("界面字体已恢复为系统默认，重启后生效");
        }
        return;
    }
    let resolved = app
        .font_families
        .iter()
        .find(|name| name.eq_ignore_ascii_case(&choice))
        .cloned();
    let accepted = if is_path_like(&choice) {
        std::path::Path::new(&choice).is_file()
    } else {
        resolved.is_some() || app.font_families.is_empty()
    };
    if accepted {
        let final_name = resolved.unwrap_or(choice);
        if app.settings.ui_font != final_name {
            app.settings.ui_font = final_name.clone();
            ui.toast(format!("界面字体已设为「{final_name}」，重启后生效"));
        }
    } else {
        ui.toast(format!("未找到字体「{choice}」")).danger();
    }
}
