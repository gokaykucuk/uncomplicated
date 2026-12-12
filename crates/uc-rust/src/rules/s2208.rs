//! Wildcard imports should not be used (Clippy `wildcard_imports`).
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["use_wildcard"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        // Clippy skips test crates (`cargo clippy --tests`): `#[cfg(test)]` code is never linted.
        if ctx.file.is_test || ctx.in_test_code(node) || is_test_module(ctx, node) {
            return;
        }
        // Path segments: those of enclosing `a::{...}` lists, then the wildcard's own.
        let mut segments: Vec<String> = Vec::new();
        let mut decl = None;
        for a in ctx.ancestors(node) {
            match a.kind() {
                "scoped_use_list" => {
                    if let Some(p) = a.child_by_field_name("path") {
                        let mut s: Vec<String> = path_text(ctx, p).split("::").map(str::to_string).collect();
                        s.append(&mut segments);
                        segments = s;
                    }
                }
                "use_declaration" => {
                    decl = Some(a);
                    break;
                }
                "use_list" => {}
                _ => return,
            }
        }
        let Some(decl) = decl else { return };
        if let Some(p) = named(node).first() {
            segments.extend(path_text(ctx, *p).split("::").map(str::to_string));
        }
        segments.retain(|s| !s.is_empty());
        let Some(last) = segments.last() else { return };
        // Preludes are meant to be glob-imported.
        if segments.iter().any(|s| s.contains("prelude")) {
            return;
        }
        // Enum variants (`use Enum::*`) are `enum_glob_use`; enums are CamelCase, modules aren't
        // (except the Windows API crates' `windows::Win32::Foundation`).
        let windows_api = matches!(segments[0].as_str(), "windows" | "windows_sys")
            && segments.get(1).is_some_and(|s| matches!(s.as_str(), "Win32" | "Wdk"));
        if (last.starts_with(|c: char| c.is_uppercase()) && !windows_api) || is_enum(ctx, last) {
            return;
        }
        // Only private imports: re-exports are an API choice.
        if !is_private(ctx, decl) {
            return;
        }
        ctx.report(node, message("S2208"));
    }
}

/// Test modules the syntax can't tie to `#[cfg(test)]`: a `tests.rs`/`foo_tests.rs` file
/// (declared with `#[cfg(test)] mod tests;` elsewhere), or a module named `test`/`tests`.
fn is_test_module(ctx: &Ctx<'_>, node: Nd<'_>) -> bool {
    let file = ctx.file.path.rsplit(['/', '\\']).next().unwrap_or("");
    let stem = file.strip_suffix(".rs").unwrap_or(file);
    matches!(stem, "test" | "tests")
        || stem.ends_with("_test")
        || stem.ends_with("_tests")
        || ctx.ancestors(node).any(|a| {
            a.kind() == "mod_item"
                && a.child_by_field_name("name").is_some_and(|n| matches!(ctx.text(n), "test" | "tests"))
        })
}

fn is_enum(ctx: &Ctx<'_>, name: &str) -> bool {
    ctx.nodes
        .iter()
        .any(|n| n.kind() == "enum_item" && n.child_by_field_name("name").is_some_and(|id| ctx.text(id) == name))
}

/// Whether a `use` is visible to its module only: no visibility, `pub(self)`, or `pub(crate)`
/// at the root of a crate.
fn is_private(ctx: &Ctx<'_>, decl: Nd<'_>) -> bool {
    let mut c = decl.walk();
    let Some(vis) = decl.children(&mut c).find(|ch| ch.kind() == "visibility_modifier") else { return true };
    let v: String = ctx.text(vis).chars().filter(|c| !c.is_whitespace()).collect();
    match v.as_str() {
        "pub(self)" | "pub(inself)" => true,
        "pub(crate)" | "pub(incrate)" => {
            let root = ctx.parent(decl).is_some_and(|p| p.kind() == "source_file");
            let file = ctx.file.path.rsplit(['/', '\\']).next().unwrap_or("");
            root && matches!(file, "lib.rs" | "main.rs")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn wildcard_imports() {
        check(
            "S2208",
            r#"
use a::*; // Noncompliant {{Replace this wildcard import with specific imports.}}
use a::b::{*}; // Noncompliant
use a::b::{c, d::*}; // Noncompliant
use std::{
    ops::*, // Noncompliant
    rc::Rc,
};
use super::*; // Noncompliant
use crate::*; // Noncompliant
use a::b::prelude::*;
use a::my_prelude_x::*;
use std::io::prelude::{*};
use a::E::*;
use windows::Win32::Foundation::*; // Noncompliant
use windows_sys::Win32::{Foundation::*, System::Threading::*}; // Noncompliant 2
use self::Kind::*;
use self::kind::*; // Noncompliant
use self::lower_enum::*;
pub use std::collections::*;
pub(crate) use std::cmp::*;
pub(super) use std::hash::*;
pub(self) use std::fmt::*; // Noncompliant
use a::b::c;
fn body() {
    use std::mem::*; // Noncompliant
}
mod inner {
    pub(crate) use std::fmt::*;
    use std::io::*; // Noncompliant
}
enum lower_enum { A }
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::*;
}
#[allow(clippy::wildcard_imports)]
use std::any::*;
#[macro_rules_attribute::apply(each_provider)]
mod tests {
    use super::super::*;
}
"#,
        );
    }

    #[test]
    fn test_files_are_skipped() {
        let res = run("S2208", "use super::*;\n");
        assert_eq!(res.issues.len(), 1);
        let rules = crate::RustRules::new(|m| (m.key == "S2208").then(Default::default));
        for path in ["src/tests.rs", "src/parser_tests.rs", "src/a/hash_test.rs"] {
            let res = crate::analyze(path, "use super::*;\n", false, &rules, &crate::FileOptions::default());
            assert!(res.issues.is_empty(), "{path}");
        }
        let res = crate::analyze(
            "tests/it.rs",
            "use super::*;\n",
            true,
            &crate::RustRules::new(|m| (m.key == "S2208").then(Default::default)),
            &crate::FileOptions::default(),
        );
        assert!(res.issues.is_empty());
    }
}
