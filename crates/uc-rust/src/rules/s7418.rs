//! Lint attributes should not be used on crate imports (Clippy `useless_attribute`).
use crate::helpers_items::{LINT_LEVELS, attribute_list, entry_path, item_allows};
use crate::prelude::*;
use crate::suppress::{attribute_path, outer_attributes};

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Rustc lints that fire on `use` items themselves.
const USE_LINTS: &[&str] = &[
    "ambiguous_glob_reexports",
    "dead_code",
    "deprecated",
    "deprecated_in_future",
    "exported_private_dependencies",
    "hidden_glob_reexports",
    "unreachable_pub",
    "unused",
    "unused_braces",
    "unused_import_braces",
    "unused_imports",
    "redundant_imports",
];

/// Clippy lints that fire on `use` items themselves.
const USE_CLIPPY_LINTS: &[&str] = &[
    "wildcard_imports",
    "enum_glob_use",
    "redundant_pub_crate",
    "macro_use_imports",
    "unsafe_removed_from_name",
    "module_name_repetitions",
    "single_component_path_imports",
    "disallowed_types",
    "unused_trait_names",
    "allow_attributes",
];

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["use_declaration", "extern_crate_declaration"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let attrs = outer_attributes(node);
        if attrs.is_empty() || item_allows(ctx, node, "S7418") {
            return;
        }
        let is_use = node.kind() == "use_declaration";
        let macro_use = attrs.iter().any(|a| attribute_path(ctx, *a) == "macro_use");
        // Like Clippy, in order: a lint that applies to the item ends the check (attributes
        // before it are still reported).
        for attr in attrs {
            if !LINT_LEVELS.contains(&attribute_path(ctx, attr)) {
                continue;
            }
            let Some(entries) = attribute_list(ctx, attr) else { continue };
            for entry in &entries {
                let path = entry_path(entry);
                if is_use {
                    let segments: Vec<&str> = path.split("::").collect();
                    match segments.as_slice() {
                        [name] if !name.is_empty() => {
                            if USE_LINTS.contains(name) {
                                return;
                            }
                        }
                        ["clippy", name] => {
                            if USE_CLIPPY_LINTS.contains(name) {
                                return;
                            }
                        }
                        // Other tools' lints (`rustdoc::`), literals.
                        _ => return,
                    }
                } else if (path == "unused_imports" && macro_use) || path == "unused_extern_crates" {
                    return;
                }
            }
            ctx.report(attr, message("S7418"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn useless_attribute() {
        check(
            "S7418",
            r#"
#[allow(unused_variables)] // Noncompliant {{Remove this useless lint attribute, or place it on the imported items themselves.}}
use std::fmt;
#[allow(unused_imports)]
use std::io;
#[allow(clippy::wildcard_imports)]
use std::collections::*;
#[allow(clippy::all)]
use std::cmp;
#[allow(clippy::useless_attribute, missing_docs)]
use std::num;
#[deny(missing_docs)] #[allow(unused_imports)] // Noncompliant
use std::hash;
#[allow(unused_imports)] #[deny(missing_docs)]
use std::ops;
#[allow(rustdoc::broken_intra_doc_links)]
use std::rc;
#[allow(non_snake_case, unused)]
use std::sync;
#[warn(clippy::pedantic, // Noncompliant
    clippy::nursery)]
use std::cell;
#[allow(clippy::pedantic, reason = "x")] // Noncompliant
use std::any;
#[expect(non_camel_case_types)] // Noncompliant
use std::borrow;
#[cfg_attr(feature = "x", allow(non_snake_case))]
use std::char;
#[allow(deprecated)]
pub use std::mem;
#[allow(unused_extern_crates)]
extern crate core;
#[allow(non_snake_case)] // Noncompliant
extern crate alloc;
#[macro_use]
#[allow(unused_imports)]
extern crate log;
#[allow(unused_imports)] // Noncompliant
extern crate serde;
fn f() {
    #[allow(non_snake_case)] // Noncompliant
    use std::ptr;
}
#[allow(non_snake_case)]
mod m {}
#[doc(hidden)]
#[allow(missing_docs)] // Noncompliant
pub use std::vec;
#[deny(missing_docs)]
#[allow(clippy::useless_attribute)]
use std::string;
"#,
        );
    }
}
