//! `splitn` should not be used with a limit of 0 or 1 (Clippy `suspicious_splitn`).
//!
//! `splitn`, `rsplitn`, `splitn_mut` and `rsplitn_mut` of `str` and slices with a constant count
//! of 0 or 1. The receiver must be known to be a string or a slice (a literal, a typed binding,
//! a `Vec`...), or the pattern a char or string literal (`str` patterns). Empty string and
//! array literals are ignored, like Clippy does.
use crate::helpers_std::{Std, const_int, expr_std, is_str_pattern_literal};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(m) = method_call(ctx, node) else { return };
        if !matches!(m.name, "splitn" | "rsplitn" | "splitn_mut" | "rsplitn_mut") || m.args.len() != 2 {
            return;
        }
        if !matches!(const_int(ctx, m.args[0], true), Some(0 | 1)) {
            return;
        }
        let recv = strip_parens(m.receiver);
        // Clippy ignores empty literals: `"".splitn(1, ..)`, `[].splitn(1, ..)`.
        if string_value(ctx, recv).is_some_and(|s| s.is_empty())
            || (recv.kind() == "array_expression" && named(recv).is_empty())
        {
            return;
        }
        let mutable = m.name.ends_with("_mut");
        let known = expr_std(ctx, recv).is_some_and(|t| {
            if mutable {
                matches!(t.std, Std::Vec | Std::Slice | Std::Array)
            } else {
                t.std.is_string() || t.std.is_sequence()
            }
        });
        if known || (!mutable && is_str_pattern_literal(m.args[1])) {
            ctx.report(node, message("S7430"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn splitn() {
        check(
            "S7430",
            r#"
struct My;
impl My {
    fn splitn(&self, n: usize, c: char) -> usize { 0 }
}

const ONE: usize = 1;

fn f(s: &str, st: String, sl: &[u8], v: Vec<u8>, mut vm: Vec<u8>, x: Thing) {
    let a = s.splitn(1, ':'); // Noncompliant {{Use `splitn` with at least two splits.}}
    let b = s.splitn(0, ':'); // Noncompliant
    let d = st.splitn(1, ","); // Noncompliant
    let e = sl.splitn(1, |x| *x == 0); // Noncompliant
    let f = v.splitn(0, |x| *x == 0); // Noncompliant
    let g = s.rsplitn(1, ':'); // Noncompliant
    let i = "abc".splitn(1, ':'); // Noncompliant
    let k = vm.splitn_mut(1, |x| *x == 0); // Noncompliant
    let l = [1, 2].splitn(1, |x| *x == 0); // Noncompliant
    let m = s.splitn(ONE, ':'); // Noncompliant
    let n = s.splitn(1usize, ':'); // Noncompliant
    let o = s.splitn(1 + 0, ':'); // Noncompliant
    let p = x.splitn(1, ':'); // Noncompliant
    let q = x
        .name
        .splitn(1, '='); // Noncompliant@-2
}

fn ok(s: &str, x: Thing, n: usize) {
    let c = s.splitn(2, ':');
    let h = "".splitn(1, ':');
    let j = My.splitn(1, x);
    let k = x.splitn(1, |c| c == 0);
    let l = s.splitn(n, ':');
    let m = [].splitn(1, |x: &u8| *x == 0);
}
"#,
        );
    }
}
