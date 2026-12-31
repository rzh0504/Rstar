use cpui::{Edges, IconName, Key, Options, Shortcut, Style, Ui, Window};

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
        .icon(crate::icon::APP_ICON.clone())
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
    let shortcuts = !state.confirm_discard && ui.input().preedit.is_empty();
    if shortcuts {
        state.editor.close_search_on_escape(ui);
        let replace = ui.shortcut_pressed(Shortcut::command('h'));
        if ui.shortcut_pressed(Shortcut::command('f')) || replace {
            state.editor.open_find(replace);
            ui.request_repaint();
        }
        if ui.shortcut_pressed(Shortcut::command('g')) {
            state.editor.open_goto();
            ui.request_repaint();
        }
        if ui.key_pressed(Key::F3) {
            if state.editor.find_query.is_empty() {
                state.editor.open_find(false);
            } else if ui.input().shift {
                state.editor.find_prev();
            } else {
                state.editor.find_next();
            }
            ui.request_repaint();
        }
    }
    let mut win_action = None;
    let mut save = shortcuts
        && ui.shortcut_pressed(Shortcut::command('s'))
        && state.modified()
        && state.saving.is_none();
    let mut do_format = shortcuts && ui.shortcut_pressed(format_shortcut);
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
                    ui.icon(IconName::Code).size(16.0).text_color(if focused {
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
                            ui.text(hint).text_sm().muted().truncate().tooltip(hint);
                            ui.row().gap(8.0).items_center().children(|ui| {
                                if ui
                                    .button("")
                                    .icon(IconName::Search)
                                    .icon_only()
                                    .ghost()
                                    .tooltip(format!("查找和替换 ({})", Shortcut::command('f')))
                                    .aria_label("查找和替换")
                                    .clicked()
                                {
                                    state.editor.open_find(false);
                                }
                                if ui.button("格式化").tooltip(format_tip.clone()).clicked() {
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
                                    .tooltip(format!("保存并关闭 ({})", Shortcut::command('s')))
                                    .primary()
                                    .disabled(!modified || state.saving.is_some())
                                    .clicked()
                                {
                                    save = true;
                                }
                            });
                        });
                    if state.editor.find_open {
                        notice = find_bar(ui, &mut state.editor);
                    }
                    if state.editor.goto_open {
                        ui.row().w_fill().gap(6.0).items_center().children(|ui| {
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
                                ui.button("跳转").small().outline().clicked() || input.submitted();
                            if submit {
                                let count = state.editor.line_count();
                                match state.editor.goto_input.trim().parse::<usize>() {
                                    Ok(line) if (1..=count).contains(&line) => {
                                        state.editor.goto_line(line);
                                        state.editor.close_goto();
                                    }
                                    _ => {
                                        state.editor.goto_focus = true;
                                        ui.toast(format!("请输入 1 到 {count} 之间的行号"))
                                            .warning();
                                    }
                                }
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
                            ui.text(error)
                                .text_sm()
                                .text_color(t.danger)
                                .line_clamp(3)
                                .tooltip(error);
                        });
                    }
                    ui.key("code-editor", |ui| {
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
        let content = state.editor.file_text();
        let result = match state.kind {
            EditorKind::Profile => app
                .core
                .save_profile_local(state.profile_id, &content)
                .map(|snapshot| state.saving = Some(snapshot)),
            EditorKind::Override => {
                app.core
                    .save_profile_override(state.profile_id, &content, &state.original)
            }
            EditorKind::Script => {
                app.core
                    .save_profile_script(state.profile_id, &content, &state.original)
            }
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
        ui.toast(message).success();
    }
    dialogs(app, ui);
}

fn find_bar(ui: &mut Ui<'_>, editor: &mut code_editor::CodeEditor) -> Option<String> {
    let layout = if ui.available_width() < 52.0 * ui.theme().font_size {
        Style::column()
    } else {
        Style::row()
    };
    let mut notice = None;
    ui.container(layout.w_fill().gap(8.0)).children(|ui| {
        ui.row().w_fill().gap(6.0).items_center().children(|ui| {
            let query = ui
                .text_input(&mut editor.find_query)
                .placeholder("查找")
                .mono()
                .small()
                .w_fill()
                .aria_label("查找")
                .response();
            if editor.find_focus {
                ui.focus(&query);
                editor.find_focus = false;
            }
            let matches = editor.match_count();
            ui.text(format!("{matches} 处")).text_sm().muted();
            let backwards = query.submitted() && ui.input().shift;
            if ui
                .button("下一个")
                .small()
                .outline()
                .disabled(matches == 0)
                .clicked()
                || (query.submitted() && !backwards)
            {
                editor.find_next();
                ui.request_repaint();
            }
            if ui
                .button("上一个")
                .small()
                .outline()
                .disabled(matches == 0)
                .clicked()
                || backwards
            {
                editor.find_prev();
                ui.request_repaint();
            }
        });
        ui.row().w_fill().gap(6.0).items_center().children(|ui| {
            let replace = ui
                .text_input(&mut editor.replace_text)
                .placeholder("替换为")
                .mono()
                .small()
                .w_fill()
                .aria_label("替换为")
                .response();
            if editor.replace_focus {
                ui.focus(&replace);
                editor.replace_focus = false;
            }
            let empty = editor.match_count() == 0;
            if ui
                .button("替换")
                .small()
                .outline()
                .disabled(empty)
                .clicked()
                || replace.submitted()
            {
                editor.replace_current();
                ui.request_repaint();
            }
            if ui
                .button("全部替换")
                .small()
                .outline()
                .disabled(empty)
                .clicked()
            {
                let n = editor.replace_all();
                if n > 0 {
                    notice = Some(format!("已替换 {n} 处"));
                }
                ui.request_repaint();
            }
            if ui
                .button("")
                .icon(IconName::Close)
                .icon_only()
                .ghost()
                .small()
                .tooltip("关闭查找")
                .aria_label("关闭查找")
                .clicked()
            {
                editor.close_find();
            }
        });
    });
    notice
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::EditorState;

    struct Probe(Rstar);

    impl cpui::App for Probe {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            show_window(&mut self.0, ui);
        }
    }

    #[test]
    fn search_and_goto_return_focus_to_the_document() {
        let mut app = Probe(Rstar::new_for_test());
        let text = "function main(config) {\n  // 节点选择\n  config.mode = 'rule';\n  return config;\n}\n";
        app.0.editor = Some(EditorState {
            profile_id: 1,
            profile_name: "默认配置".into(),
            kind: EditorKind::Script,
            original: text.into(),
            editor: code_editor::CodeEditor::new(text.into()),
            error: None,
            confirm_discard: false,
            saving: None,
        });
        let mut target = cpui::Offscreen::new(620.0, 420.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(app.0.light_theme());
        ctx.frame(&mut target, &mut app);
        ctx.input.push_shortcut(Shortcut::command('f'));
        ctx.frame(&mut target, &mut app);
        ctx.input.text.push_str("config");
        ctx.frame(&mut target, &mut app);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        let editor = &app.0.editor.as_ref().unwrap().editor;
        assert_eq!(editor.find_query, "config");
        assert_eq!(editor.text, text);
        assert_eq!(editor.line_col(), (1, 21));
        ctx.input.push_shortcut(Shortcut::command('h'));
        ctx.frame(&mut target, &mut app);
        ctx.input.text.push_str("value");
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.0.editor.as_ref().unwrap().editor.replace_text, "value");
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut target, &mut app);
        assert!(!app.0.editor.as_ref().unwrap().editor.find_open);
        ctx.input.text.push_str("input");
        ctx.frame(&mut target, &mut app);
        assert!(
            app.0
                .editor
                .as_ref()
                .unwrap()
                .editor
                .text
                .starts_with("function main(input) {")
        );
        ctx.input.push_shortcut(Shortcut::command('g'));
        ctx.frame(&mut target, &mut app);
        ctx.input.text.push('3');
        ctx.frame(&mut target, &mut app);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        ctx.input.text.push_str("// ");
        ctx.frame(&mut target, &mut app);

        assert!(
            app.0
                .editor
                .as_ref()
                .unwrap()
                .editor
                .text
                .contains("\n//   config.mode")
        );
    }
}
