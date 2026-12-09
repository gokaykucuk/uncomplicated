//! Helpers for rules about comparisons, casts and boolean logic: the primitive type of an
//! expression when the syntax tells it, constant values as Clippy's `ConstEvalCtxt` computes them,
//! value equality as Clippy's `eq_expr_value` decides it and rustc's `can_have_side_effects`,
//! approximated on the syntax tree. When unsure, every helper answers "don't know".

use tree_sitter::Node;

use crate::Ctx;
use crate::helpers::{
    FLOAT_TYPES, INT_TYPES, binary_op, enclosing_impl, float_value, int_value, literal_suffix, method_call, named,
    operands, string_value, strip_parens, type_name, unary,
};
use crate::scope::{self, BindingKind};

const MAX_DEPTH: u32 = 6;

// ---- primitive types -------------------------------------------------------------------------

/// The primitive type `t` names (numbers, `bool`, `char`), as a static string.
pub fn prim_name(t: &str) -> Option<&'static str> {
    INT_TYPES.iter().chain(FLOAT_TYPES).chain(&["bool", "char"]).find(|p| **p == t).copied()
}

pub fn is_int(t: &str) -> bool {
    INT_TYPES.contains(&t)
}

pub fn is_unsigned(t: &str) -> bool {
    t.starts_with('u') && is_int(t)
}

pub fn is_float(t: &str) -> bool {
    FLOAT_TYPES.contains(&t)
}

/// Pointer-sized integer types.
pub fn is_target_sized(t: &str) -> bool {
    matches!(t, "usize" | "isize")
}

/// Whether a type node is a primitive type: `u32`, or `std::primitive::u32`.
pub fn prim_type_node<'t>(ctx: &Ctx<'t>, ty: Node<'t>) -> Option<&'static str> {
    match ty.kind() {
        "primitive_type" => prim_name(ctx.text(ty)),
        "scoped_type_identifier" => {
            let path = ty.child_by_field_name("path")?;
            let p: String = ctx.text(path).split_whitespace().collect();
            if matches!(p.trim_start_matches("::"), "std::primitive" | "core::primitive") {
                prim_name(ctx.text(ty.child_by_field_name("name")?))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// `T::MAX` / `T::MIN` (also `std::T::MAX`, `core::T::MIN`) with `T` a numeric primitive:
/// (type, is max).
pub fn prim_bound_const<'t>(ctx: &Ctx<'t>, e: Node<'t>) -> Option<(&'static str, bool)> {
    if e.kind() != "scoped_identifier" {
        return None;
    }
    let text: String = ctx.text(e).split_whitespace().collect();
    let segs: Vec<&str> = text.trim_start_matches("::").split("::").collect();
    let (ty, name) = match segs.as_slice() {
        [ty, name] => (*ty, *name),
        ["std" | "core", ty, name] => (*ty, *name),
        _ => return None,
    };
    let ty = prim_name(ty).filter(|t| is_int(t) || is_float(t))?;
    match name {
        "MAX" => Some((ty, true)),
        "MIN" => Some((ty, false)),
        _ => None,
    }
}

/// Methods of numeric primitives returning `Self`.
const SAME_TYPE_METHODS: &[&str] = &[
    "wrapping_add",
    "wrapping_sub",
    "wrapping_mul",
    "wrapping_div",
    "wrapping_rem",
    "wrapping_neg",
    "wrapping_shl",
    "wrapping_shr",
    "wrapping_pow",
    "wrapping_abs",
    "saturating_add",
    "saturating_sub",
    "saturating_mul",
    "saturating_div",
    "saturating_pow",
    "pow",
    "abs",
    "min",
    "max",
    "clamp",
    "rotate_left",
    "rotate_right",
    "swap_bytes",
    "reverse_bits",
    "to_be",
    "to_le",
    "rem_euclid",
    "div_euclid",
    "signum",
    "isqrt",
    "sqrt",
    "floor",
    "ceil",
    "round",
    "trunc",
    "fract",
    "powi",
    "powf",
    "exp",
    "ln",
    "log10",
    "log2",
    "mul_add",
    "hypot",
    "recip",
    "cbrt",
    "to_degrees",
    "to_radians",
    "copysign",
];
/// Methods of integer primitives returning `u32`.
const U32_METHODS: &[&str] = &[
    "count_ones",
    "count_zeros",
    "leading_zeros",
    "trailing_zeros",
    "leading_ones",
    "trailing_ones",
    "ilog2",
    "ilog10",
];

/// The primitive type of an expression when the syntax tells it: suffixed literals, casts,
/// `T::MAX`, typed bindings (parameters, `let x: T`, `let x = <typed>`), `self.field` of a struct
/// declared next to the impl, arithmetic on those, and a few inherent methods (`wrapping_add`,
/// `count_ones`, `len` of std collections...).
pub fn prim_type<'t>(ctx: &Ctx<'t>, e: Node<'t>) -> Option<&'static str> {
    prim_type_d(ctx, e, 0)
}

fn prim_type_d<'t>(ctx: &Ctx<'t>, e: Node<'t>, depth: u32) -> Option<&'static str> {
    if depth > MAX_DEPTH {
        return None;
    }
    let e = strip_parens(e);
    match e.kind() {
        "integer_literal" | "float_literal" => literal_suffix(ctx, e).and_then(prim_name),
        "char_literal" => Some(if ctx.text(e).starts_with('b') { "u8" } else { "char" }),
        "boolean_literal" => Some("bool"),
        "type_cast_expression" => prim_type_node(ctx, e.child_by_field_name("type")?),
        "scoped_identifier" => prim_bound_const(ctx, e).map(|(t, _)| t),
        "identifier" => {
            if is_const_name(ctx.text(e)) {
                let (_, ty) = const_item(ctx, e)?;
                return prim_type_node(ctx, ty);
            }
            let b = scope::binding_of(ctx, e)?;
            if let Some(t) = b.ty {
                return prim_type_node(ctx, t);
            }
            if b.kind == BindingKind::Let { b.init.and_then(|i| prim_type_d(ctx, i, depth + 1)) } else { None }
        }
        "field_expression" => prim_type_node(ctx, field_type(ctx, e)?),
        "unary_expression" => {
            let (op, inner) = unary(e)?;
            match op {
                "-" | "!" => prim_type_d(ctx, inner, depth + 1),
                "*" => {
                    let inner = strip_parens(inner);
                    let ty = if inner.kind() == "identifier" {
                        scope::binding_of(ctx, inner)?.ty?
                    } else {
                        field_type(ctx, inner)?
                    };
                    if ty.kind() != "reference_type" {
                        return None;
                    }
                    prim_type_node(ctx, ty.child_by_field_name("type")?)
                }
                _ => None,
            }
        }
        "binary_expression" => {
            let op = binary_op(e)?;
            let (l, r) = operands(e)?;
            match op {
                "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" => Some("bool"),
                "<<" | ">>" => prim_type_d(ctx, l, depth + 1).filter(|t| is_int(t)),
                "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" => {
                    match (prim_type_d(ctx, l, depth + 1), prim_type_d(ctx, r, depth + 1)) {
                        (Some(a), Some(b)) => (a == b).then_some(a),
                        (Some(a), None) if literal_fits(ctx, r, a) => Some(a),
                        (None, Some(b)) if literal_fits(ctx, l, b) => Some(b),
                        _ => None,
                    }
                }
                _ => None,
            }
        }
        "call_expression" => {
            if let Some(f) = called_fn(ctx, e) {
                return prim_type_node(ctx, f.child_by_field_name("return_type")?);
            }
            let m = method_call(ctx, e)?;
            if m.turbofish.is_some() {
                return None;
            }
            if m.name == "len" && m.args.is_empty() {
                return is_std_collection(ctx, m.receiver).then_some("usize");
            }
            let recv = prim_type_d(ctx, m.receiver, depth + 1)?;
            if SAME_TYPE_METHODS.contains(&m.name) && (is_int(recv) || is_float(recv)) {
                Some(recv)
            } else if U32_METHODS.contains(&m.name) && m.args.is_empty() && is_int(recv) {
                Some("u32")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Whether `e` is an unsuffixed numeric literal (or its negation) that takes type `ty`.
fn literal_fits(ctx: &Ctx<'_>, e: Node<'_>, ty: &str) -> bool {
    let mut e = strip_parens(e);
    if let Some(("-", inner)) = unary(e) {
        e = strip_parens(inner);
    }
    match e.kind() {
        "integer_literal" => literal_suffix(ctx, e).is_none() && (is_int(ty) || is_float(ty)),
        "float_literal" => literal_suffix(ctx, e).is_none() && is_float(ty),
        _ => false,
    }
}

/// Whether an expression is evidently a std collection, slice or `str` (whose `len()` is `usize`).
pub fn is_std_collection(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    let e = strip_parens(e);
    let ty = match e.kind() {
        "array_expression" => return true,
        "field_expression" => field_type(ctx, e).map(|t| ctx.text(t).split_whitespace().collect::<String>()),
        "string_literal" | "raw_string_literal" | "identifier" => scope::infer_type(ctx, e),
        _ => None,
    };
    ty.is_some_and(|t| is_std_collection_type(&t))
}

/// `Vec<T>`, `&[T]`, `&str`, `String`, `HashMap<K, V>`... (references and `mut` allowed).
pub fn is_std_collection_type(ty: &str) -> bool {
    let mut t = ty.trim();
    loop {
        if let Some(r) = t.strip_prefix('&') {
            t = r.trim_start();
            if t.starts_with('\'') {
                t = t.trim_start_matches(|c: char| c == '\'' || c == '_' || c.is_alphanumeric()).trim_start();
            }
            t = t.strip_prefix("mut").map_or(t, str::trim_start);
            continue;
        }
        break;
    }
    if t.starts_with('[') {
        return true;
    }
    let base = t.split('<').next().unwrap_or(t).trim();
    let base = base.rsplit("::").next().unwrap_or(base);
    matches!(
        base,
        "Vec"
            | "VecDeque"
            | "String"
            | "str"
            | "HashMap"
            | "HashSet"
            | "BTreeMap"
            | "BTreeSet"
            | "BinaryHeap"
            | "LinkedList"
    )
}

/// Declared type of `self.field` or `local.field` when the struct is declared in this file:
/// for `self`, next to the method's impl; for a parameter or `let` typed `S`, `&S` or `&mut S`,
/// in a block or module enclosing the use.
pub fn field_type<'t>(ctx: &Ctx<'t>, e: Node<'t>) -> Option<Node<'t>> {
    let e = strip_parens(e);
    if e.kind() != "field_expression" {
        return None;
    }
    let value = strip_parens(e.child_by_field_name("value")?);
    let field = e.child_by_field_name("field")?;
    if field.kind() != "field_identifier" {
        return None;
    }
    let item = match value.kind() {
        "self" => {
            let f = ctx.enclosing_fn_item(e)?;
            let (imp, _) = enclosing_impl(ctx, f)?;
            let ty_name = type_name(ctx, imp.child_by_field_name("type")?);
            unique_struct(ctx, ctx.parent(imp)?, ty_name)?
        }
        "identifier" => {
            let mut ty = scope::binding_of(ctx, value)?.ty?;
            while ty.kind() == "reference_type" {
                ty = ty.child_by_field_name("type")?;
            }
            if !matches!(ty.kind(), "type_identifier" | "generic_type") {
                return None;
            }
            let ty_name = type_name(ctx, ty);
            item_scopes(ctx, e).find_map(|scope| unique_struct(ctx, scope, ty_name))?
        }
        _ => return None,
    };
    let body = item.child_by_field_name("body")?;
    let fname = ctx.text(field);
    named(body)
        .into_iter()
        .filter(|d| d.kind() == "field_declaration")
        .find(|d| d.child_by_field_name("name").is_some_and(|n| ctx.text(n) == fname))
        .and_then(|d| d.child_by_field_name("type"))
}

/// The only `struct` named `name` among the items of `scope`.
fn unique_struct<'t>(ctx: &Ctx<'t>, scope: Node<'t>, name: &str) -> Option<Node<'t>> {
    let mut found = None;
    for item in named(scope) {
        if item.kind() == "struct_item" && item.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name) {
            if found.is_some() {
                return None;
            }
            found = Some(item);
        }
    }
    found
}

/// The function a call refers to, when it is declared in this file: `f(..)` for a function
/// of an enclosing block or module, `self.f(..)`, `Self::f(..)` and `Type::f(..)` for an
/// inherent method of a type whose impls are next to the call's impl (or in an enclosing
/// module). The name must be unique there (`#[cfg]` variants make it ambiguous).
pub fn called_fn<'t>(ctx: &Ctx<'t>, call: Node<'t>) -> Option<Node<'t>> {
    if call.kind() != "call_expression" {
        return None;
    }
    let f = call.child_by_field_name("function")?;
    match f.kind() {
        "identifier" => {
            let name = ctx.text(f);
            for scope in item_scopes(ctx, call) {
                let fns: Vec<Node<'t>> = named(scope)
                    .into_iter()
                    .filter(|i| {
                        i.kind() == "function_item"
                            && i.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
                    })
                    .collect();
                match fns.as_slice() {
                    [] => continue,
                    [one] => return Some(*one),
                    _ => return None,
                }
            }
            None
        }
        "scoped_identifier" => {
            let path = f.child_by_field_name("path")?;
            let name = ctx.text(f.child_by_field_name("name")?);
            if (path.kind() == "identifier" && ctx.text(path) == "Self") || path.kind() == "self" {
                let (imp, _) = enclosing_impl(ctx, ctx.enclosing_fn_item(call)?)?;
                let ty = type_name(ctx, imp.child_by_field_name("type")?);
                return inherent_method(ctx, ctx.parent(imp)?, ty, name);
            }
            if path.kind() != "identifier" {
                return None;
            }
            let ty = ctx.text(path);
            item_scopes(ctx, call).find_map(|scope| inherent_method(ctx, scope, ty, name))
        }
        "field_expression" => {
            let recv = strip_parens(f.child_by_field_name("value")?);
            let name = f.child_by_field_name("field")?;
            if recv.kind() != "self" || name.kind() != "field_identifier" {
                return None;
            }
            let (imp, _) = enclosing_impl(ctx, ctx.enclosing_fn_item(call)?)?;
            let ty = type_name(ctx, imp.child_by_field_name("type")?);
            inherent_method(ctx, ctx.parent(imp)?, ty, ctx.text(name))
        }
        _ => None,
    }
}

/// Blocks and modules whose items are visible at `at`, innermost first, up to the enclosing
/// module.
pub fn item_scopes<'c, 't>(ctx: &'c Ctx<'t>, at: Node<'t>) -> impl Iterator<Item = Node<'t>> + 'c {
    let mut done = false;
    ctx.ancestors(at)
        .take_while(move |a| {
            let go = !done;
            done |= is_module_scope(ctx, *a);
            go
        })
        .filter(move |a| a.kind() == "block" || is_module_scope(ctx, *a))
}

fn is_module_scope(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    n.kind() == "source_file"
        || (n.kind() == "declaration_list" && ctx.parent(n).is_some_and(|p| p.kind() == "mod_item"))
}

/// The only method `name` of the inherent impls of `ty` among the items of `scope`.
fn inherent_method<'t>(ctx: &Ctx<'t>, scope: Node<'t>, ty: &str, name: &str) -> Option<Node<'t>> {
    let mut found = None;
    for imp in named(scope) {
        if imp.kind() != "impl_item"
            || imp.child_by_field_name("trait").is_some()
            || imp.child_by_field_name("type").is_none_or(|t| type_name(ctx, t) != ty)
        {
            continue;
        }
        let Some(body) = imp.child_by_field_name("body") else { continue };
        for f in named(body) {
            if f.kind() == "function_item" && f.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name) {
                if found.is_some() {
                    return None;
                }
                found = Some(f);
            }
        }
    }
    found
}

// ---- constants -------------------------------------------------------------------------------

/// A constant value.
#[derive(Debug, Clone, PartialEq)]
pub enum Const {
    Int(i128),
    Float(f64),
    Bool(bool),
    Char(char),
    Str(String),
}

impl Const {
    /// Ordering of two constants of the same kind.
    pub fn partial_cmp(&self, other: &Const) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Const::Int(a), Const::Int(b)) => Some(a.cmp(b)),
            (Const::Float(a), Const::Float(b)) => a.partial_cmp(b),
            (Const::Bool(a), Const::Bool(b)) => Some(a.cmp(b)),
            (Const::Char(a), Const::Char(b)) => Some(a.cmp(b)),
            (Const::Str(a), Const::Str(b)) => Some(a.cmp(b)),
            _ => None,
        }
    }
}

/// A constant expression: its value and its type when the syntax tells it.
#[derive(Debug, Clone)]
pub struct Konst {
    pub val: Const,
    pub ty: Option<&'static str>,
    /// Comes from a `const` item or `T::MIN`/`T::MAX` (not from a literal).
    pub named: bool,
}

/// Value of a constant expression Clippy's const evaluator also computes: literals (negated
/// numbers included), `T::MAX` / `T::MIN`, and `const` items of this file whose value is one of
/// those. Casts, calls and arithmetic are not evaluated.
pub fn eval_const<'t>(ctx: &Ctx<'t>, e: Node<'t>) -> Option<Konst> {
    eval_d(ctx, e, 0)
}

fn eval_d<'t>(ctx: &Ctx<'t>, e: Node<'t>, depth: u32) -> Option<Konst> {
    if depth > MAX_DEPTH {
        return None;
    }
    let e = strip_parens(e);
    let lit = |val, ty| Some(Konst { val, ty, named: false });
    match e.kind() {
        "integer_literal" => lit(Const::Int(int_value(ctx, e)?), literal_suffix(ctx, e).and_then(prim_name)),
        "float_literal" => lit(Const::Float(float_value(ctx, e)?), literal_suffix(ctx, e).and_then(prim_name)),
        "boolean_literal" => lit(Const::Bool(ctx.text(e) == "true"), Some("bool")),
        "char_literal" => {
            let t = ctx.text(e);
            let c = char_value(t)?;
            if t.starts_with('b') { lit(Const::Int(c as i128), Some("u8")) } else { lit(Const::Char(c), Some("char")) }
        }
        "string_literal" | "raw_string_literal" => {
            let t = ctx.text(e);
            if t.starts_with('b') || t.starts_with('c') {
                return None;
            }
            lit(Const::Str(string_value(ctx, e)?), None)
        }
        "unary_expression" => {
            let ("-", inner) = unary(e)? else { return None };
            let k = eval_d(ctx, inner, depth + 1)?;
            let val = match k.val {
                Const::Int(v) => Const::Int(v.checked_neg()?),
                Const::Float(v) => Const::Float(-v),
                _ => return None,
            };
            Some(Konst { val, ..k })
        }
        "scoped_identifier" => {
            let (ty, max) = prim_bound_const(ctx, e)?;
            let val = if let Some((lo, hi)) = crate::helpers::int_bounds(ty) {
                Const::Int(if max { i128::try_from(hi).ok()? } else { lo })
            } else {
                match (ty, max) {
                    ("f32", true) => Const::Float(f32::MAX as f64),
                    ("f32", false) => Const::Float(f32::MIN as f64),
                    ("f64", true) => Const::Float(f64::MAX),
                    ("f64", false) => Const::Float(f64::MIN),
                    _ => return None,
                }
            };
            Some(Konst { val, ty: Some(ty), named: true })
        }
        "identifier" if is_const_name(ctx.text(e)) => {
            let (value, ty) = const_item(ctx, e)?;
            let k = eval_d(ctx, value, depth + 1)?;
            Some(Konst { val: k.val, ty: prim_type_node(ctx, ty).or(k.ty), named: true })
        }
        _ => None,
    }
}

fn char_value(t: &str) -> Option<char> {
    let inner = t.strip_prefix('b').unwrap_or(t).strip_prefix('\'')?.strip_suffix('\'')?;
    let mut chars = inner.chars();
    let c = chars.next()?;
    if c != '\\' {
        return chars.next().is_none().then_some(c);
    }
    let rest = chars.as_str();
    Some(match rest {
        "n" => '\n',
        "t" => '\t',
        "r" => '\r',
        "0" => '\0',
        "\\" => '\\',
        "'" => '\'',
        "\"" => '"',
        _ => {
            if let Some(h) = rest.strip_prefix('x') {
                char::from_u32(u32::from_str_radix(h, 16).ok()?)?
            } else {
                let h = rest.strip_prefix("u{")?.strip_suffix('}')?.replace('_', "");
                char::from_u32(u32::from_str_radix(&h, 16).ok()?)?
            }
        }
    })
}

/// SCREAMING_CASE names (constants and statics by convention).
pub fn is_const_name(name: &str) -> bool {
    name.chars().any(|c| c.is_ascii_uppercase()) && !name.chars().any(|c| c.is_lowercase())
}

/// The `const` item a bare identifier refers to, searching the enclosing blocks and modules of
/// this file: (value, declared type).
pub fn const_item<'t>(ctx: &Ctx<'t>, ident: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    let name = ctx.text(ident);
    for scope in item_scopes(ctx, ident) {
        let mut found = None;
        for item in named(scope) {
            let is_named = |n: Node<'_>| n.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name);
            match item.kind() {
                "const_item" if is_named(item) => {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(item);
                }
                // A static with that name: not a constant we can see.
                "static_item" if is_named(item) => return None,
                _ => {}
            }
        }
        if let Some(c) = found {
            return Some((c.child_by_field_name("value")?, c.child_by_field_name("type")?));
        }
    }
    None
}

/// Whether Clippy's const evaluator could see `e` as a constant: it mentions no local variable
/// (lowercase identifier or `self` outside paths). Conservative: unknown things count as maybe
/// constant.
pub fn maybe_const(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    let is_var = |n: Node<'_>| match n.kind() {
        "self" => true,
        "identifier" => {
            !is_const_name(ctx.text(n))
                && ctx.parent(n).is_none_or(|p| !matches!(p.kind(), "scoped_identifier" | "generic_function"))
        }
        _ => false,
    };
    !(is_var(e) || ctx.descendants(e).any(is_var))
}

// ---- double comparisons against constants --------------------------------------------------

/// What Clippy's `const_comparisons` finds in `x OP c1 && x OP c2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstCmp {
    /// One side has no effect (`x <= 400 && x < 500`): `redundant_comparisons`.
    Redundant,
    /// Never true (`x <= 400 && x > 500`): `impossible_comparisons`.
    Impossible,
}

/// `x OP c` as (op with `x` on the left, `x`, `c`); yoda comparisons are flipped.
fn comparison_to_const<'t>(ctx: &Ctx<'t>, e: Node<'t>) -> Option<(&'t str, Node<'t>, Konst)> {
    let op = binary_op(e)?;
    if !matches!(op, "<" | "<=" | ">" | ">=") {
        return None;
    }
    let (l, r) = operands(e)?;
    let (l, r) = (strip_parens(l), strip_parens(r));
    let (op, var, k) = match (eval_const(ctx, l), eval_const(ctx, r)) {
        (Some(_), Some(_)) | (None, None) => return None,
        (None, Some(k)) => (op, l, k),
        (Some(k), None) => (swapped_cmp(op)?, r, k),
    };
    // Clippy evaluates more than we do (arithmetic, casts of constants, `const fn` calls): the
    // other side must be clearly non-constant.
    if maybe_const(ctx, var) || matches!(k.val, Const::Bool(_)) {
        return None;
    }
    Some((op, var, k))
}

/// Clippy's `const_comparisons` check of an `&&` expression.
pub fn const_comparisons(ctx: &Ctx<'_>, and: Node<'_>) -> Option<ConstCmp> {
    use std::cmp::Ordering;
    if binary_op(and)? != "&&" {
        return None;
    }
    let (l, r) = operands(and)?;
    let (lop, lvar, lk) = comparison_to_const(ctx, strip_parens(l))?;
    let (rop, rvar, rk) = comparison_to_const(ctx, strip_parens(r))?;
    if lk.ty.is_some() && rk.ty.is_some() && lk.ty != rk.ty {
        return None;
    }
    if !eq_expr_value(ctx, lvar, rvar) || can_have_side_effects(ctx, lvar) {
        return None;
    }
    let ord = lk.val.partial_cmp(&rk.val)?;
    let inclusive = |op: &str| matches!(op, "<=" | ">=");
    if inclusive(lop) && inclusive(rop) && ord == Ordering::Equal {
        return None;
    }
    let lesser = |op: &str| matches!(op, "<" | "<=");
    if lesser(lop) == lesser(rop) {
        return Some(ConstCmp::Redundant);
    }
    // `x < c1 && x > c2` is possible only when c1 > c2 (and the reverse).
    let possible = if lesser(lop) { ord == Ordering::Greater } else { ord == Ordering::Less };
    (!possible).then_some(ConstCmp::Impossible)
}

// ---- side effects and equality ---------------------------------------------------------------

/// rustc's `Expr::can_have_side_effects`: paths and literals are pure; field access, indexing
/// (of the base), unary operators, casts, references, binary operators, tuples, arrays and
/// tuple-struct constructors are pure when their operands are; anything else (calls, method
/// calls, macros, blocks, `if`, `match`...) may have side effects.
pub fn can_have_side_effects(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    let e = strip_parens(e);
    match e.kind() {
        "identifier" | "scoped_identifier" | "self" | "integer_literal" | "float_literal" | "string_literal"
        | "raw_string_literal" | "char_literal" | "boolean_literal" | "unit_expression" => false,
        "field_expression" => e.child_by_field_name("value").is_none_or(|v| can_have_side_effects(ctx, v)),
        "index_expression" => named(e).first().is_none_or(|b| can_have_side_effects(ctx, *b)),
        "unary_expression" | "reference_expression" | "type_cast_expression" => {
            let inner = e.child_by_field_name("value").or_else(|| named(e).first().copied());
            inner.is_none_or(|i| can_have_side_effects(ctx, i))
        }
        "binary_expression" => {
            operands(e).is_none_or(|(l, r)| can_have_side_effects(ctx, l) || can_have_side_effects(ctx, r))
        }
        "tuple_expression" | "array_expression" => named(e).into_iter().any(|c| can_have_side_effects(ctx, c)),
        "call_expression" => {
            let Some(f) = e.child_by_field_name("function") else { return true };
            let is_ctor = matches!(f.kind(), "identifier" | "scoped_identifier")
                && crate::helpers::last_segment(ctx.text(f)).starts_with(|c: char| c.is_ascii_uppercase());
            !is_ctor || crate::helpers::call_args(e).into_iter().any(|a| can_have_side_effects(ctx, a))
        }
        _ => true,
    }
}

/// Kinds `eq_expr_value` (Clippy's `SpanlessEq` denying side effects) never considers equal.
fn never_equal(kind: &str) -> bool {
    matches!(
        kind,
        "call_expression"
            | "macro_invocation"
            | "closure_expression"
            | "assignment_expression"
            | "compound_assignment_expr"
            | "block"
            | "unsafe_block"
            | "async_block"
            | "const_block"
            | "if_expression"
            | "match_expression"
            | "loop_expression"
            | "while_expression"
            | "for_expression"
            | "await_expression"
            | "try_expression"
            | "return_expression"
            | "break_expression"
            | "continue_expression"
            | "yield_expression"
            | "ERROR"
    )
}

/// Comparisons with their operands swapped: `a < b` is `b > a`.
pub fn swapped_cmp(op: &str) -> Option<&'static str> {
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

/// Clippy's `eq_expr_value`: same value without side effects. Syntactic equality ignoring
/// parentheses, comparisons equal to their swapped form; calls, macros, closures and blocks are
/// never equal.
pub fn eq_expr_value(ctx: &Ctx<'_>, a: Node<'_>, b: Node<'_>) -> bool {
    let (a, b) = (strip_parens(a), strip_parens(b));
    if let (Some(oa), Some(ob)) = (binary_op(a), binary_op(b)) {
        let (Some((al, ar)), Some((bl, br))) = (operands(a), operands(b)) else { return false };
        return (oa == ob && eq_expr_value(ctx, al, bl) && eq_expr_value(ctx, ar, br))
            || (swapped_cmp(oa) == Some(ob) && eq_expr_value(ctx, al, br) && eq_expr_value(ctx, ar, bl));
    }
    if a.kind() != b.kind() || never_equal(a.kind()) || ctx.descendants(a).any(|d| never_equal(d.kind())) {
        return false;
    }
    ctx.same_tokens(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::with_ctx;

    fn find<'t>(ctx: &Ctx<'t>, text: &str) -> Node<'t> {
        *ctx.nodes.iter().filter(|n| n.is_named()).find(|n| ctx.text(**n) == text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn types() {
        with_ctx(
            "struct S { n: u16, v: Vec<u8> }\nconst K: u8 = 3;\nimpl S { fn m(&self, a: u32, r: &i64, s: &str) { let b = 5u8; let c: f64 = g(); let d = a as i16; let e = h(); \
             (self.n); (self.v.len()); (a + 1); (b); (c); (d); (e); (*r); (s.len()); (a.wrapping_add(1)); (a.count_ones()); (u32::MAX); (std::i8::MIN); (K); (a << 2); (1 + 2); } }",
            |ctx| {
                let ty = |t: &str| prim_type(ctx, find(ctx, t));
                assert_eq!(ty("(self.n)"), Some("u16"));
                assert_eq!(ty("(self.v.len())"), Some("usize"));
                assert_eq!(ty("(a + 1)"), Some("u32"));
                assert_eq!(ty("(b)"), Some("u8"));
                assert_eq!(ty("(c)"), Some("f64"));
                assert_eq!(ty("(d)"), Some("i16"));
                assert_eq!(ty("(e)"), None);
                assert_eq!(ty("(*r)"), Some("i64"));
                assert_eq!(ty("(s.len())"), Some("usize"));
                assert_eq!(ty("(a.wrapping_add(1))"), Some("u32"));
                assert_eq!(ty("(a.count_ones())"), Some("u32"));
                assert_eq!(ty("(u32::MAX)"), Some("u32"));
                assert_eq!(ty("(std::i8::MIN)"), Some("i8"));
                assert_eq!(ty("(K)"), Some("u8"));
                assert_eq!(ty("(a << 2)"), Some("u32"));
                assert_eq!(ty("(1 + 2)"), None);
            },
        );
    }

    #[test]
    fn consts_and_equality() {
        with_ctx(
            "const A: i32 = -5;\nfn f(x: i32) { (A); (-3); ('\\n'); (b'a'); (\"s\"); (i8::MIN); (x.y); (FOO); (u32::MAX); (x < 1); (1 > x); (f(x)); (f(x)); }",
            |ctx| {
                let v = |t: &str| eval_const(ctx, find(ctx, t)).map(|k| k.val);
                assert_eq!(v("(A)"), Some(Const::Int(-5)));
                assert_eq!(v("(-3)"), Some(Const::Int(-3)));
                assert_eq!(v("('\\n')"), Some(Const::Char('\n')));
                assert_eq!(v("(b'a')"), Some(Const::Int(97)));
                assert_eq!(v("(\"s\")"), Some(Const::Str("s".into())));
                assert_eq!(v("(i8::MIN)"), Some(Const::Int(-128)));
                assert_eq!(v("(FOO)"), None);
                assert!(maybe_const(ctx, find(ctx, "(FOO)")));
                assert!(maybe_const(ctx, find(ctx, "(u32::MAX)")));
                assert!(!maybe_const(ctx, find(ctx, "(x.y)")));
                assert!(eq_expr_value(ctx, find(ctx, "(x < 1)"), find(ctx, "(1 > x)")));
                let calls: Vec<_> = ctx.nodes.iter().filter(|n| ctx.text(**n) == "(f(x))").copied().collect();
                assert!(!eq_expr_value(ctx, calls[0], calls[1]));
                assert!(can_have_side_effects(ctx, calls[0]));
                assert!(!can_have_side_effects(ctx, find(ctx, "(x.y)")));
            },
        );
    }
}
