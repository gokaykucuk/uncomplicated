//! Where Rust code opts out: `#[allow(clippy::lint)]` / `#[expect(...)]` attributes (Clippy users
//! silence lints this way, not with `NOSONAR`), and test code inside source files
//! (`#[cfg(test)] mod tests`, `#[test] fn`), which main-code rules skip.

use tree_sitter::Node;

use crate::Ctx;

/// Outer attributes of an item, nearest last (comments between them are skipped).
pub fn outer_attributes<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    let mut cur = n.prev_sibling();
    while let Some(p) = cur {
        match p.kind() {
            "attribute_item" => out.push(p),
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        cur = p.prev_sibling();
    }
    // Attributes that are children of the node itself (match arms, field initializers).
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        if ch.kind() == "attribute_item" {
            out.push(ch);
        } else if !matches!(ch.kind(), "line_comment" | "block_comment") {
            break;
        }
    }
    out.reverse();
    out
}

/// Text of an attribute without whitespace: `#[cfg(test)]` → `cfg(test)`.
pub fn attribute_body(ctx: &Ctx<'_>, attr_item: Node<'_>) -> String {
    let attr = attr_item.named_child(0).filter(|a| a.kind() == "attribute").unwrap_or(attr_item);
    ctx.text(attr).chars().filter(|c| !c.is_whitespace()).collect()
}

/// Path of an attribute (`tokio::test` for `#[tokio::test(flavor = "x")]`).
pub fn attribute_path<'t>(ctx: &Ctx<'t>, attr_item: Node<'t>) -> &'t str {
    let Some(attr) = attr_item.named_child(0).filter(|a| a.kind() == "attribute") else { return "" };
    attr.named_child(0).map_or("", |p| ctx.text(p))
}

fn is_cfg_test(body: &str) -> bool {
    // `cfg(test)`, `cfg(all(test, feature = "x"))`; not `cfg(not(test))`.
    body.starts_with("cfg(")
        && !body.contains("not(")
        && body.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|t| t == "test")
}

fn is_test_fn_attr(path: &str) -> bool {
    let last = path.rsplit("::").next().unwrap_or(path);
    matches!(last, "test" | "rstest" | "bench" | "test_case" | "quickcheck" | "proptest")
}

/// Byte ranges of test code: `#[cfg(test)]` modules (and any item under `#[cfg(test)]`),
/// `#[test]`-like functions, and the whole file under an inner `#![cfg(test)]`.
pub fn test_ranges(ctx: &Ctx<'_>) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &n in &ctx.nodes {
        match n.kind() {
            "inner_attribute_item" => {
                if is_cfg_test(&attribute_body(ctx, n)) {
                    let scope = n
                        .parent()
                        .map_or(ctx.root, |p| if p.kind() == "declaration_list" { p.parent().unwrap_or(p) } else { p });
                    out.push((scope.start_byte(), scope.end_byte()));
                }
            }
            "mod_item"
            | "function_item"
            | "impl_item"
            | "use_declaration"
            | "struct_item"
            | "enum_item"
            | "const_item"
            | "static_item"
            | "macro_invocation"
            | "trait_item"
            | "expression_statement"
            | "let_declaration" => {
                let attrs = outer_attributes(n);
                let test = attrs.iter().any(|a| {
                    is_cfg_test(&attribute_body(ctx, *a))
                        || (n.kind() == "function_item" && is_test_fn_attr(attribute_path(ctx, *a)))
                });
                if test {
                    let start = attrs.first().map_or(n.start_byte(), |a| a.start_byte());
                    out.push((start, n.end_byte()));
                }
            }
            _ => {}
        }
    }
    out.sort_unstable();
    // Drop ranges nested in others.
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(out.len());
    for r in out {
        if merged.last().is_some_and(|l| r.1 <= l.1) {
            continue;
        }
        merged.push(r);
    }
    merged
}

/// A region where Clippy lints are allowed: byte range and lint name (or group, or `all`),
/// without the `clippy::` prefix.
#[derive(Debug, Clone)]
pub struct Allow {
    pub start: usize,
    pub end: usize,
    pub lint: String,
}

/// `clippy::x` names inside `allow(...)`, `expect(...)` and `cfg_attr(..., allow(...))` of a
/// whitespace-free attribute body.
pub fn allowed_names(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    // Find each `allow(` / `expect(` group and collect its `clippy::` names.
    while let Some(i) = ["allow(", "expect("].iter().filter_map(|k| rest.find(k).map(|i| (i, k.len()))).min() {
        let (at, len) = i;
        // Must be at the start or after `,` / `(` (not part of another identifier).
        let ok = at == 0 || matches!(rest.as_bytes()[at - 1], b',' | b'(');
        let inner = &rest[at + len..];
        let mut depth = 1usize;
        let mut end = inner.len();
        for (j, ch) in inner.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = j;
                        break;
                    }
                }
                _ => {}
            }
        }
        if ok {
            for part in inner[..end].split(',') {
                if let Some(name) = part.strip_prefix("clippy::") {
                    let name: String = name.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                    if !name.is_empty() {
                        out.push(name);
                    }
                }
            }
        }
        rest = &inner[end.min(inner.len())..];
    }
    out
}

/// Regions covered by `allow`/`expect` attributes naming Clippy lints.
pub fn allows(ctx: &Ctx<'_>) -> Vec<Allow> {
    let mut out = Vec::new();
    if !ctx.src.contains("clippy::") {
        return out;
    }
    for &n in &ctx.nodes {
        let inner = match n.kind() {
            "attribute_item" => false,
            "inner_attribute_item" => true,
            _ => continue,
        };
        let body = attribute_body(ctx, n);
        if !body.contains("clippy::") {
            continue;
        }
        let names = allowed_names(&body);
        if names.is_empty() {
            continue;
        }
        let (start, end) = if inner {
            let scope = n
                .parent()
                .map_or(ctx.root, |p| if p.kind() == "declaration_list" { p.parent().unwrap_or(p) } else { p });
            (scope.start_byte(), scope.end_byte())
        } else {
            match n.parent() {
                Some(p) if matches!(p.kind(), "match_arm" | "field_initializer" | "shorthand_field_initializer") => {
                    (p.start_byte(), p.end_byte())
                }
                _ => {
                    let mut target = n.next_sibling();
                    while let Some(t) = target {
                        if matches!(t.kind(), "attribute_item" | "line_comment" | "block_comment") || !t.is_named() {
                            target = t.next_sibling();
                        } else {
                            break;
                        }
                    }
                    // An item's lint levels apply to all its attributes, those before this one too.
                    let mut first = n;
                    while let Some(p) = first.prev_sibling()
                        && matches!(p.kind(), "attribute_item" | "line_comment" | "block_comment")
                    {
                        first = p;
                    }
                    match target {
                        Some(t) => (first.start_byte(), t.end_byte()),
                        None => (first.start_byte(), n.end_byte()),
                    }
                }
            }
        };
        for lint in names {
            out.push(Allow { start, end, lint });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::allowed_names;

    #[test]
    fn names() {
        assert_eq!(allowed_names("allow(clippy::eq_op,dead_code)"), vec!["eq_op"]);
        assert_eq!(allowed_names("expect(clippy::all)"), vec!["all"]);
        assert_eq!(
            allowed_names("cfg_attr(feature=\"x\",allow(clippy::pedantic,clippy::eq_op))"),
            vec!["pedantic", "eq_op"]
        );
        assert!(allowed_names("deny(clippy::eq_op)").is_empty());
        assert!(allowed_names("disallow(clippy::eq_op)").is_empty());
    }
}
