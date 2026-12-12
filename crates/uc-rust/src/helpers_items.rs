//! Helpers for rules about items, signatures, attributes and impls.

use tree_sitter::Node;
use uc_core::Span;

use crate::Ctx;
use crate::helpers::{int_value, last_segment, literal_suffix, named, path_text, resolve, strip_parens};
use crate::suppress::{attribute_path, outer_attributes};

// ---- functions -------------------------------------------------------------------------------

/// Span of a function's signature, like rustc's `def_span`: from its first token (visibility,
/// qualifiers or `fn`; attributes excluded) to the end of its return type, or of its parameters.
pub fn signature_span(f: Node<'_>) -> Span {
    let end = f
        .child_by_field_name("return_type")
        .or_else(|| f.child_by_field_name("parameters"))
        .or_else(|| f.child_by_field_name("name"))
        .map_or(f.end_byte(), |n| n.end_byte());
    Span::new(f.start_byte() as u32, end as u32)
}

/// ABI of a function from its `extern` qualifier: `None` without one (the Rust ABI), `Some("C")`
/// for a bare `extern`, else the ABI string (`"Rust"`, `"system"`...).
pub fn fn_abi<'t>(ctx: &Ctx<'t>, f: Node<'t>) -> Option<&'t str> {
    let mut c = f.walk();
    let mods = f.children(&mut c).find(|ch| ch.kind() == "function_modifiers")?;
    let mut c = mods.walk();
    let ext = mods.children(&mut c).find(|ch| ch.kind() == "extern_modifier")?;
    let abi = named(ext).into_iter().find(|n| n.kind() == "string_literal").map(|s| ctx.text(s).trim_matches('"'));
    Some(abi.unwrap_or("C"))
}

/// Whether a function (item or signature) is a direct item of a `trait` declaration.
pub fn is_trait_item(ctx: &Ctx<'_>, f: Node<'_>) -> bool {
    ctx.parent(f)
        .filter(|l| l.kind() == "declaration_list")
        .and_then(|l| ctx.parent(l))
        .is_some_and(|t| t.kind() == "trait_item")
}

/// Identifier text without the raw prefix (`r#type` → `type`).
pub fn ident_name(s: &str) -> &str {
    s.strip_prefix("r#").unwrap_or(s)
}

// ---- attributes ------------------------------------------------------------------------------

/// Lint levels of lint attributes (`#[allow(...)]`...).
pub const LINT_LEVELS: &[&str] = &["allow", "warn", "deny", "forbid", "expect"];

/// Entries of an attribute's parenthesized argument list, whitespace and comments removed, split
/// at top-level commas: `#[allow(clippy::x, reason = "a, b")]` → [`clippy::x`, `reason="a, b"`].
/// `None` when the attribute has no list (`#[allow]`, `#[doc = ".."]`).
pub fn attribute_list(ctx: &Ctx<'_>, attr_item: Node<'_>) -> Option<Vec<String>> {
    let attr = attr_item.named_child(0).filter(|a| a.kind() == "attribute")?;
    let args = attr.child_by_field_name("arguments")?;
    if args.kind() != "token_tree" || !ctx.text(args).starts_with('(') {
        return None;
    }
    let mut c = args.walk();
    let children: Vec<Node<'_>> = args.children(&mut c).collect();
    let inner = children.get(1..children.len().saturating_sub(1)).unwrap_or(&[]);
    let mut out = Vec::new();
    let mut cur = String::new();
    for &t in inner {
        match t.kind() {
            "," => out.push(std::mem::take(&mut cur)),
            "line_comment" | "block_comment" => {}
            _ => push_tokens(ctx, t, &mut cur),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Some(out)
}

/// Appends the text of a token (or of a nested token tree's tokens) without whitespace or
/// comments.
fn push_tokens(ctx: &Ctx<'_>, t: Node<'_>, out: &mut String) {
    if t.kind() == "token_tree" {
        let mut c = t.walk();
        for ch in t.children(&mut c) {
            if !matches!(ch.kind(), "line_comment" | "block_comment") {
                push_tokens(ctx, ch, out);
            }
        }
    } else {
        out.push_str(ctx.text(t));
    }
}

/// Path of an entry of a lint list (`clippy::x` for `clippy::x`, `reason` for `reason="..."`);
/// empty for literals.
pub fn entry_path(entry: &str) -> &str {
    let end = entry.find(['=', '(']).unwrap_or(entry.len());
    let p = &entry[..end];
    if p.starts_with(|c: char| c.is_alphabetic() || c == '_') { p } else { "" }
}

/// Clippy lint names (without `clippy::`) an attribute allows or expects, including through
/// `cfg_attr(..., allow(...))`.
pub fn allowed_clippy_lints(ctx: &Ctx<'_>, attr_item: Node<'_>) -> Vec<String> {
    let body = crate::suppress::attribute_body(ctx, attr_item);
    if !body.contains("clippy::") {
        return Vec::new();
    }
    crate::suppress::allowed_names(&body)
}

/// Whether one of an item's outer attributes allows the lint behind rule `key` (the lint, its
/// group or `clippy::all`). Clippy applies an item's lint levels to the whole item, attributes
/// included; the engine's suppression only covers what follows each `allow`.
pub fn item_allows(ctx: &Ctx<'_>, item: Node<'_>, key: &str) -> bool {
    outer_attributes(item)
        .into_iter()
        .any(|a| allowed_clippy_lints(ctx, a).iter().any(|l| crate::lints::allowed_by(key, l)))
}

/// Outer attributes of an item with this path (`inline`, `repr`), nearest last.
pub fn attributes_named<'t>(ctx: &Ctx<'t>, item: Node<'t>, path: &str) -> Vec<Node<'t>> {
    outer_attributes(item).into_iter().filter(|a| attribute_path(ctx, *a) == path).collect()
}

// ---- impls and types -------------------------------------------------------------------------

/// Path of the trait an `impl` implements, resolved through imports and generic arguments
/// removed (`impl fmt::Display for X` → `std::fmt::Display`).
pub fn impl_trait_path(ctx: &Ctx<'_>, imp: Node<'_>) -> Option<String> {
    let t = imp.child_by_field_name("trait")?;
    Some(resolve(ctx, &path_text(ctx, t)))
}

/// Whether the file has a glob import of `module` (`use std::fmt::*;` for `std::fmt`).
pub fn glob_imports(ctx: &Ctx<'_>, module: &str) -> bool {
    ctx.nodes.iter().any(|n| {
        n.kind() == "use_wildcard"
            && ctx.parent(*n).is_some_and(|p| p.kind() == "use_declaration")
            && n.named_child(0).is_some_and(|p| path_text(ctx, p).trim_start_matches("::") == module)
    })
}

/// Whether a trait path names `std::<module>::<name>` (or `core::`/`alloc::`), directly, through
/// imports or through a glob import of the module.
pub fn is_std_trait(ctx: &Ctx<'_>, imp: Node<'_>, module: &str, name: &str) -> bool {
    let Some(p) = impl_trait_path(ctx, imp) else { return false };
    let full = format!("{module}::{name}");
    if crate::helpers::is_std(&p, &full) {
        return true;
    }
    p == name && ["std", "core", "alloc"].iter().any(|c| glob_imports(ctx, &format!("{c}::{module}")))
}

/// Fields of the struct or union named `name` declared in this file: (field name, type text
/// without whitespace). `None` unless exactly one such struct exists.
pub fn struct_fields(ctx: &Ctx<'_>, name: &str) -> Option<Vec<(String, String)>> {
    let mut found = None;
    for &n in &ctx.nodes {
        if matches!(n.kind(), "struct_item" | "union_item")
            && n.child_by_field_name("name").is_some_and(|id| ctx.text(id) == name)
        {
            if found.is_some() {
                return None;
            }
            found = Some(n);
        }
    }
    let body = found?.child_by_field_name("body")?;
    if body.kind() != "field_declaration_list" {
        return None;
    }
    let fields = named(body)
        .into_iter()
        .filter(|f| f.kind() == "field_declaration")
        .filter_map(|f| {
            let n = f.child_by_field_name("name")?;
            let t = f.child_by_field_name("type")?;
            Some((ident_name(ctx.text(n)).to_string(), ctx.text(t).chars().filter(|c| !c.is_whitespace()).collect()))
        })
        .collect();
    Some(fields)
}

// ---- constant evaluation ---------------------------------------------------------------------

/// Bit width and signedness of an integer type name (`usize`/`isize` as 64-bit).
fn int_width(ty: &str) -> Option<(u32, bool)> {
    Some(match ty {
        "i8" => (8, true),
        "i16" => (16, true),
        "i32" => (32, true),
        "i64" | "isize" => (64, true),
        "i128" => (128, true),
        "u8" => (8, false),
        "u16" => (16, false),
        "u32" => (32, false),
        "u64" | "usize" => (64, false),
        "u128" => (128, false),
        _ => return None,
    })
}

/// `v as ty` for an integer type (wrapping like Rust casts).
fn cast(v: i128, ty: &str) -> Option<i128> {
    let (bits, signed) = int_width(ty)?;
    if bits == 128 {
        return Some(v);
    }
    let mask = (1i128 << bits) - 1;
    let low = v & mask;
    Some(if signed && low >> (bits - 1) == 1 { low - (1i128 << bits) } else { low })
}

/// Value of an integer constant expression on a 64-bit target, when the syntax decides it:
/// literals, `-`, arithmetic, shifts and bit operations, `as` casts to integer types,
/// `<int>::MAX`/`MIN`/`BITS`, and names of `const` items of this file with such values.
pub fn const_int(ctx: &Ctx<'_>, e: Node<'_>) -> Option<i128> {
    eval(ctx, e, 0)
}

fn eval(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> Option<i128> {
    if depth > 16 {
        return None;
    }
    let e = strip_parens(e);
    match e.kind() {
        "integer_literal" => {
            let v = int_value(ctx, e)?;
            match literal_suffix(ctx, e) {
                Some(s) => cast(v, s).filter(|c| *c == v),
                None => Some(v),
            }
        }
        "unary_expression" => {
            let (op, inner) = crate::helpers::unary(e)?;
            let v = eval(ctx, inner, depth + 1)?;
            match op {
                "-" => v.checked_neg(),
                _ => None,
            }
        }
        "binary_expression" => {
            let (l, r) = crate::helpers::operands(e)?;
            let (a, b) = (eval(ctx, l, depth + 1)?, eval(ctx, r, depth + 1)?);
            match crate::helpers::binary_op(e)? {
                "+" => a.checked_add(b),
                "-" => a.checked_sub(b),
                "*" => a.checked_mul(b),
                "/" => a.checked_div(b),
                "%" => a.checked_rem(b),
                "<<" => u32::try_from(b).ok().filter(|s| *s < 127).and_then(|s| a.checked_mul(1i128 << s)),
                ">>" => u32::try_from(b).ok().filter(|s| *s < 127).map(|s| a >> s),
                "|" => Some(a | b),
                "&" => Some(a & b),
                "^" => Some(a ^ b),
                _ => None,
            }
        }
        "type_cast_expression" => {
            let v = eval(ctx, e.child_by_field_name("value")?, depth + 1)?;
            let ty = e.child_by_field_name("type")?;
            cast(v, ctx.text(ty))
        }
        "scoped_identifier" => {
            let p = path_text(ctx, e);
            let ty = p.strip_prefix("std::").or_else(|| p.strip_prefix("core::")).unwrap_or(&p);
            let (t, c) = ty.split_once("::")?;
            let (bits, signed) = int_width(t)?;
            match c {
                "MAX" => match (bits, signed) {
                    (128, true) => Some(i128::MAX),
                    (128, false) => None,
                    (b, true) => Some((1i128 << (b - 1)) - 1),
                    (b, false) => Some((1i128 << b) - 1),
                },
                "MIN" => Some(match (bits, signed) {
                    (128, true) => i128::MIN,
                    (b, true) => -(1i128 << (b - 1)),
                    _ => 0,
                }),
                "BITS" => Some(bits as i128),
                _ => None,
            }
        }
        "identifier" => {
            let name = ctx.text(e);
            let mut found = None;
            for &n in &ctx.nodes {
                if n.kind() == "const_item" && n.child_by_field_name("name").is_some_and(|id| ctx.text(id) == name) {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(n);
                }
            }
            let c = found?;
            let ty = c.child_by_field_name("type")?;
            let v = eval(ctx, c.child_by_field_name("value")?, depth + 1)?;
            cast(v, ctx.text(ty)).filter(|c| *c == v)
        }
        _ => None,
    }
}

// ---- format strings --------------------------------------------------------------------------

/// The argument a format placeholder refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatArg {
    Index(usize),
    Name(String),
}

/// A placeholder of a format string: its argument and formatting trait (`""` Display, `"?"`
/// Debug, `"x"` LowerHex...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    pub arg: FormatArg,
    pub debug: bool,
    pub display: bool,
}

/// Placeholders of a format string (`{{`/`}}` escapes skipped), with implicit positions resolved
/// (`{:.*}` takes the precision from the next position first). `None` when malformed.
pub fn placeholders(s: &str) -> Option<Vec<Placeholder>> {
    let mut out = Vec::new();
    let mut next = 0usize;
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' if b.get(i + 1) == Some(&b'{') => i += 2,
            b'}' if b.get(i + 1) == Some(&b'}') => i += 2,
            b'{' => {
                let end = i + s[i..].find('}')?;
                let inner = &s[i + 1..end];
                let (arg, spec) = inner.split_once(':').unwrap_or((inner, ""));
                let arg = arg.trim();
                if spec.contains(".*") {
                    next += 1;
                }
                let arg = if arg.is_empty() {
                    next += 1;
                    FormatArg::Index(next - 1)
                } else if let Ok(n) = arg.parse::<usize>() {
                    FormatArg::Index(n)
                } else {
                    FormatArg::Name(arg.to_string())
                };
                let last = spec.chars().last();
                let debug = last == Some('?');
                let display = !debug && !last.is_some_and(|c| c.is_ascii_alphabetic());
                out.push(Placeholder { arg, debug, display });
                i = end + 1;
            }
            _ => i += 1,
        }
    }
    Some(out)
}

/// Top-level arguments of a macro invocation's token tree, split at commas: the tokens and
/// nested token trees of each.
pub fn macro_args<'t>(mac: Node<'t>) -> Vec<Vec<Node<'t>>> {
    let mut c = mac.walk();
    let Some(tt) = mac.children(&mut c).find(|n| n.kind() == "token_tree") else { return Vec::new() };
    let mut c = tt.walk();
    let children: Vec<Node<'t>> = tt.children(&mut c).collect();
    let inner = if children.len() >= 2 { &children[1..children.len() - 1] } else { &[][..] };
    let mut out: Vec<Vec<Node<'t>>> = vec![Vec::new()];
    for &n in inner {
        if matches!(n.kind(), "line_comment" | "block_comment") {
            continue;
        }
        if n.kind() == "," {
            out.push(Vec::new());
        } else {
            out.last_mut().unwrap().push(n);
        }
    }
    if out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

/// Position of the format string among a std formatting macro's arguments.
pub fn format_string_position(name: &str) -> Option<usize> {
    Some(match name {
        "format" | "format_args" | "print" | "println" | "eprint" | "eprintln" | "panic" | "unreachable" | "todo"
        | "unimplemented" => 0,
        "write" | "writeln" | "assert" | "debug_assert" => 1,
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => 2,
        _ => return None,
    })
}

/// Last segment of a macro invocation's path when it is `name`, `std::name` or `core::name`.
pub fn std_macro_name<'t>(ctx: &Ctx<'t>, mac: Node<'t>) -> Option<&'t str> {
    let m = mac.child_by_field_name("macro")?;
    let t = ctx.text(m);
    let name = last_segment(t);
    let prefix = t.strip_suffix(name).unwrap_or("").trim_start_matches("::");
    matches!(prefix, "" | "std::" | "core::" | "alloc::").then_some(name)
}

/// Char column of a byte offset (rustc's `CharPos` column).
pub fn char_col(src: &str, byte: usize) -> usize {
    let start = src[..byte].rfind('\n').map_or(0, |i| i + 1);
    src[start..byte].chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::with_ctx;

    #[test]
    fn format_placeholders() {
        let p = placeholders("{} {:?} {0:#x} {name} {:.*} {{}} {self:>5}").unwrap();
        let args: Vec<FormatArg> = p.iter().map(|p| p.arg.clone()).collect();
        assert_eq!(
            args,
            vec![
                FormatArg::Index(0),
                FormatArg::Index(1),
                FormatArg::Index(0),
                FormatArg::Name("name".into()),
                FormatArg::Index(3),
                FormatArg::Name("self".into()),
            ]
        );
        let traits: Vec<(bool, bool)> = p.iter().map(|p| (p.display, p.debug)).collect();
        assert_eq!(
            traits,
            vec![(true, false), (false, true), (false, false), (true, false), (true, false), (true, false)]
        );
    }

    #[test]
    fn constants() {
        with_ctx(
            "const BIG: usize = 1 << 40;\nconst NEG: i8 = -1;\nfn f() { [0x1_0000_0000, u32::MAX as usize + 1, -1i32 as usize, isize::MIN, BIG, NEG as u8, (2 * 3) | 1, x]; }",
            |ctx| {
                let arr = ctx.nodes.iter().find(|n| n.kind() == "array_expression").unwrap();
                let vals: Vec<Option<i128>> = named(*arr).into_iter().map(|e| const_int(ctx, e)).collect();
                assert_eq!(
                    vals,
                    vec![
                        Some(0x1_0000_0000),
                        Some(0x1_0000_0000),
                        Some(u64::MAX as i128),
                        Some(i64::MIN as i128),
                        Some(1 << 40),
                        Some(255),
                        Some(7),
                        None
                    ]
                );
            },
        );
    }

    #[test]
    fn attribute_lists() {
        with_ctx("#[allow(clippy::x, reason = \"a, b\")]\n#[doc = \"x\"]\nuse a::b;", |ctx| {
            let attrs: Vec<_> = ctx.nodes.iter().filter(|n| n.kind() == "attribute_item").copied().collect();
            assert_eq!(
                attribute_list(ctx, attrs[0]),
                Some(vec!["clippy::x".to_string(), "reason=\"a, b\"".to_string()])
            );
            assert_eq!(attribute_list(ctx, attrs[1]), None);
            assert_eq!(entry_path("reason=\"a\""), "reason");
            assert_eq!(allowed_clippy_lints(ctx, attrs[0]), vec!["x".to_string()]);
        });
    }
}
