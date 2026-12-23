//! Lightweight syntax-highlighted code editor drawn on a cpui canvas.

use std::collections::BTreeSet;
use std::ops::Range;
use std::time::{Duration, Instant};

use cpui::{
    Color, CursorIcon, Font, Key, MotionEffect, Place, Rect, Sizing, TextDirection, Theme, Ui,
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

#[derive(Clone)]
struct Completion {
    start: usize,
    end: usize,
    candidates: Vec<String>,
    selected: usize,
}

const WHEEL_GLIDE_TIME: f32 = 0.125;
const WHEEL_GLIDE_MAX: f32 = 0.5;

#[derive(Clone, Copy)]
struct WheelGlide {
    distance: (f32, f32),
    applied: f32,
    started: Instant,
    duration: f32,
    sampled: Instant,
}

impl WheelGlide {
    fn new(delta: (f32, f32), now: Instant) -> WheelGlide {
        WheelGlide {
            distance: delta,
            applied: 0.0,
            started: now,
            duration: WHEEL_GLIDE_TIME,
            sampled: now,
        }
    }

    fn rest(&self) -> (f32, f32) {
        let left = 1.0 - self.applied;
        (self.distance.0 * left, self.distance.1 * left)
    }

    fn extend(&mut self, delta: (f32, f32)) -> bool {
        let left = self.rest();
        if left.0 * delta.0 + left.1 * delta.1 <= 0.0 {
            return false;
        }
        let ran = self.sampled.saturating_duration_since(self.started);
        self.distance = (left.0 + delta.0, left.1 + delta.1);
        self.applied = 0.0;
        self.started = self.sampled;
        self.duration = (WHEEL_GLIDE_TIME + ran.as_secs_f32()).min(WHEEL_GLIDE_MAX);
        true
    }

    fn step(&mut self, now: Instant) -> ((f32, f32), bool) {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let progress = (elapsed / self.duration).min(1.0);
        let applied = 1.0 - (1.0 - progress).powi(3);
        let fraction = applied - self.applied;
        self.applied = applied;
        self.sampled = now;
        (
            (self.distance.0 * fraction, self.distance.1 * fraction),
            progress >= 1.0,
        )
    }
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
    typing_group: Option<(u8, Instant)>,
    pub find_open: bool,
    pub find_query: String,
    pub replace_text: String,
    find_matches: Vec<Range<usize>>,
    last_find_query: String,
    pub find_focus: bool,
    pub goto_open: bool,
    pub goto_input: String,
    pub goto_focus: bool,
    completion: Option<Completion>,
    wheel_glide: Option<WheelGlide>,
    viewport: Rect,
    reveal_caret: bool,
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
            typing_group: None,
            find_open: false,
            find_query: String::new(),
            replace_text: String::new(),
            find_matches: Vec::new(),
            last_find_query: String::new(),
            find_focus: false,
            goto_open: false,
            goto_input: String::new(),
            goto_focus: false,
            completion: None,
            wheel_glide: None,
            viewport: Rect::new(0.0, 0.0, 0.0, 0.0),
            reveal_caret: false,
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
        self.last_find_query.clear();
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

    fn record(&mut self, group: Option<u8>) {
        let now = Instant::now();
        let coalesce = group.is_some_and(|kind| {
            self.typing_group.is_some_and(|(last, at)| {
                last == kind && now.duration_since(at) < Duration::from_millis(900)
            })
        });
        if !coalesce {
            self.undo.push(Snapshot {
                text: self.text.clone(),
                caret: self.caret,
                anchor: self.anchor,
            });
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.typing_group = group.map(|kind| (kind, now));
    }

    fn replace_range(&mut self, range: Range<usize>, text: &str, group: Option<u8>) -> bool {
        if range.is_empty() && text.is_empty() {
            return false;
        }
        self.record(group);
        self.text.replace_range(range.clone(), text);
        self.caret = range.start + text.len();
        self.anchor = None;
        self.reindex();
        true
    }

    fn replace_selection(&mut self, text: &str, group: Option<u8>) -> bool {
        let range = self.selection_range().unwrap_or(self.caret..self.caret);
        self.replace_range(range, text, group)
    }

    fn insert(&mut self, text: &str) -> bool {
        self.replace_selection(text, None)
    }

    fn insert_typed(&mut self, text: &str) -> bool {
        let group = (text.chars().count() == 1 && self.selection_range().is_none()).then_some(1);
        self.replace_selection(text, group)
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
        self.record(None);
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
        self.record(Some(2));
        self.text.replace_range(prev..self.caret, "");
        self.caret = prev;
        self.anchor = None;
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
        self.record(Some(3));
        self.text.replace_range(self.caret..self.caret + len, "");
        self.anchor = None;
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
        self.replace_selection(&insert, None)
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
        self.typing_group = None;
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
        self.typing_group = None;
        self.reindex();
        true
    }

    fn move_to(&mut self, pos: usize, shift: bool) {
        let pos = self.clamp_boundary(pos);
        self.typing_group = None;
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

    pub fn open_find(&mut self) {
        self.find_open = true;
        self.goto_open = false;
        self.find_focus = true;
        if let Some(range) = self.selection_range() {
            let selected = self.text[range].to_string();
            if !selected.is_empty() && !selected.contains('\n') {
                self.find_query = selected;
            }
        }
        self.last_find_query.clear();
    }

    pub fn close_find(&mut self) {
        self.find_open = false;
    }

    pub fn open_goto(&mut self) {
        self.goto_open = true;
        self.find_open = false;
        self.goto_focus = true;
        self.goto_input.clear();
    }

    pub fn close_goto(&mut self) {
        self.goto_open = false;
    }

    fn ensure_matches(&mut self) {
        if self.find_query == self.last_find_query {
            return;
        }
        self.last_find_query = self.find_query.clone();
        self.find_matches.clear();
        if !self.find_query.is_empty() {
            self.find_matches = self
                .text
                .match_indices(&self.find_query)
                .map(|(i, m)| i..i + m.len())
                .collect();
        }
    }

    pub fn match_count(&mut self) -> usize {
        self.ensure_matches();
        self.find_matches.len()
    }

    pub fn find_next(&mut self) -> bool {
        self.ensure_matches();
        if self.find_matches.is_empty() {
            return false;
        }
        let from = self.selection_range().map_or(self.caret, |r| r.end);
        let index = self
            .find_matches
            .iter()
            .position(|range| range.start >= from)
            .unwrap_or(0);
        self.select_match(index);
        true
    }

    pub fn find_prev(&mut self) -> bool {
        self.ensure_matches();
        if self.find_matches.is_empty() {
            return false;
        }
        let from = self.selection_range().map_or(self.caret, |r| r.start);
        let index = self
            .find_matches
            .iter()
            .rposition(|range| range.end <= from)
            .unwrap_or(self.find_matches.len() - 1);
        self.select_match(index);
        true
    }

    fn select_match(&mut self, index: usize) {
        let range = self.find_matches[index].clone();
        self.anchor = Some(range.start);
        self.caret = range.end;
        self.typing_group = None;
        self.completion = None;
        self.reveal_caret = true;
    }

    pub fn replace_current(&mut self) -> bool {
        self.ensure_matches();
        if self.find_query.is_empty() {
            return false;
        }
        if let Some(range) = self.selection_range()
            && self.text[range.clone()] == self.find_query
        {
            let replacement = self.replace_text.clone();
            let start = range.start;
            self.replace_range(range, &replacement, None);
            self.last_find_query.clear();
            self.caret = start + replacement.len();
            self.anchor = None;
            self.find_next();
            return true;
        }
        self.find_next()
    }

    pub fn replace_all(&mut self) -> usize {
        self.ensure_matches();
        if self.find_matches.is_empty() {
            return 0;
        }
        let replacement = self.replace_text.clone();
        let matches = std::mem::take(&mut self.find_matches);
        let count = matches.len();
        self.record(None);
        for range in matches.into_iter().rev() {
            self.text.replace_range(range, &replacement);
        }
        self.caret = self.caret.min(self.text.len());
        while self.caret > 0 && !self.text.is_char_boundary(self.caret) {
            self.caret -= 1;
        }
        self.anchor = None;
        self.reindex();
        self.last_find_query.clear();
        self.reveal_caret = true;
        count
    }

    pub fn replace_all_text(&mut self, text: String) -> bool {
        if text == self.text {
            return false;
        }
        let (line, col) = self.line_col();
        self.record(None);
        self.text = text;
        self.reindex();
        let line = (line - 1).min(self.line_count().saturating_sub(1));
        let (start, end) = self.line_range(line);
        self.caret = self.text[start..end]
            .char_indices()
            .nth(col.saturating_sub(1))
            .map(|(i, _)| start + i)
            .unwrap_or(end);
        self.anchor = None;
        self.typing_group = None;
        self.completion = None;
        self.wheel_glide = None;
        self.reveal_caret = true;
        true
    }

    pub fn goto_line(&mut self, line: usize) {
        let line = line.clamp(1, self.line_count());
        self.caret = self.lines[line - 1];
        self.anchor = None;
        self.typing_group = None;
        self.completion = None;
        self.reveal_caret = true;
    }

    fn update_completion(&mut self, syntax: Syntax) {
        if self.selection_range().is_some() {
            self.completion = None;
            return;
        }
        let end = self.caret.min(self.text.len());
        let mut start = end;
        for (i, ch) in self.text[..end].char_indices().rev() {
            if is_word_char(ch) {
                start = i;
            } else {
                break;
            }
        }
        let prefix = &self.text[start..end];
        if prefix.chars().count() < 2 {
            self.completion = None;
            return;
        }
        let keywords: &[&str] = if syntax == Syntax::JavaScript {
            JS_COMPLETIONS
        } else {
            YAML_COMPLETIONS
        };
        let mut candidates: Vec<String> = Vec::new();
        let mut seen = BTreeSet::new();
        for &word in keywords {
            if word.starts_with(prefix) && word != prefix && seen.insert(word.to_string()) {
                candidates.push(word.to_string());
            }
        }
        let mut words = BTreeSet::new();
        let mut word_start = None;
        for (i, ch) in self.text.char_indices() {
            if is_word_char(ch) {
                if word_start.is_none() {
                    word_start = Some(i);
                }
            } else if let Some(ws) = word_start.take() {
                let word = &self.text[ws..i];
                if word.starts_with(prefix) && word != prefix {
                    words.insert(word.to_string());
                }
            }
        }
        if let Some(ws) = word_start {
            let word = &self.text[ws..];
            if word.starts_with(prefix) && word != prefix {
                words.insert(word.to_string());
            }
        }
        for word in words {
            if candidates.len() >= 8 {
                break;
            }
            if seen.insert(word.clone()) {
                candidates.push(word);
            }
        }
        candidates.truncate(8);
        self.completion = if candidates.is_empty() {
            None
        } else {
            Some(Completion {
                start,
                end,
                candidates,
                selected: 0,
            })
        };
    }

    fn apply_completion(&mut self, index: usize) -> bool {
        let Some(completion) = self.completion.clone() else {
            return false;
        };
        let Some(word) = completion.candidates.get(index).cloned() else {
            return false;
        };
        let range = completion.start..completion.end.min(self.text.len());
        let changed = self.replace_range(range, &word, None);
        self.completion = None;
        changed
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '$' | '-')
}

const JS_COMPLETIONS: &[&str] = &[
    "function", "return", "const", "let", "var", "if", "else", "for", "while", "true",
    "false", "null", "undefined", "JSON", "Object", "Array", "String", "Number", "Boolean",
    "Math", "console", "length", "parseInt", "parseFloat", "main", "config",
];

const YAML_COMPLETIONS: &[&str] = &[
    "rules",
    "proxies",
    "proxy-groups",
    "prepend-rules",
    "append-rules",
    "prepend-proxies",
    "append-proxies",
    "prepend-proxy-groups",
    "append-proxy-groups",
    "dns",
    "tun",
    "mode",
    "log-level",
    "hosts",
    "sniffer",
    "rule-providers",
    "proxy-providers",
    "true",
    "false",
];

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
const POPUP_PAD: f32 = 4.0;
const POPUP_ROW: f32 = 26.0;
const POPUP_MARGIN: f32 = 8.0;

struct Metrics {
    font: Font,
    font_size: f32,
    line_h: f32,
    gutter_w: f32,
}

fn metrics(ui: &Ui<'_>, editor: &CodeEditor) -> Metrics {
    let theme = ui.theme();
    let font_size = (theme.font_size - 2.5).max(10.5);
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
    let mut index = if rel_x <= 0.0 {
        0
    } else {
        ui.font_system()
            .index_at(look.font, line_text, TextDirection::Ltr, rel_x)
            .min(line_text.len())
    };
    while index > 0 && !line_text.is_char_boundary(index) {
        index -= 1;
    }
    start + index
}

fn completion_popup_rect(
    ui: &Ui<'_>,
    look: &Metrics,
    editor: &CodeEditor,
    rect: Rect,
    completion: &Completion,
) -> Rect {
    let line = editor.line_of(completion.end.min(editor.text.len()));
    let line_start = editor.lines[line];
    let prefix = &editor.text[line_start..completion.end.min(editor.text.len())];
    let fonts = ui.font_system();
    let x = rect.x
        + look.gutter_w
        + PAD_X
        - editor.scroll_x
        + fonts.measure(look.font, prefix)
        + 2.0;
    let y = rect.y + PAD_Y + line as f32 * look.line_h - editor.scroll_y + look.line_h;
    let max_w = completion
        .candidates
        .iter()
        .map(|candidate| fonts.measure(look.font, candidate))
        .fold(0.0f32, f32::max);
    let w = (max_w + 28.0).clamp(200.0, 360.0).min((rect.w - 16.0).max(80.0));
    let h = completion.candidates.len() as f32 * POPUP_ROW + POPUP_PAD * 2.0;
    let x = x
        .min(rect.x + rect.w - w - POPUP_MARGIN)
        .max(rect.x + POPUP_MARGIN);
    let y = if y + h > rect.y + rect.h - POPUP_MARGIN {
        (y - look.line_h - h - 4.0).max(rect.y + POPUP_MARGIN)
    } else {
        y
    };
    Rect::new(x, y, w, h)
}

fn popup_row_at(popup: Rect, px: f32, py: f32, rows: usize) -> Option<usize> {
    if px < popup.x || px >= popup.x + popup.w || py < popup.y || py >= popup.y + popup.h {
        return None;
    }
    let row = ((py - popup.y - POPUP_PAD) / POPUP_ROW).floor() as isize;
    (row >= 0 && (row as usize) < rows).then_some(row as usize)
}

fn max_scroll_x(ui: &Ui<'_>, editor: &CodeEditor, look: &Metrics, view_w: f32) -> f32 {
    let fonts = ui.font_system();
    let widest = (0..editor.line_count())
        .map(|line| fonts.measure(look.font, editor.line_str(line)))
        .fold(0.0f32, f32::max);
    (widest + 12.0 - view_w).max(0.0)
}

fn brace_info(c: char) -> Option<(char, char, bool)> {
    match c {
        '(' => Some(('(', ')', true)),
        ')' => Some(('(', ')', false)),
        '[' => Some(('[', ']', true)),
        ']' => Some(('[', ']', false)),
        '{' => Some(('{', '}', true)),
        '}' => Some(('{', '}', false)),
        _ => None,
    }
}

fn ignored_style(editor: &CodeEditor, pos: usize) -> bool {
    let pos = pos.min(editor.text.len());
    let line = editor.line_of(pos);
    let Some(spans) = editor.highlights.get(line) else {
        return false;
    };
    let rel = pos.saturating_sub(editor.lines[line]);
    spans.iter().any(|span| {
        span.start <= rel
            && rel < span.end
            && matches!(span.style, TokenStyle::Comment | TokenStyle::String)
    })
}

fn matching_bracket(editor: &CodeEditor) -> Option<(usize, usize)> {
    let caret = editor.caret.min(editor.text.len());
    let mut chosen = None;
    if let Some(ch) = editor.text[caret..].chars().next()
        && let Some(info) = brace_info(ch)
    {
        chosen = Some((caret, info));
    }
    if chosen.is_none() && caret > 0 {
        let prev = editor.text[..caret]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(caret);
        if let Some(ch) = editor.text[prev..].chars().next()
            && let Some(info) = brace_info(ch)
        {
            chosen = Some((prev, info));
        }
    }
    let (pos, (open, close, is_open)) = chosen?;
    if ignored_style(editor, pos) {
        return None;
    }
    if is_open {
        let mut depth = 0i32;
        for (i, ch) in editor.text[pos..].char_indices() {
            let abs = pos + i;
            if ch == '\n' || ignored_style(editor, abs) {
                continue;
            }
            if ch == open {
                depth += 1;
            } else if ch == close {
                depth -= 1;
                if depth == 0 {
                    return Some((pos, abs));
                }
            }
        }
    } else {
        let mut depth = 1i32;
        for (i, ch) in editor.text[..pos].char_indices().rev() {
            if ignored_style(editor, i) {
                continue;
            }
            if ch == close {
                depth += 1;
            } else if ch == open {
                depth -= 1;
                if depth == 0 {
                    return Some((i, pos));
                }
            }
        }
    }
    None
}

pub fn show(ui: &mut Ui<'_>, editor: &mut CodeEditor, syntax: Syntax, placeholder: &str) {
    editor.ensure_highlights(syntax);
    editor.ensure_matches();
    let bracket_pair = matching_bracket(editor);
    let look = metrics(ui, editor);
    let mut glide_scrolled = false;
    if editor.wheel_glide.is_some() && editor.viewport.h > 1.0 {
        if let Some(glide) = &mut editor.wheel_glide {
            let ((dx, dy), done) = glide.step(Instant::now());
            if dx != 0.0 || dy != 0.0 {
                editor.scroll_y = (editor.scroll_y + dy).max(0.0);
                editor.scroll_x = (editor.scroll_x + dx).max(0.0);
                glide_scrolled = true;
            }
            if done {
                editor.wheel_glide = None;
            }
        }
        let max_y = (editor.line_count() as f32 * look.line_h + PAD_Y * 2.0
            - editor.viewport.h)
            .max(0.0);
        editor.scroll_y = editor.scroll_y.clamp(0.0, max_y);
        if glide_scrolled && editor.scroll_x > 0.0 {
            let view_w = (editor.viewport.w - look.gutter_w - PAD_X * 2.0).max(40.0);
            editor.scroll_x = editor.scroll_x.min(max_scroll_x(ui, editor, &look, view_w));
        }
    }
    let response = ui
        .canvas(Sizing::FILL, Sizing::FILL)
        .keys(&[Key::Tab, Key::PageUp, Key::PageDown, Key::Escape])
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
                // Search matches.
                let match_bg = t.warning.alpha(if t.is_dark() { 0.20 } else { 0.22 });
                for found in &editor.find_matches {
                    if found.start < line_end && found.end > line_start {
                        let lo = found.start.max(line_start) - line_start;
                        let hi = found.end.min(line_end) - line_start;
                        let x1 = (text_x + p.measure(font, &line[..lo])).max(gutter_w);
                        let x2 = text_x + p.measure(font, &line[..hi]);
                        if x2 > x1 {
                            p.rect(
                                Rect::new(x1, y + 1.0, (x2 - x1).max(1.0), line_h - 2.0),
                                match_bg,
                            );
                        }
                    }
                }
                // Matching brackets.
                if let Some((a, b)) = bracket_pair {
                    let bracket_bg = t.accent.alpha(if t.is_dark() { 0.30 } else { 0.18 });
                    for pos in [a, b] {
                        if pos >= line_start && pos < line_end {
                            let rel = pos - line_start;
                            let len = line[rel..]
                                .chars()
                                .next()
                                .map(char::len_utf8)
                                .unwrap_or(1)
                                .min(line.len() - rel);
                            let x1 = text_x + p.measure(font, &line[..rel]);
                            let x2 = text_x + p.measure(font, &line[..rel + len]);
                            let x1 = x1.max(gutter_w);
                            if x2 > x1 {
                                p.rect(
                                    Rect::new(x1, y + 1.0, (x2 - x1).max(1.0), line_h - 2.0),
                                    bracket_bg,
                                );
                            }
                        }
                    }
                }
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
    editor.viewport = rect;
    if !response.focused() && !editor.focused_once {
        ui.focus(&response);
        editor.focused_once = true;
        ui.request_repaint();
    }
    let pointer = ui.pointer();
    let inside = pointer.is_some_and(|(x, y)| {
        x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h
    });
    let popup_hit = editor.completion.as_ref().is_some_and(|completion| {
        let popup = completion_popup_rect(ui, &look, editor, rect, completion);
        pointer.is_some_and(|(x, y)| {
            x >= popup.x && x < popup.x + popup.w && y >= popup.y && y < popup.y + popup.h
        })
    });
    if inside && !popup_hit {
        ui.set_cursor(CursorIcon::Text);
    }
    let mut changed = editor.reveal_caret;
    editor.reveal_caret = false;
    let mut scroll_changed = glide_scrolled;
    let mut dismiss_completion = false;
    let mut refresh_completion = false;
    let mut typed = false;
    let (pointer_pressed, pointer_down, wheel_y, wheel_x, wheel_notches, shift) = {
        let input = ui.input();
        (
            input.pressed,
            input.down,
            input.scroll,
            input.scroll_x,
            input.scroll_notches,
            input.shift,
        )
    };
    if pointer_pressed && !popup_hit {
        dismiss_completion = true;
        editor.wheel_glide = None;
    }
    if inside && pointer_pressed && !popup_hit
        && let Some((px, py)) = pointer
    {
        let pos = pointer_byte(ui, editor, &look, rect, px, py);
        if shift {
            if editor.anchor.is_none() {
                editor.anchor = Some(editor.caret);
            }
        } else {
            editor.anchor = None;
        }
        editor.caret = pos;
        if editor.anchor == Some(editor.caret) {
            editor.anchor = None;
        }
        editor.selecting = true;
        changed = true;
    } else if editor.selecting && pointer_down {
        if inside
            && let Some((px, py)) = pointer
        {
            if editor.anchor.is_none() {
                editor.anchor = Some(editor.caret);
            }
            editor.caret = pointer_byte(ui, editor, &look, rect, px, py);
            if editor.anchor == Some(editor.caret) {
                editor.anchor = None;
            }
            changed = true;
        }
    } else if !pointer_down {
        editor.selecting = false;
    }
    if response.focused() && ui.input().preedit.is_empty() {
        let shift = ui.input().shift;
        let pressed = |key: Key| ui.key_pressed_on(&response, key);
        let mut copy: Option<String> = None;
        let mut completion_up = false;
        let mut completion_down = false;
        let mut completion_enter = false;
        let mut completion_tab = false;
        let completion_open = editor.completion.is_some();
        if completion_open {
            let len = editor
                .completion
                .as_ref()
                .map_or(1, |c| c.candidates.len().max(1));
            if pressed(Key::Escape) {
                editor.completion = None;
                changed = true;
            }
            if pressed(Key::Down) {
                if let Some(completion) = &mut editor.completion {
                    completion.selected = (completion.selected + 1) % len;
                }
                completion_down = true;
                changed = true;
            }
            if pressed(Key::Up) {
                if let Some(completion) = &mut editor.completion {
                    completion.selected = (completion.selected + len - 1) % len;
                }
                completion_up = true;
                changed = true;
            }
            if pressed(Key::Enter) || pressed(Key::Tab) {
                let index = editor.completion.as_ref().map_or(0, |c| c.selected);
                changed |= editor.apply_completion(index);
                completion_enter = true;
                completion_tab = true;
            }
        }
        if pressed(Key::SelectAll) {
            editor.anchor = Some(0);
            editor.caret = editor.text.len();
            changed = true;
            dismiss_completion = true;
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
                dismiss_completion = true;
            }
        }
        if pressed(Key::Undo) {
            changed |= editor.undo();
            dismiss_completion = true;
        }
        if pressed(Key::Redo) {
            changed |= editor.redo();
            dismiss_completion = true;
        }
        if pressed(Key::Backspace) && editor.backspace() {
            changed = true;
            refresh_completion |= completion_open;
        }
        if pressed(Key::Delete) && editor.delete() {
            changed = true;
            refresh_completion |= completion_open;
        }
        if pressed(Key::Enter) && !completion_enter {
            changed |= editor.enter();
            dismiss_completion = true;
        }
        if pressed(Key::Tab) && !completion_tab {
            changed |= editor.insert("  ");
            dismiss_completion = true;
        }
        if pressed(Key::Left) {
            editor.move_horizontal(false, shift);
            changed = true;
            dismiss_completion = true;
        }
        if pressed(Key::Right) {
            editor.move_horizontal(true, shift);
            changed = true;
            dismiss_completion = true;
        }
        if pressed(Key::WordLeft) {
            editor.move_word(false, shift);
            changed = true;
            dismiss_completion = true;
        }
        if pressed(Key::WordRight) {
            editor.move_word(true, shift);
            changed = true;
            dismiss_completion = true;
        }
        if pressed(Key::Up) && !completion_up {
            editor.move_vertical(false, shift);
            changed = true;
            dismiss_completion = true;
        }
        if pressed(Key::Down) && !completion_down {
            editor.move_vertical(true, shift);
            changed = true;
            dismiss_completion = true;
        }
        if pressed(Key::Home) {
            editor.move_home(shift);
            changed = true;
            dismiss_completion = true;
        }
        if pressed(Key::End) {
            editor.move_end(shift);
            changed = true;
            dismiss_completion = true;
        }
        let page = ((rect.h / look.line_h).floor() as isize).max(1);
        if pressed(Key::PageUp) {
            editor.move_lines(-page, shift);
            changed = true;
            dismiss_completion = true;
        }
        if pressed(Key::PageDown) {
            editor.move_lines(page, shift);
            changed = true;
            dismiss_completion = true;
        }
        if let Some(text) = copy {
            ui.copy_text(text);
        }
    }
    if let Some(ime) = ui.ime_on(&response) {
        let pasted = ime.pasted();
        let text = ime.text().replace("\r\n", "\n").replace('\r', "\n");
        if !text.is_empty() {
            let text = text.replace('\t', "  ");
            changed |= editor.insert_typed(&text);
            if pasted {
                dismiss_completion = true;
            } else {
                typed = true;
            }
        }
    }
    if !response.focused() || editor.selection_range().is_some() {
        editor.completion = None;
    } else if dismiss_completion {
        editor.completion = None;
    } else if typed || refresh_completion {
        editor.update_completion(syntax);
    }
    let max_scroll_y =
        (editor.line_count() as f32 * look.line_h + PAD_Y * 2.0 - rect.h).max(0.0);
    let view_w = (rect.w - look.gutter_w - PAD_X * 2.0).max(40.0);
    if changed {
        editor.wheel_glide = None;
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
        if caret_x < editor.scroll_x {
            editor.scroll_x = caret_x;
        } else if caret_x + 12.0 > editor.scroll_x + view_w {
            editor.scroll_x = caret_x + 12.0 - view_w;
        }
        editor.scroll_x = editor.scroll_x.max(0.0);
        if editor.scroll_x > 0.0 {
            editor.scroll_x = editor.scroll_x.min(max_scroll_x(ui, editor, &look, view_w));
        }
    }
    if inside && (wheel_y != 0.0 || wheel_x != 0.0) {
        editor.completion = None;
        let motion = ui.theme().motion_enabled(MotionEffect::Scroll);
        let now = Instant::now();
        if wheel_notches && motion {
            let mut continued = false;
            if let Some(glide) = &mut editor.wheel_glide {
                continued = glide.extend((wheel_x, wheel_y));
            }
            if !continued {
                editor.wheel_glide = Some(WheelGlide::new((wheel_x, wheel_y), now));
            }
        } else {
            editor.wheel_glide = None;
            editor.scroll_y = (editor.scroll_y + wheel_y).max(0.0);
            editor.scroll_x = (editor.scroll_x + wheel_x).max(0.0);
            scroll_changed = true;
        }
    }
    if changed || scroll_changed {
        editor.scroll_y = editor.scroll_y.clamp(0.0, max_scroll_y);
        if scroll_changed && editor.scroll_x > 0.0 {
            editor.scroll_x = editor.scroll_x.min(max_scroll_x(ui, editor, &look, view_w));
        }
    }
    if changed || scroll_changed || editor.wheel_glide.is_some() {
        ui.request_repaint();
    }
    if response.focused()
        && let Some(completion) = editor.completion.clone()
    {
        let popup = completion_popup_rect(ui, &look, editor, rect, &completion);
        let t = ui.theme();
        let hovered =
            pointer.and_then(|(x, y)| popup_row_at(popup, x, y, completion.candidates.len()));
        let mut picked = None;
        ui.overlay(Place::At(popup.x, popup.y))
            .w(popup.w)
            .bg_surface()
            .rounded(t.radius_lg)
            .shadow_md()
            .children(|ui| {
                let resp = ui.canvas(popup.w, popup.h).track_pointer().paint(|p| {
                    let th = *p.theme();
                    let ink = if th.is_dark() {
                        Color::hex(0xffffff)
                    } else {
                        Color::hex(0x000000)
                    };
                    let hover_fill = ink.alpha(if th.is_dark() { 0.07 } else { 0.055 });
                    let selected_fill = th.accent.alpha(if th.is_dark() { 0.32 } else { 0.16 });
                    let font = Font::mono(look.font_size);
                    for (i, candidate) in completion.candidates.iter().enumerate() {
                        let row_y = POPUP_PAD + i as f32 * POPUP_ROW;
                        let row = Rect::new(
                            POPUP_PAD,
                            row_y,
                            (popup.w - POPUP_PAD * 2.0).max(0.0),
                            POPUP_ROW,
                        );
                        if i == completion.selected {
                            p.rounded(row, th.radius_sm, selected_fill);
                        } else if hovered == Some(i) {
                            p.rounded(row, th.radius_sm, hover_fill);
                        }
                        p.text(
                            font,
                            (
                                row.x + 8.0,
                                row_y + (POPUP_ROW - look.font_size * 1.3) * 0.5,
                            ),
                            candidate,
                            th.foreground,
                        );
                    }
                });
                if resp.clicked()
                    && let Some((x, y)) = ui.pointer()
                    && let Some(row) = popup_row_at(popup, x, y, completion.candidates.len())
                {
                    picked = Some(row);
                }
            });
        if let Some(index) = picked
            && editor.apply_completion(index)
        {
            editor.reveal_caret = true;
            ui.focus(&response);
            ui.request_repaint();
        }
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

    #[test]
    fn finds_and_replaces_with_undo() {
        let mut editor = CodeEditor::new("one two one".into());
        editor.find_query = "one".into();
        assert_eq!(editor.match_count(), 2);
        assert!(editor.find_next());
        assert_eq!(editor.selected_text(), "one");
        assert!(editor.find_next());
        assert_eq!(editor.caret, 11);
        assert!(editor.find_next());
        assert_eq!(editor.caret, 3);
        editor.replace_text = "1".into();
        assert_eq!(editor.replace_all(), 2);
        assert_eq!(editor.text, "1 two 1");
        assert!(editor.undo());
        assert_eq!(editor.text, "one two one");
    }

    #[test]
    fn matches_brackets_ignoring_strings() {
        let mut editor = CodeEditor::new("function main() { return \"}\"; }".into());
        editor.ensure_highlights(Syntax::JavaScript);
        let open = editor.text.find('{').unwrap();
        editor.caret = open;
        assert_eq!(matching_bracket(&editor), Some((open, editor.text.len() - 1)));
    }

    #[test]
    fn completes_words_and_keywords() {
        let mut editor = CodeEditor::new("function main(config) { conf }".into());
        editor.caret = editor.text.find("conf ").unwrap() + 4;
        editor.update_completion(Syntax::JavaScript);
        let completion = editor.completion.as_ref().unwrap();
        assert!(completion.candidates.contains(&"config".to_string()));
    }

    #[test]
    fn prefers_keywords_in_completion_order() {
        let mut editor = CodeEditor::new("const trim = true;\ntr".into());
        editor.caret = editor.text.len();
        editor.update_completion(Syntax::JavaScript);
        let completion = editor.completion.as_ref().unwrap();
        assert_eq!(completion.candidates[0], "true");
        assert!(completion.candidates.contains(&"trim".to_string()));
    }

    #[test]
    fn replaces_all_text_with_undo() {
        let mut editor = CodeEditor::new("abc\ndef".into());
        editor.caret = 4;
        assert!(editor.replace_all_text("x\ny\n".into()));
        assert_eq!(editor.text, "x\ny\n");
        assert!(editor.undo());
        assert_eq!(editor.text, "abc\ndef");
        assert_eq!(editor.caret, 4);
    }

    #[test]
    fn editing_multibyte_rule_lines_keeps_char_boundaries() {
        let mut editor = CodeEditor::new(
            "const proxyRuleConfig = [\n  { name: \"🛑 广告拦截\" },\n];\n".into(),
        );
        let insert = "// 放在 proxyRuleConfig 下面即可\nconst customRules = [\n  \"DOMAIN,xxx.com,🚀 节点选择\",\n];\n";
        let pos = editor.text.find("];").unwrap() + 3;
        editor.caret = pos;
        assert!(editor.insert(insert));
        assert!(editor.text.is_char_boundary(editor.caret));
        editor.ensure_highlights(Syntax::JavaScript);
        let _ = matching_bracket(&editor);
        let _ = editor.line_col();
        for line in 0..editor.line_count() {
            let (start, end) = editor.line_range(line);
            let text = &editor.text[start..end];
            for (i, _) in text.char_indices() {
                assert!(editor.text.is_char_boundary(start + i));
            }
        }
    }

    #[test]
    fn deleting_clears_stale_anchor_at_caret() {
        let mut editor = CodeEditor::new("a🚀b".into());
        editor.caret = 5;
        editor.anchor = Some(5);
        assert!(editor.backspace());
        assert_eq!(editor.text, "ab");
        assert_eq!(editor.caret, 1);
        assert!(editor.anchor.is_none());
        assert!(editor.backspace());
        assert_eq!(editor.text, "b");
        let mut editor = CodeEditor::new("a🚀b".into());
        editor.caret = 1;
        editor.anchor = Some(1);
        assert!(editor.delete());
        assert_eq!(editor.text, "ab");
        assert_eq!(editor.anchor, None);
    }

    #[test]
    fn pointer_positions_stay_on_char_boundaries() {
        struct Probe {
            editor: CodeEditor,
        }
        impl cpui::App for Probe {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let look = metrics(ui, &self.editor);
                let rect = Rect::new(0.0, 0.0, 900.0, 600.0);
                for line in 0..self.editor.line_count() {
                    let (start, end) = self.editor.line_range(line);
                    let width = ui
                        .font_system()
                        .measure(look.font, &self.editor.text[start..end]);
                    let y = rect.y + PAD_Y + line as f32 * look.line_h + look.line_h * 0.5;
                    let mut x = rect.x + look.gutter_w + PAD_X - 20.0;
                    while x <= rect.x + look.gutter_w + PAD_X + width + 20.0 {
                        let pos = pointer_byte(ui, &self.editor, &look, rect, x, y);
                        assert!(self.editor.text.is_char_boundary(pos), "x={x} pos={pos}");
                        x += 1.0;
                    }
                }
            }
        }
        let text = "🛑🛑🛑🛑🛑🛑🛑🛑🛑🛑🛑🛑\n  \"节点选择🚀\",\n";
        let Ok(mut target) = cpui::Offscreen::new(400.0, 200.0, 1.0) else {
            return;
        };
        let mut ctx = cpui::Context::new(Theme::light());
        let mut app = Probe {
            editor: CodeEditor::new(text.into()),
        };
        ctx.frame(&mut target, &mut app);
    }

    #[test]
    fn wheel_glide_eases_and_extends_same_direction() {
        let start = Instant::now();
        let mut glide = WheelGlide::new((0.0, 120.0), start);
        let ((_, dy), done) = glide.step(start);
        assert_eq!(dy, 0.0);
        assert!(!done);
        let ((_, first), done) = glide.step(start + Duration::from_millis(62));
        assert!(first > 0.0 && first < 120.0);
        assert!(!done);
        assert!(glide.extend((0.0, 60.0)));
        assert!(!glide.extend((0.0, -30.0)));
        let ((_, rest), done) = glide.step(start + Duration::from_secs(1));
        assert!(done);
        assert!((first + rest - 180.0).abs() < 0.01);
    }
}
