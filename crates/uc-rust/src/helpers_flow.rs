//! Helpers for rules about control flow, statements and loops: `if` chains, statements and their
//! semicolons, match arms, syntactic expression equality (Clippy's `SpanlessEq`) and the little
//! type knowledge the syntax gives (primitive operands, types without drop glue).

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::Ctx;
use crate::helpers::{
    FLOAT_TYPES, INT_TYPES, block_tail, first_named, int_value, literal_suffix, macro_name, named, self_param,
    strip_parens,
};
use crate::scope;

// ---- if chains -------------------------------------------------------------------------------

/// Whether an `if_expression` is the `else if` of another `if`.
pub fn is_else_if(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    n.kind() == "if_expression" && ctx.parent(n).is_some_and(|p| p.kind() == "else_clause")
}

/// The conditions and blocks of an `if` / `else if` chain, and its final `else` block.
pub struct IfChain<'t> {
    /// Conditions (`let_condition` / `let_chain` for `if let`).
    pub conds: Vec<Node<'t>>,
    /// The block of each condition.
    pub blocks: Vec<Node<'t>>,
    pub else_block: Option<Node<'t>>,
}

pub fn if_chain(n: Node<'_>) -> IfChain<'_> {
    let mut chain = IfChain { conds: Vec::new(), blocks: Vec::new(), else_block: None };
    let mut cur = Some(n);
    while let Some(ifx) = cur.take() {
        let (Some(cond), Some(block)) = (ifx.child_by_field_name("condition"), ifx.child_by_field_name("consequence"))
        else {
            break;
        };
        chain.conds.push(cond);
        chain.blocks.push(block);
        if let Some(alt) = ifx.child_by_field_name("alternative").and_then(first_named) {
            match alt.kind() {
                "if_expression" => cur = Some(alt),
                "block" => chain.else_block = Some(alt),
                _ => {}
            }
        }
    }
    chain
}

// ---- statements ------------------------------------------------------------------------------

/// Expressions that end with a block and need no `;` to be a statement.
pub fn is_block_like(n: Node<'_>) -> bool {
    matches!(
        n.kind(),
        "block"
            | "unsafe_block"
            | "async_block"
            | "const_block"
            | "gen_block"
            | "try_block"
            | "if_expression"
            | "match_expression"
            | "loop_expression"
            | "while_expression"
            | "for_expression"
    )
}

/// Whether an `expression_statement` contains its own trailing `;`.
pub fn has_own_semicolon(stmt: Node<'_>) -> bool {
    stmt.child(stmt.child_count().saturating_sub(1)).is_some_and(|c| c.kind() == ";")
}

/// The `;` after a block-like expression statement (`if a {};`): tree-sitter makes it an
/// `empty_statement` sibling; rustc makes it part of the statement.
pub fn semicolon_after<'t>(stmt: Node<'t>) -> Option<Node<'t>> {
    if stmt.kind() != "expression_statement" || has_own_semicolon(stmt) {
        return None;
    }
    let mut next = stmt.next_sibling();
    while let Some(n) = next {
        match n.kind() {
            "line_comment" | "block_comment" => next = n.next_sibling(),
            "empty_statement" => return Some(n),
            _ => return None,
        }
    }
    None
}

/// The expression of a statement that ends with `;` (rustc's `StmtKind::Semi`), and the end of
/// the statement.
pub fn semi_statement<'t>(stmt: Node<'t>) -> Option<(Node<'t>, usize)> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let expr = first_named(stmt)?;
    if has_own_semicolon(stmt) {
        return Some((expr, stmt.end_byte()));
    }
    semicolon_after(stmt).map(|s| (expr, s.end_byte()))
}

/// Whether a statement has outer attributes (`#[allow(..)] if a {};`).
pub fn has_attributes(n: Node<'_>) -> bool {
    let mut cur = n.prev_sibling();
    while let Some(p) = cur {
        match p.kind() {
            "attribute_item" => return true,
            "line_comment" | "block_comment" => cur = p.prev_sibling(),
            _ => return false,
        }
    }
    false
}

/// The tail expression of a block (its value), block-like ones included: tree-sitter wraps a
/// final `if`/`match`/`{}`... without `;` in an `expression_statement`, rustc makes it the tail.
/// Returns the statement node in that case (`tail_expr` gives the expression).
pub fn block_value(block: Node<'_>) -> Option<Node<'_>> {
    if let Some(t) = block_tail(block) {
        return Some(t);
    }
    let last = *named(block).last()?;
    (last.kind() == "expression_statement" && !has_own_semicolon(last) && first_named(last).is_some_and(is_block_like))
        .then_some(last)
}

/// The expression of a tail as `block_value` returns it.
pub fn tail_expr(tail: Node<'_>) -> Node<'_> {
    if tail.kind() == "expression_statement" { first_named(tail).unwrap_or(tail) } else { tail }
}

/// Statements of a block as rustc sees them (empty statements dropped), and its tail expression.
pub fn stmts_and_tail(block: Node<'_>) -> (Vec<Node<'_>>, Option<Node<'_>>) {
    let tail = block_value(block);
    let stmts = named(block).into_iter().filter(|s| s.kind() != "empty_statement" && Some(*s) != tail).collect();
    (stmts, tail.map(tail_expr))
}

/// Whether there is only whitespace between two nodes.
pub fn only_whitespace_between(ctx: &Ctx<'_>, a: Node<'_>, b: Node<'_>) -> bool {
    ctx.src.get(a.end_byte()..b.start_byte()).is_some_and(|s| s.trim().is_empty())
}

// ---- match arms ------------------------------------------------------------------------------

/// Arms of a `match_expression`.
pub fn match_arms<'t>(m: Node<'t>) -> Vec<Node<'t>> {
    m.child_by_field_name("body")
        .map(|b| named(b).into_iter().filter(|a| a.kind() == "match_arm").collect())
        .unwrap_or_default()
}

/// The pattern of an arm, without its guard (`None` for `_`).
pub fn arm_pattern<'t>(arm: Node<'t>) -> Option<Node<'t>> {
    let mp = arm.child_by_field_name("pattern")?;
    let guard = mp.child_by_field_name("condition");
    named(mp).into_iter().find(|c| Some(*c) != guard)
}

/// Whether a `match` has a `#[cfg]` attribute on an arm (Clippy skips most match lints then).
pub fn arms_have_cfg(ctx: &Ctx<'_>, arms: &[Node<'_>]) -> bool {
    arms.iter().any(|arm| {
        let mut c = arm.walk();
        arm.children(&mut c).any(|a| a.kind() == "attribute_item" && crate::suppress::attribute_path(ctx, a) == "cfg")
    })
}

/// Alternatives of a top-level or-pattern (the pattern itself otherwise).
pub fn alternatives<'t>(p: Node<'t>) -> Vec<Node<'t>> {
    if p.kind() == "or_pattern" { named(p).into_iter().flat_map(alternatives).collect() } else { vec![p] }
}

/// Whether a pattern binds a name (`x`, `x @ ..`, `ref x`, `mut x`, `Some(x)`).
pub fn pattern_binds(ctx: &Ctx<'_>, p: Node<'_>) -> bool {
    !scope::pattern_bindings(ctx, p).is_empty()
}

// ---- names -----------------------------------------------------------------------------------

/// Whether an identifier token (macro arguments included) or `self` inside `n` has one of the
/// names.
pub fn mentions_any(ctx: &Ctx<'_>, n: Node<'_>, names: &FxHashSet<&str>) -> bool {
    !names.is_empty()
        && ctx.tokens_in(n).iter().any(|&t| {
            let t = ctx.nodes[t as usize];
            matches!(t.kind(), "identifier" | "self") && names.contains(ctx.text(t))
        })
}

/// Names bound by a `let` statement, or the identifiers of a pattern.
pub fn bound_names<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Vec<&'t str> {
    let p = if n.kind() == "let_declaration" { n.child_by_field_name("pattern") } else { Some(n) };
    p.map(|p| scope::pattern_bindings(ctx, p).into_iter().map(|b| ctx.text(b)).collect()).unwrap_or_default()
}

/// Names bound by the patterns of `if let` conditions.
pub fn cond_bindings<'t>(ctx: &Ctx<'t>, cond: Node<'t>) -> Vec<&'t str> {
    let mut out = Vec::new();
    for d in std::iter::once(cond).chain(ctx.descendants(cond)) {
        if d.kind() == "let_condition"
            && let Some(p) = d.child_by_field_name("pattern")
        {
            out.extend(bound_names(ctx, p));
        }
    }
    out
}

// ---- syntactic equality ------------------------------------------------------------------------

/// Kinds whose evaluation may have a side effect: Clippy's `eq_expr_value` never finds two of
/// them equal. Macros are opaque, so they count too.
fn is_effectful(kind: &str) -> bool {
    matches!(
        kind,
        "call_expression"
            | "macro_invocation"
            | "assignment_expression"
            | "compound_assignment_expr"
            | "await_expression"
            | "try_expression"
            | "closure_expression"
            | "yield_expression"
    )
}

/// Whether `n` contains a call, macro, assignment, `await`, `?` or closure.
pub fn has_effectful_node(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    is_effectful(n.kind()) || ctx.descendants(n).any(|d| is_effectful(d.kind()))
}

/// Structural equality of two expressions, like Clippy's `SpanlessEq`: parentheses, whitespace
/// and comments are ignored, integer literals compare by value, and `a == b` equals `b == a`
/// (`<` mirrors `>`; `&&` and `||` commute). Names compare by text: the caller makes sure they
/// refer to the same things.
pub fn eq_expr(ctx: &Ctx<'_>, a: Node<'_>, b: Node<'_>) -> bool {
    let (a, b) = (strip_parens(a), strip_parens(b));
    if a.kind() == "binary_expression" && b.kind() == "binary_expression" {
        let (Some(oa), Some(ob)) = (bin_op(a), bin_op(b)) else { return false };
        let (Some(la), Some(ra), Some(lb), Some(rb)) = (
            a.child_by_field_name("left"),
            a.child_by_field_name("right"),
            b.child_by_field_name("left"),
            b.child_by_field_name("right"),
        ) else {
            return false;
        };
        if oa == ob && eq_expr(ctx, la, lb) && eq_expr(ctx, ra, rb) {
            return true;
        }
        let swapped = match oa {
            "==" | "!=" | "&&" | "||" => oa,
            "<" => ">",
            ">" => "<",
            "<=" => ">=",
            ">=" => "<=",
            _ => return false,
        };
        return swapped == ob && eq_expr(ctx, ra, lb) && eq_expr(ctx, la, rb);
    }
    if a.kind() != b.kind() {
        return false;
    }
    if a.kind() == "integer_literal" {
        return int_value(ctx, a).is_some()
            && int_value(ctx, a) == int_value(ctx, b)
            && literal_suffix(ctx, a) == literal_suffix(ctx, b);
    }
    if a.child_count() == 0 || matches!(a.kind(), "string_literal" | "raw_string_literal" | "char_literal") {
        return ctx.text(a) == ctx.text(b);
    }
    let ca = non_trivia_children(a);
    let cb = non_trivia_children(b);
    ca.len() == cb.len() && ca.iter().zip(&cb).all(|(x, y)| eq_expr(ctx, *x, *y))
}

fn bin_op<'t>(n: Node<'t>) -> Option<&'t str> {
    n.child_by_field_name("operator").map(|o| o.kind())
}

fn non_trivia_children(n: Node<'_>) -> Vec<Node<'_>> {
    let mut c = n.walk();
    n.children(&mut c).filter(|c| !matches!(c.kind(), "line_comment" | "block_comment")).collect()
}

// ---- types -------------------------------------------------------------------------------------

/// Primitive scalar types: operators on them are built in, never overloaded.
pub fn is_prim(t: &str) -> bool {
    INT_TYPES.contains(&t) || FLOAT_TYPES.contains(&t) || matches!(t, "bool" | "char" | "{integer}" | "{float}")
}

/// Type of an expression when the syntax tells it: `scope::infer_type`, plus unsuffixed number
/// literals (`{integer}`, `{float}`), comparisons and `&&`/`||` (`bool`), arithmetic and unary
/// operators on primitives, `<int>::MAX`-like constants, and `self` in `&self` methods.
pub fn expr_type(ctx: &Ctx<'_>, e: Node<'_>) -> Option<String> {
    expr_type_depth(ctx, e, 0)
}

fn expr_type_depth(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let e = strip_parens(e);
    match e.kind() {
        "integer_literal" => Some(literal_suffix(ctx, e).unwrap_or("{integer}").to_string()),
        "float_literal" => Some(literal_suffix(ctx, e).unwrap_or("{float}").to_string()),
        "binary_expression" => {
            let op = bin_op(e)?;
            match op {
                "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" => Some("bool".into()),
                _ => {
                    let l = expr_type_depth(ctx, e.child_by_field_name("left")?, depth + 1)?;
                    let r = expr_type_depth(ctx, e.child_by_field_name("right")?, depth + 1)?;
                    if !is_prim(&l) || !is_prim(&r) {
                        return None;
                    }
                    if matches!(op, "<<" | ">>") {
                        return Some(l);
                    }
                    // `{integer}` takes the other side's type.
                    Some(if l.starts_with('{') { r } else { l })
                }
            }
        }
        "unary_expression" => {
            let op = e.child(0)?.kind();
            let inner = first_named(e)?;
            let t = expr_type_depth(ctx, inner, depth + 1)?;
            match op {
                "-" | "!" if is_prim(&t) => Some(t),
                "*" => t.strip_prefix("&mut ").or_else(|| t.strip_prefix('&')).map(str::to_string),
                _ => None,
            }
        }
        "scoped_identifier" => {
            // `i32::MAX`, `f64::EPSILON`, `u8::BITS`.
            let path = e.child_by_field_name("path")?;
            let name = ctx.text(e.child_by_field_name("name")?);
            let ty = ctx.text(path).trim_start_matches("std::").trim_start_matches("core::");
            if is_prim(ty) && name.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                return Some(if name == "BITS" { "u32".into() } else { ty.to_string() });
            }
            None
        }
        "self" => {
            let f = ctx.enclosing_fn_item(e)?;
            let p = self_param(f)?;
            let t = ctx.text(p);
            if t.starts_with("&mut") {
                Some("&mut Self".into())
            } else if t.starts_with('&') {
                Some("&Self".into())
            } else {
                None
            }
        }
        "identifier" => {
            // A declared type keeps its generic arguments (`Vec<u8>`), unlike `infer_type`.
            if let Some(b) = scope::binding_of(ctx, e)
                && let Some(t) = b.ty
            {
                return Some(ctx.text(t).chars().filter(|c| !c.is_whitespace()).collect());
            }
            scope::infer_type(ctx, e)
        }
        _ => scope::infer_type(ctx, e),
    }
}

/// Whether a type (as `expr_type` writes it) certainly has no significant drop: primitives,
/// references, pointers, strings, and std containers of such (their `Drop` only frees memory).
pub fn no_drop_type(t: &str) -> bool {
    let t = t.trim();
    let t = t.strip_prefix("std::").or_else(|| t.strip_prefix("alloc::")).unwrap_or(t);
    if is_prim(t) || t.starts_with('&') || t.starts_with("*const") || t.starts_with("*mut") {
        return true;
    }
    if matches!(t, "String" | "str" | "()" | "&str" | "PathBuf" | "OsString") {
        return true;
    }
    if let Some(inner) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return no_drop_type(split_top(inner, ';').first().copied().unwrap_or(inner));
    }
    if let Some(inner) = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        return split_top(inner, ',').iter().all(|p| p.trim().is_empty() || no_drop_type(p));
    }
    let Some((base, args)) = t.split_once('<') else { return false };
    let Some(args) = args.strip_suffix('>') else { return false };
    let base = base.rsplit("::").next().unwrap_or(base);
    matches!(
        base,
        "Vec" | "Option" | "Box" | "Rc" | "Arc" | "VecDeque" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet"
    ) && split_top(args, ',').iter().all(|a| no_drop_type(a))
}

/// Splits at `sep` outside of `<>`, `()` and `[]`.
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for (i, c) in s.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

// ---- divergence and unit -----------------------------------------------------------------------

/// Macros that never return.
pub fn is_diverging_macro(name: &str) -> bool {
    matches!(name, "panic" | "unreachable" | "todo" | "unimplemented")
}

/// Macros that evaluate to `()`.
fn is_unit_macro(name: &str) -> bool {
    matches!(
        name,
        "println"
            | "print"
            | "eprintln"
            | "eprint"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "trace"
            | "debug"
            | "info"
            | "warn"
            | "error"
    )
}

/// What the type of an expression is, as far as the syntax tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitKind {
    /// `()`.
    Unit,
    /// `!`: `return`, `break`, `continue`, `panic!`...
    Never,
    Unknown,
}

/// Whether an expression is certainly `()` or `!`.
pub fn unit_kind(ctx: &Ctx<'_>, e: Node<'_>) -> UnitKind {
    let e = strip_parens(e);
    match e.kind() {
        "unit_expression"
        | "assignment_expression"
        | "compound_assignment_expr"
        | "for_expression"
        | "while_expression" => UnitKind::Unit,
        "return_expression" | "break_expression" | "continue_expression" => UnitKind::Never,
        "macro_invocation" => match macro_name(ctx, e) {
            Some(m) if is_diverging_macro(m) => UnitKind::Never,
            Some(m) if is_unit_macro(m) => UnitKind::Unit,
            _ => UnitKind::Unknown,
        },
        "block" | "unsafe_block" => {
            let block = if e.kind() == "unsafe_block" { first_named(e) } else { Some(e) };
            block.map_or(UnitKind::Unknown, |b| block_unit_kind(ctx, b))
        }
        "if_expression" => {
            let chain = if_chain(e);
            let Some(els) = chain.else_block else {
                // An `if` without `else` is `()`.
                return UnitKind::Unit;
            };
            combine(chain.blocks.iter().chain(std::iter::once(&els)).map(|b| block_unit_kind(ctx, *b)))
        }
        "match_expression" => {
            let arms = match_arms(e);
            if arms.is_empty() {
                return UnitKind::Never;
            }
            combine(
                arms.iter().map(|a| a.child_by_field_name("value").map_or(UnitKind::Unknown, |v| unit_kind(ctx, v))),
            )
        }
        "loop_expression" => {
            // `loop` without `break` never ends; with `break;` it is `()`.
            let body = e.child_by_field_name("body");
            let breaks: Vec<Node<'_>> = body
                .map(|b| ctx.descendants(b).filter(|d| d.kind() == "break_expression").collect())
                .unwrap_or_default();
            if breaks.is_empty() {
                UnitKind::Never
            } else if breaks.iter().all(|b| named(*b).iter().all(|c| c.kind() == "label")) {
                UnitKind::Unit
            } else {
                UnitKind::Unknown
            }
        }
        _ => UnitKind::Unknown,
    }
}

/// `()` if some branch is `()` and the others `()` or `!`; `!` if all are `!`.
fn combine(kinds: impl Iterator<Item = UnitKind>) -> UnitKind {
    let mut any_unit = false;
    for k in kinds {
        match k {
            UnitKind::Unknown => return UnitKind::Unknown,
            UnitKind::Unit => any_unit = true,
            UnitKind::Never => {}
        }
    }
    if any_unit { UnitKind::Unit } else { UnitKind::Never }
}

/// Type of a block: its tail's, or `!` when a statement diverges, `()` otherwise.
pub fn block_unit_kind(ctx: &Ctx<'_>, block: Node<'_>) -> UnitKind {
    let (stmts, tail) = stmts_and_tail(block);
    if stmts.iter().any(|s| stmt_diverges(ctx, *s)) {
        return UnitKind::Never;
    }
    match tail {
        Some(t) => unit_kind(ctx, t),
        None => UnitKind::Unit,
    }
}

/// Whether a statement certainly diverges (`return;`, `panic!();`, `loop {}`).
pub fn stmt_diverges(ctx: &Ctx<'_>, stmt: Node<'_>) -> bool {
    stmt.kind() == "expression_statement" && first_named(stmt).is_some_and(|e| unit_kind(ctx, e) == UnitKind::Never)
}
