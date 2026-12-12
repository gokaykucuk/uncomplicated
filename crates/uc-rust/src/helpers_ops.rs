//! Helpers for rules about operators, literals, comparisons and arithmetic: Clippy's `SpanlessEq`
//! (side-effect-free syntactic equality), constant evaluation of integer expressions (literals and
//! same-file `const` items), Clippy's numeric literal anatomy (`NumericLiteral`), whether a literal
//! is an expression Clippy sees, and test functions.

use std::cell::RefCell;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::Ctx;
use crate::helpers::{FLOAT_TYPES, binary_op, literal_suffix, macro_name, named, operands, strip_parens, unary};
use crate::suppress::{attribute_path, outer_attributes};

// ---- syntactic equality ------------------------------------------------------------------------

/// Kinds Clippy's `eq_expr_value` (`SpanlessEq` denying side effects) never considers equal: calls
/// (including tuple-struct and variant constructors), macros, closures, desugared `?`, `.await`
/// and `for`, assignments, jumps.
fn never_equal(kind: &str) -> bool {
    matches!(
        kind,
        "call_expression"
            | "macro_invocation"
            | "closure_expression"
            | "await_expression"
            | "try_expression"
            | "try_block"
            | "assignment_expression"
            | "compound_assignment_expr"
            | "for_expression"
            | "while_expression"
            | "loop_expression"
            | "async_block"
            | "gen_block"
            | "return_expression"
            | "break_expression"
            | "continue_expression"
            | "yield_expression"
            | "let_condition"
            | "let_chain"
            | "generic_function"
            | "ERROR"
    )
}

/// Comparison operator with swapped operands (`a < b` ≡ `b > a`).
fn swapped_cmp(op: &str) -> Option<&'static str> {
    Some(match op {
        "==" => "==",
        "!=" => "!=",
        "<" => ">",
        ">" => "<",
        "<=" => ">=",
        ">=" => "<=",
        _ => return None,
    })
}

fn is_comment(n: Node<'_>) -> bool {
    matches!(n.kind(), "line_comment" | "block_comment")
}

/// Whether two expressions are the same side-effect-free value, like Clippy's `eq_expr_value`:
/// same tree once parentheses are dropped, no calls, macros, closures, `?`, `.await` or
/// assignments; comparisons also match with swapped operands.
pub fn same_value(ctx: &Ctx<'_>, a: Node<'_>, b: Node<'_>) -> bool {
    let (a, b) = (strip_parens(a), strip_parens(b));
    if a.kind() != b.kind() || never_equal(a.kind()) {
        return false;
    }
    if a.kind() == "binary_expression" {
        let (Some(op_a), Some(op_b), Some((la, ra)), Some((lb, rb))) =
            (binary_op(a), binary_op(b), operands(a), operands(b))
        else {
            return false;
        };
        return (op_a == op_b && same_value(ctx, la, lb) && same_value(ctx, ra, rb))
            || (swapped_cmp(op_a) == Some(op_b) && same_value(ctx, la, rb) && same_value(ctx, ra, lb));
    }
    if a.child_count() == 0 || matches!(a.kind(), "string_literal" | "raw_string_literal" | "char_literal") {
        return ctx.text(a) == ctx.text(b);
    }
    let (mut ca, mut cb) = (a.walk(), b.walk());
    let mut xs = a.children(&mut ca).filter(|c| !is_comment(*c));
    let mut ys = b.children(&mut cb).filter(|c| !is_comment(*c));
    loop {
        match (xs.next(), ys.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                let eq = if x.is_named() || y.is_named() { same_value(ctx, x, y) } else { x.kind() == y.kind() };
                if !eq {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// The expression with its enclosing parentheses: `(a - a)` for `a - a`. The compiler gives a
/// parenthesized expression the span of its parentheses, so that is where Clippy reports.
pub fn with_parens<'t>(ctx: &Ctx<'t>, mut n: Node<'t>) -> Node<'t> {
    while let Some(p) = ctx.parent(n).filter(|p| p.kind() == "parenthesized_expression") {
        n = p;
    }
    n
}

// ---- test functions ----------------------------------------------------------------------------

/// Whether `n` is inside a test function (`#[test]`, `#[tokio::test]`, `#[rstest]`,
/// `#[proptest::property_test]`, `#[bench]`...), where Clippy's `is_in_test_function` holds.
/// Helpers in `#[cfg(test)]` modules are not test functions.
pub fn in_test_fn(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    ctx.ancestors(n).filter(|a| a.kind() == "function_item").any(|f| {
        outer_attributes(f).iter().any(|a| {
            let p = attribute_path(ctx, *a);
            let last = p.rsplit("::").next().unwrap_or(p);
            last == "test"
                || last.ends_with("_test")
                || matches!(last, "rstest" | "bench" | "test_case" | "quickcheck" | "proptest")
        })
    })
}

// ---- constant evaluation -----------------------------------------------------------------------

/// Value of an integer literal that has an integer type (no float suffix: `1f32` is a float).
pub fn int_literal(ctx: &Ctx<'_>, n: Node<'_>) -> Option<i128> {
    if n.kind() != "integer_literal" || literal_suffix(ctx, n).is_some_and(|s| FLOAT_TYPES.contains(&s)) {
        return None;
    }
    crate::helpers::int_value(ctx, n)
}

/// Value of an integer literal, possibly parenthesized or negated (`1`, `(1)`, `-1`).
pub fn simple_int(ctx: &Ctx<'_>, n: Node<'_>) -> Option<i128> {
    let n = strip_parens(n);
    if let Some(("-", inner)) = unary(n) {
        return simple_int(ctx, inner)?.checked_neg();
    }
    int_literal(ctx, n)
}

/// Value of an integer constant expression made of literals: `0`, `-1`, `(1 << 3) | 1`.
pub fn const_int<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<i128> {
    eval(ctx, n, None, 0)
}

/// Like `const_int`, also resolving `const` items of the file (`MASK`, `Self::MASK`, `Flags::A`)
/// when the name refers to exactly one evaluable item visible at `n`.
pub fn const_int_with_items<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<i128> {
    eval(ctx, n, Some(n), 0)
}

fn eval<'t>(ctx: &Ctx<'t>, n: Node<'t>, items_at: Option<Node<'t>>, depth: u32) -> Option<i128> {
    if depth > 8 {
        return None;
    }
    let n = strip_parens(n);
    match n.kind() {
        "integer_literal" => int_literal(ctx, n),
        "unary_expression" => match unary(n)? {
            ("-", e) => eval(ctx, e, items_at, depth + 1)?.checked_neg(),
            _ => None,
        },
        "binary_expression" => {
            let (l, r) = operands(n)?;
            let (a, b) = (eval(ctx, l, items_at, depth + 1)?, eval(ctx, r, items_at, depth + 1)?);
            match binary_op(n)? {
                "+" => a.checked_add(b),
                "-" => a.checked_sub(b),
                "*" => a.checked_mul(b),
                "/" => a.checked_div(b),
                "%" => a.checked_rem(b),
                "&" => Some(a & b),
                "|" => Some(a | b),
                "^" => Some(a ^ b),
                "<<" => u32::try_from(b).ok().filter(|b| *b < 64).and_then(|b| a.checked_mul(1 << b)),
                ">>" => u32::try_from(b).ok().filter(|b| *b < 128).map(|b| a >> b),
                _ => None,
            }
        }
        "identifier" | "scoped_identifier" => {
            let at = items_at?;
            let item = const_item_for(ctx, n, at)?;
            eval(ctx, item.child_by_field_name("value")?, Some(item), depth + 1)
        }
        _ => None,
    }
}

/// Declared type of a same-file `const` item an identifier or path refers to (`u32`...).
pub fn const_item_type<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<&'t str> {
    let item = const_item_for(ctx, strip_parens(n), n)?;
    item.child_by_field_name("type").map(|t| ctx.text(t))
}

/// `const` items of a file by name (indices into `Ctx::nodes`), with the file's source address
/// and length.
type ConstItems = (usize, usize, FxHashMap<String, Vec<u32>>);

thread_local! {
    /// `const` items of the file being analyzed. Reset by `reset_const_items` (from `run_once`,
    /// which runs before node dispatch for each file) and rebuilt when the source differs.
    static CONST_ITEMS: RefCell<Option<ConstItems>> = const { RefCell::new(None) };
}

/// Forgets the previous file's `const` items. Call from `run_once` of rules that use
/// `const_int_with_items` or `const_item_type`.
pub fn reset_const_items() {
    CONST_ITEMS.with_borrow_mut(|c| *c = None);
}

fn const_items_named<'t>(ctx: &Ctx<'t>, name: &str) -> Vec<Node<'t>> {
    let key = (ctx.src.as_ptr() as usize, ctx.src.len());
    CONST_ITEMS.with_borrow_mut(|c| {
        if c.as_ref().is_none_or(|(p, l, _)| (*p, *l) != key) {
            let mut m: FxHashMap<String, Vec<u32>> = FxHashMap::default();
            for (i, &n) in ctx.nodes.iter().enumerate() {
                if n.kind() == "const_item"
                    && let Some(id) = n.child_by_field_name("name")
                {
                    m.entry(ctx.text(id).to_string()).or_default().push(i as u32);
                }
            }
            *c = Some((key.0, key.1, m));
        }
        c.as_ref()
            .and_then(|(_, _, m)| m.get(name))
            .map(|v| v.iter().map(|&i| ctx.nodes[i as usize]).collect())
            .unwrap_or_default()
    })
}

fn contains(outer: Node<'_>, inner: Node<'_>) -> bool {
    outer.start_byte() <= inner.start_byte() && inner.end_byte() <= outer.end_byte()
}

/// Whether a generic `const` parameter named `name` of an enclosing item shadows items.
fn const_param_shadows(ctx: &Ctx<'_>, name: &str, at: Node<'_>) -> bool {
    ctx.ancestors(at).any(|a| {
        a.child_by_field_name("type_parameters").is_some_and(|tp| {
            named(tp).into_iter().any(|p| {
                p.kind() == "const_parameter" && p.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
            })
        })
    })
}

/// The `const` item `n` (an identifier or a `Type::NAME` path) refers to, found in this file:
/// the only item with that name, visible at `at`, not a trait's (overridable) constant.
fn const_item_for<'t>(ctx: &Ctx<'t>, n: Node<'t>, at: Node<'t>) -> Option<Node<'t>> {
    match n.kind() {
        "identifier" => {
            let name = ctx.text(n);
            if crate::scope::lookup(ctx, name, at).is_some() || const_param_shadows(ctx, name, at) {
                return None;
            }
            let [item] = const_items_named(ctx, name)[..] else { return None };
            let container = item.parent()?;
            if container.kind() == "declaration_list" && container.parent().is_some_and(|p| p.kind() != "mod_item") {
                return None; // associated constant: needs `Self::`
            }
            contains(container, at).then_some(item)
        }
        "scoped_identifier" => {
            let path = n.child_by_field_name("path")?;
            let name = ctx.text(n.child_by_field_name("name")?);
            let [item] = const_items_named(ctx, name)[..] else { return None };
            let imp = item
                .parent()
                .filter(|p| p.kind() == "declaration_list")?
                .parent()
                .filter(|p| p.kind() == "impl_item")?;
            if imp.child_by_field_name("trait").is_some() {
                return None;
            }
            let self_ty = crate::helpers::type_name(ctx, imp.child_by_field_name("type")?);
            let ok = match ctx.text(path) {
                "Self" => contains(imp, at),
                p => path.kind() == "identifier" && p == self_ty,
            };
            ok.then_some(item)
        }
        _ => None,
    }
}

// ---- integer types -----------------------------------------------------------------------------

/// Whether a type text (`u32`, `&u8`, `&mut usize`) names an unsigned integer type; `None` when
/// it is no primitive integer type.
pub fn is_unsigned_type(ty: &str) -> Option<bool> {
    let t = ty.trim_start_matches('&').trim_start_matches("mut").trim_start().trim_start_matches('&');
    match t {
        "u8" | "u16" | "u32" | "u64" | "u128" | "usize" => Some(true),
        "i8" | "i16" | "i32" | "i64" | "i128" | "isize" => Some(false),
        _ => None,
    }
}

/// Whether the syntax says that an integer expression is unsigned: a suffixed literal, a cast, a
/// typed binding or a typed `const` item. `None` when unknown.
pub fn unsigned_evidence<'t>(ctx: &Ctx<'t>, e: Node<'t>) -> Option<bool> {
    let e = strip_parens(e);
    if let Some(t) = crate::scope::infer_type(ctx, e) {
        return is_unsigned_type(&t);
    }
    match e.kind() {
        "identifier" | "scoped_identifier" => const_item_type(ctx, e).and_then(is_unsigned_type),
        "binary_expression" if !matches!(binary_op(e), Some("<<" | ">>")) => {
            let (l, r) = operands(e)?;
            unsigned_evidence(ctx, l).or_else(|| unsigned_evidence(ctx, r))
        }
        "binary_expression" => unsigned_evidence(ctx, operands(e)?.0),
        _ => None,
    }
}

// ---- bit masks ---------------------------------------------------------------------------------

/// Verdict of Clippy's bit-mask check on a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitMask {
    /// `bad_bit_mask`: the comparison is constant (`x & 2 == 3`).
    Bad,
    /// `ineffective_bit_mask`: the bit operation doesn't change the result (`x | 1 > 3`).
    Ineffective,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CmpKind {
    Eq,
    Lt,
    Gt,
}

/// Clippy's `operators::bit_mask` check on a comparison `x <bit-op> m <cmp> c` (either side):
/// `m` and `c` are non-negative integer constants (literal expressions or same-file `const`
/// items). Ordering comparisons need an unsigned type, which the syntax must show (a suffix, a
/// cast, a typed binding or constant). Uses `const_int_with_items`: call `reset_const_items`
/// from `run_once`.
pub fn bit_mask<'t>(ctx: &Ctx<'t>, cmp: Node<'t>) -> Option<BitMask> {
    let kind = match binary_op(cmp)? {
        "==" | "!=" => CmpKind::Eq,
        "<" | ">=" => CmpKind::Lt,
        ">" | "<=" => CmpKind::Gt,
        _ => return None,
    };
    let (lhs, rhs) = operands(cmp)?;
    let bit_side = |bit: Node<'t>, other: Node<'t>| -> Option<(Node<'t>, &'t str, i128)> {
        let bit = strip_parens(bit);
        let op = binary_op(bit).filter(|op| matches!(*op, "&" | "|" | "^"))?;
        Some((bit, op, const_int_with_items(ctx, other).filter(|v| *v >= 0)?))
    };
    // `c < x & m` is `x & m > c`.
    let (bit, bit_op, cmp_val, other, kind) = match bit_side(lhs, rhs) {
        Some((b, o, v)) => (b, o, v, rhs, kind),
        None => {
            let (b, o, v) = bit_side(rhs, lhs)?;
            let swapped = match kind {
                CmpKind::Eq => CmpKind::Eq,
                CmpKind::Lt => CmpKind::Gt,
                CmpKind::Gt => CmpKind::Lt,
            };
            (b, o, v, lhs, swapped)
        }
    };
    let (bl, br) = operands(bit)?;
    let op_val = const_int_with_items(ctx, br).or_else(|| const_int_with_items(ctx, bl)).filter(|v| *v >= 0)?;
    let (op_val, cmp_val) = (op_val as u128, cmp_val as u128);
    if bit_op == "&" && op_val == 0 {
        return Some(BitMask::Bad);
    }
    let unsigned = || [bl, br, other].into_iter().find_map(|e| unsigned_evidence(ctx, e)) == Some(true);
    match kind {
        CmpKind::Eq => match bit_op {
            "&" if op_val & cmp_val != cmp_val => Some(BitMask::Bad),
            "|" if op_val | cmp_val != cmp_val => Some(BitMask::Bad),
            _ => None,
        },
        CmpKind::Lt if unsigned() => match bit_op {
            "&" if op_val < cmp_val => Some(BitMask::Bad),
            "|" if op_val >= cmp_val => Some(BitMask::Bad),
            "^" if op_val == 0 && cmp_val == 0 => Some(BitMask::Bad),
            "^" | "|" if u128::MAX.wrapping_shl(cmp_val.trailing_zeros()) & op_val == 0 => Some(BitMask::Ineffective),
            _ => None,
        },
        CmpKind::Gt if unsigned() => match bit_op {
            "&" if op_val <= cmp_val => Some(BitMask::Bad),
            "|" if op_val > cmp_val => Some(BitMask::Bad),
            "^" | "|" if u128::MAX.checked_shl(cmp_val.trailing_ones()).unwrap_or(0) & op_val == 0 => {
                Some(BitMask::Ineffective)
            }
            _ => None,
        },
        _ => None,
    }
}

// ---- numeric literals --------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Radix {
    Binary,
    Octal,
    Decimal,
    Hexadecimal,
}

impl Radix {
    pub fn base(self) -> u32 {
        match self {
            Radix::Binary => 2,
            Radix::Octal => 8,
            Radix::Decimal => 10,
            Radix::Hexadecimal => 16,
        }
    }
}

/// A numeric literal split like Clippy's `NumericLiteral`: radix, integer part, fraction,
/// exponent digits and suffix (the `_` before a suffix is dropped; digit underscores are kept).
#[derive(Debug, Clone, Copy)]
pub struct NumLit<'a> {
    pub radix: Radix,
    pub integer: &'a str,
    pub fraction: Option<&'a str>,
    /// Exponent after `e`/`E`, sign included.
    pub exponent: Option<&'a str>,
    pub suffix: Option<&'a str>,
    /// A float literal (`1.5`, `1e3`, `1f32`).
    pub float: bool,
}

/// Anatomy of an `integer_literal` or `float_literal` node.
pub fn num_lit<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<NumLit<'t>> {
    if !matches!(n.kind(), "integer_literal" | "float_literal") {
        return None;
    }
    let text = ctx.text(n);
    let suffix = literal_suffix(ctx, n);
    let unsuffixed = &text[..text.len() - suffix.map_or(0, str::len)];
    let float = n.kind() == "float_literal" || suffix.is_some_and(|s| FLOAT_TYPES.contains(&s));
    let (radix, mut digits) = match unsuffixed.get(..2) {
        Some("0x") => (Radix::Hexadecimal, &unsuffixed[2..]),
        Some("0b") => (Radix::Binary, &unsuffixed[2..]),
        Some("0o") => (Radix::Octal, &unsuffixed[2..]),
        _ => (Radix::Decimal, unsuffixed),
    };
    if suffix.is_some() {
        digits = digits.strip_suffix('_').unwrap_or(digits);
    }
    let (mut integer, mut fraction, mut exponent) = (digits, None, None);
    if float {
        for (i, c) in digits.char_indices() {
            match c {
                '.' => {
                    integer = &digits[..i];
                    fraction = Some(&digits[i + 1..]);
                }
                'e' | 'E' => {
                    let exp_start = if digits[..i].ends_with('_') { i - 1 } else { i };
                    if integer.len() > exp_start {
                        integer = &digits[..exp_start];
                    } else {
                        fraction = digits.get(integer.len() + 1..exp_start);
                    }
                    exponent = Some(&digits[i + 1..]);
                    break;
                }
                _ => {}
            }
        }
    }
    if integer.is_empty() || !integer.chars().all(|c| c == '_' || c.is_digit(radix.base())) {
        return None;
    }
    Some(NumLit { radix, integer, fraction, exponent, suffix, float })
}

/// Clippy's `mistyped_literal_suffixes`: an unsuffixed literal whose last digit group looks like
/// a type suffix (`2_32` → `2_i32`, `1e1_64` → `1e1_f64`).
pub fn is_mistyped_suffix(lit: &NumLit<'_>) -> bool {
    if lit.suffix.is_some() {
        return false;
    }
    let (part, suffixes, is_float): (&str, &[&str], bool) = match (lit.exponent, lit.fraction) {
        (Some(e), _) => (e, &["32", "64"], true),
        (None, Some(_)) => return false,
        (None, None) => (lit.integer, &["8", "16", "32", "64"], false),
    };
    let mut split = part.rsplit('_');
    let last = split.next().unwrap_or("");
    if split.next().is_none() || !suffixes.contains(&last) {
        return false;
    }
    if is_float {
        return true;
    }
    let main = &part[..part.len() - last.len()];
    let Ok(v) = u64::from_str_radix(&main.replace('_', ""), lit.radix.base()) else { return false };
    match last {
        "8" => u8::try_from(v).is_ok(),
        "16" => u16::try_from(v).is_ok(),
        "32" => u32::try_from(v).is_ok(),
        _ => true,
    }
}

/// Macros known to evaluate their arguments as expressions, or to pass code through with its
/// spans (`thread_local!`, `bitflags!`): Clippy sees the literals in their arguments. Other
/// macros may consume tokens as data (`stringify!`, `quote!`, DSLs such as `bitmaps! { 0101 => 1 }`)
/// and are skipped.
const EXPRESSION_MACROS: &[&str] = &[
    "print",
    "println",
    "eprint",
    "eprintln",
    "format",
    "format_args",
    "write",
    "writeln",
    "panic",
    "unreachable",
    "todo",
    "unimplemented",
    "vec",
    "matches",
    "dbg",
    "thread_local",
    "trace",
    "debug",
    "info",
    "warn",
    "error",
    "log",
    "event",
    "span",
    "trace_span",
    "debug_span",
    "info_span",
    "warn_span",
    "error_span",
    "bail",
    "ensure",
    "anyhow",
    "format_err",
    "eyre",
    "bitflags",
    "lazy_static",
    "cfg_if",
    "json",
    "proptest",
    "prop_assume",
];

fn is_expression_macro(name: &str) -> bool {
    EXPRESSION_MACROS.contains(&name)
        || ["assert", "debug_assert", "prop_assert", "const_assert"].iter().any(|p| name.starts_with(p))
}

/// Whether a literal node is an expression Clippy lints: not a tuple index, not inside an
/// attribute or a `macro_rules!` definition, and, inside macro arguments, only in macros that
/// pass their arguments through as code (`println!`, `assert!`, `vec!`...; `is_expression_macro`),
/// including nested macro calls in the token tree.
pub fn literal_is_expression(ctx: &Ctx<'_>, lit: Node<'_>) -> bool {
    if ctx.parent(lit).is_some_and(|p| {
        p.kind() == "field_expression" && p.child_by_field_name("field").is_some_and(|f| f.id() == lit.id())
    }) {
        return false;
    }
    for a in ctx.ancestors(lit) {
        match a.kind() {
            "attribute_item" | "inner_attribute_item" | "macro_definition" => return false,
            "token_tree" => {
                let name = match a.parent() {
                    Some(p) if p.kind() == "macro_invocation" => macro_name(ctx, p),
                    _ => match a.prev_sibling() {
                        Some(bang) if bang.kind() == "!" => bang.prev_sibling().map(|m| ctx.text(m)),
                        _ => continue,
                    },
                };
                if !name.is_some_and(is_expression_macro) {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

// ---- macro arguments ---------------------------------------------------------------------------

/// Top-level comma-separated arguments of a macro invocation's token tree, each as the list of
/// its token-tree children (delimiters and commas excluded).
pub fn macro_args<'t>(tt: Node<'t>) -> Vec<Vec<Node<'t>>> {
    let mut c = tt.walk();
    let children: Vec<Node<'t>> = tt.children(&mut c).filter(|n| !is_comment(*n)).collect();
    let inner = children.get(1..children.len().saturating_sub(1)).unwrap_or(&[]);
    let mut out = vec![Vec::new()];
    for &n in inner {
        if n.kind() == "," {
            out.push(Vec::new());
        } else if let Some(last) = out.last_mut() {
            last.push(n);
        }
    }
    if out.last().is_some_and(Vec::is_empty) {
        out.pop();
    }
    out
}

/// Leaf tokens of a token-tree slice (nested token trees flattened, delimiters included).
pub fn flat_tokens<'t>(items: &[Node<'t>], out: &mut Vec<Node<'t>>) {
    for &n in items {
        if n.kind() == "token_tree" {
            let mut c = n.walk();
            let kids: Vec<Node<'t>> = n.children(&mut c).filter(|k| !is_comment(*k)).collect();
            flat_tokens(&kids, out);
        } else {
            out.push(n);
        }
    }
}

const EFFECT_KEYWORDS: &[&str] = &[
    "await", "move", "async", "loop", "while", "for", "match", "return", "break", "continue", "yield", "let", "if",
    "unsafe", "static",
];

/// Whether a token-tree slice reads as a side-effect-free expression: no calls (a `(...)` group
/// right after a name, `)`, `]` or `!`), no blocks, closures, `?`, assignments or ranges, and no
/// `<`/`>` (generic arguments, whose commas would split macro arguments wrongly).
pub fn tokens_pure(ctx: &Ctx<'_>, items: &[Node<'_>]) -> bool {
    for (i, &n) in items.iter().enumerate() {
        match n.kind() {
            "token_tree" => {
                let open = ctx.text(n).chars().next();
                let prev = i.checked_sub(1).map(|j| items[j]);
                let call = prev.is_some_and(|p| {
                    matches!(p.kind(), "identifier" | "self" | "super" | "crate" | ">" | "token_tree" | "!" | "?")
                        || (!p.is_named() && ctx.text(p).chars().all(|c| c.is_alphanumeric() || c == '_'))
                });
                if open == Some('{') || (open == Some('(') && call) {
                    return false;
                }
                let mut c = n.walk();
                let kids: Vec<_> = n.children(&mut c).filter(|k| !is_comment(*k)).collect();
                if !tokens_pure(ctx, kids.get(1..kids.len().saturating_sub(1)).unwrap_or(&[])) {
                    return false;
                }
            }
            "?" | "|" | "||" | "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "=>"
            | ".." | "..=" | "..." | ";" | "'" | "lifetime" | "<" | ">" => return false,
            _ => {
                if EFFECT_KEYWORDS.contains(&ctx.text(n)) {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::with_ctx;

    #[test]
    fn literal_anatomy() {
        with_ctx("fn f() { 1_234.567_8e-1_32; 0xFF_u8; 1234567f32; 2_32; 1.; }", |ctx| {
            let lits: Vec<_> =
                ctx.nodes.iter().filter(|n| matches!(n.kind(), "integer_literal" | "float_literal")).copied().collect();
            let a = num_lit(ctx, lits[0]).unwrap();
            assert_eq!((a.integer, a.fraction, a.exponent, a.suffix), ("1_234", Some("567_8"), Some("-1_32"), None));
            assert!(a.float && is_mistyped_suffix(&a));
            let b = num_lit(ctx, lits[1]).unwrap();
            assert_eq!((b.radix, b.integer, b.suffix), (Radix::Hexadecimal, "FF", Some("u8")));
            let c = num_lit(ctx, lits[2]).unwrap();
            assert!(c.float && c.integer == "1234567");
            assert!(is_mistyped_suffix(&num_lit(ctx, lits[3]).unwrap()));
            assert_eq!(num_lit(ctx, lits[4]).unwrap().fraction, Some(""));
        });
    }

    #[test]
    fn constants() {
        with_ctx(
            "const A: u32 = 0b10; const B: u32 = A | 1; mod m { const C: u8 = 3; const D: u8 = 1; } const D: u8 = 2; struct S; impl S { const K: u32 = 4; fn g(&self) { Self::K; } }\nfn f(x: u32) { B; S::K; (1 << 3) | 1; -1; 1f32; C; D; }",
            |ctx| {
                reset_const_items();
                let ids: Vec<_> = ctx
                    .nodes
                    .iter()
                    .filter(|n| n.kind() == "expression_statement")
                    .filter_map(|n| crate::helpers::statement_expr(*n))
                    .collect();
                let vals: Vec<Option<i128>> = ids.iter().map(|n| const_int_with_items(ctx, *n)).collect();
                assert_eq!(vals, vec![Some(4), Some(3), Some(4), Some(9), Some(-1), None, None, None]);
                assert_eq!(const_item_type(ctx, ids[1]), Some("u32"));
            },
        );
    }
}
