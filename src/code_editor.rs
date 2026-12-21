//! Lightweight syntax-highlighted code editor drawn on a cpui canvas.

use std::ops::Range;

use cpui::{
    Color, CursorIcon, Font, Key, Rect, Sizing, TextDirection, Theme, Ui,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Yaml,
    JavaScript,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TokenStyle {
    Default,
    Comment,
    Keyword,
    Key,
    String,
    Number,
    Literal,
    Punct,
}

impl TokenStyle {
    fn color(self, t: &Theme) -> Color {
        match self {
            TokenStyle::Default => t.foreground,
            TokenStyle::Comment => t.muted_foreground,
            TokenStyle::Keyword | TokenStyle::Key => t.accent,
            TokenStyle::String => t.success,
            TokenStyle::Number | TokenStyle::Literal => t.warning,
            TokenStyle::Punct => t.muted_foreground,
        }
    }
}

#[derive(Clone)]
struct Span {
    start: usize,
    end: usize,
    style: TokenStyle,
}

#[derive(Clone)]
struct Snapshot {
    text: String,
    caret: usize,
    anchor: Option<usize>,
}

pub struct CodeEditor {
    pub text: String,
    lines: Vec<usize>,
    pub caret: usize,
    pub anchor: Option<usize>,
    pub scroll_x: f32,
    pub scroll_y: f32,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    highlights: Vec<Vec<Span>>,
    highlighted_for: Option<Syntax>,
    dirty: bool,
    selecting: bool,
    focused_once: bool,
}

impl CodeEditor {
    pub fn new(text: String) -> CodeEditor {
        let mut editor = CodeEditor {
            text,
            lines: Vec::new(),
            caret: 0,
            anchor: None,
            scroll_x: 0.0,
            scroll_y: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            highlights: Vec::new(),
            highlighted_for: None,
            dirty: true,
            selecting: false,
            focused_once: false,
        };
        editor.reindex();
        editor
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line_col(&self) -> (usize, usize) {
        let line = self.line_of(self.caret);
        let start = self.lines[line];
        let col = self.text[start..self.caret].chars().count() + 1;
        (line + 1, col)
    }

    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    fn reindex(&mut self) {
        self.lines.clear();
        self.lines.push(0);
        for (i, b) in self.text.bytes().enumerate() {
            if b == b'\n' {
                self.lines.push(i + 1);
            }
        }
        self.dirty = true;
    }

    fn line_of(&self, pos: usize) -> usize {
        self.lines.partition_point(|&start| start <= pos).saturating_sub(1)
    }

    fn line_range(&self, line: usize) -> (usize, usize) {
        let start = self.lines[line];
        let end = if line + 1 < self.lines.len() {
            self.lines[line + 1].saturating_sub(1)
        } else {
            self.text.len()
        };
        (start, end)
    }

    fn line_str(&self, line: usize) -> &str {
        let (start, end) = self.line_range(line);
        &self.text[start..end]
    }

    fn selection_range(&self) -> Option<Range<usize>> {
        let anchor = self.anchor?;
        if anchor == self.caret {
            return None;
        }
        Some(if anchor < self.caret {
            anchor..self.caret
        } else {
            self.caret..anchor
        })
    }

    fn record(&mut self) {
        self.undo.push(Snapshot {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        });
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn replace_selection(&mut self, text: &str) -> bool {
        let changed = !self.selected_text().is_empty() || !text.is_empty();
        if !changed {
            return false;
        }
        self.record();
        let range = self
            .selection_range()
            .unwrap_or(self.caret..self.caret);
        self.text.replace_range(range.clone(), text);
        self.caret = range.start + text.len();
        self.anchor = None;
        self.reindex();
        true
    }

    fn insert(&mut self, text: &str) -> bool {
        self.replace_selection(text)
    }

    fn selected_text(&self) -> String {
        self.selection_range()
            .map(|range| self.text[range].to_string())
            .unwrap_or_default()
    }

    fn delete_selection(&mut self) -> bool {
        let Some(range) = self.selection_range() else {
            return false;
        };
        self.record();
        self.text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = None;
        self.reindex();
        true
    }

    fn backspace(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.caret == 0 {
            return false;
        }
        let prev = self.text[..self.caret]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.record();
        self.text.replace_range(prev..self.caret, "");
        self.caret = prev;
        self.reindex();
        true
    }

    fn delete(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.caret >= self.text.len() {
            return false;
        }
        let len = self.text[self.caret..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(0);
        self.record();
        self.text.replace_range(self.caret..self.caret + len, "");
        self.reindex();
        true
    }

    fn enter(&mut self) -> bool {
        let line = self.line_of(self.caret);
        let start = self.lines[line];
        let indent: String = self.text[start..self.caret]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let mut insert = String::from("\n");
        insert.push_str(&indent);
        self.replace_selection(&insert)
    }

    fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        let current = Snapshot {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        };
        self.redo.push(current);
        self.text = snapshot.text;
        self.caret = snapshot.caret.min(self.text.len());
        self.anchor = snapshot.anchor;
        self.reindex();
        true
    }

    fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        let current = Snapshot {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        };
        self.undo.push(current);
        self.text = snapshot.text;
        self.caret = snapshot.caret.min(self.text.len());
        self.anchor = snapshot.anchor;
        self.reindex();
        true
    }

    fn move_to(&mut self, pos: usize, shift: bool) {
        let pos = self.clamp_boundary(pos);
        if shift {
            if self.anchor.is_none() {
                self.anchor = Some(self.caret);
            }
            self.caret = pos;
            if self.anchor == Some(pos) {
                self.anchor = None;
            }
        } else {
            self.anchor = None;
            self.caret = pos;
        }
    }

    fn clamp_boundary(&self, pos: usize) -> usize {
        let mut pos = pos.min(self.text.len());
        while pos > 0 && !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        pos
    }

    fn move_horizontal(&mut self, right: bool, shift: bool) {
        if !shift && let Some(range) = self.selection_range() {
            let pos = if right { range.end } else { range.start };
            self.move_to(pos, false);
            return;
        }
        let pos = if right {
            if self.caret >= self.text.len() {
                return;
            }
            self.caret
                + self.text[self.caret..]
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or(0)
        } else {
            if self.caret == 0 {
                return;
            }
            self.text[..self.caret]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0)
        };
        self.move_to(pos, shift);
    }

    fn move_word(&mut self, right: bool, shift: bool) {
        let mut pos = self.caret;
        if right {
            let mut chars = self.text[pos..].char_indices().peekable();
            while let Some((i, c)) = chars.next() {
                if c.is_alphanumeric() || c == '_' {
                    pos = self.caret + i + c.len_utf8();
                    while let Some(&(j, c)) = chars.peek() {
                        if c.is_alphanumeric() || c == '_' {
                            chars.next();
                            pos = self.caret + j + c.len_utf8();
                        } else {
                            break;
                        }
                    }
                    break;
                }
            }
        } else {
            let mut seen = false;
            let mut new_pos = 0;
            for (i, c) in self.text[..pos].char_indices().rev() {
                if c.is_alphanumeric() || c == '_' {
                    new_pos = i;
                    seen = true;
                } else if seen {
                    break;
                }
            }
            if seen {
                pos = new_pos;
            }
        }
        self.move_to(pos, shift);
    }

    fn move_vertical(&mut self, down: bool, shift: bool) {
        let line = self.line_of(self.caret);
        let target = if down {
            if line + 1 >= self.lines.len() {
                return;
            }
            line + 1
        } else {
            if line == 0 {
                return;
            }
            line - 1
        };
        let col = self.text[self.lines[line]..self.caret].chars().count();
        let (start, end) = self.line_range(target);
        let line_text = &self.text[start..end];
        let pos = line_text
            .char_indices()
            .nth(col)
            .map(|(i, _)| start + i)
            .unwrap_or(end);
        self.move_to(pos, shift);
    }

    fn move_home(&mut self, shift: bool) {
        let line = self.line_of(self.caret);
        self.move_to(self.lines[line], shift);
    }

    fn move_end(&mut self, shift: bool) {
        let line = self.line_of(self.caret);
        let (_, end) = self.line_range(line);
        self.move_to(end, shift);
    }

    fn move_lines(&mut self, delta: isize, shift: bool) {
        let line = self.line_of(self.caret) as isize;
        let target = (line + delta).clamp(0, self.lines.len() as isize - 1) as usize;
        let (_, end) = self.line_range(target);
        self.move_to(end, shift);
    }

    fn ensure_highlights(&mut self, syntax: Syntax) {
        if !self.dirty && self.highlighted_for == Some(syntax) {
            return;
        }
        self.highlights = highlight(&self.text, syntax);
        self.highlighted_for = Some(syntax);
        self.dirty = false;
    }
}

fn push_span(spans: &mut Vec<Span>, start: usize, end: usize, style: TokenStyle) {
    if start >= end {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.end == start
        && last.style == style
    {
        last.end = end;
        return;
    }
    spans.push(Span { start, end, style });
}

fn highlight(text: &str, syntax: Syntax) -> Vec<Vec<Span>> {
    let mut out = Vec::new();
    let mut js_state = JsState::default();
    for line in text.split('\n') {
        let spans = match syntax {
            Syntax::Yaml => highlight_yaml(line),
            Syntax::JavaScript => highlight_js(line, &mut js_state),
        };
        out.push(spans);
    }
    out
}

fn highlight_yaml(line: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let len = line.len();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i >= len {
        return spans;
    }
    push_span(&mut spans, 0, i, TokenStyle::Default);
    if bytes[i] == b'#' {
        push_span(&mut spans, i, len, TokenStyle::Comment);
        return spans;
    }
    if bytes[i] == b'-' && (i + 1 == len || bytes[i + 1] == b' ') {
        push_span(&mut spans, i, i + 1, TokenStyle::Punct);
        i += 1;
        let ws = i;
        while i < len && bytes[i] == b' ' {
            i += 1;
        }
        push_span(&mut spans, ws, i, TokenStyle::Default);
    }
    let mut colon = None;
    let mut quote: Option<u8> = None;
    let mut j = i;
    while j < len {
        let b = bytes[j];
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' && j + 1 < len {
                j += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            j += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b':' if j + 1 == len || bytes[j + 1] == b' ' || bytes[j + 1] == b'\t' => {
                colon = Some(j);
                break;
            }
            b'#' if bytes[j - 1] == b' ' || bytes[j - 1] == b'\t' => break,
            _ => {}
        }
        j += 1;
    }
    if let Some(c) = colon
        && c > i
    {
        let key_end = i + line[i..c].trim_end().len();
        push_span(&mut spans, i, key_end, TokenStyle::Key);
        push_span(&mut spans, key_end, c, TokenStyle::Default);
        push_span(&mut spans, c, c + 1, TokenStyle::Punct);
        i = c + 1;
    }
    let mut default_start = i;
    while i < len {
        let ch = line[i..].chars().next().unwrap_or('\0');
        let start = i;
        if ch == '#' && (start == 0 || bytes[start - 1] == b' ' || bytes[start - 1] == b'\t') {
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, len, TokenStyle::Comment);
            return spans;
        }
        if ch == '"' || ch == '\'' {
            let q = ch;
            i += q.len_utf8();
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                i += c.len_utf8();
                if q == '\'' && c == '\'' && line[i..].starts_with('\'') {
                    i += 1;
                    continue;
                }
                if q == '"' && c == '\\' && i < len {
                    if let Some(next) = line[i..].chars().next() {
                        i += next.len_utf8();
                    }
                    continue;
                }
                if c == q {
                    break;
                }
            }
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::String);
            default_start = i;
            continue;
        }
        if ch == '&' || ch == '*' {
            i += ch.len_utf8();
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                if c.is_alphanumeric() || c == '_' || c == '-' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::Literal);
            default_start = i;
            continue;
        }
        let is_number = ch.is_ascii_digit()
            || (ch == '-'
                && line[i + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit()));
        if is_number {
            i += ch.len_utf8();
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-') {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::Number);
            default_start = i;
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            i += ch.len_utf8();
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                if c.is_alphanumeric() || c == '_' || c == '-' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[start..i];
            if matches!(
                word,
                "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
            ) {
                push_span(&mut spans, default_start, start, TokenStyle::Default);
                push_span(&mut spans, start, i, TokenStyle::Literal);
                default_start = i;
            }
            continue;
        }
        if matches!(ch, '[' | ']' | '{' | '}' | ',' | ':' | '|' | '>' | '?') {
            i += ch.len_utf8();
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::Punct);
            default_start = i;
            continue;
        }
        i += ch.len_utf8();
    }
    push_span(&mut spans, default_start, len, TokenStyle::Default);
    spans
}

#[derive(Default)]
struct JsState {
    block_comment: bool,
    template: bool,
}

fn js_keyword(word: &str) -> TokenStyle {
    match word {
        "true" | "false" | "null" | "undefined" | "NaN" | "Infinity" => TokenStyle::Literal,
        "let" | "const" | "var" | "function" | "return" | "if" | "else" | "for" | "while"
        | "do" | "switch" | "case" | "break" | "continue" | "new" | "this" | "typeof"
        | "instanceof" | "in" | "of" | "try" | "catch" | "finally" | "throw" | "class"
        | "extends" | "super" | "import" | "export" | "default" | "async" | "await"
        | "yield" | "delete" | "void" => TokenStyle::Keyword,
        _ => TokenStyle::Default,
    }
}

fn highlight_js(line: &str, state: &mut JsState) -> Vec<Span> {
    let mut spans = Vec::new();
    let len = line.len();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut default_start = 0usize;
    while i < len {
        let ch = line[i..].chars().next().unwrap_or('\0');
        let start = i;
        if state.block_comment {
            if let Some(end) = line[i..].find("*/") {
                i += end + 2;
                push_span(&mut spans, default_start, start, TokenStyle::Default);
                push_span(&mut spans, start, i, TokenStyle::Comment);
                default_start = i;
                state.block_comment = false;
                continue;
            }
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, len, TokenStyle::Comment);
            return spans;
        }
        if state.template {
            let mut escaped = false;
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                i += c.len_utf8();
                if escaped {
                    escaped = false;
                    continue;
                }
                if c == '\\' {
                    escaped = true;
                } else if c == '`' {
                    state.template = false;
                    break;
                }
            }
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::String);
            default_start = i;
            continue;
        }
        if ch == '/' && i + 1 < len && bytes[i + 1] == b'/' {
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, len, TokenStyle::Comment);
            return spans;
        }
        if ch == '/' && i + 1 < len && bytes[i + 1] == b'*' {
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            if let Some(end) = line[i + 2..].find("*/") {
                i = i + 2 + end + 2;
                push_span(&mut spans, start, i, TokenStyle::Comment);
                default_start = i;
            } else {
                push_span(&mut spans, start, len, TokenStyle::Comment);
                state.block_comment = true;
                return spans;
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            let q = ch;
            i += q.len_utf8();
            let mut escaped = false;
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                i += c.len_utf8();
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    break;
                }
            }
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::String);
            default_start = i;
            continue;
        }
        if ch == '`' {
            i += 1;
            let mut escaped = false;
            let mut closed = false;
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                i += c.len_utf8();
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '`' {
                    closed = true;
                    break;
                }
            }
            if !closed {
                state.template = true;
            }
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::String);
            default_start = i;
            continue;
        }
        if ch.is_ascii_digit() {
            i += 1;
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | 'x' | 'X') {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::Number);
            default_start = i;
            continue;
        }
        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            i += ch.len_utf8();
            while i < len {
                let c = line[i..].chars().next().unwrap_or('\0');
                if c.is_alphanumeric() || c == '_' || c == '$' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let style = js_keyword(&line[start..i]);
            if style != TokenStyle::Default {
                push_span(&mut spans, default_start, start, TokenStyle::Default);
                push_span(&mut spans, start, i, style);
                default_start = i;
            }
            continue;
        }
        if !ch.is_whitespace() {
            i += ch.len_utf8();
            push_span(&mut spans, default_start, start, TokenStyle::Default);
            push_span(&mut spans, start, i, TokenStyle::Punct);
            default_start = i;
        } else {
            i += ch.len_utf8();
        }
    }
    push_span(&mut spans, default_start, len, TokenStyle::Default);
    spans
}

const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 10.0;

struct Metrics {
    font: Font,
    font_size: f32,
    line_h: f32,
    gutter_w: f32,
}

fn metrics(ui: &Ui<'_>, editor: &CodeEditor) -> Metrics {
    let theme = ui.theme();
    let font_size = theme.font_size;
    let font = Font::mono(font_size);
    let line_h = (font_size * 1.55).ceil();
    let digits = editor.line_count().max(1).to_string().len();
    let digit_w = ui.font_system().measure(font, "0");
    let gutter_w = (digits as f32 * digit_w + 26.0).max(48.0);
    Metrics {
        font,
        font_size,
        line_h,
        gutter_w,
    }
}

fn pointer_byte(
    ui: &Ui<'_>,
    editor: &CodeEditor,
    look: &Metrics,
    rect: Rect,
    px: f32,
    py: f32,
) -> usize {
    let rel_y = py - rect.y - PAD_Y + editor.scroll_y;
    let line = (rel_y / look.line_h).floor().max(0.0) as usize;
    let line = line.min(editor.line_count().saturating_sub(1));
    let rel_x = px - rect.x - look.gutter_w - PAD_X + editor.scroll_x;
    let (start, end) = editor.line_range(line);
    let line_text = &editor.text[start..end];
    let index = if rel_x <= 0.0 {
        0
    } else {
        ui.font_system()
            .index_at(look.font, line_text, TextDirection::Ltr, rel_x)
            .min(line_text.len())
    };
    start + editor.clamp_boundary(index)
}

pub fn show(ui: &mut Ui<'_>, editor: &mut CodeEditor, syntax: Syntax, placeholder: &str) {
    editor.ensure_highlights(syntax);
    let look = metrics(ui, editor);
    let response = ui
        .canvas(Sizing::FILL, Sizing::FILL)
        .keys(&[Key::Tab, Key::PageUp, Key::PageDown])
        .ime()
        .track_pointer()
        .aria_label("代码编辑器")
        .paint(|p| {
            let (w, h) = p.size();
            if w <= 1.0 || h <= 1.0 {
                return;
            }
            let t = *p.theme();
            let font = look.font;
            let line_h = look.line_h;
            let gutter_w = look.gutter_w;
            let first = ((editor.scroll_y - PAD_Y).max(0.0) / line_h).floor() as usize;
            let last = (((editor.scroll_y + h - PAD_Y) / line_h).ceil() as usize)
                .min(editor.line_count().saturating_sub(1));
            let caret_line = editor.line_of(editor.caret);
            let selection = editor.selection_range();
            let text_x = gutter_w + PAD_X - editor.scroll_x;
            let surface = crate::widgets::soft_bg(&t);
            let line_bg = {
                let ink = if t.is_dark() {
                    Color::hex(0xffffff)
                } else {
                    Color::hex(0x000000)
                };
                ink.alpha(if t.is_dark() { 0.045 } else { 0.035 })
            };
            for line_idx in first..=last {
                let y = PAD_Y + line_idx as f32 * line_h - editor.scroll_y;
                if line_idx == caret_line {
                    p.rect(Rect::new(0.0, y, w, line_h), line_bg);
                }
                let line = editor.line_str(line_idx);
                let (line_start, _) = editor.line_range(line_idx);
                let line_end = line_start + line.len();
                // Selection background.
                if let Some(sel) = &selection
                    && sel.start < line_end
                    && sel.end > line_start
                {
                    let lo = sel.start.max(line_start) - line_start;
                    let hi = sel.end.min(line_end) - line_start;
                    let x1 = text_x + p.measure(font, &line[..lo]);
                    let x2 = text_x + p.measure(font, &line[..hi]);
                    let x1 = x1.max(gutter_w);
                    if x2 > x1 {
                        p.rect(
                            Rect::new(x1, y + 1.0, (x2 - x1).max(1.0), line_h - 2.0),
                            t.selection,
                        );
                    }
                }
                // Tokens.
                if !line.is_empty() {
                    if let Some(spans) = editor.highlights.get(line_idx) {
                        let mut x = 0.0;
                        let mut last_end = 0usize;
                        for span in spans {
                            if span.start > last_end {
                                let gap = &line[last_end..span.start.min(line.len())];
                                let gw = p.measure(font, gap);
                                p.text(
                                    font,
                                    (
                                        text_x + x,
                                        y + (line_h - look.font_size * 1.3) * 0.5,
                                    ),
                                    gap,
                                    t.foreground,
                                );
                                x += gw;
                            }
                            let start = span.start.min(line.len());
                            let end = span.end.min(line.len());
                            if start < end {
                                let text = &line[start..end];
                                let tw = p.measure(font, text);
                                p.text(
                                    font,
                                    (
                                        text_x + x,
                                        y + (line_h - look.font_size * 1.3) * 0.5,
                                    ),
                                    text,
                                    span.style.color(&t),
                                );
                                x += tw;
                                last_end = end;
                            }
                        }
                        if last_end < line.len() {
                            let tail = &line[last_end..];
                            p.text(
                                font,
                                (
                                    text_x + x,
                                    y + (line_h - look.font_size * 1.3) * 0.5,
                                ),
                                tail,
                                t.foreground,
                            );
                        }
                    } else {
                        p.text(
                            font,
                            (
                                text_x,
                                y + (line_h - look.font_size * 1.3) * 0.5,
                            ),
                            line,
                            t.foreground,
                        );
                    }
                } else if editor.text.is_empty() && line_idx == 0 && !placeholder.is_empty() {
                    p.text(
                        font,
                        (
                            text_x,
                            y + (line_h - look.font_size * 1.3) * 0.5,
                        ),
                        placeholder,
                        t.muted_foreground,
                    );
                }
                // Caret and IME composition.
                if line_idx == caret_line {
                    let caret_rel = editor.caret - line_start;
                    let cx = text_x + p.measure(font, &line[..caret_rel.min(line.len())]);
                    if let Some(ime) = p.ime() {
                        let preedit = ime.preedit();
                        if !preedit.is_empty() {
                            let width = p.measure(font, preedit);
                            p.text(
                                font,
                                (
                                    cx,
                                    y + (line_h - look.font_size * 1.3) * 0.5,
                                ),
                                preedit,
                                t.foreground,
                            );
                            p.rect(
                                Rect::new(cx, y + line_h - 4.0, width, 1.5),
                                t.accent,
                            );
                            let before = match ime.preedit_cursor() {
                                Some(cursor) => &preedit[..cursor.start],
                                None => preedit,
                            };
                            let ox = p.measure(font, before);
                            p.ime_caret(Rect::new(cx + ox, y + 2.0, 1.5, line_h - 4.0));
                        } else {
                            p.ime_caret(Rect::new(cx, y + 2.0, 1.5, line_h - 4.0));
                        }
                    }
                    if cx >= gutter_w {
                        p.rect(
                            Rect::new(cx, y + 2.0, 1.5, line_h - 4.0),
                            t.accent,
                        );
                    }
                }
                // Gutter is painted last so horizontally scrolled code never overlaps line numbers.
                p.rect(Rect::new(0.0, y, gutter_w, line_h), surface);
                let number = format!("{}", line_idx + 1);
                let number_w = p.measure(font, &number);
                let number_color = if line_idx == caret_line {
                    t.foreground
                } else {
                    t.muted_foreground
                };
                p.text(
                    font,
                    (
                        gutter_w - 12.0 - number_w,
                        y + (line_h - look.font_size * 1.3) * 0.5,
                    ),
                    &number,
                    number_color,
                );
            }
        });
    let rect = response.rect();
    if rect.w <= 1.0 || rect.h <= 1.0 {
        return;
    }
    if !response.focused() && !editor.focused_once {
        ui.focus(&response);
        editor.focused_once = true;
        ui.request_repaint();
    }
    let pointer = ui.pointer();
    let inside = pointer.is_some_and(|(x, y)| {
        x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h
    });
    if inside {
        ui.set_cursor(CursorIcon::Text);
    }
    let mut changed = false;
    let input = ui.input();
    let scroll_y = input.scroll;
    let scroll_x = input.scroll_x;
    if inside && (scroll_y != 0.0 || scroll_x != 0.0) {
        editor.scroll_y = (editor.scroll_y + scroll_y).max(0.0);
        editor.scroll_x = (editor.scroll_x + scroll_x).max(0.0);
        changed = true;
    }
    if inside && input.pressed
        && let Some((px, py)) = pointer
    {
        let pos = pointer_byte(ui, editor, &look, rect, px, py);
        if input.shift {
            if editor.anchor.is_none() {
                editor.anchor = Some(editor.caret);
            }
        } else {
            editor.anchor = None;
        }
        editor.caret = pos;
        editor.selecting = true;
        changed = true;
    } else if editor.selecting && input.down {
        if inside
            && let Some((px, py)) = pointer
        {
            if editor.anchor.is_none() {
                editor.anchor = Some(editor.caret);
            }
            editor.caret = pointer_byte(ui, editor, &look, rect, px, py);
            changed = true;
        }
    } else if !input.down {
        editor.selecting = false;
    }
    if response.focused() && ui.input().preedit.is_empty() {
        let shift = ui.input().shift;
        let pressed = |key: Key| ui.key_pressed_on(&response, key);
        let mut copy: Option<String> = None;
        if pressed(Key::SelectAll) {
            editor.anchor = Some(0);
            editor.caret = editor.text.len();
            changed = true;
        }
        if pressed(Key::Copy) {
            let text = editor.selected_text();
            if !text.is_empty() {
                copy = Some(text);
            }
        }
        if pressed(Key::Cut) {
            let text = editor.selected_text();
            if !text.is_empty() {
                copy = Some(text);
                changed |= editor.delete_selection();
            }
        }
        if pressed(Key::Undo) {
            changed |= editor.undo();
        }
        if pressed(Key::Redo) {
            changed |= editor.redo();
        }
        if pressed(Key::Backspace) {
            changed |= editor.backspace();
        }
        if pressed(Key::Delete) {
            changed |= editor.delete();
        }
        if pressed(Key::Enter) {
            changed |= editor.enter();
        }
        if pressed(Key::Tab) {
            changed |= editor.insert("  ");
        }
        if pressed(Key::Left) {
            editor.move_horizontal(false, shift);
            changed = true;
        }
        if pressed(Key::Right) {
            editor.move_horizontal(true, shift);
            changed = true;
        }
        if pressed(Key::WordLeft) {
            editor.move_word(false, shift);
            changed = true;
        }
        if pressed(Key::WordRight) {
            editor.move_word(true, shift);
            changed = true;
        }
        if pressed(Key::Up) {
            editor.move_vertical(false, shift);
            changed = true;
        }
        if pressed(Key::Down) {
            editor.move_vertical(true, shift);
            changed = true;
        }
        if pressed(Key::Home) {
            editor.move_home(shift);
            changed = true;
        }
        if pressed(Key::End) {
            editor.move_end(shift);
            changed = true;
        }
        let page = ((rect.h / look.line_h).floor() as isize).max(1);
        if pressed(Key::PageUp) {
            editor.move_lines(-page, shift);
            changed = true;
        }
        if pressed(Key::PageDown) {
            editor.move_lines(page, shift);
            changed = true;
        }
        if let Some(text) = copy {
            ui.copy_text(text);
        }
    }
    if let Some(ime) = ui.ime_on(&response) {
        let text = ime.text().replace("\r\n", "\n").replace('\r', "\n");
        if !text.is_empty() {
            let text = text.replace('\t', "  ");
            changed |= editor.insert(&text);
        }
    }
    if changed {
        let (line, _) = editor.line_col();
        let caret_line = line.saturating_sub(1);
        let line_top = caret_line as f32 * look.line_h;
        let view_h = (rect.h - PAD_Y * 2.0).max(look.line_h);
        if line_top < editor.scroll_y {
            editor.scroll_y = line_top;
        } else if line_top + look.line_h > editor.scroll_y + view_h {
            editor.scroll_y = line_top + look.line_h - view_h;
        }
        editor.scroll_y = editor.scroll_y.max(0.0);
        let line_start = editor.lines[caret_line.min(editor.lines.len() - 1)];
        let caret_x = ui
            .font_system()
            .measure(look.font, &editor.text[line_start..editor.caret.min(editor.text.len())]);
        let view_w = (rect.w - look.gutter_w - PAD_X * 2.0).max(40.0);
        if caret_x < editor.scroll_x {
            editor.scroll_x = caret_x;
        } else if caret_x + 12.0 > editor.scroll_x + view_w {
            editor.scroll_x = caret_x + 12.0 - view_w;
        }
        editor.scroll_x = editor.scroll_x.max(0.0);
        let max_scroll_y =
            (editor.line_count() as f32 * look.line_h + PAD_Y * 2.0 - rect.h).max(0.0);
        editor.scroll_y = editor.scroll_y.min(max_scroll_y);
        ui.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style_at(spans: &[Span], text: &str, needle: &str) -> TokenStyle {
        let pos = text.find(needle).unwrap();
        spans
            .iter()
            .find(|span| span.start <= pos && pos < span.end)
            .map(|span| span.style)
            .unwrap_or(TokenStyle::Default)
    }

    #[test]
    fn highlights_yaml_keys_strings_and_comments() {
        let line = "prepend-rules: # comment";
        let spans = highlight_yaml(line);
        assert_eq!(style_at(&spans, line, "prepend-rules"), TokenStyle::Key);
        assert_eq!(style_at(&spans, line, "# comment"), TokenStyle::Comment);
        let line = "  - DOMAIN-SUFFIX,example.com,DIRECT";
        let spans = highlight_yaml(line);
        assert_eq!(style_at(&spans, line, "DOMAIN-SUFFIX"), TokenStyle::Default);
        let line = "port: 7890\n";
        let line = line.trim_end();
        let spans = highlight_yaml(line);
        assert_eq!(style_at(&spans, line, "7890"), TokenStyle::Number);
    }

    #[test]
    fn highlights_js_keywords_strings_and_comments() {
        let line = "function main(config) { return \"x\"; } // hi";
        let spans = highlight_js(line, &mut JsState::default());
        assert_eq!(style_at(&spans, line, "function"), TokenStyle::Keyword);
        assert_eq!(style_at(&spans, line, "\"x\""), TokenStyle::String);
        assert_eq!(style_at(&spans, line, "// hi"), TokenStyle::Comment);
        let mut state = JsState::default();
        let _ = highlight_js("/* start", &mut state);
        let spans = highlight_js("middle", &mut state);
        assert_eq!(style_at(&spans, "middle", "middle"), TokenStyle::Comment);
        let spans = highlight_js("end */ const a = 1;", &mut state);
        assert_eq!(style_at(&spans, "end */ const a = 1;", "const"), TokenStyle::Keyword);
    }
}
