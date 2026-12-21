use cpui::{FileDialog, FileDialogOutcome, IconName, Style, Ui};

use crate::app::{EditorKind, ProfileEditState, Rstar};
use crate::code_editor::{self, Syntax};
use crate::model::{fmt_ago, fmt_bytes, fmt_interval};
use crate::widgets;

enum ProfileAction {
    Activate(u64),
    Update(u64),
    Delete(u64),
    Copy(String),
    EditInfo(u64),
    EditOverride(u64),
    EditScript(u64),
}

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    if let Some(FileDialogOutcome::Chosen(paths)) = ui.file_dialog_outcome("import_local_profile")
        && let Some(path) = paths.first().cloned()
    {
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        match std::fs::read_to_string(&path) {
            Ok(content) => match app.core.import_local_profile(name, content) {
                Ok(()) => app.notify_success("已导入本地配置"),
                Err(e) => app.notify_error(format!("导入本地配置失败：{e}")),
            },
            Err(e) => app.notify_error(format!("读取配置文件失败：{e}")),
        }
    } else if let Some(FileDialogOutcome::Unavailable) = ui.file_dialog_outcome("import_local_profile") {
        app.notify_error("无法打开文件选择对话框");
    }
    let any_updating = app.core.profiles.iter().any(|p| p.updating);
    let any_updatable = app.core.profiles.iter().any(|p| !p.url.is_empty());
    let mut action: Option<ProfileAction> = None;

    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(14.0).children(|ui| {
            let mut update_all = false;
            let mut open_import = false;
            let mut open_local = false;
            let mut open_local_input = false;
            widgets::page_header(ui, "订阅", "管理订阅链接与本地配置", |ui| {
                if ui
                    .button("更新全部")
                    .icon(IconName::Refresh)
                    .outline()
                    .loading(any_updating)
                    .disabled(!any_updatable)
                    .clicked()
                {
                    update_all = true;
                }
                if ui
                    .button("直接输入")
                    .icon(IconName::Edit)
                    .outline()
                    .clicked()
                {
                    open_local_input = true;
                }
                if ui
                    .button("导入本地")
                    .icon(IconName::FolderOpen)
                    .outline()
                    .clicked()
                {
                    open_local = true;
                }
                if ui
                    .button("导入订阅")
                    .icon(IconName::Plus)
                    .primary()
                    .clicked()
                {
                    open_import = true;
                }
            });
            if update_all {
                app.core.update_all_profiles();
                app.notify_info("开始更新全部订阅");
            }
            if open_local_input {
                app.profile_ui.local_name.clear();
                app.profile_ui.local_error = None;
                app.profile_ui.local_content = Some(code_editor::CodeEditor::new(
                    crate::core::profiles::DEFAULT_PROFILE_YAML.to_string(),
                ));
                ui.open_dialog("local_profile_input");
            }
            if open_local {
                ui.show_file_dialog(
                    "import_local_profile",
                    FileDialog::open_file()
                        .filter("YAML 配置", &["yaml", "yml"])
                        .title("选择本地配置文件"),
                );
            }
            if open_import {
                app.profile_ui.import_name.clear();
                app.profile_ui.import_url.clear();
                app.profile_ui.import_tried = false;
                ui.open_dialog("import_profile");
            }

            if app.core.profiles.is_empty() {
                ui.empty("还没有订阅")
                    .icon(IconName::FileConfig)
                    .description("点击右上角「导入订阅」「直接输入」或「导入本地」开始使用。");
                return;
            }

            let t = ui.theme();
            for profile in &app.core.profiles {
                let active = profile.active;
                let updating = profile.updating;
                ui.key(profile.id, |ui| {
                    let card = widgets::card_flat(
                        ui,
                        active.then_some(t.accent.alpha(0.5)),
                        |ui| {
                            ui.row()
                                .w_fill()
                                .items_start()
                                .gap(12.0)
                                .children(|ui| {
                                    ui.icon(IconName::FileConfig)
                                        .size(18.0)
                                        .text_color(if active {
                                            t.accent
                                        } else {
                                            t.muted_foreground
                                        });
                                    ui.column().w_fill().gap(3.0).children(|ui| {
                                        ui.row().gap(8.0).items_center().children(|ui| {
                                            ui.text(&profile.name)
                                                .font_semibold()
                                                .text_size(15.0);
                                            if active {
                                                ui.badge("使用中").primary();
                                            }
                                            if profile.has_override {
                                                ui.badge("覆写");
                                            }
                                            if profile.has_script {
                                                ui.badge("脚本");
                                            }
                                        });
                                        let url_text = if profile.url.is_empty() {
                                            "本地配置 · 无订阅链接"
                                        } else {
                                            profile.url.as_str()
                                        };
                                        ui.text(url_text)
                                            .text_sm()
                                            .mono()
                                            .muted()
                                            .truncate();
                                    });
                                    if !active
                                        && !updating
                                        && ui.button("使用").small().outline().clicked()
                                    {
                                        action = Some(ProfileAction::Activate(profile.id));
                                    }
                                    if !profile.url.is_empty()
                                        && ui
                                            .button("更新")
                                            .small()
                                            .icon(IconName::Refresh)
                                            .loading(updating)
                                            .clicked()
                                    {
                                        action = Some(ProfileAction::Update(profile.id));
                                    }
                                });
                        ui.row()
                            .w_fill()
                            .gap(16.0)
                            .items_center()
                            .children(|ui| {
                                ui.text(format!("节点 {}", profile.nodes))
                                    .text_sm()
                                    .muted();
                                ui.text(format!("更新于 {}", fmt_ago(profile.updated_secs)))
                                    .text_sm()
                                    .muted();
                                ui.text(fmt_interval(profile.interval_hours))
                                    .text_sm()
                                    .muted();
                                ui.spacer();
                                if profile.unlimited() {
                                    ui.text(format!(
                                        "已用 {} · 不限流量",
                                        fmt_bytes(profile.used_bytes)
                                    ))
                                    .text_sm()
                                    .muted();
                                } else {
                                    let fraction = (profile.used_bytes as f64
                                        / profile.total_bytes as f64)
                                        .clamp(0.0, 1.0);
                                    ui.column().w(230.0).gap(5.0).children(|ui| {
                                        ui.row()
                                            .w_fill()
                                            .justify_between()
                                            .children(|ui| {
                                                ui.text(format!(
                                                    "已用 {}",
                                                    fmt_bytes(profile.used_bytes)
                                                ))
                                                .text_sm()
                                                .muted();
                                                ui.text(format!(
                                                    "共 {}",
                                                    fmt_bytes(profile.total_bytes)
                                                ))
                                                .text_sm()
                                                .muted();
                                            });
                                        ui.progress(fraction).aria_label("流量使用");
                                    });
                                }
                            });
                    },
                );
                    let menu_theme = crate::theme::menu_theme(&t);
                    ui.with_theme(menu_theme, |ui| {
                        ui.context_menu(&card).children(|ui| {
                            if ui
                                .menu_item("编辑信息")
                                .icon(IconName::Edit)
                                .clicked()
                            {
                                action = Some(ProfileAction::EditInfo(profile.id));
                            }
                            if ui
                                .menu_item("覆写配置")
                                .icon(IconName::Brackets)
                                .clicked()
                            {
                                action = Some(ProfileAction::EditOverride(profile.id));
                            }
                            if ui
                                .menu_item("扩展脚本")
                                .icon(IconName::Code)
                                .clicked()
                            {
                                action = Some(ProfileAction::EditScript(profile.id));
                            }
                            ui.menu_separator();
                            if !profile.url.is_empty() {
                                if ui
                                    .menu_item("复制链接")
                                    .icon(IconName::Copy)
                                    .clicked()
                                {
                                    action = Some(ProfileAction::Copy(profile.url.clone()));
                                }
                                ui.menu_separator();
                            }
                            if ui
                                .menu_item("删除")
                                .icon(IconName::Trash)
                                .danger()
                                .clicked()
                            {
                                action = Some(ProfileAction::Delete(profile.id));
                            }
                        });
                    });
                });
            }
        });
    });

    let Some(action) = action else {
        return;
    };
    match action {
        ProfileAction::Activate(id) => {
            app.core.activate_profile(id);
        }
        ProfileAction::Update(id) => {
            app.core.update_profile(id);
        }
        ProfileAction::Delete(id) => {
            app.profile_ui.deleting = Some(id);
            ui.open_dialog("delete_profile");
        }
        ProfileAction::Copy(url) => {
            ui.copy_text(url);
            app.notify_success("已复制订阅链接");
        }
        ProfileAction::EditInfo(id) => {
            if let Some(profile) = app.core.profiles.iter().find(|p| p.id == id) {
                app.profile_ui.edit = Some(ProfileEditState {
                    id,
                    name: profile.name.clone(),
                    url: profile.url.clone(),
                    interval_hours: profile.interval_hours,
                    tried: false,
                    error: None,
                });
                ui.open_dialog("edit_profile");
            }
        }
        ProfileAction::EditOverride(id) => {
            if app.open_editor(id, EditorKind::Override) {
                crate::pages::editor::open_window(ui);
            }
        }
        ProfileAction::EditScript(id) => {
            if app.open_editor(id, EditorKind::Script) {
                crate::pages::editor::open_window(ui);
            }
        }
    }
}

pub fn dialogs(app: &mut Rstar, ui: &mut Ui<'_>) {
    let mut submit = false;
    let mut cancel = false;
    {
        let state = &mut app.profile_ui;
        let _ = ui.dialog("import_profile").title("导入订阅").children(|ui| {
            ui.column().w_fill().gap(12.0).children(|ui| {
                ui.field("名称")
                    .description("用于区分不同订阅，留空则自动命名")
                    .children(|ui| {
                        ui.text_input(&mut state.import_name).placeholder("例如：个人订阅");
                    });
                let url_text = state.import_url.trim().to_string();
                let problem = if url_text.is_empty() {
                    Some("请输入订阅链接")
                } else if !(url_text.starts_with("http://")
                    || url_text.starts_with("https://"))
                {
                    Some("链接需以 http:// 或 https:// 开头")
                } else {
                    None
                };
                ui.field("订阅链接")
                    .required()
                    .when_some(problem.filter(|_| state.import_tried), |f, msg| {
                        f.error(msg)
                    })
                    .children(|ui| {
                        ui.text_input(&mut state.import_url)
                            .placeholder("https://example.com/subscribe?token=…")
                            .mono()
                            .response();
                    });
                ui.row().w_fill().justify_end().gap(8.0).children(|ui| {
                    if ui.button("取消").outline().clicked() {
                        cancel = true;
                    }
                    if ui.button("导入").primary().clicked() {
                        submit = true;
                    }
                });
            });
        });
    }
    if submit {
        let url = app.profile_ui.import_url.trim().to_string();
        let valid = url.starts_with("http://") || url.starts_with("https://");
        app.profile_ui.import_tried = true;
        if valid {
            let name = app.profile_ui.import_name.trim().to_string();
            app.profile_ui.import_name.clear();
            app.profile_ui.import_url.clear();
            app.profile_ui.import_tried = false;
            app.core.import_profile(name, url);
            ui.close_dialog("import_profile");
            app.notify_info("正在导入订阅…");
        }
    }
    if cancel {
        app.profile_ui.import_tried = false;
        ui.close_dialog("import_profile");
    }

    if app.profile_ui.local_content.is_some() {
        let mut submit = false;
        let mut cancel = false;
        {
            let state = &mut app.profile_ui;
            let editor = state.local_content.as_mut().unwrap();
            let _ = ui
                .dialog("local_profile_input")
                .title("新建本地订阅")
                .children(|ui| {
                    ui.column().w_fill().gap(12.0).children(|ui| {
                        ui.field("名称")
                            .description("用于区分不同配置，留空则自动命名")
                            .children(|ui| {
                                ui.text_input(&mut state.local_name)
                                    .placeholder("例如：本地配置");
                            });
                        let t = ui.theme();
                        ui.field("YAML 配置")
                            .required()
                            .children(|ui| {
                                ui.container(
                                    Style::column()
                                        .w_fill()
                                        .h(260.0)
                                        .bg(widgets::soft_bg(&t))
                                        .overflow_hidden()
                                        .rounded(t.radius_lg + 2.0),
                                )
                                .children(|ui| {
                                    code_editor::show(
                                        ui,
                                        editor,
                                        Syntax::Yaml,
                                        "在此粘贴或输入 Clash YAML 配置",
                                    );
                                });
                            });
                        if let Some(error) = &state.local_error {
                            let danger = ui.theme().danger;
                            ui.text(error).text_sm().text_color(danger);
                        }
                        ui.row().w_fill().justify_end().gap(8.0).children(|ui| {
                            if ui.button("取消").outline().clicked() {
                                cancel = true;
                            }
                            if ui.button("创建").primary().clicked() {
                                submit = true;
                            }
                        });
                    });
                });
        }
        if submit {
            let name = app.profile_ui.local_name.trim().to_string();
            let content = app
                .profile_ui
                .local_content
                .as_ref()
                .map(|editor| editor.text.clone())
                .unwrap_or_default();
            match app.core.import_local_profile(name, content) {
                Ok(()) => {
                    app.profile_ui.local_content = None;
                    app.profile_ui.local_name.clear();
                    app.profile_ui.local_error = None;
                    ui.close_dialog("local_profile_input");
                    app.notify_info("正在导入本地配置…");
                }
                Err(e) => {
                    app.profile_ui.local_error = Some(e);
                }
            }
        } else if cancel || ui.dialog_dismissed("local_profile_input") {
            app.profile_ui.local_content = None;
            app.profile_ui.local_name.clear();
            app.profile_ui.local_error = None;
            if cancel {
                ui.close_dialog("local_profile_input");
            }
        }
    }

    if let Some(mut state) = app.profile_ui.edit.take() {
        let mut submit = false;
        let mut cancel = false;
        let _ = ui.dialog("edit_profile").title("编辑订阅信息").children(|ui| {
            ui.column().w_fill().gap(12.0).children(|ui| {
                let name_problem = state
                    .name
                    .trim()
                    .is_empty()
                    .then_some("请输入订阅名称");
                ui.field("名称")
                    .required()
                    .when_some(name_problem.filter(|_| state.tried), |f, msg| {
                        f.error(msg)
                    })
                    .children(|ui| {
                        ui.text_input(&mut state.name)
                            .placeholder("例如：个人订阅")
                            .autofocus();
                    });
                let url_text = state.url.trim();
                let url_problem =
                    (!url_text.is_empty()
                        && !(url_text.starts_with("http://")
                            || url_text.starts_with("https://")))
                    .then_some("链接需以 http:// 或 https:// 开头");
                ui.field("订阅链接")
                    .description("留空表示本地配置，不自动更新")
                    .when_some(url_problem.filter(|_| state.tried), |f, msg| {
                        f.error(msg)
                    })
                    .children(|ui| {
                        ui.text_input(&mut state.url)
                            .placeholder("https://example.com/subscribe?token=…")
                            .mono();
                    });
                ui.field("更新间隔")
                    .description("单位小时，0 表示仅手动更新")
                    .children(|ui| {
                        ui.row().gap(8.0).items_center().children(|ui| {
                            ui.number_input(&mut state.interval_hours, 0u32..=8760)
                                .w(120.0)
                                .aria_label("更新间隔");
                            ui.text("小时").text_sm().muted();
                        });
                    });
                if let Some(error) = &state.error {
                    let danger = ui.theme().danger;
                    ui.text(error).text_sm().text_color(danger);
                }
                ui.row().w_fill().justify_end().gap(8.0).children(|ui| {
                    if ui.button("取消").outline().clicked() {
                        cancel = true;
                    }
                    if ui.button("保存").primary().clicked() {
                        submit = true;
                    }
                });
            });
        });
        if submit {
            state.tried = true;
            let name = state.name.trim().to_string();
            let url = state.url.trim().to_string();
            let valid = !name.is_empty()
                && (url.is_empty()
                    || url.starts_with("http://")
                    || url.starts_with("https://"));
            if valid {
                match app
                    .core
                    .edit_profile_info(state.id, &name, &url, state.interval_hours)
                {
                    Ok(()) => {
                        ui.close_dialog("edit_profile");
                        app.notify_success("订阅信息已更新");
                    }
                    Err(e) => {
                        state.error = Some(e);
                        app.profile_ui.edit = Some(state);
                    }
                }
            } else {
                state.error = None;
                app.profile_ui.edit = Some(state);
            }
        } else if cancel {
            ui.close_dialog("edit_profile");
        } else if !ui.dialog_dismissed("edit_profile") {
            app.profile_ui.edit = Some(state);
        }
    }

    if let Some(id) = app.profile_ui.deleting {
        let name = app
            .core
            .profiles
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let confirmed = ui
            .alert_dialog("delete_profile", format!("删除订阅「{name}」？"))
            .description("将移除该订阅及其生成的节点，此操作无法撤销。")
            .cancel("取消")
            .confirm("删除")
            .danger()
            .confirmed();
        if confirmed {
            app.core.delete_profile(id);
            app.profile_ui.deleting = None;
            app.notify_success(format!("已删除订阅「{name}」"));
        } else if ui.dialog_dismissed("delete_profile") {
            app.profile_ui.deleting = None;
        }
    }
}
