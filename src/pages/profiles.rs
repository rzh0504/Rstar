use cpui::{IconName, Ui};

use crate::app::Rstar;
use crate::model::{fmt_ago, fmt_bytes, fmt_interval};
use crate::widgets;

enum ProfileAction {
    Activate(u64),
    Update(u64),
    Delete(u64),
    Copy(String),
}

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let any_updating = app.core.profiles.iter().any(|p| p.updating);
    let any_updatable = app.core.profiles.iter().any(|p| !p.url.is_empty());
    let mut action: Option<ProfileAction> = None;

    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(14.0).children(|ui| {
            let mut update_all = false;
            let mut open_import = false;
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
            if open_import {
                app.profile_ui.import_name.clear();
                app.profile_ui.import_url.clear();
                app.profile_ui.import_tried = false;
                ui.open_dialog("import_profile");
            }

            if app.core.profiles.is_empty() {
                ui.empty("还没有订阅")
                    .icon(IconName::FileConfig)
                    .description("点击右上角「导入订阅」，粘贴订阅链接开始使用。");
                return;
            }

            let t = ui.theme();
            for profile in &app.core.profiles {
                let active = profile.active;
                let updating = profile.updating;
                ui.key(profile.id, |ui| {
                    widgets::card_flat(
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
                                let more = ui
                                    .button("")
                                    .icon(IconName::More)
                                    .icon_only()
                                    .ghost()
                                    .small()
                                    .tooltip("更多操作")
                                    .response();
                                ui.dropdown_menu(&more).children(|ui| {
                                    if !profile.url.is_empty() {
                                        if ui
                                            .menu_item("复制链接")
                                            .icon(IconName::Copy)
                                            .clicked()
                                        {
                                            action =
                                                Some(ProfileAction::Copy(profile.url.clone()));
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
