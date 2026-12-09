//! Case mismatches in pattern arms of match expressions should be avoided (Clippy
//! `match_str_case_mismatch`).
//!
//! A `match` on a `&str` whose scrutinee changes the case of a string (`to_lowercase()`,
//! `to_ascii_uppercase()`...) can't match a string literal arm with the other case. The scrutinee
//! is a `&str` when an arm pattern is a string literal; Clippy reports the first such arm that
//! doesn't respect the case, on the literal.
use crate::helpers_flow::{alternatives, arm_pattern, arms_have_cfg, expr_type, match_arms};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

#[derive(Clone, Copy)]
enum Case {
    Lower,
    AsciiLower,
    Upper,
    AsciiUpper,
}

impl Case {
    fn of(method: &str) -> Option<Case> {
        Some(match method {
            "to_lowercase" => Case::Lower,
            "to_ascii_lowercase" => Case::AsciiLower,
            "to_uppercase" => Case::Upper,
            "to_ascii_uppercase" => Case::AsciiUpper,
            _ => return None,
        })
    }

    /// Clippy's check of an arm's string.
    fn respected_by(self, s: &str) -> bool {
        match self {
            Case::Lower => s.chars().all(|c| c.to_lowercase().next() == Some(c)),
            Case::AsciiLower => !s.chars().any(|c| c.is_ascii_uppercase()),
            Case::Upper => s.chars().all(|c| c.to_uppercase().next() == Some(c)),
            Case::AsciiUpper => !s.chars().any(|c| c.is_ascii_lowercase()),
        }
    }
}

/// A `&str` string literal (not a byte or C string).
fn is_str_literal(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    matches!(n.kind(), "string_literal" | "raw_string_literal") && !ctx.text(n).starts_with(['b', 'c'])
}

/// Whether an expression is a `String` or a `&str`, as far as the syntax tells.
fn is_stringy(ctx: &Ctx<'_>, e: Nd<'_>, depth: u32) -> bool {
    let e = strip_parens(e);
    if depth > 6 {
        return false;
    }
    if let Some(m) = method_call(ctx, e) {
        return match m.name {
            "to_string" | "as_str" | "trim" | "trim_start" | "trim_end" => m.args.is_empty(),
            _ if Case::of(m.name).is_some() => m.args.is_empty() && is_stringy(ctx, m.receiver, depth + 1),
            "to_owned" | "clone" => is_stringy(ctx, m.receiver, depth + 1),
            _ => false,
        };
    }
    match e.kind() {
        "string_literal" | "raw_string_literal" => is_str_literal(ctx, e),
        "macro_invocation" => macro_name(ctx, e) == Some("format"),
        _ => expr_type(ctx, e)
            .is_some_and(|t| matches!(t.trim_start_matches('&').trim_start_matches("mut "), "String" | "str" | "&str")),
    }
}

/// Whether the value of a case-changing call `c` (a `String`) is turned into a `&str` right away:
/// `c.as_str()`, `&*c`, `&c[..]`, `c.trim()`...
fn converted_to_str(ctx: &Ctx<'_>, c: Nd<'_>) -> bool {
    let mut cur = c;
    let mut parent = ctx.parent(cur);
    while let Some(p) = parent.filter(|p| p.kind() == "parenthesized_expression") {
        cur = p;
        parent = ctx.parent(p);
    }
    let Some(p) = parent else { return false };
    match p.kind() {
        "field_expression" => ctx.parent(p).and_then(|call| method_call(ctx, call)).is_some_and(|m| {
            m.receiver == cur
                && m.args.is_empty()
                && matches!(m.name, "as_str" | "as_ref" | "as_mut_str" | "trim" | "trim_start" | "trim_end")
        }),
        "unary_expression" => unary(p).is_some_and(|(op, _)| op == "*"),
        "index_expression" => {
            p.named_child(0) == Some(cur) && p.named_child(1).is_some_and(|r| ctx.text(r).trim() == "..")
        }
        _ => false,
    }
}

/// The case the scrutinee is converted to: the first case-changing call on a string in the
/// scrutinee (pre-order), like Clippy's visitor.
fn case_of_scrutinee(ctx: &Ctx<'_>, scrutinee: Nd<'_>) -> Option<Case> {
    std::iter::once(scrutinee).chain(ctx.descendants(scrutinee)).find_map(|n| {
        let m = method_call(ctx, n)?;
        let case = Case::of(m.name)?;
        (m.args.is_empty() && (is_stringy(ctx, m.receiver, 0) || converted_to_str(ctx, n))).then_some(case)
    })
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["match_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let arms = match_arms(node);
        // String literal arms, in order: they also make the scrutinee a `&str`.
        let literals: Vec<Nd<'_>> = arms
            .iter()
            .filter_map(|a| arm_pattern(*a))
            .flat_map(alternatives)
            .filter(|p| is_str_literal(ctx, *p))
            .collect();
        if literals.is_empty() || arms_have_cfg(ctx, &arms) {
            return;
        }
        let Some(scrutinee) = node.child_by_field_name("value") else { return };
        let Some(case) = case_of_scrutinee(ctx, scrutinee) else { return };
        if let Some(bad) = literals.into_iter().find(|l| string_value(ctx, *l).is_some_and(|s| !case.respected_by(&s)))
        {
            ctx.report(bad, message("S7428"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn case_mismatch() {
        check(
            "S7428",
            r#"
fn f(text: &str, s: String, c: char) {
    match text.to_lowercase().as_str() {
        "foo" => g(),
        "Bar" => g(), // Noncompliant {{Refactor this `match` so that all arms compare strings in consistent casing.}}
        "BAZ" => g(),
        _ => g(),
    }
    match &*text.to_ascii_lowercase() {
        "foo" | "BAZ" => g(), // Noncompliant
        "Bar" => g(),
        _ => g(),
    }
    match &text.to_uppercase()[..] {
        "FOO" => g(),
        "bar" => g(), // Noncompliant
        _ => g(),
    }
    match s.to_ascii_uppercase().as_str() {
        "FOO" => g(),
        r"bar" => g(), // Noncompliant
        _ => g(),
    }
    match text.to_lowercase().as_ref() {
        "Bar" => g(), // Noncompliant
        _ => g(),
    }
    match (text.to_lowercase()).trim() {
        "Bar" => g(), // Noncompliant
        _ => g(),
    }
    match text.trim().to_lowercase().as_str() {
        "foo" | "ß" => g(),
        "ǅ" => g(), // Noncompliant
        _ => g(),
    }
    match text.to_uppercase().as_str() {
        "ß" => g(), // Noncompliant
        _ => g(),
    }
    match text.to_lowercase().as_str() {
        "\u{41}" => g(), // Noncompliant
        _ => g(),
    }
    match h(text.to_lowercase()).as_str() {
        "Bar" => g(), // Noncompliant
        _ => g(),
    }

    // Consistent casing.
    match text.to_lowercase().as_str() {
        "foo" | "bar" => g(),
        "" => g(),
        _ => g(),
    }
    match text.to_ascii_lowercase().as_str() {
        "é" | "É" => g(),
        _ => g(),
    }
    match text.to_ascii_uppercase().as_str() {
        "FOO_1" => g(),
        _ => g(),
    }
    // No case change, or not in the scrutinee.
    match text {
        "Bar" => g(),
        _ => g(),
    }
    let low = text.to_lowercase();
    match low.as_str() {
        "Bar" => g(),
        _ => g(),
    }
    // Not a string: `char::to_lowercase`.
    match c.to_lowercase().to_string().as_str() {
        "Bar" => g(),
        _ => g(),
    }
    // Byte strings, guards, nested patterns.
    match text.to_lowercase().as_bytes() {
        b"Bar" => g(),
        _ => g(),
    }
    match text.to_lowercase().as_str() {
        x if x == "A" => g(),
        _ => g(),
    }
    match (text.to_lowercase().as_str(), 1) {
        ("Bar", 1) => g(),
        _ => g(),
    }
    match text.to_lowercase().as_str() {
        #[cfg(unix)]
        "Bar" => g(),
        _ => g(),
    }
}
"#,
        );
    }
}
