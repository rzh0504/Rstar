use cpui::{Edges, IconName, Options, Style, Ui, Window};

use crate::app::{EditorKind, Rstar};
use crate::{theme, widgets};

pub fn window() -> Window {
    Window::named("editor")
}

fn options() -> Options {
    Options::new("Rstar 编辑器")
        .size(960.0, 680.0)
        .min_size(620.0, 420.0)
        .decorations(false)
        .centered()
        .icon(crate::icon::app_icon())
}

pub fn open_window(ui: &mut Ui<'_>) {
    ui.open_window(window(), options());
}

pub fn show_window(app: &mut Rstar, ui: &mut Ui<'_>) {
    let Some(mut state) = app.editor.take() else {
        ui.close_window();
        return;
    };
    ui.set_toast_insets(Edges {
        top: 52.0,
        right: 12.0,
        bottom: 12.0,
        left: 12.0,
    });
    let t = ui.theme();
    let scheme = app.active_scheme(&t);
    let frame = theme::chrome_bg(scheme);
    let focused = ui.window_focused();
    let maximized = ui.window_maximized();
    let (kind_title, hint, placeholder, aria) = match state.kind {
        EditorKind::Override => (
            "覆写配置",
            "相同顶层键覆盖原配置，prepend-xxx / append-xxx 可前插或追加列表项",
            "# 在此编写覆写配置 YAML",
            "覆写配置编辑器",
        ),
        EditorKind::Script => (
            "扩展脚本",
            "定义 function main(config) { ... return config }，可修改生成的配置对象",
            "function main(config) { return config; }",
            "扩展脚本编辑器",
        ),
    };
    let window_title = format!("{kind_title} · {}", state.profile_name);
    let mut win_action = None;
    let mut save = false;
    let mut cancel = false;
    let mut close_editor = false;
    ui.column().fill().bg(frame).children(|ui| {
        ui.row()
            .w_fill()
            .h(40.0)
            .items_center()
            .drag_window()
            .children(|ui| {
                ui.row().pl(16.0).gap(8.0).items_center().children(|ui| {
                    ui.icon(IconName::Code)
                        .size(16.0)
                        .text_color(if focused {
                            t.foreground
                        } else {
                            t.muted_foreground
                        });
                    ui.text(&window_title)
                        .font_semibold()
                        .text_size(13.5)
                        .text_color(if focused {
                            t.foreground
                        } else {
                            t.muted_foreground
                        });
                });
                ui.spacer();
                if ui
                    .add(widgets::CaptionButton::new(
                        widgets::Caption::Minimize,
                        maximized,
                        focused,
                    ))
                    .clicked()
                {
                    win_action = Some(0u8);
                }
                if ui
                    .add(widgets::CaptionButton::new(
                        widgets::Caption::Maximize,
                        maximized,
                        focused,
                    ))
                    .maximize_button()
                    .clicked()
                {
                    win_action = Some(1);
                }
                if ui
                    .add(widgets::CaptionButton::new(
                        widgets::Caption::Close,
                        maximized,
                        focused,
                    ))
                    .clicked()
                {
                    win_action = Some(2);
                }
            });
        ui.row().fill().px(6.0).pb(6.0).children(|ui| {
            let content = Style::column()
                .fill()
                .bg(t.background)
                .overflow_hidden()
                .rounded(t.radius_lg);
            ui.container(content).children(|ui| {
                ui.column().fill().p(16.0).gap(10.0).children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(16.0)
                        .children(|ui| {
                            ui.text(hint).text_sm().muted().truncate();
                            ui.row().gap(8.0).items_center().children(|ui| {
                                if ui.button("取消").outline().clicked() {
                                    cancel = true;
                                }
                                let modified = state.content != state.original;
                                if ui
                                    .button("保存")
                                    .icon(IconName::Save)
                                    .primary()
                                    .disabled(!modified)
                                    .clicked()
                                {
                                    save = true;
                                }
                            });
                        });
                    if let Some(error) = &state.error {
                        let err_bg = t.danger.alpha(if t.is_dark() { 0.14 } else { 0.08 });
                        ui.container(
                            Style::row()
                                .w_fill()
                                .p(10.0)
                                .gap(8.0)
                                .items_start()
                                .rounded(t.radius_lg + 2.0)
                                .bg(err_bg),
                        )
                        .children(|ui| {
                            ui.icon(IconName::Alert).size(15.0).text_color(t.danger);
                            ui.text(error).text_sm().text_color(t.danger);
                        });
                    }
                    let mut selection = None;
                    ui.container(
                        Style::column()
                            .fill()
                            .p(12.0)
                            .bg(widgets::soft_bg(&t))
                            .rounded(t.radius_lg + 2.0),
                    )
                    .focus_within(|s| s.ring(2.0, t.ring))
                    .children(|ui| {
                        let resp = ui
                            .textarea(&mut state.content)
                            .placeholder(placeholder)
                            .mono()
                            .no_wrap()
                            .h_fill()
                            .w_fill()
                            .unframed()
                            .aria_label(aria)
                            .response();
                        selection = ui.text_selection(&resp);
                    });
                    let lines = state.content.split('\n').count();
                    let chars = state.content.chars().count();
                    let cursor = selection.map(|sel| {
                        let caret = sel.caret.min(state.content.len());
                        let before = &state.content[..caret];
                        let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
                        let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
                        (line, column)
                    });
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(12.0)
                        .children(|ui| {
                            ui.text(format!("{lines} 行 · {chars} 字符"))
                                .text_sm()
                                .muted();
                            if let Some((line, column)) = cursor {
                                ui.text(format!("行 {line}，列 {column}"))
                                    .text_sm()
                                    .muted()
                                    .tabular_nums(true);
                            }
                        });
                });
            });
        });
    });
    match win_action {
        Some(0) => ui.minimize_window(),
        Some(1) => ui.set_window_maximized(!maximized),
        Some(2) => ui.request_close(),
        _ => {}
    }
    if save {
        let cleared = state.content.trim().is_empty();
        let result = match state.kind {
            EditorKind::Override => app
                .core
                .save_profile_override(state.profile_id, state.content.clone()),
            EditorKind::Script => app
                .core
                .save_profile_script(state.profile_id, state.content.clone()),
        };
        match result {
            Ok(notified) => {
                if !notified {
                    let saved = match (state.kind, cleared) {
                        (EditorKind::Override, true) => "覆写配置已清除",
                        (EditorKind::Override, false) => "覆写配置已保存",
                        (EditorKind::Script, true) => "扩展脚本已清除",
                        (EditorKind::Script, false) => "扩展脚本已保存",
                    };
                    app.notify_success(saved);
                }
                close_editor = true;
            }
            Err(e) => {
                state.error = Some(e);
            }
        }
    } else if cancel {
        if state.content != state.original {
            state.confirm_discard = true;
        } else {
            close_editor = true;
        }
    }
    if close_editor {
        app.editor = None;
        ui.close_window();
    } else {
        app.editor = Some(state);
    }
    dialogs(app, ui);
}

pub fn dialogs(app: &mut Rstar, ui: &mut Ui<'_>) {
    let Some(state) = &app.editor else {
        return;
    };
    if !state.confirm_discard {
        return;
    }
    ui.open_dialog("editor_discard");
    let confirmed = ui
        .alert_dialog("editor_discard", "放弃未保存的修改？")
        .description("当前编辑内容尚未保存，关闭后将丢失。")
        .cancel("继续编辑")
        .confirm("放弃修改")
        .danger()
        .confirmed();
    if confirmed {
        app.editor = None;
        ui.close_window();
    } else if ui.dialog_dismissed("editor_discard")
        && let Some(state) = &mut app.editor
    {
        state.confirm_discard = false;
    }
}
