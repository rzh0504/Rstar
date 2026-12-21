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

                widgets::setting_row(ui, "颜色模式", None, |ui| {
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
                });

                scheme_section(ui, app, false, accent_line);
                scheme_section(ui, app, true, accent_line);

                if toggle_row(ui, &mut app.settings.compact, "紧凑密度", None) {
                    let (light, dark) = app.themes();
                    ui.set_themes(light, dark);
                }
            });

            ui.card_flat().children(|ui| {
                card_title(ui, accent_line, "字体", IconName::Font);

                font_row(app, ui);

                widgets::setting_row(
                    ui,
                    "界面字号",
                    Some("界面正文大小，12–18 px，立即生效"),
                    |ui| {
                        let mut size = app.settings.ui_font_size;
                        if ui
                            .number_input(&mut size, 12.0f32..=18.0)
                            .w(96.0)
                            .aria_label("界面字号")
                            .changed()
                        {
                            app.settings.ui_font_size = size.round().clamp(12.0, 18.0);
                            let (light, dark) = app.themes();
                            ui.set_themes(light, dark);
                        }
                    },
                );
            });

            ui.card_flat().children(|ui| {
                card_title(ui, accent_line, "代理", IconName::Globe);

                widgets::setting_row(
                    ui,
                    "混合端口",
                    Some("HTTP 与 SOCKS5 共用的本地端口，默认 7890"),
                    |ui| {
                        ui.number_input(&mut app.demo.core.mixed_port, 1024u32..=65535)
                            .w(120.0)
                            .aria_label("混合端口");
                    },
                );

                toggle_row(ui, &mut app.demo.core.allow_lan, "允许局域网连接", None);

                if toggle_row(ui, &mut app.demo.core.system_proxy, "系统代理", None) {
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
                    Some("接管全部流量，需要管理员权限"),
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
                    Some("Concord，由 Rust 编写的代理内核（演示数据）"),
                    |ui| {
                        ui.badge("0.1.0 · Mock");
                    },
                );

                toggle_row(
                    ui,
                    &mut app.settings.watchdog,
                    "内存看门狗",
                    Some("内存吃紧时主动释放空闲连接与缓存"),
                );
                let enabled = app.settings.watchdog;
                widgets::setting_row(
                    ui,
                    "内存上限",
                    Some("内核进程的内存预算，单位 MiB"),
                    |ui| {
                        ui.number_input(&mut app.settings.memory_limit, 16u32..=512)
                            .w(120.0)
                            .aria_label("内存上限")
                            .disabled(!enabled);
                    },
                );

                widgets::setting_row(ui, "运行日志", None, |ui| {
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

            ui.card_flat().children(|ui| {
                card_title(ui, accent_line, "启动与窗口", IconName::Monitor);

                toggle_row(ui, &mut app.settings.autostart, "开机自启", None);
                toggle_row(ui, &mut app.settings.start_minimized, "启动时最小化", None);
                toggle_row(
                    ui,
                    &mut app.settings.close_to_tray,
                    "关闭时最小化到托盘",
                    Some("关闭主窗口后代理继续在后台运行"),
                );

                widgets::setting_row(
                    ui,
                    "显示主窗口",
                    Some("全局快捷键：在任何应用中唤出或隐藏主窗口"),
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
        ui.text(title).text_sm().muted().font_medium();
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

fn toggle_row(ui: &mut Ui<'_>, value: &mut bool, title: &str, tip: Option<&str>) -> bool {
    let mut next = *value;
    let mut changed = false;
    let label = title.to_string();
    widgets::setting_row(ui, title, tip, |ui| {
        changed = ui.switch(&mut next, "").aria_label(label).changed();
    });
    if changed {
        *value = next;
    }
    changed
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
    widgets::setting_row(
        ui,
        "界面字体",
        Some("重启后生效；可选择已安装字体，或输入字体文件路径；留空使用系统默认"),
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
