//! Regular expressions should be syntactically valid (`clippy::invalid_regex`).
//!
//! `regex` crate constructors (`Regex::new`, `RegexBuilder::new`, `RegexSet::new(&[...])` and
//! their `bytes` versions) called with a string literal, a `const` of this file or a `concat!` of
//! literals whose pattern doesn't parse. Like Clippy, the issue is on the error inside the literal
//! when the literal has no escapes, on the whole argument otherwise.
use crate::helpers_api::{find_item, regex_syntax_error};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// (constructor, takes a set of patterns, `bytes` regex).
const CONSTRUCTORS: &[(&str, bool, bool)] = &[
    ("regex::Regex::new", false, false),
    ("regex::RegexBuilder::new", false, false),
    ("regex::RegexSet::new", true, false),
    ("regex::bytes::Regex::new", false, true),
    ("regex::bytes::RegexBuilder::new", false, true),
    ("regex::bytes::RegexSet::new", true, true),
];

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        // Cheap test before resolving the path.
        let Some(f) = node.child_by_field_name("function") else { return };
        if f.kind() != "scoped_identifier" || !ctx.text(f).ends_with("new") {
            return;
        }
        let Some(path) = call_path(ctx, node) else { return };
        let Some(&(_, set, bytes)) = CONSTRUCTORS.iter().find(|c| c.0 == path) else { return };
        let [arg] = call_args(node)[..] else { return };
        if set {
            let arg = strip_parens(arg);
            if arg.kind() != "reference_expression" {
                return;
            }
            let Some(array) = arg.child_by_field_name("value").map(strip_parens) else { return };
            if array.kind() == "array_expression" {
                for e in named(array) {
                    check(ctx, e, bytes);
                }
            }
        } else {
            check(ctx, arg, bytes);
        }
    }
}

fn check(ctx: &Ctx<'_>, e: Nd<'_>, bytes: bool) {
    let e = strip_parens(e);
    match e.kind() {
        "string_literal" | "raw_string_literal" => {
            let text = ctx.text(e);
            if !(text.starts_with('"') || text.starts_with('r')) {
                return; // byte and C strings
            }
            let Some(pattern) = string_value(ctx, e) else { return };
            let Some(err) = regex_syntax_error(&pattern, bytes) else { return };
            // The source after the opening quote must spell the pattern for positions to map.
            let open = match text.strip_prefix('r') {
                Some(raw) => 2 + raw.chars().take_while(|c| *c == '#').count(),
                None => 1,
            };
            let content = &text[open..];
            if content.starts_with(pattern.as_str())
                && let Some((line, col, len)) = err.at
                && let Some((from, to)) = byte_range(&pattern, line, col, len)
            {
                let base = (e.start_byte() + open) as u32;
                ctx.report_span(Span::new(base + from as u32, base + to as u32), message("S5856"));
            } else {
                ctx.report(e, message("S5856"));
            }
        }
        "identifier" => {
            if scope::binding_of(ctx, e).is_some() {
                return;
            }
            let Some(c) = find_item(ctx, &["const_item"], ctx.text(e)) else { return };
            let Some(v) = c.child_by_field_name("value").map(strip_parens) else { return };
            if matches!(v.kind(), "string_literal" | "raw_string_literal")
                && matches!(ctx.text(v).as_bytes().first(), Some(b'"' | b'r'))
                && let Some(pattern) = string_value(ctx, v)
                && regex_syntax_error(&pattern, bytes).is_some()
            {
                ctx.report(e, message("S5856"));
            }
        }
        "macro_invocation" => {
            if let Some(pattern) = concat_value(ctx, e)
                && regex_syntax_error(&pattern, bytes).is_some()
            {
                ctx.report(e, message("S5856"));
            }
        }
        _ => {}
    }
}

/// Value of `concat!("a", "b", ...)` when every argument is a string literal.
fn concat_value(ctx: &Ctx<'_>, m: Nd<'_>) -> Option<String> {
    let path = ctx.text(m.child_by_field_name("macro")?);
    if !matches!(path, "concat" | "std::concat" | "core::concat" | "::std::concat" | "::core::concat") {
        return None;
    }
    let tt = named(m).into_iter().find(|c| c.kind() == "token_tree")?;
    let mut out = String::new();
    let mut want_value = true;
    let mut c = tt.walk();
    for t in tt.children(&mut c) {
        match t.kind() {
            "(" | ")" | "[" | "]" | "{" | "}" if t.parent() == Some(tt) => {}
            "," if !want_value => want_value = true,
            "string_literal" | "raw_string_literal"
                if want_value && matches!(ctx.text(t).as_bytes().first(), Some(b'"' | b'r')) =>
            {
                out.push_str(&string_value(ctx, t)?);
                want_value = false;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Byte range in `s` of `len` chars from char `col` of line `line` (clamped to the line).
fn byte_range(s: &str, line: usize, col: usize, len: usize) -> Option<(usize, usize)> {
    let line_start = if line == 0 { 0 } else { s.match_indices('\n').nth(line - 1)?.0 + 1 };
    let text = &s[line_start..];
    let text = &text[..text.find('\n').unwrap_or(text.len())];
    let offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
    let from = *offsets.get(col)?;
    let to = offsets.get(col + len.max(1)).copied().unwrap_or(text.len());
    Some((line_start + from, line_start + to))
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn invalid_regexes() {
        check(
            "S5856",
            r##"
use regex::{Regex, RegexBuilder, RegexSet};
use regex::bytes;

const PAT: &str = "(";
const OK: &str = "a+";

fn f() {
    let _ = Regex::new("("); // Noncompliant {{Correct the regex pattern to ensure it compiles without errors.}}
    let _ = Regex::new(r"(");  // Noncompliant
    let _ = Regex::new(r#"a("#); // Noncompliant
    let _ = Regex::new("a\\d("); // Noncompliant
    let _ = RegexBuilder::new("[a-"); // Noncompliant
    let _ = RegexSet::new(&["ok", "("]); // Noncompliant
    let _ = regex::Regex::new(r"\p{Foo}"); // Noncompliant
    let _ = Regex::new(r"(?-u)\xFF"); // Noncompliant
    let _ = bytes::RegexSet::new(&[r"\xFF", "("]); // Noncompliant
    let _ = Regex::new(PAT); // Noncompliant
    let _ = Regex::new(concat!("(", "a")); // Noncompliant
    let _ = Regex::new(r"a{2,1}"); // Noncompliant
    let _ = Regex::new(r"\1"); // Noncompliant
    let _ = Regex::new(r"(?<n>a)(?<n>b)"); // Noncompliant
    let _ = Regex::new(r"(?x)
        abc
        ( # Noncompliant
    ");
    let _ = Regex::new("x\n("); // Noncompliant
}

fn ok() {
    let _ = Regex::new("ok");
    let _ = Regex::new(OK);
    let _ = Regex::new(r"a{1000000}"); // too big to compile, but valid
    let _ = Regex::new(r"\p{Greek}+\d\w\b");
    let _ = bytes::Regex::new(r"(?-u)\xFF");
    let _ = RegexSet::new(["ok", "("]); // Clippy only checks `&[...]`
    let s = "(";
    let _ = Regex::new(s); // not a constant
    let _ = fancy_regex::Regex::new(r"(?=a)\1");
    let _ = Regex::new(&format!("({x}"));
}
"##,
        );
        // Another crate's `Regex`.
        check("S5856", "use fancy_regex::Regex;\nfn f() { let _ = Regex::new(\"(\"); }\n");
    }

    #[test]
    fn positions() {
        let r = run("S5856", "use regex::Regex;\nfn f() { Regex::new(\"ab(\"); Regex::new(\"a\\tb(\"); }\n");
        let cols: Vec<u32> = r.issues.iter().map(|i| i.loc.col).collect();
        // On the `(` when the literal has no escapes, on the literal otherwise.
        assert_eq!(cols.len(), 2);
        assert_eq!(cols[0], 23);
        assert_eq!(cols[1], 39);
    }
}
