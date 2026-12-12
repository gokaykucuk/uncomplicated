//! Inline vector literals should be preferred to chains of insertions (Clippy
//! `vec_init_then_push`).
//!
//! `let mut v = Vec::new();` (or `vec![]`, `Vec::default()`, `Vec::with_capacity(<constant>)`,
//! `Default::default()` with a `Vec` type, or the assignment `v = Vec::new();`) immediately
//! followed by `v.push(..);` statements. Like Clippy: with a capacity, there must be at least as
//! many pushes as the capacity; when the vector is extended later (a mutating method, `&mut v`),
//! more than 3 pushes (or than the capacity) are needed. A method we can't classify counts as a
//! possible extension. Clippy's single-slot search is mirrored: a nested block inside a
//! statement or the block's tail expression abandons the search.
use crate::helpers_std::{Std, const_int, type_std};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Init {
    /// `Vec::new()`, `vec![]`, `Vec::default()`, `Default::default()`.
    Default,
    /// `Vec::with_capacity(n)` with a constant `n`.
    Capacity(i128),
}

struct Searcher<'t> {
    name: &'t str,
    /// The `let` or the assignment that created the vector.
    start: Nd<'t>,
    init: Init,
    found: u32,
    last_push: Nd<'t>,
}

/// How the initializer creates a vector (`None`: not a new vector, or a non-constant capacity).
fn init_kind(ctx: &Ctx<'_>, init: Nd<'_>, let_ty: Option<Nd<'_>>) -> Option<Init> {
    let init = strip_parens(init);
    match init.kind() {
        "macro_invocation" => {
            let tt = init
                .child_by_field_name("macro")
                .and_then(|_| named(init).into_iter().find(|c| c.kind() == "token_tree"))?;
            (macro_name(ctx, init) == Some("vec") && named(tt).is_empty() && is_std(&resolve(ctx, "Vec"), "vec::Vec"))
                .then_some(Init::Default)
        }
        "call_expression" => {
            let path = call_path(ctx, init)?;
            let args = call_args(init);
            if is_std(&path, "vec::Vec::new") || is_std(&path, "vec::Vec::default") {
                return args.is_empty().then_some(Init::Default);
            }
            if is_std(&path, "vec::Vec::with_capacity") && args.len() == 1 {
                return const_int(ctx, args[0], false).map(Init::Capacity);
            }
            if is_std(&path, "default::Default::default")
                && args.is_empty()
                && let_ty.and_then(|t| type_std(ctx, t)).is_some_and(|t| t.std == Std::Vec && t.refs == 0)
            {
                return Some(Init::Default);
            }
            None
        }
        _ => None,
    }
}

/// `name.push(x);` (exactly one argument).
fn is_push(ctx: &Ctx<'_>, stmt: Nd<'_>, name: &str) -> bool {
    let Some(e) = statement_expr(stmt) else { return false };
    let Some(m) = method_call(ctx, strip_parens(e)) else { return false };
    m.name == "push" && m.args.len() == 1 && m.turbofish.is_none() && {
        let r = strip_parens(m.receiver);
        r.kind() == "identifier" && ctx.text(r) == name
    }
}

/// Macros whose expansion has no block (`vec![..]`, `write!(..)`); other macros may have one
/// (`format!` and `println!` do).
const BLOCKLESS_MACROS: &[&str] = &[
    "vec",
    "format_args",
    "concat",
    "stringify",
    "line",
    "column",
    "file",
    "env",
    "option_env",
    "include_str",
    "include_bytes",
    "matches",
    "write",
    "writeln",
    "cfg",
];

/// Whether the subtree contains a block (Clippy's visitor resets its search on every block).
fn has_block(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    let blocky = |d: Nd<'_>| match d.kind() {
        "block" => true,
        "macro_invocation" => !macro_name(ctx, d).is_some_and(|m| BLOCKLESS_MACROS.contains(&m)),
        _ => false,
    };
    blocky(n) || ctx.descendants(n).any(blocky)
}

/// Classifies a method call on the vector: `true` if it may extend it.
fn extends(name: &str) -> bool {
    VEC_MUT.contains(&name) || !VEC_OTHER.contains(&name)
}

/// Whether a use of the vector inside a macro's tokens may extend it: `write!(v, ..)`, `&mut v`,
/// `v.<method>(..)` with a mutating method, or any use in a macro not known to only read.
fn extends_in_macro(ctx: &Ctx<'_>, id: Nd<'_>) -> bool {
    let Some(mac) = ctx.ancestors(id).find(|a| a.kind() == "macro_invocation") else { return true };
    let name = macro_name(ctx, mac).unwrap_or("");
    if !READ_MACROS.contains(&name) {
        return true;
    }
    let prev = id.prev_sibling();
    if prev.is_some_and(|p| p.kind() == "mutable_specifier" || ctx.text(p) == "mut") {
        return true;
    }
    let next = id.next_sibling();
    if next.is_some_and(|n| n.kind() == ".")
        && let Some(method) = next.and_then(|n| n.next_sibling())
        && method.kind() == "identifier"
        && method.next_sibling().is_some_and(|a| a.kind() == "token_tree" && ctx.text(a).starts_with('('))
    {
        return extends(ctx.text(method));
    }
    false
}

/// Methods of `Vec` (or traits it implements) taking `&mut self`: a later call extends or
/// mutates the vector itself (slice methods like `sort` don't count, as in Clippy).
const VEC_MUT: &[&str] = &[
    "push",
    "pop",
    "insert",
    "remove",
    "swap_remove",
    "truncate",
    "resize",
    "resize_with",
    "extend",
    "extend_from_slice",
    "extend_from_within",
    "append",
    "clear",
    "dedup",
    "dedup_by",
    "dedup_by_key",
    "drain",
    "retain",
    "retain_mut",
    "reserve",
    "reserve_exact",
    "try_reserve",
    "try_reserve_exact",
    "shrink_to_fit",
    "shrink_to",
    "split_off",
    "splice",
    "set_len",
    "as_mut_ptr",
    "as_mut_slice",
    "spare_capacity_mut",
    "push_within_capacity",
    "extract_if",
    "pop_if",
    "as_mut",
    "borrow_mut",
    "deref_mut",
    "write",
    "write_all",
    "write_fmt",
    "flush",
];

/// Methods that read the vector, consume it or mutate it as a slice.
const VEC_OTHER: &[&str] = &[
    "len",
    "is_empty",
    "capacity",
    "iter",
    "iter_mut",
    "into_iter",
    "first",
    "last",
    "first_mut",
    "last_mut",
    "get",
    "get_mut",
    "contains",
    "as_slice",
    "as_ptr",
    "clone",
    "to_vec",
    "to_owned",
    "into_boxed_slice",
    "join",
    "concat",
    "starts_with",
    "ends_with",
    "binary_search",
    "binary_search_by",
    "binary_search_by_key",
    "windows",
    "chunks",
    "chunks_exact",
    "chunks_mut",
    "rchunks",
    "split_first",
    "split_last",
    "split_at",
    "split_at_mut",
    "is_sorted",
    "sort",
    "sort_by",
    "sort_by_key",
    "sort_unstable",
    "sort_unstable_by",
    "sort_unstable_by_key",
    "sort_by_cached_key",
    "reverse",
    "swap",
    "fill",
    "fill_with",
    "copy_from_slice",
    "clone_from_slice",
    "rotate_left",
    "rotate_right",
    "as_ref",
    "borrow",
    "eq",
    "ne",
    "hash",
    "cmp",
    "partial_cmp",
    "into",
    "leak",
    "repeat",
    "to_ascii_uppercase",
    "to_ascii_lowercase",
];

/// Macros that only read their arguments.
const READ_MACROS: &[&str] = &[
    "println",
    "print",
    "eprintln",
    "eprint",
    "format",
    "format_args",
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "panic",
    "dbg",
    "trace",
    "debug",
    "info",
    "warn",
    "error",
];

/// Whether the vector is extended after the last push (Clippy's `ControlFlow::Break(true)`);
/// an assignment of the variable first means it isn't.
fn extended_later(ctx: &Ctx<'_>, s: &Searcher<'_>) -> bool {
    let decl = match s.start.kind() {
        "let_declaration" => Some(s.start),
        _ => scope::lookup(ctx, s.name, s.start).map(|b| b.decl),
    };
    let Some(decl) = decl else { return true };
    let scope_node =
        ctx.ancestors(decl).find(|a| a.kind() == "block").or_else(|| ctx.enclosing_function(decl)).unwrap_or(ctx.root);
    let after = s.last_push.end_byte();
    for id in ctx.descendants(scope_node) {
        if id.start_byte() < after || id.kind() != "identifier" || ctx.text(id) != s.name {
            continue;
        }
        let Some(p) = ctx.parent(id) else { continue };
        if p.kind() == "token_tree" {
            if extends_in_macro(ctx, id) {
                return true;
            }
            continue;
        }
        if scope::binding_of(ctx, id).map(|b| b.decl) != Some(decl) {
            continue;
        }
        match p.kind() {
            "reference_expression" => {
                let mut c = p.walk();
                if p.children(&mut c).any(|ch| ch.kind() == "mutable_specifier") {
                    return true;
                }
            }
            "assignment_expression" if p.child_by_field_name("left") == Some(id) => return false,
            "field_expression" if p.child_by_field_name("value") == Some(id) => {
                if let Some(call) = ctx.parent(p).filter(|c| c.kind() == "call_expression")
                    && let Some(m) = method_call(ctx, call)
                    && m.receiver == id
                    && extends(m.name)
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn display(ctx: &Ctx<'_>, s: Searcher<'_>) {
    let required = match s.init {
        _ if s.found == 0 => return,
        Init::Capacity(c) if c > s.found as i128 => return,
        Init::Capacity(c) => c,
        Init::Default => 3,
    };
    if (s.found as i128) <= required && extended_later(ctx, &s) {
        return;
    }
    let span = Span::new(s.start.start_byte() as u32, s.last_push.end_byte() as u32);
    ctx.report_span(span, message("S7089"));
}

/// `let mut v = <new vec>;`
fn searcher_of_let<'t>(ctx: &Ctx<'t>, stmt: Nd<'t>) -> Option<Searcher<'t>> {
    let mut c = stmt.walk();
    let is_mut = stmt.children(&mut c).any(|ch| ch.kind() == "mutable_specifier");
    let pat = stmt.child_by_field_name("pattern")?;
    if !is_mut || pat.kind() != "identifier" || stmt.child_by_field_name("alternative").is_some() {
        return None;
    }
    let init = init_kind(ctx, stmt.child_by_field_name("value")?, stmt.child_by_field_name("type"))?;
    Some(Searcher { name: ctx.text(pat), start: stmt, init, found: 0, last_push: stmt })
}

/// `v = <new vec>;` on a local variable.
fn searcher_of_assign<'t>(ctx: &Ctx<'t>, stmt: Nd<'t>) -> Option<Searcher<'t>> {
    let e = strip_parens(statement_expr(stmt)?);
    if e.kind() != "assignment_expression" {
        return None;
    }
    let left = e.child_by_field_name("left")?;
    if left.kind() != "identifier" {
        return None;
    }
    scope::binding_of(ctx, left)?;
    let init = init_kind(ctx, e.child_by_field_name("right")?, None)?;
    Some(Searcher { name: ctx.text(left), start: e, init, found: 0, last_push: stmt })
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["block"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let items = block_items(node);
        // The block's value: a tail expression, or a final block-like expression statement
        // without `;` (`if c { .. }`), which rustc also treats as the tail.
        let tail = block_tail(node).or_else(|| {
            items.last().copied().filter(|l| l.kind() == "expression_statement" && !ctx.text(*l).ends_with(';'))
        });
        let mut searcher: Option<Searcher<'_>> = None;
        for stmt in items {
            if Some(stmt) == tail {
                // Walking the tail: a nested block resets the search.
                if searcher.is_some() && has_block(ctx, stmt) {
                    searcher = None;
                }
                break;
            }
            if stmt.kind() == "empty_statement" {
                continue;
            }
            if let Some(mut s) = searcher.take() {
                if is_push(ctx, stmt, s.name) {
                    s.found += 1;
                    s.last_push = stmt;
                    searcher = Some(s);
                } else {
                    display(ctx, s);
                }
            }
            if searcher.is_none() {
                searcher = match stmt.kind() {
                    "let_declaration" => searcher_of_let(ctx, stmt),
                    "expression_statement" => searcher_of_assign(ctx, stmt),
                    _ => None,
                };
                if searcher.is_some() {
                    continue;
                }
            }
            if searcher.is_some() && has_block(ctx, stmt) {
                searcher = None;
            }
        }
        if let Some(s) = searcher {
            display(ctx, s);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn vec_init_then_push() {
        check(
            "S7089",
            r#"
fn take(v: Vec<u8>) {}
fn take_mut(v: &mut Vec<u8>) {}

fn a1() {
    let mut v = Vec::new(); // Noncompliant {{Use a vector literal to initialize the vector.}}
    v.push(1);
    v.push(2);
    take(v);
}
fn a3() {
    let mut v = Vec::new(); // Noncompliant
    v.push(1);
    v.push(2);
    v.push(3);
    v.push(4);
    v.extend([4]);
}
fn a4() {
    let mut v = Vec::with_capacity(2); // Noncompliant
    v.push(1);
    v.push(2);
}
fn a7() {
    let mut v: Vec<u8> = vec![]; // Noncompliant
    v.push(1);
    let x = v.len();
}
fn a8() {
    let mut v: Vec<u8> = Default::default(); // Noncompliant
    v.push(1);
}
fn a9() {
    let mut v: Vec<u8>;
    v = Vec::new(); // Noncompliant
    v.push(1);
}
fn a12() {
    let mut v = Vec::new(); // Noncompliant
    v.push(1);
    v.sort();
}
fn a14() {
    let mut v = Vec::default(); // Noncompliant
    v.push(1u8);
    v.push(2);
    v[0] = 3;
    let z = v.iter().count();
}
fn a17() {
    let mut v = Vec::new(); // Noncompliant
    v.push(1u8);
    v = Vec::new(); // Noncompliant
    v.push(2);
}
fn a18() {
    let mut v = Vec::new(); // Noncompliant
    v.push(1u8);
    let w = &v;
    println!("{:?}", v);
    take(v);
}
fn a20() -> Vec<u8> {
    let mut v = Vec::new(); // Noncompliant
    v.push(1u8);
    v
}
fn a23() {
    let mut v = std::vec::Vec::<u8>::new(); // Noncompliant
    v.push(1u8);
}
fn a27() {
    let mut v = Vec::new(); // Noncompliant
    v.push(1u8);
    v.iter_mut();
}
fn m2() {
    let mut v = Vec::new(); // Noncompliant
    v.push(vec![1]);
    v.push(vec![2]);
}
fn m3() {
    let mut v = Vec::new(); // Noncompliant
    v.push(1);
    println!("x");
}
fn m4() {
    let mut v: Vec<String> = Vec::new(); // Noncompliant
    v.push("a".into());
    assert_eq!(v.len(), 1);
}
fn m6() {
    let mut v = Vec::new(); // Noncompliant
    v.push(1);
    v.push(2);
    v.push(3);
    v.push(4);
    let x = 1;
}
"#,
        );
    }

    #[test]
    fn compliant() {
        check(
            "S7089",
            r#"
const CAP: usize = 1;

fn a2() {
    let mut v = Vec::new();
    v.push(1);
    v.push(2);
    v.push(3);
    v.extend([4]);
}
fn a5() {
    let mut v = Vec::with_capacity(3);
    v.push(1);
    v.push(2);
}
fn a6(n: usize) {
    let mut v = Vec::with_capacity(n);
    v.push(1);
}
fn a10() {
    let mut v = Vec::new();
    let y = 1;
    v.push(1);
}
fn a11() {
    let mut v = Vec::new();
    v.push(1);
    take_mut(&mut v);
}
fn a13() {
    let mut v = Vec::new();
    v.push({ 1 });
}
fn a15(c: bool) {
    let mut v = Vec::new();
    v.push(1u8);
    if c { v.push(2); }
}
fn a16() {
    let mut v = Vec::<u8>::new();
    v.push(1);
    for x in &mut v {}
}
fn a19() {
    let mut v = Vec::new();
    v.push(1u8)
}
fn a21() {
    let mut v = Vec::new();
    v.push(1u8);
    v.push(2u8);
    let c = || v.push(3);
}
fn a24() {
    let mut v = Vec::with_capacity(CAP);
    v.push(1u8);
}
fn a25() {
    let mut v = Vec::new();
    v.push(1u8);
    v.retain(|x| *x > 0);
}
fn a26() {
    let mut v = Vec::new();
    v.push(1u8);
    v.as_mut_slice();
}
fn unknown_method() {
    let mut v = Vec::new();
    v.push(1u8);
    v.frobnicate();
}
fn write_later() {
    let mut v = Vec::new();
    v.push(1u8);
    write!(v, "x");
}
fn m1() {
    let mut v = Vec::new();
    v.push(format!("a"));
    v.push(format!("b"));
}
fn m5() {
    let mut v = Vec::new();
    v.push(1);
    v.push(2);
    v.push(3);
    v.push(4);
    v.push({ 5 });
}
fn m9() {
    let mut v = Vec::new();
    v.push(1);
    let w = v.clone();
    v.extend(w);
}
fn pop_in_assert() {
    let mut v = Vec::new();
    v.push(1);
    assert!(v.pop().is_some());
}
fn tail_block(c: bool) -> u8 {
    let mut v = Vec::new();
    v.push(1u8);
    if c { 1 } else { 2 }
}
fn not_mut() {
    let v = Vec::new();
    v.push(1u8);
}
fn other_vec(w: &mut Vec<u8>) {
    let mut v = Vec::new();
    w.push(1u8);
    v.push(1u8);
}
fn not_a_vec() {
    let mut v = VecDeque::new();
    v.push(1u8);
    let mut w = vec![1];
    w.push(2);
}
"#,
        );
    }
}
