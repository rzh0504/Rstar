use cpui::{Edges, IconName, Options, Shortcut, Style, Ui, Window};

use crate::app::{EditorKind, Rstar};
use crate::code_editor::{self, Syntax};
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
    let (kind_title, hint, placeholder, syntax) = match state.kind {
        EditorKind::Profile => (
            "订阅配置",
            "直接编辑本地配置 YAML，保存后校验并应用到内核",
            "# 在此编写配置 YAML",
            Syntax::Yaml,
        ),
        EditorKind::Override => (
            "覆写配置",
            "相同顶层键覆盖原配置，prepend-xxx / append-xxx 可前插或追加列表项",
            "# 在此编写覆写配置 YAML",
            Syntax::Yaml,
        ),
        EditorKind::Script => (
            "扩展脚本",
            "定义 function main(config) { ... return config }，可修改生成的配置对象",
            "function main(config) { return config; }",
            Syntax::JavaScript,
        ),
    };
    let window_title = format!("{kind_title} · {}", state.profile_name);
    let format_shortcut = Shortcut::command('f').shift();
    let format_tip = format!("格式化 ({format_shortcut})");
    if ui.shortcut_pressed(Shortcut::command('f'))
        || ui.shortcut_pressed(Shortcut::command('h'))
    {
        state.editor.open_find();
        ui.request_repaint();
    }
    if ui.shortcut_pressed(Shortcut::command('g')) {
        state.editor.open_goto();
        ui.request_repaint();
    }
    let mut win_action = None;
    let mut save =
        ui.shortcut_pressed(Shortcut::command('s')) && state.modified() && state.saving.is_none();
    let mut do_format = ui.shortcut_pressed(format_shortcut);
    let mut cancel = false;
    let mut close_editor = false;
    let mut notice: Option<String> = None;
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
                                if ui
                                    .button("格式化")
                                    .tooltip(format_tip.clone())
                                    .clicked()
                                {
                                    do_format = true;
                                }
                                if ui.button("取消").clicked() {
                                    cancel = true;
                                }
                                let modified = state.modified();
                                if ui
                                    .button(if state.saving.is_some() {
                                        "校验中…"
                                    } else {
                                        "保存"
                                    })
                                    .icon(IconName::Save)
                                    .primary()
                                    .disabled(!modified || state.saving.is_some())
                                    .clicked()
                                {
                                    save = true;
                                }
                            });
                        });
                    if state.editor.find_open {
                        ui.row()
                            .w_fill()
                            .gap(6.0)
                            .items_center()
                            .children(|ui| {
                                let query = ui
                                    .text_input(&mut state.editor.find_query)
                                    .placeholder("查找")
                                    .mono()
                                    .small()
                                    .w(190.0)
                                    .aria_label("查找")
                                    .response();
                                if state.editor.find_focus {
                                    ui.focus(&query);
                                    state.editor.find_focus = false;
                                }
                                let replace = ui
                                    .text_input(&mut state.editor.replace_text)
                                    .placeholder("替换为")
                                    .mono()
                                    .small()
                                    .w(190.0)
                                    .aria_label("替换为")
                                    .response();
                                let count = state.editor.match_count();
                                ui.text(format!("{count} 处")).text_sm().muted();
                                if query.submitted() || ui.button("下一个").small().outline().clicked() {
                                    state.editor.find_next();
                                    ui.request_repaint();
                                }
                                if ui.button("上一个").small().outline().clicked() {
                                    state.editor.find_prev();
                                    ui.request_repaint();
                                }
                                if ui.button("替换").small().outline().clicked() {
                                    state.editor.replace_current();
                                    ui.request_repaint();
                                }
                                if ui.button("全部替换").small().outline().clicked() {
                                    let n = state.editor.replace_all();
                                    if n > 0 {
                                        notice = Some(format!("已替换 {n} 处"));
                                    }
                                    ui.request_repaint();
                                }
                                if replace.submitted() {
                                    state.editor.replace_current();
                                    ui.request_repaint();
                                }
                                ui.spacer();
                                if ui
                                    .button("")
                                    .icon(IconName::Close)
                                    .icon_only()
                                    .ghost()
                                    .small()
                                    .tooltip("关闭查找")
                                    .clicked()
                                {
                                    state.editor.close_find();
                                }
                            });
                    }
                    if state.editor.goto_open {
                        ui.row()
                            .w_fill()
                            .gap(6.0)
                            .items_center()
                            .children(|ui| {
                                ui.text("跳转到行").text_sm().muted();
                                let input = ui
                                    .text_input(&mut state.editor.goto_input)
                                    .placeholder("行号")
                                    .small()
                                    .w(100.0)
                                    .aria_label("行号")
                                    .response();
                                if state.editor.goto_focus {
                                    ui.focus(&input);
                                    state.editor.goto_focus = false;
                                }
                                let submit =
                                    input.submitted() || ui.button("跳转").small().outline().clicked();
                                if submit
                                    && let Ok(line) =
                                        state.editor.goto_input.trim().parse::<usize>()
                                {
                                    state.editor.goto_line(line);
                                    state.editor.close_goto();
                                    state.editor.goto_input.clear();
                                    ui.request_repaint();
                                }
                                if ui
                                    .button("")
                                    .icon(IconName::Close)
                                    .icon_only()
                                    .ghost()
                                    .small()
                                    .tooltip("关闭跳转")
                                    .clicked()
                                {
                                    state.editor.close_goto();
                                }
                            });
                    }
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
                    ui.container(
                        Style::column()
                            .fill()
                            .bg(widgets::soft_bg(&t))
                            .overflow_hidden()
                            .rounded(t.radius_lg + 2.0),
                    )
                    .children(|ui| {
                        code_editor::show(ui, &mut state.editor, syntax, placeholder);
                    });
                    let lines = state.editor.line_count();
                    let chars = state.editor.char_count();
                    let (line, column) = state.editor.line_col();
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(12.0)
                        .children(|ui| {
                            ui.text(format!("{lines} 行 · {chars} 字符"))
                                .text_sm()
                                .muted();
                            ui.text(format!("行 {line}，列 {column}"))
                                .text_sm()
                                .muted()
                                .tabular_nums(true);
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
    if do_format {
        let formatted = match state.kind {
            EditorKind::Profile | EditorKind::Override => {
                let text = crate::code_format::format_yaml(&state.editor.text);
                let checked = if state.kind == EditorKind::Profile {
                    crate::core::profiles::validate_profile_yaml(&text)
                } else {
                    crate::core::profiles::validate_override_yaml(&text)
                };
                checked.and_then(|()| {
                    if state.editor.text.trim().is_empty() {
                        return Ok(text);
                    }
                    let before: serde_json::Value = serde_saphyr::from_str(&state.editor.text)
                        .map_err(|e| format!("原文解析失败：{e}"))?;
                    let after: serde_json::Value = serde_saphyr::from_str(&text)
                        .map_err(|e| format!("格式化结果解析失败：{e}"))?;
                    if before != after {
                        return Err("格式化结果与原配置不一致，已取消".into());
                    }
                    Ok(text)
                })
            }
            EditorKind::Script => {
                let text = crate::code_format::format_js(&state.editor.text);
                crate::core::profiles::validate_script_syntax(&text).map(|()| text)
            }
        };
        match formatted {
            Ok(text) => {
                if state.editor.replace_all_text(text) {
                    state.error = None;
                    ui.request_repaint();
                }
            }
            Err(e) => state.error = Some(format!("格式化失败：{e}")),
        }
    }
    if save {
        state.error = None;
        let result = match state.kind {
            EditorKind::Profile => app
                .core
                .save_profile_local(state.profile_id, &state.editor.text)
                .map(|snapshot| state.saving = Some(snapshot)),
            EditorKind::Override => app
                .core
                .save_profile_override(state.profile_id, state.editor.text.clone()),
            EditorKind::Script => app
                .core
                .save_profile_script(state.profile_id, state.editor.text.clone()),
        };
        match result {
            Ok(()) => {
                if state.kind != EditorKind::Profile {
                    close_editor = true;
                }
            }
            Err(e) => {
                state.error = Some(e);
            }
        }
    } else if cancel {
        if state.modified() {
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
    if let Some(message) = notice {
        app.notify_success(message);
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
