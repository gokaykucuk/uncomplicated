//! Standard outputs should not be used directly to log anything (`clippy::print_stdout`).
//!
//! `print!` and `println!` invocations (bare or `std::`-qualified). Like Clippy, build scripts
//! are skipped; so are files that define or import their own `print`/`println` macros or are
//! `#![no_std]`. Invocations inside other macros' arguments are not visible.
use std::cell::Cell;

use crate::helpers_api::{in_cfg_test_statement, is_build_script};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

thread_local! {
    /// Whether the file being analyzed on this thread is skipped (set by `run_once`).
    static SKIP_FILE: Cell<bool> = const { Cell::new(false) };
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["macro_invocation"]
    }

    fn run_once(&self, ctx: &Ctx<'_>) {
        // Examples print by design (and `cargo clippy` lints them only with `--examples`).
        let example = ctx.file.path.split(['/', '\\']).any(|c| c == "examples");
        let skip = example || is_build_script(ctx.file.path) || defines_print_macros(ctx.src) || is_no_std(ctx);
        SKIP_FILE.with(|s| s.set(skip));
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if SKIP_FILE.with(Cell::get) {
            return;
        }
        let Some(m) = node.child_by_field_name("macro") else { return };
        if !ctx.text(m).ends_with("print") && !ctx.text(m).ends_with("println") {
            return;
        }
        let path = path_text(ctx, m);
        let name = last_segment(&path);
        if !matches!(name, "print" | "println") {
            return;
        }
        let resolved = resolve(ctx, &path);
        if (resolved == name || resolved == format!("std::{name}")) && !in_cfg_test_statement(ctx, node) {
            ctx.report(node, message("S106"));
        }
    }
}

/// `macro_rules! print` or `macro_rules! println` in the file.
fn defines_print_macros(src: &str) -> bool {
    memchr::memmem::find_iter(src.as_bytes(), b"macro_rules!").any(|i| {
        let rest = src[i + "macro_rules!".len()..].trim_start();
        let name: &str = &rest[..rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len())];
        matches!(name, "print" | "println")
    })
}

/// `#![no_std]` (unconditional) on the file.
fn is_no_std(ctx: &Ctx<'_>) -> bool {
    let mut c = ctx.root.walk();
    ctx.root
        .named_children(&mut c)
        .filter(|n| n.kind() == "inner_attribute_item")
        .any(|a| ctx.text(a).chars().filter(|c| !c.is_whitespace()).collect::<String>() == "#![no_std]")
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn print_stdout() {
        check(
            "S106",
            r#"
fn f() {
    println!("x"); // Noncompliant {{Use a logging framework to log this message to the console.}}
    print!("x"); // Noncompliant
    std::println!("x"); // Noncompliant
    ::std::print!("x"); // Noncompliant
    println!( // Noncompliant
        "multi",
    );
    let s = if true { println!() } else { () }; // Noncompliant
    eprintln!("x");
    eprint!("x");
    log::info!("x");
    my::println!("x");
    let v = format!("{}", 1);
    writeln!(out, "x");
    vec![println!("z")]; // macro arguments are opaque
    #[cfg(test)]
    println!("only in tests");
    #[cfg(debug_assertions)]
    println!("debug"); // Noncompliant
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() { println!("in tests"); }
}
"#,
        );
        check(
            "S106",
            r#"
macro_rules! println { ($($t:tt)*) => {} }
fn f() { println!("x"); }
"#,
        );
        check("S106", "#![no_std]\nfn f() { println!(\"x\"); }\n");
        check("S106", "use crate::console::println;\nfn f() { println!(\"x\"); }\n");
    }
}
