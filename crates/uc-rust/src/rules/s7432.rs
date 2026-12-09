//! Reversed ranges and slices should not be empty (Clippy `reversed_empty_ranges`).
//!
//! `a..b` (`a..=b`) with constant integer bounds and `a >= b` (`a > b`). Used as an index, only
//! reversed ranges are reported (`x[n..n]` is a useful idiom); elsewhere `n..n` is reported only
//! as a `for` loop's iterable, like Clippy does.
use std::cmp::Ordering;

use crate::helpers_std::{const_int, range_parts};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// The node `n` stands for once parentheses around it are removed, and the parent of that.
fn outer<'t>(ctx: &Ctx<'t>, n: Nd<'t>) -> (Nd<'t>, Option<Nd<'t>>) {
    let mut cur = n;
    while let Some(p) = ctx.parent(cur) {
        if p.kind() != "parenthesized_expression" {
            return (cur, Some(p));
        }
        cur = p;
    }
    (cur, None)
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["range_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some((Some(start), op, Some(end))) = range_parts(ctx, node) else { return };
        let (Some(a), Some(b)) = (const_int(ctx, start, true), const_int(ctx, end, true)) else { return };
        let ord = a.cmp(&b);
        let empty = match op {
            ".." => ord != Ordering::Less,
            "..=" => ord == Ordering::Greater,
            _ => false,
        };
        if !empty {
            return;
        }
        let (me, parent) = outer(ctx, node);
        let report = match parent {
            // `x[a..b]`: the range is the index, not the indexed value.
            Some(p) if p.kind() == "index_expression" && named(p).get(1) == Some(&me) => ord != Ordering::Equal,
            Some(p) if p.kind() == "for_expression" && p.child_by_field_name("value") == Some(me) => true,
            _ => ord != Ordering::Equal,
        };
        if report {
            ctx.report(node, message("S7432"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn reversed_ranges() {
        check(
            "S7432",
            r#"
const N: usize = 3;
const M: i32 = 10;

fn f(arr: [u8; 4], s: &str) {
    for i in 10..0 {} // Noncompliant {{Invert the start and end values of the range, and reverse it with `.rev()`.}}
    for i in 5..5 {} // Noncompliant
    for i in (5..5) {} // Noncompliant
    for i in (10..0).rev() {} // Noncompliant
    let d = (10..=0).count(); // Noncompliant
    let g = &arr[3..1]; // Noncompliant
    let i = &s[3..1]; // Noncompliant
    let j = (M..0).count(); // Noncompliant
    let l = (5u8..1).count(); // Noncompliant
    let m = (-1..-5).count(); // tree-sitter-rust parses this as `(-1..) - 5`
    let u = &arr[(3..1)]; // Noncompliant
    let z = (N..2).count(); // Noncompliant
    let ae = (1i64 << 3..2).count(); // Noncompliant
}

fn ok(arr: [u8; 4], n: usize) {
    for i in (5..5).rev() {}
    let c = (3..3).count();
    let e = (0..=0).count();
    let h = &arr[3..3];
    let k = ('z'..'a').count();
    let y = (0..N).count();
    let o = (2.0..1.0).contains(&1.5);
    let p = (n..0).count();
    let q = (1..2).count();
    let r = (5..=5).count();
}
"#,
        );
    }
}
