//! Accessing an array element should not trigger a panic (Clippy `out_of_bounds_indexing`).
//!
//! Indexing or slicing an array of known length (array literal, `[T; N]` binding, parameter or
//! struct field) with constant indices that are out of bounds.
use crate::helpers_std::{Std, const_int, expr_std, range_parts};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["index_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let parts = named(node);
        let (Some(&base), Some(&index)) = (parts.first(), parts.get(1)) else { return };
        let index = strip_parens(index);
        // The (cheap) constant index first, the array's length only then.
        let array_len = || {
            let ty = expr_std(ctx, base)?;
            (ty.std == Std::Array).then_some(ty.len)?
        };
        if let Some((start, op, end)) = range_parts(ctx, index) {
            let s = match start {
                Some(e) => const_int(ctx, e, true),
                None => Some(0),
            };
            let e = end.and_then(|e| const_int(ctx, e, true));
            if !(start.is_some() && s.is_some()) && e.is_none() {
                return;
            }
            let Some(size) = array_len() else { return };
            if let (Some(s), Some(e)) = (s, start)
                && s > size
            {
                ctx.report(e, message("S6466"));
                return;
            }
            let (Some(end), Some(v)) = (end, e) else { return };
            let v = if op == "..=" { v + 1 } else { v };
            if v > size {
                ctx.report(end, message("S6466"));
            }
            return;
        }
        if index.kind() == "const_block" {
            return;
        }
        // Only `usize` indices: a literal with another suffix is a type error left to rustc.
        if literal_suffix(ctx, index).is_some_and(|s| s != "usize") {
            return;
        }
        if let Some(i) = const_int(ctx, index, true)
            && array_len().is_some_and(|size| i >= size)
        {
            ctx.report(node, message("S6466"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn out_of_bounds() {
        check(
            "S6466",
            r#"
const N: usize = 3;

struct S {
    buf: [u8; 4],
    v: Vec<u8>,
}

impl S {
    fn g(&self) -> &[u8] {
        &self.buf[2..9] // Noncompliant
    }
    fn h(&self) -> u8 {
        self.buf[1]
    }
}

fn f(v: Vec<u8>, arr: [u8; 4], r: &[u8; 4]) {
    let n = &arr[2..9]; // Noncompliant {{Accessing an array with an out-of-bounds index will cause a runtime panic.}}
    let o = &arr[5..]; // Noncompliant
    let p = &arr[..=4]; // Noncompliant
    let t = &r[..6]; // Noncompliant
    let w = &arr[..N + 2]; // Noncompliant
    let aa = [1, 2, 3];
    let ab = &aa[1..5]; // Noncompliant
    let ac = [0u8; 8];
    let ad = &ac[9..]; // Noncompliant
    let x = [1, 2, 3, 4];
    let y = x[9]; // Noncompliant
    let z = x[N + 1]; // Noncompliant
    let g = &arr[i..9]; // Noncompliant
}

fn ok(v: Vec<u8>, arr: [u8; 4], i: usize) {
    let a = &arr[2..4];
    let b = &arr[4..];
    let c = &arr[..=3];
    let d = &v[2..9];
    let e = arr[3];
    let f = arr[i];
    let h = &arr[..];
}
"#,
        );
    }
}
