//! Small built-in formatters for the YAML override and JavaScript extension editors.

#[derive(Clone, Debug, PartialEq)]
enum TokKind {
    Word,
    Number,
    Str,
    Regex,
    LineComment,
    BlockComment,
    Punct,
    Newline(usize),
}

#[derive(Clone, Debug)]
struct Tok {
    kind: TokKind,
    text: String,
}

pub fn format_yaml(source: &str) -> String {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<String> = Vec::new();
    let mut stack: Vec<usize> = vec![0];
    let mut block: Option<(usize, usize)> = None;

    for raw in normalized.split('\n') {
        let trimmed = raw.trim_end_matches([' ', '\t']);
        if let Some((old_base, new_base)) = block {
            if trimmed.is_empty() {
                out.push(String::new());
                continue;
            }
            let lead = leading_spaces(trimmed);
            if lead > old_base {
                let shift = new_base as isize - old_base as isize;
                let new_lead = (lead as isize + shift).max(0) as usize;
                let mut line = " ".repeat(new_lead);
                line.push_str(&trimmed[lead..]);
                out.push(line);
                continue;
            }
            block = None;
        }
        if trimmed.trim().is_empty() {
            if !out.is_empty() && out.last().is_some_and(|line| !line.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        let lead = leading_spaces(trimmed);
        while stack.len() > 1 && *stack.last().unwrap() > lead {
            stack.pop();
        }
        if lead > *stack.last().unwrap() {
            stack.push(lead);
        }
        let depth = stack.len() - 1;
        let indent = depth * 2;
        let content = &trimmed[lead..];
        if content.starts_with('#') {
            out.push(format!("{}{}", " ".repeat(indent), content));
            continue;
        }
        let formatted = format_yaml_line(content);
        if yaml_block_header(&formatted) {
            block = Some((lead, indent));
        }
        out.push(format!("{}{}", " ".repeat(indent), formatted));
    }
    while out.last().is_some_and(|line| line.is_empty()) {
        out.pop();
    }
    let mut result = out.join("\n");
    if !result.is_empty() {
        result.push('\n');
    }
    result
}

fn leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|b| *b == b' ').count()
}

fn format_yaml_line(content: &str) -> String {
    if let Some(rest) = content.strip_prefix('-')
        && (rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t'))
    {
        let rest = rest.trim_start();
        if rest.is_empty() {
            return "-".into();
        }
        return format!("- {}", format_yaml_mapping(rest));
    }
    format_yaml_mapping(content)
}

fn format_yaml_mapping(text: &str) -> String {
    if text.starts_with('#') {
        return text.to_string();
    }
    let Some(colon) = yaml_mapping_colon(text) else {
        return text.to_string();
    };
    let key = text[..colon].trim_end();
    if key.is_empty() {
        return text.to_string();
    }
    let value = text[colon + 1..].trim_start();
    if value.is_empty() {
        format!("{key}:")
    } else {
        format!("{key}: {value}")
    }
}

fn yaml_mapping_colon(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut flow = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if q == b'\'' && b == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            if q == b'"' && b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'[' | b'{' => flow += 1,
            b']' | b'}' => flow = flow.saturating_sub(1),
            b':' if flow == 0 => {
                let next = bytes.get(i + 1);
                if next.is_none() || matches!(next, Some(b' ' | b'\t')) {
                    return Some(i);
                }
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => break,
            _ => {}
        }
        i += 1;
    }
    None
}

fn yaml_block_header(content: &str) -> bool {
    let value = if let Some(rest) = content.strip_prefix("- ") {
        rest.trim()
    } else if let Some(colon) = yaml_mapping_colon(content) {
        content[colon + 1..].trim()
    } else {
        return false;
    };
    let value = value.split(" #").next().unwrap_or(value).trim();
    let mut chars = value.chars();
    match chars.next() {
        Some('|' | '>') => chars.all(|c| matches!(c, '+' | '-' | '0'..='9')),
        _ => false,
    }
}

pub fn format_js(source: &str) -> String {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let toks = tokenize_js(&normalized);
    let mut out = String::new();
    let mut depth = 0usize;
    let mut ternary = 0usize;
    let mut prev: Option<Tok> = None;
    let mut prev_unary = false;
    let mut pending_newlines = 0usize;
    let mut at_line_start = true;
    let mut wrote_content = false;

    for tok in toks {
        if let TokKind::Newline(count) = tok.kind {
            pending_newlines = pending_newlines.max(count);
            continue;
        }
        if pending_newlines > 0 {
            if wrote_content {
                for _ in 0..pending_newlines.min(2) {
                    out.push('\n');
                }
            }
            pending_newlines = 0;
            at_line_start = true;
        }
        let is_closing = tok.kind == TokKind::Punct
            && matches!(tok.text.as_str(), ")" | "]" | "}");
        if at_line_start {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            let indent = if is_closing { depth.saturating_sub(1) } else { depth };
            for _ in 0..indent {
                out.push_str("  ");
            }
            at_line_start = false;
        } else if let Some(prev) = prev.as_ref()
            && needs_space(prev, prev_unary, ternary, &tok)
        {
            out.push(' ');
        }
        let before = prev.clone();
        out.push_str(&tok.text);
        if tok.kind == TokKind::Punct {
            match tok.text.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                "?" => ternary += 1,
                ":" if ternary > 0 => ternary -= 1,
                _ => {}
            }
        }
        prev_unary = tok.kind == TokKind::Punct
            && (matches!(tok.text.as_str(), "!" | "~")
                || (matches!(tok.text.as_str(), "+" | "-")
                    && unary_context(before.as_ref())));
        prev = Some(tok);
        wrote_content = true;
    }
    let mut result = out.trim_end().to_string();
    if !result.is_empty() {
        result.push('\n');
    }
    result
}

fn tokenize_js(src: &str) -> Vec<Tok> {
    let bytes = src.as_bytes();
    let mut toks: Vec<Tok> = Vec::new();
    let mut prev_sig: Option<Tok> = None;
    let mut broken = false;
    let mut i = 0usize;

    while i < bytes.len() {
        let ch = src[i..].chars().next().unwrap_or('\0');
        if ch == '\u{feff}' {
            i += ch.len_utf8();
            continue;
        }
        if matches!(ch, ' ' | '\t' | '\n' | '\r') {
            let mut newlines = 0usize;
            while i < bytes.len() {
                match bytes[i] {
                    b' ' | b'\t' | b'\r' => i += 1,
                    b'\n' => {
                        newlines += 1;
                        i += 1;
                    }
                    _ => break,
                }
            }
            if newlines > 0 {
                broken = true;
                toks.push(Tok {
                    kind: TokKind::Newline(newlines),
                    text: String::new(),
                });
            }
            continue;
        }
        if ch == '/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += src[i..].chars().next().map_or(1, char::len_utf8);
            }
            toks.push(Tok {
                kind: TokKind::LineComment,
                text: src[start..i].to_string(),
            });
            continue;
        }
        if ch == '/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            while i < bytes.len() {
                if src[i..].starts_with("*/") {
                    i += 2;
                    break;
                }
                i += src[i..].chars().next().map_or(1, char::len_utf8);
            }
            toks.push(Tok {
                kind: TokKind::BlockComment,
                text: src[start..i].to_string(),
            });
            continue;
        }
        if ch == '\'' || ch == '"' || ch == '`' {
            let start = i;
            let quote = ch;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = src[i..].chars().next().unwrap_or('\0');
                i += c.len_utf8();
                if c == '\\' {
                    if i < bytes.len() {
                        i += src[i..].chars().next().map_or(0, char::len_utf8);
                    }
                    continue;
                }
                if c == quote {
                    break;
                }
                if quote != '`' && c == '\n' {
                    break;
                }
            }
            let tok = Tok {
                kind: TokKind::Str,
                text: src[start..i].to_string(),
            };
            prev_sig = Some(tok.clone());
            broken = false;
            toks.push(tok);
            continue;
        }
        if ch == '/'
            && (regex_allowed(prev_sig.as_ref())
                || (broken
                    && prev_sig
                        .as_ref()
                        .is_some_and(|p| p.kind == TokKind::Punct && p.text == "}")))
            && let Some(end) = scan_regex(src, i)
        {
            let tok = Tok {
                kind: TokKind::Regex,
                text: src[i..end].to_string(),
            };
            prev_sig = Some(tok.clone());
            toks.push(tok);
            broken = false;
            i = end;
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '.'
                && bytes
                    .get(i + 1)
                    .is_some_and(|b| b.is_ascii_digit()))
        {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = src[i..].chars().next().unwrap_or('\0');
                let exponent_sign = matches!(c, '+' | '-')
                    && matches!(bytes[i - 1], b'e' | b'E')
                    && !matches!(bytes.get(start + 1), Some(b'x' | b'X'))
                    && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') || exponent_sign {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let tok = Tok {
                kind: TokKind::Number,
                text: src[start..i].to_string(),
            };
            prev_sig = Some(tok.clone());
            broken = false;
            toks.push(tok);
            continue;
        }
        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = src[i..].chars().next().unwrap_or('\0');
                if c.is_alphanumeric() || c == '_' || c == '$' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let tok = Tok {
                kind: TokKind::Word,
                text: src[start..i].to_string(),
            };
            prev_sig = Some(tok.clone());
            broken = false;
            toks.push(tok);
            continue;
        }
        let op = JS_OPS.iter().find(|op| src[i..].starts_with(**op));
        let text = if let Some(op) = op {
            i += op.len();
            (*op).to_string()
        } else {
            i += ch.len_utf8();
            ch.to_string()
        };
        let tok = Tok {
            kind: TokKind::Punct,
            text,
        };
        prev_sig = Some(tok.clone());
        broken = false;
        toks.push(tok);
    }
    toks
}

const JS_OPS: &[&str] = &[
    ">>>=", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=",
    "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=",
    "^=", "<<", ">>", "**", "...",
];

fn scan_regex(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = start + 1;
    let mut class = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' || b == b'\r' {
            return None;
        }
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                escaped = true;
                i += 1;
            }
            b'[' => {
                class = true;
                i += 1;
            }
            b']' => {
                class = false;
                i += 1;
            }
            b'/' if !class => {
                i += 1;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                {
                    i += 1;
                }
                return Some(i);
            }
            _ => i += 1,
        }
    }
    None
}

fn regex_allowed(prev: Option<&Tok>) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    match prev.kind {
        TokKind::Word => matches!(
            prev.text.as_str(),
            "return"
                | "typeof"
                | "instanceof"
                | "in"
                | "of"
                | "new"
                | "delete"
                | "void"
                | "throw"
                | "case"
                | "do"
                | "else"
                | "yield"
                | "await"
                | "default"
        ),
        TokKind::Punct => !matches!(prev.text.as_str(), ")" | "]" | "}" | "++" | "--"),
        _ => false,
    }
}

fn unary_context(prev: Option<&Tok>) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    match prev.kind {
        TokKind::Word => matches!(
            prev.text.as_str(),
            "return"
                | "typeof"
                | "instanceof"
                | "in"
                | "of"
                | "new"
                | "delete"
                | "void"
                | "throw"
                | "case"
                | "do"
                | "else"
                | "yield"
                | "await"
        ),
        TokKind::Punct => !matches!(prev.text.as_str(), ")" | "]" | "}" | "++" | "--"),
        _ => false,
    }
}

fn keyword_space_before_group(word: &str) -> bool {
    matches!(
        word,
        "if" | "for"
            | "while"
            | "switch"
            | "catch"
            | "with"
            | "return"
            | "throw"
            | "typeof"
            | "void"
            | "delete"
            | "case"
            | "await"
            | "yield"
            | "function"
            | "in"
            | "of"
            | "instanceof"
            | "new"
    )
}

fn is_operator_punct(tok: &Tok) -> bool {
    tok.kind == TokKind::Punct
        && !matches!(
            tok.text.as_str(),
            "(" | ")" | "[" | "]" | "{" | "}" | "," | ";" | ":" | "." | "?."
        )
}

fn needs_space(prev: &Tok, prev_unary: bool, ternary: usize, next: &Tok) -> bool {
    let pt = (prev.kind == TokKind::Punct).then_some(prev.text.as_str());
    let nt = (next.kind == TokKind::Punct).then_some(next.text.as_str());
    if matches!(next.kind, TokKind::LineComment | TokKind::BlockComment) {
        return !matches!(pt, Some("(" | "["));
    }
    if matches!(prev.kind, TokKind::LineComment) {
        return true;
    }
    if matches!(prev.kind, TokKind::BlockComment) {
        return !matches!(nt, Some(")" | "]" | "}" | "," | ";"));
    }
    if matches!(pt, Some("(" | "[")) {
        return false;
    }
    if pt == Some("{") {
        return nt != Some("}");
    }
    if matches!(nt, Some(")" | "]")) {
        return false;
    }
    if nt == Some("}") {
        return pt != Some("{");
    }
    if matches!(pt, Some("." | "?.")) || matches!(nt, Some("." | "?.")) {
        return false;
    }
    if matches!(nt, Some("," | ";")) {
        return false;
    }
    if nt == Some(":") {
        return ternary > 0;
    }
    if pt == Some(":") {
        return true;
    }
    if matches!(pt, Some("," | ";")) {
        return true;
    }
    if pt == Some("?") || nt == Some("?") {
        return true;
    }
    if matches!(nt, Some("(" | "[")) {
        if prev_unary || matches!(pt, Some(")" | "]" | "}")) {
            return false;
        }
        if pt.is_none() {
            if prev.kind == TokKind::Word {
                return keyword_space_before_group(&prev.text);
            }
            return true;
        }
        return !matches!(pt, Some("{" | "." | "?."));
    }
    if nt == Some("{") {
        return true;
    }
    // Keep adjacent signs from changing which operand is incremented or decremented.
    if matches!(
        (pt, nt),
        (Some("+"), Some("+" | "++")) | (Some("-"), Some("-" | "--"))
    ) {
        return true;
    }
    if matches!(nt, Some("++" | "--")) || matches!(pt, Some("++" | "--")) {
        return false;
    }
    if nt == Some("...") {
        return true;
    }
    if pt == Some("...") {
        return false;
    }
    if prev_unary {
        return false;
    }
    if is_operator_punct(prev) || is_operator_punct(next) {
        return true;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_yaml_layout_and_keeps_comments() {
        let src = concat!(
            "dns:\n    enable: true\n    nameserver:\n        - 1.1.1.1\n        - 8.8.8.8\n",
            "# top comment\nrules:\n    - DOMAIN-SUFFIX,example.com,DIRECT\n",
            "    - MATCH,DIRECT\nscript: |\n    line 1\n      line 2\nproxy-groups:\n",
            "    - name: HK\n      type: select\n      proxies:\n          - DIRECT\n",
            "map:   {a: 1}\ndesc: \"a: b\"\n",
        );
        let out = format_yaml(src);
        assert_eq!(
            out,
            concat!(
                "dns:\n  enable: true\n  nameserver:\n    - 1.1.1.1\n    - 8.8.8.8\n",
                "# top comment\nrules:\n  - DOMAIN-SUFFIX,example.com,DIRECT\n  - MATCH,DIRECT\n",
                "script: |\n    line 1\n      line 2\nproxy-groups:\n  - name: HK\n",
                "    type: select\n    proxies:\n      - DIRECT\nmap: {a: 1}\ndesc: \"a: b\"\n",
            )
        );
    }

    #[test]
    fn formatting_preserves_exponents_and_prefix_operators() {
        let out = format_js("const n=1e-3 + 0xFE-1; const x=a + ++b; const y=a - --b;");
        assert_eq!(
            out,
            "const n = 1e-3 + 0xFE - 1; const x = a + ++b; const y = a - --b;\n"
        );
    }

    #[test]
    fn formats_js_with_bom() {
        assert_eq!(format_js("\u{feff}const x=1;"), "const x = 1;\n");
    }

    #[test]
    fn formats_js_indent_and_spacing() {
        let src = concat!(
            "const config=[\n",
            "    { name: \"a\", urls: \"https://x\", includeAllNodes: true },\n];\n",
            "function main(config){\n  const re = /[^\\p{L}\\p{N}\\s]/gu;\n",
            "  const id = `${a}_${b+1}`;\n",
            "  if(config.proxies){return config;}else{return null;}\n  // comment\n",
            "  const x = a/b + (c?d:e);\n  return {a:1, b:[1,2,3]};\n}\n/re/.test(s);\n",
        );
        let out = format_js(src);
        assert_eq!(
            out,
            concat!(
                "const config = [\n",
                "  { name: \"a\", urls: \"https://x\", includeAllNodes: true },\n];\n",
                "function main(config) {\n  const re = /[^\\p{L}\\p{N}\\s]/gu;\n",
                "  const id = `${a}_${b+1}`;\n",
                "  if (config.proxies) { return config; } else { return null; }\n  // comment\n",
                "  const x = a / b + (c ? d : e);\n  return { a: 1, b: [1, 2, 3] };\n}\n",
                "/re/.test(s);\n",
            )
        );
    }

    #[test]
    fn formats_js_custom_rules_snippet() {
        let src = "const proxyRuleConfig = [];\n// 放在 proxyRuleConfig 下面即可\nconst customRules = [\n    \"DOMAIN,xxx.com,🚀 节点选择\",\n    \"DOMAIN-SUFFIX,example.com,Google\",\n    \"DOMAIN,ad.example.com,REJECT\",\n];\n";
        let out = format_js(src);
        crate::core::profiles::validate_script_syntax(&out).unwrap();
        assert!(out.contains("\"DOMAIN,xxx.com,🚀 节点选择\""));
    }

    #[test]
    fn formats_js_arrows_unary_and_spread() {
        let src = "const xs=[1,2].map((x)=>-x);\nconst fn=(...args)=>args.length>0;\nconst ok=a!==b&&c??d;\n";
        let out = format_js(src);
        assert_eq!(
            out,
            "const xs = [1, 2].map((x) => -x);\nconst fn = (...args) => args.length > 0;\nconst ok = a !== b && c ?? d;\n"
        );
    }
}
