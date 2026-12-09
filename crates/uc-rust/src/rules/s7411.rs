//! Shared code in all branches should be extracted (Clippy `branches_sharing_code`).
//!
//! `if`/`else` chains (with a final `else`) whose blocks all start or all end with the same
//! statements, and `match` expressions in tail position whose arm blocks all end with the same
//! expression. Like Clippy: statements are compared from the start until one differs, changes a
//! variable of the conditions or declares a variable whose drop order may matter; from the end,
//! statements and tails must not use variables declared in the differing part of a branch.
//! Variables bound by `if let` patterns differ in each branch. Chains whose blocks are all the
//! same are reported too (Clippy leaves them to `if_same_then_else` only when that lint is on).
use crate::helpers_flow::{
    block_value, cond_bindings, expr_type, if_chain, is_else_if, is_prim, match_arms, no_drop_type, stmts_and_tail,
};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Whether a `let` certainly binds a value whose drop order doesn't matter (known type without
/// significant drop). Clippy stops at other `let`s.
fn let_without_ordered_drop(ctx: &Ctx<'_>, stmt: Nd<'_>) -> bool {
    if let Some(t) = stmt.child_by_field_name("type") {
        let t: String = ctx.text(t).chars().filter(|c| !c.is_whitespace()).collect();
        return no_drop_type(&t);
    }
    let Some(init) = stmt.child_by_field_name("value") else { return false };
    let init = strip_parens(init);
    if let Some(m) = method_call(ctx, init) {
        // `len()`, `count()` are `usize`, `is_*()` are `bool`.
        if (matches!(m.name, "len" | "count" | "capacity") && m.args.is_empty()) || m.name.starts_with("is_") {
            return true;
        }
    }
    match init.kind() {
        "closure_expression" | "unit_expression" => true,
        _ => expr_type(ctx, init).is_some_and(|t| no_drop_type(&t)),
    }
}

/// Macros that only take references to their arguments (`format_args!`).
fn is_format_macro(name: &str) -> bool {
    matches!(
        name,
        "println"
            | "print"
            | "eprintln"
            | "eprint"
            | "format"
            | "format_args"
            | "panic"
            | "trace"
            | "debug"
            | "info"
            | "warn"
            | "error"
            | "unreachable"
            | "todo"
            | "unimplemented"
    )
}

/// `&self` methods of std types.
fn is_shared_ref_method(name: &str) -> bool {
    name.starts_with("is_")
        || name.starts_with("as_")
        || name.starts_with("to_")
        || matches!(
            name,
            "len"
                | "contains"
                | "contains_key"
                | "get"
                | "iter"
                | "clone"
                | "starts_with"
                | "ends_with"
                | "eq"
                | "ne"
                | "cmp"
                | "partial_cmp"
                | "keys"
                | "values"
                | "first"
                | "last"
                | "chars"
                | "bytes"
                | "lines"
                | "trim"
                | "split"
                | "find"
                | "capacity"
                | "borrow"
                | "display"
        )
}

/// Whether a use of a variable (an identifier token) only reads it through a shared reference or
/// copies it (Clippy's `capture_local_usage(..).is_imm_ref()`), as far as the syntax tells.
fn is_imm_use(ctx: &Ctx<'_>, tok: Nd<'_>, stmt: Nd<'_>) -> bool {
    let copyable =
        |e: Nd<'_>| expr_type(ctx, e).is_some_and(|t| is_prim(&t) || (t.starts_with('&') && !t.starts_with("&mut")));
    // Macro arguments: only formatting macros are known to borrow.
    if let Some(mac) = ctx.ancestors(tok).take_while(|a| *a != stmt).find(|a| a.kind() == "macro_invocation") {
        return macro_name(ctx, mac).is_some_and(is_format_macro);
    }
    let mut cur = tok;
    let mut projected_by_ref = false;
    while let Some(p) = ctx.parent(cur) {
        match p.kind() {
            "parenthesized_expression" => {}
            "field_expression" if p.child_by_field_name("value") == Some(cur) => {
                if let Some(call) = ctx.parent(p).filter(|c| c.child_by_field_name("function") == Some(p)) {
                    // A method call: autoref of the receiver, by the method's `self`.
                    return call.kind() == "call_expression"
                        && p.child_by_field_name("field").is_some_and(|f| is_shared_ref_method(ctx.text(f)));
                }
            }
            "index_expression" if p.named_child(0) == Some(cur) => projected_by_ref = true,
            "unary_expression" if unary(p).is_some_and(|(op, _)| op == "*") => projected_by_ref = true,
            "reference_expression" => {
                let mut c = p.walk();
                return !p.children(&mut c).any(|ch| ch.kind() == "mutable_specifier");
            }
            "assignment_expression" | "compound_assignment_expr" if p.child_by_field_name("left") == Some(cur) => {
                return false;
            }
            "binary_expression" if matches!(binary_op(p), Some("==" | "!=" | "<" | ">" | "<=" | ">=")) => return true,
            _ => return projected_by_ref || copyable(cur),
        }
        cur = p;
    }
    false
}

/// Whether a statement may change or move one of the variables the conditions read.
fn modifies_any(ctx: &Ctx<'_>, stmt: Nd<'_>, locals: &FxHashSet<&str>) -> bool {
    ctx.tokens_in(stmt).iter().any(|&t| {
        let t = ctx.nodes[t as usize];
        matches!(t.kind(), "identifier" | "self") && locals.contains(ctx.text(t)) && !is_imm_use(ctx, t, stmt)
    })
}

/// Variables (locals and parameters, `self`) the conditions read.
fn cond_locals<'t>(ctx: &Ctx<'t>, conds: &[Nd<'t>]) -> FxHashSet<&'t str> {
    let mut out = FxHashSet::default();
    for c in conds {
        for &t in ctx.tokens_in(*c) {
            let t = ctx.nodes[t as usize];
            match t.kind() {
                "self" => {
                    out.insert("self");
                }
                "identifier" if scope::lookup(ctx, ctx.text(t), t).is_some() => {
                    out.insert(ctx.text(t));
                }
                _ => {}
            }
        }
    }
    out
}

fn mentions(ctx: &Ctx<'_>, n: Nd<'_>, names: &FxHashSet<&str>) -> bool {
    crate::helpers_flow::mentions_any(ctx, n, names)
}

fn let_names<'t>(ctx: &Ctx<'t>, stmts: &[Nd<'t>], out: &mut FxHashSet<&'t str>) {
    for s in stmts {
        if s.kind() == "let_declaration" {
            out.extend(crate::helpers_flow::bound_names(ctx, *s));
        }
    }
}

struct Branch<'t> {
    stmts: Vec<Nd<'t>>,
    tail: Option<Nd<'t>>,
}

fn has_attribute_child(block: Nd<'_>) -> bool {
    let mut c = block.walk();
    block.children(&mut c).any(|ch| ch.kind() == "attribute_item")
}

/// Start of the line of `n`, after its indentation (Clippy's `first_line_of_span`).
fn line_start(ctx: &Ctx<'_>, n: Nd<'_>) -> usize {
    let s = n.start_byte();
    let begin = ctx.src[..s].rfind('\n').map_or(0, |i| i + 1);
    begin + ctx.src[begin..s].len() - ctx.src[begin..s].trim_start().len()
}

fn check_if(ctx: &Ctx<'_>, node: Nd<'_>) {
    let chain = if_chain(node);
    let Some(els) = chain.else_block else { return };
    let blocks: Vec<Nd<'_>> = chain.blocks.iter().copied().chain(std::iter::once(els)).collect();
    // `#[cfg]`'d statements may not exist in every branch: their alignment is unknown.
    if blocks.iter().any(|b| has_attribute_child(*b)) {
        return;
    }
    let branches: Vec<Branch<'_>> = blocks
        .iter()
        .map(|b| {
            let (stmts, tail) = stmts_and_tail(*b);
            Branch { stmts, tail }
        })
        .collect();
    let (first, rest) = (&branches[0], &branches[1..]);
    // Names that mean something else in each branch: `if let` bindings.
    let mut outside: FxHashSet<&str> = chain.conds.iter().flat_map(|c| cond_bindings(ctx, *c)).collect();
    let locals = cond_locals(ctx, &chain.conds);

    // Shared statements at the start.
    let mut start = 0;
    let mut ordered_drop = false;
    for (i, &s) in first.stmts.iter().enumerate() {
        if s.kind() == "let_declaration" && !let_without_ordered_drop(ctx, s) {
            ordered_drop = true;
            break;
        }
        let same = !mentions(ctx, s, &outside)
            && rest.iter().all(|b| b.stmts.get(i).is_some_and(|bs| ctx.same_tokens(*bs, s)));
        if !same || modifies_any(ctx, s, &locals) {
            break;
        }
        start = i + 1;
    }

    // Shared statements and tail at the end.
    let mut end: Option<usize> = None;
    let tails_eq = match first.tail {
        Some(t) => rest.iter().all(|b| b.tail.is_some_and(|bt| ctx.same_tokens(bt, t))),
        None => rest.iter().all(|b| b.tail.is_none()),
    };
    if !ordered_drop && tails_eq {
        let avail = first.stmts.len() - start;
        let mut k = 0;
        while k < avail {
            let s = first.stmts[first.stmts.len() - 1 - k];
            let same =
                rest.iter().all(|b| b.stmts.len().checked_sub(k + 1).is_some_and(|j| ctx.same_tokens(b.stmts[j], s)));
            if !same {
                break;
            }
            k += 1;
        }
        // Variables declared before the shared end differ in each branch.
        for b in &branches {
            let from = start.min(b.stmts.len());
            let to = b.stmts.len().saturating_sub(k).max(from);
            let_names(ctx, &b.stmts[from..to], &mut outside);
        }
        let mut len = k;
        for j in 0..k {
            let s = first.stmts[first.stmts.len() - k + j];
            if mentions(ctx, s, &outside) {
                // Not movable: the shared end restarts after it, its variables become branch-local.
                for b in &branches {
                    let from = b.stmts.len() - k;
                    let_names(ctx, &b.stmts[from..=from + j], &mut outside);
                }
                len = k - j - 1;
            }
        }
        if first.tail.is_none_or(|t| !mentions(ctx, t, &outside)) {
            end = Some(len);
        }
    }

    let last = branches.last().unwrap_or(first);
    let span = if start > 0 {
        Span::new(line_start(ctx, node) as u32, first.stmts[start - 1].end_byte() as u32)
    } else {
        let from = match end {
            Some(0) => match last.tail {
                Some(t) => t.start_byte(),
                None => return,
            },
            Some(len) => last.stmts[last.stmts.len() - len].start_byte(),
            None => return,
        };
        Span::new(from as u32, els.end_byte() as u32)
    };
    ctx.report_span(span, message("S7411"));
}

/// The block of a `match` arm value (`{ .. }` or `unsafe { .. }`, not labeled).
fn arm_block(n: Nd<'_>) -> Option<Nd<'_>> {
    let b = match n.kind() {
        "block" => n,
        "unsafe_block" => named(n).into_iter().find(|c| c.kind() == "block")?,
        _ => return None,
    };
    (!named(b).iter().any(|c| c.kind() == "label")).then_some(b)
}

fn check_match(ctx: &Ctx<'_>, node: Nd<'_>) {
    // Only a `match` in tail position can have its shared tail moved after it.
    let Some(mut parent) = ctx.parent(node) else { return };
    let mut at = node;
    if parent.kind() == "expression_statement" {
        at = parent;
        let Some(p) = ctx.parent(parent) else { return };
        parent = p;
    }
    if parent.kind() != "block" || block_value(parent) != Some(at) {
        return;
    }
    let arms = match_arms(node);
    if arms.len() < 2 {
        return;
    }
    let mut branches = Vec::with_capacity(arms.len());
    let mut bound: FxHashSet<&str> = FxHashSet::default();
    for arm in &arms {
        let Some(block) = arm.child_by_field_name("value").and_then(arm_block) else { return };
        if has_attribute_child(block) {
            return;
        }
        let (stmts, tail) = stmts_and_tail(block);
        let Some(tail) = tail else { return };
        if stmts.iter().any(|s| s.kind() == "let_declaration" && !let_without_ordered_drop(ctx, *s)) {
            return;
        }
        if let Some(p) = arm.child_by_field_name("pattern") {
            bound.extend(crate::helpers_flow::bound_names(ctx, p));
        }
        let_names(ctx, &stmts, &mut bound);
        branches.push(Branch { stmts, tail: Some(tail) });
    }
    let Some(first) = branches[0].tail else { return };
    if is_unit(first) || mentions(ctx, first, &bound) || branches.iter().all(|b| b.stmts.is_empty()) {
        return;
    }
    if branches[1..].iter().all(|b| b.tail.is_some_and(|t| ctx.same_tokens(t, first))) {
        ctx.report(node, message("S7411"));
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["if_expression", "match_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if node.kind() == "match_expression" {
            check_match(ctx, node);
        } else if !is_else_if(ctx, node) {
            check_if(ctx, node);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn shared_code() {
        check(
            "S7411",
            r#"
fn f(c: bool, mut x: i32, o: Option<i32>) -> i32 {
    if c { // Noncompliant {{Refactor the code to avoid duplicating logic in multiple branches.}}
        g();
        h(1);
    } else {
        g();
        h(2);
    }
    let v = if c {
        h(1);
        13
    } else {
        h(2);
        13 // Noncompliant
    };
    if c {
        h(1);
        g();
    } else {
        h(2);
        g(); // Noncompliant
    }
    if c { // Noncompliant
        g();
        h(1);
        g();
    } else {
        g();
        h(2);
        g();
    }
    if c { // Noncompliant
        g();
        h(1);
    } else if x > 1 {
        g();
        h(2);
    } else {
        g();
        h(3);
    }
    if c { // Noncompliant
        let y = 1;
        h(y);
    } else {
        let y = 1;
        h(y + 1);
    }
    if c { // Noncompliant
        x += 1;
        g();
    } else {
        x += 1;
        h(1);
    }
    if c { // Noncompliant
        println!("a");
        g();
    } else {
        println!("a");
        h(1);
    }
    if x > 0 { // Noncompliant
        println!("{}", x);
        g();
    } else {
        println!("{}", x);
        h(1);
    }
    if c { g(); 1 } else { h(1); 1 }; // Noncompliant
    // All blocks the same (`if_same_then_else` when that lint is on).
    if c { // Noncompliant
        g();
    } else {
        g();
    }
    if let Some(_) = o { // Noncompliant
        g();
    } else {
        g();
    }

    // No final `else`, nothing shared.
    if c {
        g();
    } else if x > 1 {
        g();
    }
    if c {
        g();
    } else {
        h(1);
    }
    // The shared tail uses variables that differ in each block.
    if c {
        let y = 1;
        h(y)
    } else {
        let y = 2;
        h(y)
    };
    // The shared statement changes a variable of the condition.
    if x > 1 {
        x += 1;
        g();
    } else {
        x += 1;
        h(1);
    }
    // `if let` bindings differ from the variables of the `else` block.
    if let Some(x) = o {
        h(x);
        g();
    } else {
        h(x);
        h(1);
    }
    // A `let` whose drop order may matter.
    if c {
        let guard = lock();
        g();
    } else {
        let guard = lock();
        h(1);
    }
    0
}

fn m1(o: Option<i32>) -> i32 {
    match o { // Noncompliant
        Some(_) => {
            g();
            h(1)
        }
        None => {
            h(2);
            h(1)
        }
    }
}

fn m2(o: Option<i32>) -> Result<(), ()> {
    match o { // Noncompliant
        Some(_) => {
            g();
            Ok(())
        }
        None => unsafe {
            h(1);
            Ok(())
        }
    }
}

fn m3(o: Option<i32>) -> i32 {
    // Not in tail position.
    let r = match o {
        Some(_) => {
            g();
            h(1)
        }
        None => {
            h(2);
            h(1)
        }
    };
    // Tails using arm bindings.
    match o {
        Some(y) => {
            g();
            h(y)
        }
        None => {
            let y = 2;
            h(y)
        }
    }
}

fn m4(o: Option<i32>) -> i32 {
    // An arm that isn't a block, no statements, unit tails.
    match o {
        Some(_) => {
            g();
            h(1)
        }
        None => h(1),
    }
}

fn m5(o: Option<i32>) -> i32 {
    match o {
        Some(_) => { h(1) }
        None => { h(1) }
    }
}

fn m6(o: Option<i32>) {
    match o {
        Some(_) => { g(); () }
        None => { h(1); () }
    }
}

fn m7(o: Option<i32>) -> i32 {
    match o {
        Some(_) => {
            let guard = lock();
            h(1)
        }
        None => {
            h(2);
            h(1)
        }
    }
}
"#,
        );
    }
}
