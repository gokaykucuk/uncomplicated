//! Closures of `type Fn(...) -> Ord` should not return the unit type (Clippy
//! `unit_return_expecting_ord`).
//!
//! A closure passed to a method whose key closure must return an `Ord` (or `PartialOrd`) value
//! (`sort_by_key`, `max_by_key`, `binary_search_by_key`, `is_sorted_by_key`, their `itertools`
//! and `rayon` relatives...) that evidently returns `()`: a block ending with a statement, `()`,
//! or a call of a unit function of this file. Blocks that never complete count only before
//! edition 2024 (the never type then falls back to `()`).
use crate::helpers_loops::{Flow, FlowEval, block_value, is_unit_value, method_name, reset_index};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Methods whose key closure must return `Ord`/`PartialOrd` (std slices and iterators,
/// `itertools`, `rayon`).
const KEY_METHODS: &[&str] = &[
    "sort_by_key",
    "sort_unstable_by_key",
    "sort_by_cached_key",
    "select_nth_unstable_by_key",
    "binary_search_by_key",
    "is_sorted_by_key",
    "max_by_key",
    "min_by_key",
    "sorted_by_key",
    "sorted_unstable_by_key",
    "sorted_by_cached_key",
    "k_smallest_by_key",
    "k_largest_by_key",
    "minmax_by_key",
    "position_max_by_key",
    "position_min_by_key",
    "position_minmax_by_key",
    "max_set_by_key",
    "min_set_by_key",
    "par_sort_by_key",
    "par_sort_unstable_by_key",
    "par_sort_by_cached_key",
];

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run_once(&self, _: &Ctx<'_>) {
        reset_index();
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if !method_name(ctx, node).is_some_and(|n| KEY_METHODS.contains(&n)) {
            return;
        }
        let Some(m) = method_call(ctx, node) else { return };
        for arg in &m.args {
            let closure = strip_parens(*arg);
            if closure.kind() == "closure_expression"
                && returns_unit(ctx, closure)
                && let Some(params) = closure.child_by_field_name("parameters")
            {
                let end = closure.child_by_field_name("return_type").unwrap_or(params).end_byte();
                ctx.report_span(Span::new(closure.start_byte() as u32, end as u32), message("S7421"));
            }
        }
    }
}

fn returns_unit(ctx: &Ctx<'_>, closure: Nd<'_>) -> bool {
    if let Some(t) = closure.child_by_field_name("return_type")
        && t.kind() != "unit_type"
    {
        return false;
    }
    if has_child_token(closure, "async") {
        return false;
    }
    let Some(body) = closure.child_by_field_name("body") else { return false };
    if body.kind() != "block" {
        return is_unit_value(ctx, body);
    }
    if block_value(body).is_some() {
        return is_unit_value(ctx, body);
    }
    // A `return` or `?` gives the closure the type of its value.
    if returns_from(ctx, body) {
        return false;
    }
    match FlowEval::new(ctx, None).eval(body) {
        Flow::Normal => true,
        Flow::Diverging => ctx.file.edition.is_some_and(|e| e < 2024),
        Flow::MayContinue => false,
    }
}

fn has_child_token(n: Nd<'_>, kind: &str) -> bool {
    let mut c = n.walk();
    n.children(&mut c).any(|ch| ch.kind() == kind)
}

/// Whether a closure body contains a `return` or `?` of its own (nested closures, async blocks
/// and items excluded).
fn returns_from(ctx: &Ctx<'_>, body: Nd<'_>) -> bool {
    ctx.descendants(body).any(|d| {
        matches!(d.kind(), "return_expression" | "try_expression")
            && ctx
                .ancestors(d)
                .take_while(|a| a.id() != body.id())
                .all(|a| !matches!(a.kind(), "closure_expression" | "async_block" | "function_item"))
    })
}

#[cfg(test)]
mod tests {
    use crate::analyze::ProjectInfo;
    use crate::test_util::*;

    #[test]
    fn unit_keys() {
        check(
            "S7421",
            r#"
fn foo() {}

fn f(mut v: Vec<(i32, i32)>) {
    v.sort_by_key(|x| { x.1; }); // Noncompliant {{Ensure the closure properly returns an `Ord` type or remove any extraneous semi-colons.}}
    v.sort_unstable_by_key(|x| { x.0; }); // Noncompliant
    v.sort_by_cached_key(|x| { x.0; }); // Noncompliant
    let m = v.iter().max_by_key(|x| { x.0; }); // Noncompliant
    let m = v.iter().min_by_key(|x| ()); // Noncompliant
    let m = v.iter().min_by_key(|x| foo()); // Noncompliant
    let r = v.binary_search_by_key(&(), |x| { x.0; }); // Noncompliant
    let s = v.is_sorted_by_key(|x| { x.0; }); // Noncompliant
    v.sort_by_key(|x| -> () { x.0; }); // Noncompliant
    v.sort_by_key(move |x| { x.0; }); // Noncompliant
    v.sort_by_key(|x| { // Noncompliant
        let y = x.0;
        y;
    });
    v.select_nth_unstable_by_key(1, |x| { x.0; }); // Noncompliant
    v.sort_by_key(|x| {}); // Noncompliant

    v.sort_by_key(|x| x.1);
    v.sort_by_key(|x| { return x.0; });
    v.sort_by_key(|x| { panic!(); });
    v.sort_by_key(|x| { m!(x); });
    v.sort_by_key(|x| -> i32 { x.0 });
    v.dedup_by_key(|x| { x.0; });
    v.sort_by(|a, b| { a.0.cmp(&b.0); std::cmp::Ordering::Less });
    let m = v.iter().map(|x| { x.0; });
    v.sort_by_key(key_fn);
    v.sort_by_key(|x| unknown(x));
    v.sort_by_key(|x| { if x.0 > 0 { x.0 } else { x.1 } });
    v.sort_by_key(|x| { match x.0 { _ => 1 } });
    v.sort_by_key(|x| { if x.0 > 0 { foo(); } }); // Noncompliant
}
"#,
        );
    }

    #[test]
    fn diverging_keys_before_2024() {
        let code = r#"
fn f(mut v: Vec<(i32, i32)>) {
    v.sort_by_key(|x| { panic!(); }); // Noncompliant
    v.sort_by_key(|x| { unimplemented!() });
}
"#;
        check_project("S7421", &ProjectInfo { edition: Some(2021), ..Default::default() }, code);
        check_project(
            "S7421",
            &ProjectInfo { edition: Some(2024), ..Default::default() },
            &code.replace("// Noncompliant", ""),
        );
    }
}
