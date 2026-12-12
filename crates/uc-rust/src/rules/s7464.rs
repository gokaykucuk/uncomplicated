//! Infinite iterators should be finished off with a terminating operation (Clippy
//! `infinite_iter`).
//!
//! Clippy's analysis is syntactic: an iterator is infinite when built from `a..`,
//! `iter::repeat(x)` or `.cycle()` through adapters that keep it infinite (`map`, `filter`,
//! `zip` with another infinite iterator, `chain`...), and it is consumed by an operation that
//! never returns (`count`, `sum`, `fold`, `for_each`, `max`, `collect` into a std collection,
//! `last` when the iterator isn't double-ended). Possibly infinite iterations (`take_while`,
//! `find`...) belong to `maybe_infinite_iter`, which has no Sonar key.
use crate::helpers_std::range_parts;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fin {
    Infinite,
    Maybe,
    Finite,
}

use Fin::{Finite, Infinite, Maybe};

impl Fin {
    fn and(self, b: Self) -> Self {
        match (self, b) {
            (Finite, _) | (_, Finite) => Finite,
            (Maybe, _) | (_, Maybe) => Maybe,
            _ => Infinite,
        }
    }

    fn or(self, b: Self) -> Self {
        match (self, b) {
            (Infinite, _) | (_, Infinite) => Infinite,
            (Maybe, _) | (_, Maybe) => Maybe,
            _ => Finite,
        }
    }
}

#[derive(Clone, Copy)]
enum Heuristic {
    Always,
    First,
    Any,
    All,
}

/// Clippy's table: (method, argument count, heuristic, upper bound). The argument counts are
/// Clippy's, including its quirks (`peekable`, `inspect` and `skip_while` never match).
const HEURISTICS: &[(&str, usize, Heuristic, Fin)] = &[
    ("zip", 1, Heuristic::All, Infinite),
    ("chain", 1, Heuristic::Any, Infinite),
    ("cycle", 0, Heuristic::Always, Infinite),
    ("map", 1, Heuristic::First, Infinite),
    ("by_ref", 0, Heuristic::First, Infinite),
    ("cloned", 0, Heuristic::First, Infinite),
    ("rev", 0, Heuristic::First, Infinite),
    ("inspect", 0, Heuristic::First, Infinite),
    ("enumerate", 0, Heuristic::First, Infinite),
    ("peekable", 1, Heuristic::First, Infinite),
    ("fuse", 0, Heuristic::First, Infinite),
    ("skip", 1, Heuristic::First, Infinite),
    ("skip_while", 0, Heuristic::First, Infinite),
    ("filter", 1, Heuristic::First, Infinite),
    ("filter_map", 1, Heuristic::First, Infinite),
    ("flat_map", 1, Heuristic::First, Infinite),
    ("unzip", 0, Heuristic::First, Infinite),
    ("take_while", 1, Heuristic::First, Maybe),
    ("scan", 2, Heuristic::First, Maybe),
];

/// Operations that always exhaust their iterator: (method, argument count).
const COMPLETING: &[(&str, usize)] = &[
    ("count", 0),
    ("fold", 2),
    ("for_each", 1),
    ("partition", 1),
    ("max", 0),
    ("max_by", 1),
    ("max_by_key", 1),
    ("min", 0),
    ("min_by", 1),
    ("min_by_key", 1),
    ("sum", 0),
    ("product", 0),
];

/// Collections `collect` exhausts the iterator into.
const COLLECTIONS: &[&str] = &[
    "collections::BinaryHeap",
    "collections::BTreeMap",
    "collections::BTreeSet",
    "collections::HashMap",
    "collections::HashSet",
    "collections::LinkedList",
    "vec::Vec",
    "collections::VecDeque",
];

/// Finiteness of an iterator expression, and whether it may be double-ended (`repeat` is).
fn finiteness(ctx: &Ctx<'_>, e: Nd<'_>, de: &mut bool, depth: u32) -> Fin {
    if depth > 32 {
        return Finite;
    }
    let e = strip_parens(e);
    match e.kind() {
        "call_expression" => {
            if let Some(m) = method_call(ctx, e) {
                let n = m.args.len();
                for &(name, len, h, cap) in HEURISTICS {
                    if m.name == name && n == len {
                        let f = match h {
                            Heuristic::Always => Infinite,
                            Heuristic::First => finiteness(ctx, m.receiver, de, depth + 1),
                            Heuristic::Any => {
                                finiteness(ctx, m.receiver, de, depth + 1).or(finiteness(ctx, m.args[0], de, depth + 1))
                            }
                            Heuristic::All => finiteness(ctx, m.receiver, de, depth + 1).and(finiteness(
                                ctx,
                                m.args[0],
                                de,
                                depth + 1,
                            )),
                        };
                        return f.and(cap);
                    }
                }
                return Finite;
            }
            match call_path(ctx, e) {
                Some(p) if is_std(&p, "iter::repeat") => {
                    *de = true;
                    Infinite
                }
                _ => Finite,
            }
        }
        "block" => block_tail(e).map_or(Finite, |t| finiteness(ctx, t, de, depth + 1)),
        "reference_expression" => e.child_by_field_name("value").map_or(Finite, |v| finiteness(ctx, v, de, depth + 1)),
        "range_expression" => match range_parts(ctx, e) {
            Some((Some(_), _, None)) => Infinite,
            _ => Finite,
        },
        _ => Finite,
    }
}

/// Whether `collect` gathers into a std collection: turbofish or the type of the `let` it
/// initializes.
fn collects_into_collection(ctx: &Ctx<'_>, m: &MethodCall<'_>) -> bool {
    let ty = match m.turbofish {
        Some(t) => type_args(t).first().copied(),
        None => ctx
            .parent(m.call)
            .filter(|p| p.kind() == "let_declaration" && p.child_by_field_name("value") == Some(m.call))
            .and_then(|p| p.child_by_field_name("type")),
    };
    let Some(ty) = ty else { return false };
    let base = if ty.kind() == "generic_type" { ty.child_by_field_name("type") } else { Some(ty) };
    let Some(base) = base else { return false };
    let path = resolve(ctx, &path_text(ctx, base));
    COLLECTIONS.iter().any(|c| is_std(&path, c))
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(m) = method_call(ctx, node) else { return };
        let n = m.args.len();
        let mut de = false;
        let infinite = if COMPLETING.iter().any(|&(name, len)| m.name == name && n == len) {
            finiteness(ctx, m.receiver, &mut de, 0) == Infinite
        } else if m.name == "last" && n == 0 {
            // `last` exhausts iterators that aren't double-ended; a `repeat` may be one.
            finiteness(ctx, m.receiver, &mut de, 0) == Infinite && !de
        } else if m.name == "collect" && n == 0 {
            collects_into_collection(ctx, &m) && finiteness(ctx, m.receiver, &mut de, 0) == Infinite
        } else {
            false
        };
        if infinite {
            ctx.report(node, message("S7464"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn infinite() {
        check(
            "S7464",
            r#"
use std::iter;
use std::iter::repeat;
use std::collections::HashMap;

fn f(v: Vec<u8>) {
    let a = (0..).count(); // Noncompliant {{Apply a terminating operation to this infinite iterator.}}
    let b: u32 = (0u32..).map(|x| x * 2).sum(); // Noncompliant
    let c = iter::repeat(1u8).count(); // Noncompliant
    let e = v.iter().cycle().count(); // Noncompliant
    let g: Vec<u8> = (0..).collect(); // Noncompliant
    let h = (0..).collect::<Vec<u8>>(); // Noncompliant
    let i = (0..).zip(1..).count(); // Noncompliant
    let k = (0..).chain(v.iter().copied()).count(); // Noncompliant
    let l = (0..).enumerate().filter(|x| true).map(|x| x).max(); // Noncompliant
    (0..).for_each(|x| {}); // Noncompliant
    let o = (0..).fold(0, |a, b| a + b); // Noncompliant
    let q = std::iter::repeat(3).skip(2).min(); // Noncompliant
    let r = (0..).last(); // Noncompliant
    let s = (&mut (0..)).count(); // Noncompliant
    let t = (0..).by_ref().count(); // Noncompliant
    let u = { 0.. }.count(); // Noncompliant
    let y = (0..).flat_map(|x| 0..).count(); // Noncompliant
    let ab = v.iter().cycle().cloned().count(); // Noncompliant
    let ad = (0..).partition::<Vec<_>, _>(|x| true); // Noncompliant
    let af = (0u8..).map(|x| (x, x)).collect::<HashMap<u8, u8>>(); // Noncompliant
    let ak = (0..) // Noncompliant
        .map(|x| x)
        .fuse()
        .max_by_key(|x| *x);
}

fn ok(v: Vec<u8>, it: impl Iterator<Item = u8>) {
    let d = repeat(1u8).take(3).count();
    let j = (0..).zip(v.iter()).count();
    let m = (0..).take_while(|x| *x < 10).count(); // possibly infinite
    let n = (0..).find(|x| *x > 10); // possibly infinite
    let p = (0..).position(|x| x == 5);
    let w = (0..).peekable().count(); // Clippy's table expects an argument
    let x = (0..).inspect(|x| {}).count();
    let aa = (0..).skip_while(|x| true).count();
    let ag = iter::repeat('a').collect::<String>();
    let ah = (0..).scan(0, |a, b| Some(1)).count();
    let ai = (0..).step_by(2).count();
    let r = (0..10).count();
    let z = repeat(1).last(); // `Repeat` is double-ended
    let i = 0..;
    let c = i.count(); // bindings are not followed
    let e = (..10).count();
    let g = (0..).collect::<Something>();
    let h = it.count();
}
"#,
        );
    }
}
