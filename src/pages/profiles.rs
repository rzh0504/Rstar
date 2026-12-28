use cpui::{CursorIcon, FileDialog, FileDialogOutcome, IconName, Rect, Style, Ui};

use crate::app::{EditorKind, ProfileEditState, Rstar};
use crate::model::{fmt_ago, fmt_quota};
use crate::widgets;

#[derive(Clone, Copy)]
struct DragProfile(u64);

enum ProfileAction {
    Activate(u64),
    Update(u64),
    Delete(u64),
    Copy(String),
    EditInfo(u64),
    EditConfig(u64),
    EditOverride(u64),
    EditScript(u64),
    Reorder {
        id: u64,
        target: u64,
        after: bool,
    },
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
            Ok(content) => {
                if let Err(e) = app.core.import_local_profile(name, content) {
                    app.notify_error(format!("导入本地配置失败：{e}"));
                }
            }
            Err(e) => app.notify_error(format!("读取配置文件失败：{e}")),
        }
    } else if let Some(FileDialogOutcome::Unavailable) = ui.file_dialog_outcome("import_local_profile") {
        app.notify_error("无法打开文件选择对话框");
    }
    let any_updating = app.core.profiles.iter().any(|p| p.updating);
    let any_updatable = app.core.profiles.iter().any(|p| !p.url.is_empty());
    let mut action: Option<ProfileAction> = None;
    let mut drop_indicator: Option<(cpui::Rect, bool)> = None;

    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(14.0).children(|ui| {
            let mut update_all = false;
            let mut open_import = false;
            let mut open_local = false;
            widgets::page_header(ui, "订阅", "管理订阅链接与本地配置", |ui| {
                if ui
                    .button("更新全部")
                    .icon(IconName::Refresh)
                    .loading(any_updating)
                    .disabled(!any_updatable)
                    .clicked()
                {
                    update_all = true;
                }
                if ui
                    .button("导入本地")
                    .icon(IconName::FolderOpen)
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
                    .description("点击右上角「导入订阅」或「导入本地」开始使用。");
                return;
            }

            let t = ui.theme();
            ui.grid(270.0).w_fill().gap(12.0).children(|ui| {
                for profile in &app.core.profiles {
                    let active = profile.active;
                    let updating = profile.updating;
                    ui.key(profile.id, |ui| {
                        let tint = if t.is_dark() { 0.32 } else { 0.15 };
                        let base = widgets::soft_bg(&t);
                        let fill = if active { base.mix(t.accent, tint) } else { base };
                        let style = Style::column()
                            .w_fill()
                            .p(t.spacing * 2.0)
                            .gap(t.spacing * 1.5)
                            .bg(fill)
                            .rounded(t.radius_lg + 2.0);
                        let hover_fill = if active { fill } else { t.muted };
                        let card = ui
                            .container(style)
                            .hover(|s| s.bg(hover_fill))
                            .children_with_response(|ui| {
                                ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                                    ui.text(&profile.name)
                                        .font_semibold()
                                        .text_size(17.0)
                                        .truncate();
                                    ui.spacer();
                                    if !profile.url.is_empty()
                                        && ui
                                            .button("")
                                            .icon(IconName::Refresh)
                                            .icon_only()
                                            .small()
                                            .ghost()
                                            .tooltip("更新订阅")
                                            .aria_label("更新订阅")
                                            .loading(updating)
                                            .clicked()
                                    {
                                        action = Some(ProfileAction::Update(profile.id));
                                    }
                                });
                                ui.row().w_fill().items_center().gap(6.0).children(|ui| {
                                    if active {
                                        widgets::tag(ui, "使用中", widgets::TagTone::SolidAccent);
                                    }
                                    if profile.has_override {
                                        widgets::tag(ui, "覆写", widgets::TagTone::Neutral);
                                    }
                                    ui.spacer();
                                    ui.text(format!("更新于 {}", fmt_ago(profile.updated_secs)))
                                        .text_sm()
                                        .muted();
                                });
                                ui.column().w_fill().gap(5.0).children(|ui| {
                                    ui.row().w_fill().justify_between().children(|ui| {
                                        if profile.has_usage {
                                            ui.text(format!(
                                                "已用 {}",
                                                fmt_quota(profile.used_bytes)
                                            ))
                                            .text_sm()
                                            .muted();
                                        } else {
                                            ui.spacer();
                                        }
                                        if !profile.has_usage || profile.unlimited() {
                                            ui.text("不限流量").text_sm().muted();
                                        } else {
                                            ui.text(format!(
                                                "共 {}",
                                                fmt_quota(profile.total_bytes)
                                            ))
                                            .text_sm()
                                            .muted();
                                        }
                                    });
                                    if profile.has_usage && !profile.unlimited() {
                                        let fraction = (profile.used_bytes as f64
                                            / profile.total_bytes as f64)
                                            .clamp(0.0, 1.0);
                                        ui.progress(fraction).aria_label("流量使用");
                                    } else {
                                        ui.container(cpui::Style::row().w_fill().h(6.0));
                                    }
                                });
                            },
                        ).1;
                        if !active && card.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        if !active && card.clicked() {
                            action = Some(ProfileAction::Activate(profile.id));
                        }
                        ui.drag_source(&card, || DragProfile(profile.id));
                        let mut target = ui.drop_target::<DragProfile>(&card);
                        let after = target.pointer_relative().is_some_and(|(rx, _)| rx >= 0.5);
                        if target.hovered()
                            && target.payload().is_some_and(|drag| drag.0 != profile.id)
                        {
                            drop_indicator = Some((card.rect(), after));
                        }
                        if let Some(drag) = target.drop()
                            && drag.0 != profile.id
                        {
                            action = Some(ProfileAction::Reorder {
                                id: drag.0,
                                target: profile.id,
                                after,
                            });
                        }
                        let menu_theme = crate::theme::menu_theme(&t);
                        ui.with_theme(menu_theme, |ui| {
                            ui.context_menu(&card).children(|ui| {
                                if !active
                                    && ui.menu_item("使用").icon(IconName::Check).clicked()
                                {
                                    action = Some(ProfileAction::Activate(profile.id));
                                }
                                if !active {
                                    ui.menu_separator();
                                }
                                if ui
                                    .menu_item("编辑信息")
                                    .icon(IconName::Edit)
                                    .clicked()
                                {
                                    action = Some(ProfileAction::EditInfo(profile.id));
                                }
                                if profile.url.trim().is_empty()
                                    && ui
                                        .menu_item("编辑配置")
                                        .icon(IconName::FileCode)
                                        .clicked()
                                {
                                    action = Some(ProfileAction::EditConfig(profile.id));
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
            if let Some((rect, after)) = drop_indicator {
                let x = if after {
                    rect.x + rect.w + 4.5
                } else {
                    rect.x - 7.5
                };
                let accent = t.accent;
                ui.overlay(cpui::Place::At(x, rect.y)).children(|ui| {
                    ui.canvas(3.0, rect.h).pointer_events_none().paint(|p| {
                        p.rounded(Rect::new(0.0, 0.0, 3.0, rect.h), 1.5, accent);
                    });
                });
            }
            if let Some(DragProfile(id)) = ui.drag_payload::<DragProfile>()
                && let Some(name) = app
                    .core
                    .profiles
                    .iter()
                    .find(|p| p.id == *id)
                    .map(|p| p.name.clone())
            {
                ui.drag_preview(|ui| {
                    ui.text(name).font_semibold();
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
                    local: profile.url.trim().is_empty(),
                    name: profile.name.clone(),
                    url: profile.url.clone(),
                    interval_hours: profile.interval_hours,
                    tried: false,
                    error: None,
                });
                ui.open_dialog("edit_profile");
            }
        }
        ProfileAction::EditConfig(id) => {
            if app.open_editor(id, EditorKind::Profile) {
                crate::pages::editor::open_window(ui);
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
        ProfileAction::Reorder { id, target, after } => {
            app.core.move_profile(id, target, after);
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
        }
    }
    if cancel {
        app.profile_ui.import_tried = false;
        ui.close_dialog("import_profile");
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
                if !state.local {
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
                }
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
            let url = if state.local {
                String::new()
            } else {
                state.url.trim().to_string()
            };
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
        } else if ui.dialog_dismissed("delete_profile") {
            app.profile_ui.deleting = None;
        }
    }
}
