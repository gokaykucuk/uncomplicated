//! Cognitive complexity for Rust, following sonar-rust: structural increments (+1 plus nesting)
//! for `if`, `while`, `loop`, `for` and `match`; flat increments for `else`, labeled
//! `break`/`continue` and each change of logical operator in a `&&`/`||` sequence. Nested
//! functions and closures add a nesting level.

use tree_sitter::Node;
use uc_core::Span;

use crate::Ctx;
use crate::ctx::span;

#[derive(Debug, Clone, Copy)]
pub struct Increment {
    pub span: Span,
    pub nesting: u32,
}

pub fn total(incs: &[Increment]) -> u32 {
    incs.iter().map(|i| i.nesting + 1).sum()
}

/// The file's increments, computed once (one walk serves S3776 and the file metric).
#[derive(Debug, Default)]
pub struct FileIncrements {
    pub all: Vec<Increment>,
    /// Outermost function items (not nested in another function item): start byte and the
    /// range of their increments in `all` (contiguous: the walk is in source order).
    functions: Vec<(usize, std::ops::Range<usize>)>,
}

impl FileIncrements {
    /// Increments of an outermost function item, including its nested functions and closures.
    pub fn of(&self, func: Node<'_>) -> &[Increment] {
        let start = func.start_byte();
        self.functions
            .binary_search_by_key(&start, |(s, _)| *s)
            .map_or(&[][..], |i| &self.all[self.functions[i].1.clone()])
    }
}

pub fn file_increments<'c>(ctx: &'c Ctx<'_>) -> &'c FileIncrements {
    ctx.cognitive.get_or_init(|| {
        let mut f = FileIncrements::default();
        let mut c = ctx.root.walk();
        walk(&mut c, "", 0, 0, &mut f);
        f
    })
}

/// Increments of a function item, including nested functions and closures.
pub fn increments(_ctx: &Ctx<'_>, func: Node<'_>) -> Vec<Increment> {
    let mut f = FileIncrements::default();
    let mut c = func.walk();
    walk(&mut c, "", 0, 0, &mut f);
    f.all
}

/// File-level cognitive complexity.
pub fn file_complexity(ctx: &Ctx<'_>) -> u32 {
    total(&file_increments(ctx).all)
}

fn kw(n: Node<'_>) -> Span {
    n.child(0).map_or_else(|| span(n), span)
}

fn is_logical(n: Node<'_>) -> bool {
    n.kind() == "binary_expression"
        && n.child_by_field_name("operator").is_some_and(|o| matches!(o.kind(), "&&" | "||"))
}

/// Operators of a `&&`/`||` sequence, in source order (parenthesized operands are separate).
fn flatten<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
    if let Some(l) = n.child_by_field_name("left").filter(|l| is_logical(*l)) {
        flatten(l, out);
    }
    if let Some(op) = n.child_by_field_name("operator") {
        out.push(op);
    }
    if let Some(r) = n.child_by_field_name("right").filter(|r| is_logical(*r)) {
        flatten(r, out);
    }
}

/// `nesting` is the level of the cursor's node itself and `fns` the number of enclosing function
/// items. Function items reset nesting at the top level; nested ones add a level, like closures.
fn walk<'t>(c: &mut tree_sitter::TreeCursor<'t>, parent: &str, nesting: u32, fns: u32, f: &mut FileIncrements) {
    let n = c.node();
    let kind = n.kind();
    let out = &mut f.all;
    let mut inner = nesting;
    let mut inner_fns = fns;
    match kind {
        "function_item" => {
            inner = if fns > 0 { nesting + 1 } else { 0 };
            inner_fns = fns + 1;
        }
        "if_expression" => {
            if parent != "else_clause" {
                out.push(Increment { span: kw(n), nesting });
                inner = nesting + 1;
            }
            if let Some(alt) = n.child_by_field_name("alternative") {
                out.push(Increment { span: kw(alt), nesting: 0 });
            }
        }
        "while_expression" | "loop_expression" | "for_expression" | "match_expression" => {
            // A labeled loop starts with its label: the keyword follows it.
            let keyword = {
                let mut c = n.walk();
                n.children(&mut c).find(|c| matches!(c.kind(), "while" | "loop" | "for" | "match"))
            };
            out.push(Increment { span: keyword.map_or_else(|| kw(n), span), nesting });
            inner = nesting + 1;
        }
        "break_expression" | "continue_expression" => {
            let mut c = n.walk();
            if n.named_children(&mut c).any(|c| c.kind() == "label") {
                out.push(Increment { span: span(n), nesting: 0 });
            }
        }
        // Only the top of a sequence counts it; nested operators of the same sequence are
        // reached as `left`/`right` children and skipped.
        "binary_expression"
            if is_logical(n) && !(parent == "binary_expression" && n.parent().is_some_and(is_logical)) =>
        {
            let mut ops = Vec::new();
            flatten(n, &mut ops);
            let mut prev: Option<&str> = None;
            while let Some(op) = ops.pop() {
                if prev != Some(op.kind()) {
                    out.push(Increment { span: span(op), nesting: 0 });
                }
                prev = Some(op.kind());
            }
        }
        "closure_expression" => inner = nesting + 1,
        _ => {}
    }
    let first = out.len();
    // Extra nodes (comments, and syntax errors tree-sitter attached as extras) are skipped, as in
    // sonar-rust.
    if c.goto_first_child() {
        loop {
            if !c.node().is_extra() {
                walk(c, kind, inner, inner_fns, f);
            }
            if !c.goto_next_sibling() {
                break;
            }
        }
        c.goto_parent();
    }
    if kind == "function_item" && fns == 0 {
        // Outermost function items don't nest, so their ranges are disjoint and in order.
        f.functions.push((n.start_byte(), first..f.all.len()));
    }
}
