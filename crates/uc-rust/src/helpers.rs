//! Syntax helpers shared by Rust rules. There is no type checker: identify std items by their
//! paths (resolved through the file's `use` declarations and the prelude), literals by their text,
//! and local types through `scope`. When a rule would need a type it can't see, it stays silent.

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::Ctx;

// ---- expressions -----------------------------------------------------------------------------

/// Strips parentheses: `((x))` → `x`.
pub fn strip_parens(mut n: Node<'_>) -> Node<'_> {
    while n.kind() == "parenthesized_expression" {
        match first_named(n) {
            Some(c) => n = c,
            None => break,
        }
    }
    n
}

/// First named child that isn't a comment or attribute.
pub fn first_named(n: Node<'_>) -> Option<Node<'_>> {
    let mut c = n.walk();
    n.named_children(&mut c).find(|c| !is_trivia(*c))
}

/// Named children that aren't comments or attributes.
pub fn named<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c).filter(|c| !is_trivia(*c)).collect()
}

/// Comments and attributes.
pub fn is_trivia(n: Node<'_>) -> bool {
    matches!(n.kind(), "line_comment" | "block_comment" | "attribute_item" | "inner_attribute_item")
}

/// Operator of a `binary_expression` (`"=="`, `"&&"`...).
pub fn binary_op<'t>(n: Node<'t>) -> Option<&'t str> {
    (n.kind() == "binary_expression").then(|| n.child_by_field_name("operator").map(|o| o.kind()))?
}

/// Left and right operands of a `binary_expression`.
pub fn operands<'t>(n: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    Some((n.child_by_field_name("left")?, n.child_by_field_name("right")?))
}

/// Operator and operand of a `unary_expression` (`-x`, `!x`, `*x`).
pub fn unary<'t>(n: Node<'t>) -> Option<(&'t str, Node<'t>)> {
    if n.kind() != "unary_expression" {
        return None;
    }
    let op = n.child(0)?;
    Some((op.kind(), first_named(n)?))
}

/// A method call: `receiver.name::<T>(args)`.
#[derive(Debug, Clone)]
pub struct MethodCall<'t> {
    pub call: Node<'t>,
    pub receiver: Node<'t>,
    pub name: &'t str,
    pub name_node: Node<'t>,
    pub args: Vec<Node<'t>>,
    /// `type_arguments` of a turbofish (`::<T>`).
    pub turbofish: Option<Node<'t>>,
}

/// `call_expression` whose function is a field access (`a.b(c)`, `a.b::<T>(c)`).
pub fn method_call<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<MethodCall<'t>> {
    if n.kind() != "call_expression" {
        return None;
    }
    let mut f = n.child_by_field_name("function")?;
    let mut turbofish = None;
    if f.kind() == "generic_function" {
        turbofish = f.child_by_field_name("type_arguments");
        f = f.child_by_field_name("function")?;
    }
    if f.kind() != "field_expression" {
        return None;
    }
    let name_node = f.child_by_field_name("field")?;
    Some(MethodCall {
        call: n,
        receiver: f.child_by_field_name("value")?,
        name: ctx.text(name_node),
        name_node,
        args: call_args(n),
        turbofish,
    })
}

/// Arguments of a `call_expression` (comments and attributes excluded).
pub fn call_args<'t>(call: Node<'t>) -> Vec<Node<'t>> {
    call.child_by_field_name("arguments").map(named).unwrap_or_default()
}

/// Turbofish type arguments of a path call (`transmute::<A, B>(x)`), if any.
pub fn call_turbofish<'t>(call: Node<'t>) -> Option<Node<'t>> {
    let f = call.child_by_field_name("function")?;
    (f.kind() == "generic_function").then(|| f.child_by_field_name("type_arguments"))?
}

/// The types inside `type_arguments` (`<A, B>` → [A, B]).
pub fn type_args<'t>(targs: Node<'t>) -> Vec<Node<'t>> {
    named(targs).into_iter().filter(|t| t.kind() != "lifetime").collect()
}

/// Path text of a path call's function, whitespace and turbofish removed, resolved through
/// imports and the prelude: `transmute::<A, B>(x)` with `use std::mem::transmute` →
/// `std::mem::transmute`; `Vec::new()` → `std::vec::Vec::new`. `None` for method calls and
/// calls of other expressions.
pub fn call_path(ctx: &Ctx<'_>, call: Node<'_>) -> Option<String> {
    if call.kind() != "call_expression" {
        return None;
    }
    let mut f = call.child_by_field_name("function")?;
    if f.kind() == "generic_function" {
        f = f.child_by_field_name("function")?;
    }
    if !matches!(f.kind(), "identifier" | "scoped_identifier") {
        return None;
    }
    Some(resolve(ctx, &path_text(ctx, f)))
}

/// Path text without whitespace or generic arguments: `Vec::<u8>::new` → `Vec::new`.
pub fn path_text(ctx: &Ctx<'_>, n: Node<'_>) -> String {
    let t = ctx.text(n);
    let mut out = String::with_capacity(t.len());
    let mut depth = 0u32;
    for c in t.chars() {
        match c {
            '<' => depth += 1,
            '>' if depth > 0 => depth -= 1,
            c if depth == 0 && !c.is_whitespace() => out.push(c),
            _ => {}
        }
    }
    // `Vec::<u8>::new` leaves `Vec::::new`.
    while out.contains("::::") {
        out = out.replace("::::", "::");
    }
    out.trim_end_matches("::").to_string()
}

/// Last segment of a path (`std::mem::transmute` → `transmute`).
pub fn last_segment(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// Whether a resolved path is `std::<rest>`, `core::<rest>` or `alloc::<rest>`.
pub fn is_std(path: &str, rest: &str) -> bool {
    ["std::", "core::", "alloc::"].iter().any(|p| path.strip_prefix(p) == Some(rest))
}

/// Prelude names (Rust 2021) and where they live.
const PRELUDE: &[(&str, &str)] = &[
    ("Vec", "std::vec::Vec"),
    ("String", "std::string::String"),
    ("ToString", "std::string::ToString"),
    ("Box", "std::boxed::Box"),
    ("Option", "std::option::Option"),
    ("Some", "std::option::Option::Some"),
    ("None", "std::option::Option::None"),
    ("Result", "std::result::Result"),
    ("Ok", "std::result::Result::Ok"),
    ("Err", "std::result::Result::Err"),
    ("Iterator", "std::iter::Iterator"),
    ("IntoIterator", "std::iter::IntoIterator"),
    ("DoubleEndedIterator", "std::iter::DoubleEndedIterator"),
    ("ExactSizeIterator", "std::iter::ExactSizeIterator"),
    ("drop", "std::mem::drop"),
    ("Default", "std::default::Default"),
    ("Clone", "std::clone::Clone"),
    ("From", "std::convert::From"),
    ("Into", "std::convert::Into"),
    ("TryFrom", "std::convert::TryFrom"),
    ("TryInto", "std::convert::TryInto"),
    ("FromIterator", "std::iter::FromIterator"),
];

/// Local names brought in by the file's `use` declarations → full paths (`mem` →
/// `std::mem`, `HashMap` → `std::collections::HashMap`). Glob imports are not followed.
pub fn imports<'c>(ctx: &'c Ctx<'_>) -> &'c FxHashMap<String, String> {
    ctx.imports.get_or_init(|| {
        let mut m = FxHashMap::default();
        for &n in &ctx.nodes {
            if n.kind() == "use_declaration"
                && let Some(arg) = n.child_by_field_name("argument")
            {
                collect_use(ctx, arg, "", &mut m);
            }
        }
        m
    })
}

fn join(prefix: &str, p: &str) -> String {
    if prefix.is_empty() { p.to_string() } else { format!("{prefix}::{p}") }
}

fn collect_use(ctx: &Ctx<'_>, n: Node<'_>, prefix: &str, m: &mut FxHashMap<String, String>) {
    match n.kind() {
        "identifier" | "scoped_identifier" | "crate" | "super" | "self" => {
            let p = path_text(ctx, n);
            let full = join(prefix, &p);
            let local = last_segment(&full);
            if local == "self" {
                // `use std::io::{self}` imports `io`.
                let parent = full.trim_end_matches("::self");
                m.insert(last_segment(parent).to_string(), parent.trim_start_matches("::").to_string());
            } else {
                m.insert(local.to_string(), full.trim_start_matches("::").to_string());
            }
        }
        "use_as_clause" => {
            if let (Some(p), Some(a)) = (n.child_by_field_name("path"), n.child_by_field_name("alias")) {
                let full = join(prefix, &path_text(ctx, p));
                m.insert(ctx.text(a).to_string(), full.trim_start_matches("::").to_string());
            }
        }
        "scoped_use_list" => {
            let base = n
                .child_by_field_name("path")
                .map(|p| join(prefix, &path_text(ctx, p)))
                .unwrap_or_else(|| prefix.to_string());
            if let Some(list) = n.child_by_field_name("list") {
                collect_use(ctx, list, &base, m);
            }
        }
        "use_list" => {
            for c in named(n) {
                collect_use(ctx, c, prefix, m);
            }
        }
        _ => {}
    }
}

/// Resolves the first segment of a path through imports and the prelude.
pub fn resolve(ctx: &Ctx<'_>, path: &str) -> String {
    let path = path.trim_start_matches("::");
    let (first, rest) = match path.split_once("::") {
        Some((f, r)) => (f, Some(r)),
        None => (path, None),
    };
    let base = if let Some(full) = imports(ctx).get(first) {
        full.clone()
    } else if let Some((_, full)) = PRELUDE.iter().find(|(n, _)| *n == first) {
        full.to_string()
    } else {
        first.to_string()
    };
    match rest {
        Some(r) => format!("{base}::{r}"),
        None => base,
    }
}

/// Name of a macro invocation without `!` (`println` for `std::println!(...)`).
pub fn macro_name<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<&'t str> {
    (n.kind() == "macro_invocation").then(|| n.child_by_field_name("macro").map(|m| last_segment(ctx.text(m))))?
}

// ---- literals --------------------------------------------------------------------------------

/// Integer and float type names.
pub const INT_TYPES: &[&str] =
    &["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize"];
pub const FLOAT_TYPES: &[&str] = &["f16", "f32", "f64", "f128"];

/// Value range of an integer type (`usize`/`isize` as 64-bit).
pub fn int_bounds(ty: &str) -> Option<(i128, u128)> {
    Some(match ty {
        "i8" => (i8::MIN as i128, i8::MAX as u128),
        "i16" => (i16::MIN as i128, i16::MAX as u128),
        "i32" => (i32::MIN as i128, i32::MAX as u128),
        "i64" | "isize" => (i64::MIN as i128, i64::MAX as u128),
        "i128" => (i128::MIN, i128::MAX as u128),
        "u8" => (0, u8::MAX as u128),
        "u16" => (0, u16::MAX as u128),
        "u32" => (0, u32::MAX as u128),
        "u64" | "usize" => (0, u64::MAX as u128),
        "u128" => (0, u128::MAX),
        _ => return None,
    })
}

/// Type suffix of a numeric literal (`10u8` → `u8`, `1.5f32` → `f32`, `0xffu8` → `u8`).
pub fn literal_suffix<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<&'t str> {
    if !matches!(n.kind(), "integer_literal" | "float_literal") {
        return None;
    }
    let t = ctx.text(n);
    let hex = t.starts_with("0x") || t.starts_with("0X");
    [INT_TYPES, if hex { &[][..] } else { FLOAT_TYPES }]
        .iter()
        .flat_map(|l| l.iter())
        .find(|s| t.ends_with(*s) && t.len() > s.len())
        .copied()
}

/// Value of an integer literal, or of `-literal` (underscores, radix prefixes and suffixes
/// handled). `None` for anything else or out of range.
pub fn int_value(ctx: &Ctx<'_>, n: Node<'_>) -> Option<i128> {
    let n = strip_parens(n);
    if let Some(("-", inner)) = unary(n) {
        return int_value(ctx, inner).and_then(|v| v.checked_neg());
    }
    if n.kind() != "integer_literal" {
        return None;
    }
    let mut t = ctx.text(n).replace('_', "");
    if let Some(s) = literal_suffix(ctx, n) {
        t.truncate(t.len() - s.len());
    }
    let (digits, radix) = match t.get(..2) {
        Some("0x" | "0X") => (&t[2..], 16),
        Some("0o" | "0O") => (&t[2..], 8),
        Some("0b" | "0B") => (&t[2..], 2),
        _ => (&t[..], 10),
    };
    i128::from_str_radix(digits, radix).ok()
}

/// Value of a float literal (or of an integer literal), or of `-literal`.
pub fn float_value(ctx: &Ctx<'_>, n: Node<'_>) -> Option<f64> {
    let n = strip_parens(n);
    if let Some(("-", inner)) = unary(n) {
        return float_value(ctx, inner).map(|v| -v);
    }
    match n.kind() {
        "float_literal" => {
            let mut t = ctx.text(n).replace('_', "");
            if let Some(s) = literal_suffix(ctx, n) {
                t.truncate(t.len() - s.len());
            }
            t.parse().ok()
        }
        "integer_literal" => int_value(ctx, n).map(|v| v as f64),
        _ => None,
    }
}

/// Value of a string literal (escapes decoded) or raw string literal. `None` for other nodes
/// and byte strings with non-UTF-8 escapes.
pub fn string_value(ctx: &Ctx<'_>, n: Node<'_>) -> Option<String> {
    let t = ctx.text(n);
    match n.kind() {
        "raw_string_literal" => {
            let t = t.trim_start_matches(['b', 'c']).strip_prefix('r')?;
            let hashes = t.len() - t.trim_start_matches('#').len();
            let inner = t.get(hashes + 1..t.len().checked_sub(hashes + 1)?)?;
            Some(inner.to_string())
        }
        "string_literal" => {
            let t = t.trim_start_matches(['b', 'c']);
            let inner = t.strip_prefix('"')?.strip_suffix('"')?;
            unescape(inner)
        }
        _ => None,
    }
}

fn unescape(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            'x' => {
                let h: String = chars.by_ref().take(2).collect();
                out.push(char::from_u32(u32::from_str_radix(&h, 16).ok()?)?);
            }
            'u' => {
                if chars.next()? != '{' {
                    return None;
                }
                let h: String = chars.by_ref().take_while(|c| *c != '}').filter(|c| *c != '_').collect();
                out.push(char::from_u32(u32::from_str_radix(&h, 16).ok()?)?);
            }
            '\n' => {
                // Line continuation: skip the newline and leading whitespace.
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Literals: numbers, strings, chars, booleans.
pub fn is_literal(n: Node<'_>) -> bool {
    matches!(
        n.kind(),
        "integer_literal"
            | "float_literal"
            | "string_literal"
            | "raw_string_literal"
            | "char_literal"
            | "boolean_literal"
    )
}

/// `()`.
pub fn is_unit(n: Node<'_>) -> bool {
    let n = strip_parens(n);
    n.kind() == "unit_expression"
}

// ---- blocks and statements -------------------------------------------------------------------

/// Statements and the tail expression of a block (comments and attributes excluded).
pub fn block_items<'t>(block: Node<'t>) -> Vec<Node<'t>> {
    named(block)
}

/// Tail expression of a block (its value), if any.
pub fn block_tail(block: Node<'_>) -> Option<Node<'_>> {
    let last = *block_items(block).last()?;
    (!matches!(last.kind(), "expression_statement" | "let_declaration" | "empty_statement")
        && !last.kind().ends_with("_item")
        && last.kind() != "macro_definition")
        .then_some(last)
}

/// The value of a block: its tail expression, including a block-like tail (`if`, `match`,
/// `loop`, `unsafe {}`, `{}`) that tree-sitter wraps in an `expression_statement` without `;`.
pub fn block_value(block: Node<'_>) -> Option<Node<'_>> {
    let last = *block_items(block).last()?;
    if last.kind() == "expression_statement" {
        let mut c = last.walk();
        let semi = last.children(&mut c).any(|c| c.kind() == ";");
        return if semi { None } else { first_named(last) };
    }
    block_tail(block)
}

pub fn is_empty_block(block: Node<'_>) -> bool {
    block.kind() == "block" && block_items(block).is_empty()
}

/// The expression of an `expression_statement`.
pub fn statement_expr(stmt: Node<'_>) -> Option<Node<'_>> {
    (stmt.kind() == "expression_statement").then(|| first_named(stmt))?
}

/// Conservative side-effect check: calls, macros, assignments, `await`, `?`, `break`/`return`.
pub fn has_side_effects(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    let effectful = |k: &str| {
        matches!(
            k,
            "call_expression"
                | "macro_invocation"
                | "assignment_expression"
                | "compound_assignment_expr"
                | "await_expression"
                | "try_expression"
                | "return_expression"
                | "break_expression"
                | "continue_expression"
                | "yield_expression"
        )
    };
    effectful(n.kind()) || ctx.descendants(n).any(|d| effectful(d.kind()))
}

// ---- items -----------------------------------------------------------------------------------

/// Whether an item has a `pub` (or `pub(crate)`...) visibility.
pub fn is_pub(item: Node<'_>) -> bool {
    let mut c = item.walk();
    item.children(&mut c).any(|ch| ch.kind() == "visibility_modifier")
}

/// Whether a function item is declared `unsafe`.
pub fn is_unsafe_fn(ctx: &Ctx<'_>, f: Node<'_>) -> bool {
    let mut c = f.walk();
    f.children(&mut c)
        .any(|ch| ch.kind() == "function_modifiers" && ctx.text(ch).split_whitespace().any(|w| w == "unsafe"))
}

/// Whether `n` is inside an `unsafe` block or an `unsafe fn` (closures included).
pub fn in_unsafe(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    for a in ctx.ancestors(n) {
        match a.kind() {
            "unsafe_block" => return true,
            "function_item" => return is_unsafe_fn(ctx, a),
            _ => {}
        }
    }
    false
}

/// Parameters of a function item or closure: (pattern, type) pairs; `self` excluded.
pub fn fn_params<'t>(f: Node<'t>) -> Vec<(Node<'t>, Option<Node<'t>>)> {
    let Some(ps) = f.child_by_field_name("parameters") else { return Vec::new() };
    named(ps)
        .into_iter()
        .filter_map(|p| match p.kind() {
            "parameter" => Some((p.child_by_field_name("pattern")?, p.child_by_field_name("type"))),
            // Closure parameters without a type are bare patterns.
            "identifier" | "tuple_pattern" | "reference_pattern" | "mut_pattern" => Some((p, None)),
            _ => None,
        })
        .collect()
}

/// `self` parameter of a method (`self`, `&self`, `&mut self`, `self: Box<Self>`).
pub fn self_param(f: Node<'_>) -> Option<Node<'_>> {
    let ps = f.child_by_field_name("parameters")?;
    named(ps).into_iter().find(|p| {
        p.kind() == "self_parameter"
            || (p.kind() == "parameter" && p.child_by_field_name("pattern").is_some_and(|pt| pt.kind() == "self"))
    })
}

/// Name of a type without references, pointers, paths or generics: `&mut foo::Bar<T>` → `Bar`.
pub fn type_name<'t>(ctx: &Ctx<'t>, mut ty: Node<'t>) -> &'t str {
    loop {
        match ty.kind() {
            "reference_type" | "pointer_type" => match ty.child_by_field_name("type") {
                Some(t) => ty = t,
                None => return "",
            },
            "generic_type" => match ty.child_by_field_name("type") {
                Some(t) => ty = t,
                None => return "",
            },
            "scoped_type_identifier" => return ty.child_by_field_name("name").map_or("", |n| ctx.text(n)),
            _ => return ctx.text(ty),
        }
    }
}

/// Traits named in the `#[derive(...)]` attributes of an item: (last path segment, node).
pub fn derives<'t>(ctx: &Ctx<'t>, item: Node<'t>) -> Vec<(&'t str, Node<'t>)> {
    let mut out = Vec::new();
    for a in crate::suppress::outer_attributes(item) {
        if crate::suppress::attribute_path(ctx, a) != "derive" {
            continue;
        }
        let Some(tt) = a.named_child(0).and_then(|attr| attr.child_by_field_name("arguments")) else { continue };
        let mut c = tt.walk();
        let toks: Vec<Node<'t>> = tt.children(&mut c).collect();
        // A trait path ends before `,` or `)`; its last identifier is the trait name.
        let mut last: Option<Node<'t>> = None;
        for t in toks {
            match t.kind() {
                "identifier" => last = Some(t),
                "," | ")" => {
                    if let Some(l) = last.take() {
                        out.push((ctx.text(l), l));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Whether an item has an outer attribute with this path (`inline`, `test`, `tokio::test`).
pub fn has_attribute(ctx: &Ctx<'_>, item: Node<'_>, path: &str) -> bool {
    crate::suppress::outer_attributes(item).iter().any(|a| crate::suppress::attribute_path(ctx, *a) == path)
}

/// The `impl` block a function item is declared in, if any: (impl item, trait node if a trait impl).
pub fn enclosing_impl<'t>(ctx: &Ctx<'t>, f: Node<'t>) -> Option<(Node<'t>, Option<Node<'t>>)> {
    let list = ctx.parent(f)?;
    if list.kind() != "declaration_list" {
        return None;
    }
    let imp = ctx.parent(list)?;
    (imp.kind() == "impl_item").then(|| (imp, imp.child_by_field_name("trait")))
}

#[cfg(test)]
mod tests {
    use crate::test_util::with_ctx;

    use super::*;

    #[test]
    fn paths_and_literals() {
        with_ctx(
            "use std::mem::{self, transmute as tm};\nuse std::collections::HashMap;\nfn f() { tm::<u8, i8>(1); mem::zeroed(); Vec::<u8>::new(); x.len(); \"a\\x41\\u{42}\"; r#\"q\"#; 0x_ffu8; -1_000i64; 1.5e3f32; }",
            |ctx| {
                let calls: Vec<String> = ctx
                    .nodes
                    .iter()
                    .filter(|n| n.kind() == "call_expression")
                    .filter_map(|n| call_path(ctx, *n))
                    .collect();
                assert_eq!(calls, vec!["std::mem::transmute", "std::mem::zeroed", "std::vec::Vec::new"]);
                let mc: Vec<&str> = ctx.nodes.iter().filter_map(|n| method_call(ctx, *n)).map(|m| m.name).collect();
                assert_eq!(mc, vec!["len"]);
                let strs: Vec<String> = ctx.nodes.iter().filter_map(|n| string_value(ctx, *n)).collect();
                assert_eq!(strs, vec!["aAB", "q"]);
                let ints: Vec<i128> = ctx
                    .nodes
                    .iter()
                    .filter(|n| n.kind() == "unary_expression" || n.kind() == "integer_literal")
                    .filter_map(|n| int_value(ctx, *n))
                    .collect();
                assert!(ints.contains(&255) && ints.contains(&-1000));
                let fl = ctx.nodes.iter().find(|n| n.kind() == "float_literal").unwrap();
                assert_eq!(float_value(ctx, *fl), Some(1500.0));
                assert_eq!(literal_suffix(ctx, *fl), Some("f32"));
                assert_eq!(imports(ctx).get("HashMap").map(String::as_str), Some("std::collections::HashMap"));
            },
        );
    }

    #[test]
    fn items() {
        with_ctx(
            "#[derive(Debug, Clone, std::cmp::PartialEq)]\nstruct A;\npub unsafe fn g(a: &mut foo::Bar<T>, b: u8) { unsafe { x(); } }",
            |ctx| {
                let s = ctx.nodes.iter().find(|n| n.kind() == "struct_item").unwrap();
                let d: Vec<&str> = derives(ctx, *s).into_iter().map(|d| d.0).collect();
                assert_eq!(d, vec!["Debug", "Clone", "PartialEq"]);
                let f = ctx.nodes.iter().find(|n| n.kind() == "function_item").unwrap();
                assert!(is_pub(*f) && is_unsafe_fn(ctx, *f));
                let ps = fn_params(*f);
                assert_eq!(type_name(ctx, ps[0].1.unwrap()), "Bar");
            },
        );
    }
}
