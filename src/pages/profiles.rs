use std::time::Instant;

use cpui::{IconName, Ui};

use crate::app::Rstar;
use crate::mock::{LogLevel, fmt_traffic};
use crate::widgets;

enum ProfileAction {
    Activate(u64),
    Update(u64),
    Delete(u64),
    Edit,
    Copy(String),
}

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let now = Instant::now();
    let any_updating = app.demo.any_updating(now);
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
                app.demo.update_all_profiles(now);
                ui.toast("开始更新全部订阅（演示）");
            }
            if open_import {
                app.profile_ui.import_name.clear();
                app.profile_ui.import_url.clear();
                app.profile_ui.import_tried = false;
                ui.open_dialog("import_profile");
            }

            if app.demo.profiles.is_empty() {
                ui.empty("还没有订阅")
                    .icon(IconName::FileConfig)
                    .description("点击右上角「导入订阅」，粘贴订阅链接开始使用。");
                return;
            }

            let t = ui.theme();
            for profile in &app.demo.profiles {
                let active = profile.active;
                let updating = profile.updating(now);
                widgets::card_flat(
                    ui,
                    Some(if active { t.accent.alpha(0.55) } else { t.border }),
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
                                    ui.text(&profile.url)
                                        .text_sm()
                                        .mono()
                                        .muted()
                                        .truncate();
                                });
                                if !active
                                    && ui.button("使用").small().outline().clicked()
                                {
                                    action = Some(ProfileAction::Activate(profile.id));
                                }
                                if ui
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
                                    if ui.menu_item("编辑").icon(IconName::Edit).clicked() {
                                        action = Some(ProfileAction::Edit);
                                    }
                                    if ui
                                        .menu_item("复制链接")
                                        .icon(IconName::Copy)
                                        .clicked()
                                    {
                                        action =
                                            Some(ProfileAction::Copy(profile.url.clone()));
                                    }
                                    ui.menu_separator();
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
                                ui.text(format!("更新于 {}", profile.updated))
                                    .text_sm()
                                    .muted();
                                ui.text(profile.interval).text_sm().muted();
                                ui.spacer();
                                if profile.unlimited() {
                                    ui.text(format!(
                                        "已用 {:.1} GB · 不限流量",
                                        profile.used_gb
                                    ))
                                    .text_sm()
                                    .muted();
                                } else {
                                    let fraction = profile.used_gb / profile.total_gb;
                                    ui.column().w(230.0).gap(5.0).children(|ui| {
                                        ui.row()
                                            .w_fill()
                                            .justify_between()
                                            .children(|ui| {
                                                ui.text(format!(
                                                    "已用 {}",
                                                    fmt_traffic(profile.used_gb * 1024.0)
                                                ))
                                                .text_sm()
                                                .muted();
                                                ui.text(format!(
                                                    "共 {:.0} GB",
                                                    profile.total_gb
                                                ))
                                                .text_sm()
                                                .muted();
                                            });
                                        ui.progress(fraction).aria_label("流量使用");
                                    });
                                }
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
            app.demo.activate_profile(id);
            let name = app
                .demo
                .profiles
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            app.demo
                .push_log(LogLevel::Info, format!("profile activated: {name}"));
            ui.toast(format!("已切换到订阅「{name}」（演示）"));
        }
        ProfileAction::Update(id) => {
            app.demo.update_profile(id, Instant::now());
        }
        ProfileAction::Delete(id) => {
            app.profile_ui.deleting = Some(id);
            ui.open_dialog("delete_profile");
        }
        ProfileAction::Edit => {
            ui.toast("订阅编辑将在接入内核后提供（演示）");
        }
        ProfileAction::Copy(url) => {
            ui.copy_text(url);
            ui.toast("已复制订阅链接");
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
            let name = if app.profile_ui.import_name.trim().is_empty() {
                "新订阅".to_string()
            } else {
                app.profile_ui.import_name.trim().to_string()
            };
            app.profile_ui.import_name.clear();
            app.profile_ui.import_url.clear();
            app.profile_ui.import_tried = false;
            app.demo.add_profile(name.clone(), url);
            ui.close_dialog("import_profile");
            ui.toast(format!("已导入订阅「{name}」（演示）")).success();
        }
    }
    if cancel {
        app.profile_ui.import_tried = false;
        ui.close_dialog("import_profile");
    }

    if let Some(id) = app.profile_ui.deleting {
        let name = app
            .demo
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
            app.demo.delete_profile(id);
            app.profile_ui.deleting = None;
            ui.toast(format!("已删除订阅「{name}」"));
        } else if ui.dialog_dismissed("delete_profile") {
            app.profile_ui.deleting = None;
        }
    }
}
