//! Crate-level facts of a file (`RustSummary`), for checks that pair a `#[derive]` with a manual
//! `impl` that may live in another file of the crate.

use uc_core::summary::{RustAllow, RustDerive, RustImpl, RustMethod, RustModDecl, RustSummary, RustTypeDecl};

use crate::Ctx;
use crate::ctx::span;
use crate::helpers::{derives, fn_params, named, path_text, self_param, type_name};
use crate::suppress::Allow;

pub fn summarize(ctx: &Ctx<'_>, nosonar: Vec<u32>, allows: &[Allow]) -> RustSummary {
    let mut s = RustSummary { nosonar, ..RustSummary::default() };
    let loc = |n| ctx.lines.location(span(n));
    for &n in &ctx.nodes {
        match n.kind() {
            "struct_item" | "enum_item" | "union_item" => {
                let Some(name) = n.child_by_field_name("name") else { continue };
                s.types.push(RustTypeDecl {
                    name: ctx.text(name).to_string(),
                    derives: derives(ctx, n)
                        .into_iter()
                        .map(|(d, at)| RustDerive { name: d.to_string(), loc: loc(at) })
                        .collect(),
                });
            }
            "impl_item" => {
                let Some(ty) = n.child_by_field_name("type") else { continue };
                let self_type = type_name(ctx, ty).to_string();
                let kw = n.children(&mut n.walk()).find(|c| c.kind() == "impl").unwrap_or(n);
                match n.child_by_field_name("trait") {
                    Some(tr) => {
                        let (base, args) = match tr.kind() {
                            "generic_type" => (
                                tr.child_by_field_name("type").unwrap_or(tr),
                                tr.child_by_field_name("type_arguments")
                                    .map(|a| ctx.text(a).chars().filter(|c| !c.is_whitespace()).collect())
                                    .unwrap_or_default(),
                            ),
                            _ => (tr, String::new()),
                        };
                        let p = path_text(ctx, base);
                        s.impls.push(RustImpl {
                            trait_name: crate::helpers::last_segment(&p).to_string(),
                            trait_args: args,
                            self_type,
                            loc: loc(kw),
                        });
                    }
                    None => {
                        let Some(body) = n.child_by_field_name("body") else { continue };
                        for f in named(body) {
                            if f.kind() != "function_item" {
                                continue;
                            }
                            let Some(name) = f.child_by_field_name("name") else { continue };
                            let to_string_like = ctx.text(name) == "to_string"
                                && f.child_by_field_name("type_parameters").is_none()
                                && self_param(f).is_some_and(|p| ctx.text(p).replace(' ', "") == "&self")
                                && fn_params(f).is_empty()
                                && f.child_by_field_name("return_type").is_some_and(|r| type_name(ctx, r) == "String");
                            s.methods.push(RustMethod {
                                self_type: self_type.clone(),
                                name: ctx.text(name).to_string(),
                                to_string_like,
                                loc: loc(name),
                            });
                        }
                    }
                }
            }
            "mod_item" if n.child_by_field_name("body").is_none() => {
                if let Some(paths) = mod_paths(ctx, n) {
                    s.mods.push(RustModDecl { paths, test: ctx.in_test_code(n) });
                }
            }
            "inner_attribute_item" if n.parent().is_some_and(|p| p.kind() == "source_file") => {
                s.file_allows.extend(crate::suppress::allowed_names(&crate::suppress::attribute_body(ctx, n)));
            }
            _ => {}
        }
    }
    for a in allows {
        s.allows.push(RustAllow {
            start_line: ctx.lines.location(uc_core::Span::new(a.start as u32, a.start as u32)).line,
            end_line: ctx.lines.location(uc_core::Span::new(a.end as u32, a.end as u32)).line,
            lint: a.lint.clone(),
        });
    }
    for &(a, b) in ctx.test_ranges() {
        s.test_lines.push((
            ctx.lines.location(uc_core::Span::new(a as u32, a as u32)).line,
            ctx.lines.location(uc_core::Span::new(b as u32, b as u32)).line,
        ));
    }
    s
}

/// Candidate files of an out-of-line module, relative to the analysis root, as rustc looks for
/// them: `#[path = "x.rs"]` relative to the declaring file's directory; otherwise `name.rs` or
/// `name/mod.rs` in the declaring module's directory (the file's directory for `lib.rs`,
/// `main.rs` and `mod.rs`, else a directory named after the file), under any enclosing inline
/// modules.
fn mod_paths(ctx: &Ctx<'_>, n: tree_sitter::Node<'_>) -> Option<Vec<String>> {
    let name = ctx.text(n.child_by_field_name("name")?).trim_start_matches("r#");
    let file = ctx.file.path.replace('\\', "/");
    let (dir, file_name) = file.rsplit_once('/').unwrap_or(("", file.as_str()));
    let stem = file_name.strip_suffix(".rs").unwrap_or(file_name);
    let mut inline: Vec<&str> = ctx
        .ancestors(n)
        .filter(|a| a.kind() == "mod_item")
        .filter_map(|a| a.child_by_field_name("name").map(|m| ctx.text(m)))
        .collect();
    inline.reverse();
    let path_attr = crate::suppress::outer_attributes(n).into_iter().find_map(|a| {
        let body = crate::suppress::attribute_body(ctx, a);
        let v = body.strip_prefix("path=\"")?.strip_suffix('"')?;
        Some(v.to_string())
    });
    let join =
        |parts: &[&str]| normalize(&parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("/"));
    if let Some(p) = path_attr {
        let mut parts = vec![dir];
        parts.extend(inline.iter().copied());
        parts.push(&p);
        return Some(vec![join(&parts)]);
    }
    let mut base = vec![dir];
    if !matches!(stem, "lib" | "main" | "mod") {
        base.push(stem);
    }
    base.extend(inline.iter().copied());
    let file_rs = format!("{name}.rs");
    let mut a = base.clone();
    a.push(&file_rs);
    let mut b = base;
    b.push(name);
    b.push("mod.rs");
    Some(vec![join(&a), join(&b)])
}

/// Resolves `.` and `..` components.
fn normalize(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    out.join("/")
}
