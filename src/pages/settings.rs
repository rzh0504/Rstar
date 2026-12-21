use std::time::{Duration, Instant};

use cpui::{Appearance, Color, IconName, Shortcut, Style, Ui};

use crate::app::{DEFAULT_UI_FONT_SIZE, Page, Rstar};
use crate::theme;
use crate::tray::HOTKEY_SHORTCUT;
use crate::widgets;

const APPEARANCES: [(Appearance, &str); 3] = [
    (Appearance::System, "跟随系统"),
    (Appearance::Light, "浅色"),
    (Appearance::Dark, "深色"),
];

const DEFAULT_PORT: u32 = 7890;
const DEFAULT_MEMORY_LIMIT: u32 = 48;
const INPUT_DEBOUNCE: Duration = Duration::from_millis(500);

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let accent_line = {
        let t = ui.theme();
        app.accent_line(&t)
    };
    let mut restart_core = false;
    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(18.0).children(|ui| {
            widgets::page_header(ui, "设置", "应用外观、代理行为与启动选项", |_ui| {});

            widgets::settings_group(ui, "外观", |ui| {
                if widgets::setting_row(
                    ui,
                    "颜色模式",
                    None,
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
                    None,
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
                    Some("界面正文大小，12–18 px，修改后立即生效"),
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
                let mut port = app
                    .settings_ui
                    .pending_port
                    .map_or(app.core.status.mixed_port, |(p, _)| p);
                let mut changed = false;
                let mut commit = false;
                let reset = widgets::setting_row(
                    ui,
                    "混合端口",
                    Some("HTTP 与 SOCKS5 共用的本地端口，默认 7890"),
                    port != DEFAULT_PORT,
                    |ui| {
                        let resp = ui
                            .number_input(&mut port, 1024u32..=65535)
                            .w(116.0)
                            .aria_label("混合端口")
                            .response();
                        changed = resp.changed();
                        commit = resp.submitted() || resp.lost_focus();
                    },
                );
                if reset {
                    app.settings_ui.pending_port = None;
                    if app.core.status.mixed_port != DEFAULT_PORT {
                        app.core.set_mixed_port(DEFAULT_PORT);
                    }
                } else if changed {
                    if commit {
                        app.settings_ui.pending_port = None;
                        if port != app.core.status.mixed_port {
                            app.core.set_mixed_port(port);
                        }
                    } else {
                        app.settings_ui.pending_port = Some((port, Instant::now() + INPUT_DEBOUNCE));
                    }
                } else if commit
                    && let Some((draft, _)) = app.settings_ui.pending_port.take()
                    && draft != app.core.status.mixed_port
                {
                    app.core.set_mixed_port(draft);
                }
                widgets::row_divider(ui);
                if switch_row(
                    ui,
                    &mut app.core.status.allow_lan,
                    false,
                    "允许局域网连接",
                    None,
                ) {
                    app.core.set_allow_lan(app.core.status.allow_lan);
                }
                widgets::row_divider(ui);
                // Applied/restored (and toasted) by the shell at the end of the frame.
                switch_row(
                    ui,
                    &mut app.core.status.system_proxy,
                    true,
                    "系统代理",
                    None,
                );
                widgets::row_divider(ui);
                if switch_row(
                    ui,
                    &mut app.core.status.tun,
                    false,
                    "TUN 模式",
                    Some("接管全部流量，需要管理员权限"),
                ) {
                    app.core.set_tun(app.core.status.tun);
                }
            });

            widgets::settings_group(ui, "内核", |ui| {
                let version = if app.core.status.version.is_empty() {
                    "未连接".to_string()
                } else {
                    app.core.status.version.clone()
                };
                widgets::setting_row(
                    ui,
                    "内核版本",
                    Some("Concord，由 Rust 编写的代理内核"),
                    false,
                    |ui| {
                        ui.badge(version);
                    },
                );
                widgets::row_divider(ui);
                widgets::setting_row(
                    ui,
                    "内核进程",
                    Some("重新启动 Concord 内核进程"),
                    false,
                    |ui| {
                        if ui
                            .button("重启内核")
                            .icon(IconName::Refresh)
                            .outline()
                            .small()
                            .clicked()
                        {
                            restart_core = true;
                        }
                    },
                );
                widgets::row_divider(ui);
                if switch_row(
                    ui,
                    &mut app.settings.unified_delay,
                    true,
                    "统一延迟",
                    Some("测速时请求两次，消除连接握手等带来的节点延迟差异"),
                ) {
                    app.core.set_unified_delay(app.settings.unified_delay);
                }
                widgets::row_divider(ui);
                if switch_row(
                    ui,
                    &mut app.settings.watchdog,
                    true,
                    "内存看门狗",
                    Some("内存吃紧时主动释放空闲连接与缓存"),
                ) {
                    if let Some((draft, _)) = app.settings_ui.pending_memory_limit.take() {
                        app.settings.memory_limit = draft;
                    }
                    app.core
                        .set_watchdog(app.settings.watchdog, app.settings.memory_limit);
                }
                widgets::row_divider(ui);
                let watchdog_on = app.settings.watchdog;
                let mut limit = app
                    .settings_ui
                    .pending_memory_limit
                    .map_or(app.settings.memory_limit, |(v, _)| v);
                let mut changed = false;
                let mut commit = false;
                let reset = widgets::setting_row(
                    ui,
                    "内存上限",
                    None,
                    limit != DEFAULT_MEMORY_LIMIT,
                    |ui| {
                        ui.row().gap(6.0).items_center().children(|ui| {
                            let resp = ui
                                .number_input(&mut limit, 16u32..=512)
                                .w(116.0)
                                .aria_label("内存上限")
                                .disabled(!watchdog_on)
                                .response();
                            changed = resp.changed();
                            commit = resp.submitted() || resp.lost_focus();
                            ui.text("MiB").text_sm().muted();
                        });
                    },
                );
                if reset {
                    app.settings_ui.pending_memory_limit = None;
                    if app.settings.memory_limit != DEFAULT_MEMORY_LIMIT {
                        app.settings.memory_limit = DEFAULT_MEMORY_LIMIT;
                        app.core
                            .set_watchdog(app.settings.watchdog, app.settings.memory_limit);
                    }
                } else if changed {
                    if commit {
                        app.settings_ui.pending_memory_limit = None;
                        if limit != app.settings.memory_limit {
                            app.settings.memory_limit = limit;
                            app.core
                                .set_watchdog(app.settings.watchdog, app.settings.memory_limit);
                        }
                    } else {
                        app.settings_ui.pending_memory_limit =
                            Some((limit, Instant::now() + INPUT_DEBOUNCE));
                    }
                } else if commit
                    && let Some((draft, _)) = app.settings_ui.pending_memory_limit.take()
                    && draft != app.settings.memory_limit
                {
                    app.settings.memory_limit = draft;
                    app.core
                        .set_watchdog(app.settings.watchdog, app.settings.memory_limit);
                }
                widgets::row_divider(ui);
                widgets::setting_row(ui, "运行日志", None, false, |ui| {
                    if ui
                        .button("打开日志")
                        .icon(IconName::Terminal)
                        .outline()
                        .small()
                        .clicked()
                    {
                        app.page = Page::Logs;
                    }
                });
            });

            widgets::settings_group(ui, "启动与窗口", |ui| {
                if switch_row(ui, &mut app.settings.autostart, false, "开机自启", None) {
                    let enabled = app.settings.autostart;
                    if let Err(message) = crate::winutil::set_autostart(enabled) {
                        app.notify_error(message);
                    }
                }
                widgets::row_divider(ui);
                switch_row(
                    ui,
                    &mut app.settings.start_minimized,
                    false,
                    "启动时最小化",
                    Some("启动后隐藏到系统托盘，不显示主窗口"),
                );
                widgets::row_divider(ui);
                switch_row(
                    ui,
                    &mut app.settings.close_to_tray,
                    true,
                    "关闭时最小化到托盘",
                    None,
                );
                widgets::row_divider(ui);
                let mut hotkey = app.settings.global_hotkey;
                let mut hotkey_changed = false;
                let warning = ui.theme().warning;
                let reset_hotkey = widgets::setting_row(
                    ui,
                    "全局快捷键",
                    Some("在任何应用中显示或隐藏主窗口"),
                    hotkey,
                    |ui| {
                        ui.row().gap(8.0).items_center().children(|ui| {
                            if app.hotkey_failed && hotkey {
                                ui.text("注册失败").text_sm().text_color(warning);
                            }
                            ui.kbd(
                                Shortcut::parse(HOTKEY_SHORTCUT)
                                    .unwrap_or(Shortcut::command('r')),
                            );
                            hotkey_changed =
                                ui.switch(&mut hotkey, "").aria_label("全局快捷键").changed();
                        });
                    },
                );
                if reset_hotkey || hotkey_changed {
                    let enabled = if reset_hotkey { false } else { hotkey };
                    if !app.set_global_hotkey(enabled) && enabled {
                        app.notify_warning("全局快捷键注册失败，系统托盘不可用");
                    }
                }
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
                            ui.text(format!("{} · Concord 内核", env!("CARGO_PKG_VERSION")))
                                .text_sm()
                                .muted();
                        });
                        ui.spacer();
                        if ui
                            .button("检查更新")
                            .outline()
                            .small()
                            .loading(app.update_checking)
                            .disabled(app.update_checking)
                            .clicked()
                        {
                            app.check_update(ui.waker());
                        }
                    });
                widgets::row_divider(ui);
                widgets::setting_row(ui, "界面框架", None, false, |ui| {
                    ui.text("cpui 0.4.3 · 纯 CPU 渲染").text_sm().muted();
                });
            });
        });
    });
    if restart_core {
        app.restart_core();
        app.notify_info("正在重启内核…");
    }
}

pub fn dialogs(app: &mut Rstar, ui: &mut Ui<'_>) {
    let Some(info) = app.update_info.take() else {
        return;
    };
    ui.open_dialog("update_available");
    let mut close = false;
    let mut open = false;
    let _ = ui
        .dialog("update_available")
        .title(format!("发现新版本 v{}", info.version))
        .children(|ui| {
            ui.column().w_fill().gap(12.0).children(|ui| {
                ui.text(format!(
                    "当前版本 v{}，最新版本 v{}",
                    crate::update::current_version(),
                    info.version
                ))
                .text_sm()
                .muted();
                if !info.notes.is_empty() {
                    let t = ui.theme();
                    ui.container(
                        Style::column()
                            .w_fill()
                            .p(10.0)
                            .rounded(t.radius_lg + 2.0)
                            .bg(widgets::soft_bg(&t)),
                    )
                    .children(|ui| {
                        ui.scroll().w_fill().h(160.0).children(|ui| {
                            ui.text(&info.notes).text_sm();
                        });
                    });
                }
                ui.row().w_fill().justify_end().gap(8.0).children(|ui| {
                    if ui.button("关闭").outline().clicked() {
                        close = true;
                    }
                    if ui.button("打开下载页").primary().clicked() {
                        open = true;
                    }
                });
            });
        });
    if open {
        if let Err(e) = crate::winutil::open_url(&info.url) {
            app.notify_error(e);
        }
        close = true;
    }
    if close || ui.dialog_dismissed("update_available") {
        ui.close_dialog("update_available");
    } else {
        app.update_info = Some(info);
    }
}

fn switch_row(
    ui: &mut Ui<'_>,
    value: &mut bool,
    default: bool,
    title: &str,
    tip: Option<&str>,
) -> bool {
    let current = *value;
    let mut next = current;
    let mut changed = false;
    let reset = widgets::setting_row(ui, title, tip, current != default, |ui| {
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
        Some("重启后生效；可选择已安装字体，或输入字体文件路径，留空使用系统默认"),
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
        app.notify_info("界面字体已恢复为系统默认，重启后生效");
        return;
    }
    let Some(choice) = created.or(picked) else {
        return;
    };
    let choice = choice.trim().to_string();
    if choice.is_empty() || choice == "系统默认" {
        if !app.settings.ui_font.is_empty() {
            app.settings.ui_font.clear();
            app.notify_info("界面字体已恢复为系统默认，重启后生效");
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
            app.notify_info(format!("界面字体已设为「{final_name}」，重启后生效"));
        }
    } else {
        app.notify_error(format!("未找到字体「{choice}」"));
    }
}
