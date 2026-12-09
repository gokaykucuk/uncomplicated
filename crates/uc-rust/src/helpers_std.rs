//! Helpers for rules about standard library APIs: iterators, collections, strings, I/O.
//!
//! Method names alone are ambiguous without types, so these helpers recognize a std type only
//! from local evidence: literals, constructors (`Vec::new()`, `vec![]`, `String::from(..)`),
//! typed bindings and parameters, fields of structs declared in the same file, and well-known
//! method chains (`v.iter().map(..)`, `(0..n)`, `s.split(',')`). Anything else is unknown.

use tree_sitter::Node;

use crate::Ctx;
use crate::helpers::{
    binary_op, block_tail, call_path, enclosing_impl, int_value, is_std, last_segment, macro_name, method_call, named,
    operands, path_text, resolve, strip_parens, type_args, type_name, unary,
};
use crate::scope;

const MAX_DEPTH: u32 = 8;

// ---- constants -------------------------------------------------------------------------------

/// Value of an integer constant expression: integer literals, negation, parentheses and integer
/// arithmetic. With `items`, identifiers naming a `const` item in scope are followed too (like
/// Clippy's `ConstEvalCtxt::eval`); without, only the expression itself counts (`eval_local`).
pub fn const_int(ctx: &Ctx<'_>, e: Node<'_>, items: bool) -> Option<i128> {
    const_int_d(ctx, e, items, 0)
}

fn const_int_d(ctx: &Ctx<'_>, e: Node<'_>, items: bool, depth: u32) -> Option<i128> {
    if depth > MAX_DEPTH {
        return None;
    }
    let e = strip_parens(e);
    match e.kind() {
        "integer_literal" => int_value(ctx, e),
        "unary_expression" => {
            let (op, inner) = unary(e)?;
            let v = const_int_d(ctx, inner, items, depth + 1)?;
            match op {
                "-" => v.checked_neg(),
                _ => None,
            }
        }
        "binary_expression" => {
            let (l, r) = operands(e)?;
            let (a, b) = (const_int_d(ctx, l, items, depth + 1)?, const_int_d(ctx, r, items, depth + 1)?);
            match binary_op(e)? {
                "+" => a.checked_add(b),
                "-" => a.checked_sub(b),
                "*" => a.checked_mul(b),
                "/" => a.checked_div(b),
                "%" => a.checked_rem(b),
                "<<" => u32::try_from(b).ok().filter(|s| *s < 64).and_then(|s| a.checked_shl(s)),
                ">>" => u32::try_from(b).ok().filter(|s| *s < 128).and_then(|s| a.checked_shr(s)),
                "&" => Some(a & b),
                "|" => Some(a | b),
                "^" => Some(a ^ b),
                _ => None,
            }
        }
        "identifier" if items => {
            let name = ctx.text(e);
            // Constants are upper case (`non_upper_case_globals`); that spares most lookups.
            if !name.starts_with(|c: char| c.is_ascii_uppercase()) || scope::lookup(ctx, name, e).is_some() {
                return None;
            }
            let item = find_const(ctx, name, e)?;
            const_int_d(ctx, item.child_by_field_name("value")?, items, depth + 1)
        }
        _ => None,
    }
}

/// The `const` item `name` visible at `at`: declared in an enclosing block, module or the file.
pub fn find_const<'t>(ctx: &Ctx<'t>, name: &str, at: Node<'t>) -> Option<Node<'t>> {
    for anc in ctx.ancestors(at) {
        let scope_like = match anc.kind() {
            "block" | "source_file" => true,
            "declaration_list" => ctx.parent(anc).is_some_and(|p| p.kind() == "mod_item"),
            _ => false,
        };
        if !scope_like {
            continue;
        }
        let mut c = anc.walk();
        let found = anc
            .named_children(&mut c)
            .find(|n| n.kind() == "const_item" && n.child_by_field_name("name").is_some_and(|nm| ctx.text(nm) == name));
        if found.is_some() {
            return found;
        }
    }
    None
}

// ---- std types -------------------------------------------------------------------------------

/// Standard types the syntax can identify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Std {
    String,
    Str,
    Vec,
    Slice,
    Array,
    VecDeque,
    HashMap,
    HashSet,
    BTreeMap,
    BTreeSet,
    BinaryHeap,
    LinkedList,
    Option,
    Result,
    Char,
    Bool,
    Int,
    Float,
}

impl Std {
    /// Types whose `.iter()` yields references to their elements.
    pub fn iter_yields_refs(self) -> bool {
        matches!(
            self,
            Std::Vec
                | Std::Slice
                | Std::Array
                | Std::VecDeque
                | Std::HashSet
                | Std::BTreeSet
                | Std::BinaryHeap
                | Std::LinkedList
                | Std::Option
                | Std::Result
        )
    }

    /// `Vec`, slices and arrays.
    pub fn is_sequence(self) -> bool {
        matches!(self, Std::Vec | Std::Slice | Std::Array)
    }

    /// `String` and `str`.
    pub fn is_string(self) -> bool {
        matches!(self, Std::String | Std::Str)
    }

    pub fn is_map(self) -> bool {
        matches!(self, Std::HashMap | Std::BTreeMap)
    }
}

/// A std type seen through `refs` references (`&&str` → `Str` with 2 references).
#[derive(Debug, Clone, Copy)]
pub struct StdTy<'t> {
    pub std: Std,
    pub refs: u8,
    /// Length of an array, when constant.
    pub len: Option<i128>,
    /// Element type of a `Vec`, array, slice, collection or `Option` (first type argument).
    pub elem: Option<Node<'t>>,
}

impl<'t> StdTy<'t> {
    fn of(std: Std) -> Self {
        Self { std, refs: 0, len: None, elem: None }
    }

    fn with_refs(mut self, refs: u8) -> Self {
        self.refs = refs;
        self
    }
}

/// Std collections by path under `std::collections` (`HashMap`, `hash_map::HashMap`...).
const COLLECTIONS: &[(&str, &str, Std)] = &[
    ("VecDeque", "vec_deque", Std::VecDeque),
    ("HashMap", "hash_map", Std::HashMap),
    ("HashSet", "hash_set", Std::HashSet),
    ("BTreeMap", "btree_map", Std::BTreeMap),
    ("BTreeSet", "btree_set", Std::BTreeSet),
    ("BinaryHeap", "binary_heap", Std::BinaryHeap),
    ("LinkedList", "linked_list", Std::LinkedList),
];

/// The std type a resolved path names (`std::string::String` → `String`).
pub fn std_of_path(path: &str) -> Option<Std> {
    if is_std(path, "string::String") {
        return Some(Std::String);
    }
    if is_std(path, "vec::Vec") {
        return Some(Std::Vec);
    }
    if is_std(path, "option::Option") {
        return Some(Std::Option);
    }
    if is_std(path, "result::Result") || is_std(path, "io::Result") || is_std(path, "fmt::Result") {
        return Some(Std::Result);
    }
    for (name, module, std) in COLLECTIONS {
        if path.ends_with(name)
            && (is_std(path, &format!("collections::{name}"))
                || is_std(path, &format!("collections::{module}::{name}")))
        {
            return Some(*std);
        }
    }
    None
}

/// The std type a type node denotes, references counted.
pub fn type_std<'t>(ctx: &Ctx<'t>, ty: Node<'t>) -> Option<StdTy<'t>> {
    type_std_d(ctx, ty, 0)
}

fn type_std_d<'t>(ctx: &Ctx<'t>, ty: Node<'t>, depth: u32) -> Option<StdTy<'t>> {
    if depth > MAX_DEPTH {
        return None;
    }
    match ty.kind() {
        "reference_type" => {
            let inner = type_std_d(ctx, ty.child_by_field_name("type")?, depth + 1)?;
            Some(inner.with_refs(inner.refs.saturating_add(1)))
        }
        "array_type" => {
            let elem = ty.child_by_field_name("element");
            Some(match ty.child_by_field_name("length") {
                Some(l) => StdTy { std: Std::Array, refs: 0, len: const_int(ctx, l, true), elem },
                None => StdTy { std: Std::Slice, refs: 0, len: None, elem },
            })
        }
        "primitive_type" => {
            let t = ctx.text(ty);
            let std = match t {
                "str" => Std::Str,
                "char" => Std::Char,
                "bool" => Std::Bool,
                _ if crate::helpers::INT_TYPES.contains(&t) => Std::Int,
                _ if crate::helpers::FLOAT_TYPES.contains(&t) => Std::Float,
                _ => return None,
            };
            Some(StdTy::of(std))
        }
        "type_identifier" | "scoped_type_identifier" => {
            let std = std_of_path(&resolve(ctx, &path_text(ctx, ty)))?;
            Some(StdTy::of(std))
        }
        "generic_type" => {
            let base = ty.child_by_field_name("type")?;
            let std = std_of_path(&resolve(ctx, &path_text(ctx, base)))?;
            let elem = ty.child_by_field_name("type_arguments").and_then(|a| type_args(a).into_iter().next());
            Some(StdTy { std, refs: 0, len: None, elem })
        }
        _ => None,
    }
}

/// The std type of an expression, when local evidence tells it.
pub fn expr_std<'t>(ctx: &Ctx<'t>, e: Node<'t>) -> Option<StdTy<'t>> {
    expr_std_d(ctx, e, 0)
}

fn expr_std_d<'t>(ctx: &Ctx<'t>, e: Node<'t>, depth: u32) -> Option<StdTy<'t>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let e = strip_parens(e);
    match e.kind() {
        "string_literal" | "raw_string_literal" => {
            let t = ctx.text(e);
            if t.starts_with('b') {
                Some(StdTy::of(Std::Array).with_refs(1))
            } else if t.starts_with('c') {
                None
            } else {
                Some(StdTy::of(Std::Str).with_refs(1))
            }
        }
        "char_literal" => Some(StdTy::of(if ctx.text(e).starts_with('b') { Std::Int } else { Std::Char })),
        "integer_literal" => Some(StdTy::of(Std::Int)),
        "float_literal" => Some(StdTy::of(Std::Float)),
        "boolean_literal" => Some(StdTy::of(Std::Bool)),
        "array_expression" => {
            let len = match e.child_by_field_name("length") {
                Some(l) => const_int(ctx, l, true),
                None => Some(named(e).len() as i128),
            };
            Some(StdTy { std: Std::Array, refs: 0, len, elem: None })
        }
        "reference_expression" => {
            let inner = expr_std_d(ctx, e.child_by_field_name("value")?, depth + 1)?;
            Some(inner.with_refs(inner.refs.saturating_add(1)))
        }
        "unary_expression" => {
            let ("*", inner) = unary(e)? else { return None };
            let t = expr_std_d(ctx, inner, depth + 1)?;
            match (t.refs, t.std) {
                (0, Std::String) => Some(StdTy::of(Std::Str)),
                (0, Std::Vec) => Some(StdTy { std: Std::Slice, ..t }),
                (0, _) => None,
                (r, _) => Some(t.with_refs(r - 1)),
            }
        }
        "type_cast_expression" => type_std_d(ctx, e.child_by_field_name("type")?, depth + 1),
        "macro_invocation" => match macro_name(ctx, e)? {
            "format" => Some(StdTy::of(Std::String)),
            "vec" => Some(StdTy::of(Std::Vec)),
            _ => None,
        },
        "call_expression" => {
            if let Some(p) = call_path(ctx, e) {
                return ctor_std(&p);
            }
            let m = method_call(ctx, e)?;
            method_std(ctx, &m, depth)
        }
        "identifier" => {
            let b = scope::binding_of(ctx, e)?;
            if let Some(t) = b.ty {
                return type_std_d(ctx, t, depth + 1);
            }
            if b.kind == scope::BindingKind::Let {
                return expr_std_d(ctx, b.init?, depth + 1);
            }
            None
        }
        "field_expression" => type_std_d(ctx, field_type(ctx, e)?, depth + 1),
        "index_expression" => {
            let parts = named(e);
            let (base, idx) = (*parts.first()?, *parts.get(1)?);
            let b = expr_std_d(ctx, base, depth + 1)?;
            if strip_parens(idx).kind() == "range_expression" {
                return match b.std {
                    Std::String | Std::Str => Some(StdTy::of(Std::Str)),
                    Std::Vec | Std::Array | Std::Slice => {
                        Some(StdTy { std: Std::Slice, refs: 0, len: None, elem: b.elem })
                    }
                    _ => None,
                };
            }
            match b.std {
                Std::Vec | Std::Array | Std::Slice | Std::VecDeque => type_std_d(ctx, b.elem?, depth + 1),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Type returned by a std constructor path.
fn ctor_std(path: &str) -> Option<StdTy<'static>> {
    let (ty, f) = path.rsplit_once("::")?;
    if is_std(path, "option::Option::Some") {
        return Some(StdTy::of(Std::Option));
    }
    if is_std(path, "result::Result::Ok") || is_std(path, "result::Result::Err") {
        return Some(StdTy::of(Std::Result));
    }
    let std = std_of_path(ty)?;
    let ok = match std {
        Std::String => matches!(f, "new" | "from" | "with_capacity" | "default" | "from_iter"),
        Std::Vec => matches!(f, "new" | "from" | "with_capacity" | "default" | "from_iter"),
        Std::VecDeque
        | Std::HashMap
        | Std::HashSet
        | Std::BTreeMap
        | Std::BTreeSet
        | Std::BinaryHeap
        | Std::LinkedList => {
            matches!(f, "new" | "with_capacity" | "default" | "from" | "from_iter")
        }
        _ => false,
    };
    ok.then(|| StdTy::of(std))
}

/// Type returned by a method call, when the name and the receiver tell it.
fn method_std<'t>(ctx: &Ctx<'t>, m: &crate::helpers::MethodCall<'t>, depth: u32) -> Option<StdTy<'t>> {
    let recv = || expr_std_d(ctx, m.receiver, depth + 1);
    let n = m.args.len();
    match (m.name, n) {
        // `ToString::to_string` always returns a `String`.
        ("to_string", 0) => Some(StdTy::of(Std::String)),
        ("as_str", 0) => Some(StdTy::of(Std::Str).with_refs(1)),
        ("to_owned" | "clone", 0) => {
            let r = recv()?;
            let unsized_ = matches!(r.std, Std::Str | Std::Slice);
            if m.name == "to_owned" && r.refs <= 1 && unsized_ {
                return Some(StdTy { std: if r.std == Std::Str { Std::String } else { Std::Vec }, refs: 0, ..r });
            }
            // `Clone::clone` on `&&T` clones the inner reference; on `&T` (T sized) the value.
            let refs = match r.refs {
                0 => 0,
                1 if unsized_ => 1,
                1 => 0,
                k => k - 1,
            };
            Some(r.with_refs(refs))
        }
        ("trim" | "trim_start" | "trim_end" | "trim_left" | "trim_right", 0)
        | ("trim_matches" | "trim_start_matches" | "trim_end_matches", 1) => {
            recv().filter(|r| r.std.is_string()).map(|_| StdTy::of(Std::Str).with_refs(1))
        }
        ("to_uppercase" | "to_lowercase" | "to_ascii_uppercase" | "to_ascii_lowercase", 0)
        | ("repeat" | "replace", _) => recv().filter(|r| r.std.is_string()).map(|_| StdTy::of(Std::String)),
        ("to_vec", 0) => {
            recv().filter(|r| r.std.is_sequence()).map(|r| StdTy { std: Std::Vec, refs: 0, len: None, ..r })
        }
        ("as_slice", 0) => {
            recv().filter(|r| r.std.is_sequence()).map(|r| StdTy { std: Std::Slice, refs: 1, len: None, ..r })
        }
        ("into_bytes", 0) => recv().filter(|r| r.std == Std::String).map(|_| StdTy::of(Std::Vec)),
        ("collect", 0) => {
            let targs = m.turbofish?;
            type_std_d(ctx, *type_args(targs).first()?, depth + 1)
        }
        _ => None,
    }
}

/// Declared type of a struct field accessed with `value.field`, when the struct is declared in
/// this file and the value's type is known (`self` in an `impl`, a typed binding).
pub fn field_type<'t>(ctx: &Ctx<'t>, fe: Node<'t>) -> Option<Node<'t>> {
    if fe.kind() != "field_expression" {
        return None;
    }
    let value = strip_parens(fe.child_by_field_name("value")?);
    let field = fe.child_by_field_name("field")?;
    let impl_type = || {
        let f = ctx.enclosing_fn_item(fe)?;
        let (imp, _) = enclosing_impl(ctx, f)?;
        imp.child_by_field_name("type")
    };
    let owner_ty = match value.kind() {
        "self" => impl_type()?,
        "identifier" => scope::binding_of(ctx, value)?.ty?,
        _ => return None,
    };
    // A local type name (`S`, `&mut S<T>`, `Self`): a path (`other::S`) may name another struct.
    let local_name = |mut t: Node<'t>| {
        while matches!(t.kind(), "reference_type" | "generic_type") {
            t = t.child_by_field_name("type")?;
        }
        (t.kind() == "type_identifier").then(|| type_name(ctx, t))
    };
    let mut owner = local_name(owner_ty)?;
    if owner == "Self" {
        owner = local_name(impl_type()?)?;
    }
    let st = find_struct(ctx, owner)?;
    let body = st.child_by_field_name("body")?;
    let fname = ctx.text(field);
    match body.kind() {
        "field_declaration_list" => named(body)
            .into_iter()
            .filter(|f| f.kind() == "field_declaration")
            .find(|f| f.child_by_field_name("name").is_some_and(|n| ctx.text(n) == fname))?
            .child_by_field_name("type"),
        "ordered_field_declaration_list" => {
            let i: usize = fname.parse().ok()?;
            let mut c = body.walk();
            body.children_by_field_name("type", &mut c).nth(i)
        }
        _ => None,
    }
}

/// The struct named `name` declared at the top level of the file or in its inline modules, if
/// exactly one is.
pub fn find_struct<'t>(ctx: &Ctx<'t>, name: &str) -> Option<Node<'t>> {
    fn walk<'t>(ctx: &Ctx<'t>, list: Node<'t>, name: &str, out: &mut Vec<Node<'t>>) {
        let mut c = list.walk();
        for n in list.named_children(&mut c) {
            match n.kind() {
                "struct_item" if n.child_by_field_name("name").is_some_and(|nm| ctx.text(nm) == name) => out.push(n),
                "mod_item" => {
                    if let Some(b) = n.child_by_field_name("body") {
                        walk(ctx, b, name, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(ctx, ctx.root, name, &mut out);
    (out.len() == 1).then(|| out[0])
}

// ---- iterators -------------------------------------------------------------------------------

/// Iterator adapters: an iterator when their receiver is one.
pub const ADAPTERS: &[&str] = &[
    "map",
    "filter",
    "filter_map",
    "enumerate",
    "zip",
    "chain",
    "rev",
    "skip",
    "take",
    "step_by",
    "skip_while",
    "take_while",
    "map_while",
    "peekable",
    "fuse",
    "inspect",
    "flat_map",
    "flatten",
    "cloned",
    "copied",
    "cycle",
    "scan",
    "by_ref",
];

/// Adapters that keep the item type.
const SAME_ITEMS: &[&str] = &[
    "filter",
    "skip",
    "take",
    "rev",
    "step_by",
    "skip_while",
    "take_while",
    "peekable",
    "fuse",
    "inspect",
    "chain",
    "cycle",
    "by_ref",
];

/// Methods returning an iterator whatever their receiver (std and ecosystem conventions).
const SOURCES: &[&str] = &[
    "iter",
    "iter_mut",
    "into_iter",
    "chars",
    "char_indices",
    "bytes",
    "lines",
    "split_whitespace",
    "split_ascii_whitespace",
    "encode_utf16",
    "keys",
    "values",
    "values_mut",
    "into_keys",
    "into_values",
    "drain",
    "windows",
    "chunks",
    "chunks_exact",
    "rchunks",
    "rchunks_exact",
    "chunks_mut",
    "chunks_exact_mut",
];

/// `str` methods taking a pattern and returning an iterator.
const STR_PATTERN_SOURCES: &[(&str, usize)] = &[
    ("split", 1),
    ("rsplit", 1),
    ("split_terminator", 1),
    ("rsplit_terminator", 1),
    ("split_inclusive", 1),
    ("splitn", 2),
    ("rsplitn", 2),
    ("matches", 1),
    ("rmatches", 1),
    ("match_indices", 1),
    ("rmatch_indices", 1),
];

/// Free functions returning an iterator.
const ITER_FNS: &[&str] = &[
    "iter::repeat",
    "iter::repeat_with",
    "iter::repeat_n",
    "iter::once",
    "iter::once_with",
    "iter::empty",
    "iter::from_fn",
    "iter::successors",
    "iter::zip",
    "env::args",
    "env::args_os",
    "env::vars",
    "env::vars_os",
];

/// Whether a `str` pattern argument is a literal (`','`, `", "`): evidence of `str` methods.
pub fn is_str_pattern_literal(n: Node<'_>) -> bool {
    let n = strip_parens(n);
    matches!(n.kind(), "char_literal" | "string_literal" | "raw_string_literal")
}

/// `start..end` parts: (start, operator, end). tree-sitter-rust 0.24 parses `..=end` as the
/// assignment `(..) = end`; that shape is recognized too.
pub fn range_parts<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<(Option<Node<'t>>, &'t str, Option<Node<'t>>)> {
    if n.kind() == "assignment_expression" && ctx.text(n).starts_with("..=") {
        let left = n.child_by_field_name("left")?;
        return (left.kind() == "range_expression" && left.named_child_count() == 0)
            .then(|| (None, "..=", n.child_by_field_name("right")));
    }
    if n.kind() != "range_expression" {
        return None;
    }
    let mut c = n.walk();
    let mut start = None;
    let mut op = None;
    let mut end = None;
    for ch in n.children(&mut c) {
        match ch.kind() {
            ".." | "..=" | "..." => op = Some(ctx.text(ch)),
            "line_comment" | "block_comment" => {}
            _ if ch.is_named() => {
                if op.is_none() {
                    start = Some(ch);
                } else {
                    end = Some(ch);
                }
            }
            _ => {}
        }
    }
    Some((start, op?, end))
}

/// Whether the expression is a std iterator, from evidence: a range with a start, an
/// iterator-producing function or method (`iter()`, `chars()`, `iter::repeat(..)`), an adapter
/// of an iterator, or a binding initialized with one or typed as one (`impl Iterator`,
/// `std::slice::Iter`, a type parameter bounded by `Iterator`).
pub fn is_iterator(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    is_iterator_d(ctx, e, 0)
}

fn is_iterator_d(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    let e = strip_parens(e);
    match e.kind() {
        "range_expression" => range_parts(ctx, e).is_some_and(|(s, _, _)| s.is_some()),
        "reference_expression" => {
            let mut c = e.walk();
            e.children(&mut c).any(|ch| ch.kind() == "mutable_specifier")
                && e.child_by_field_name("value").is_some_and(|v| is_iterator_d(ctx, v, depth + 1))
        }
        "call_expression" => {
            if let Some(p) = call_path(ctx, e) {
                return ITER_FNS.iter().any(|f| is_std(&p, f));
            }
            let Some(m) = method_call(ctx, e) else { return false };
            if ADAPTERS.contains(&m.name) {
                return is_iterator_d(ctx, m.receiver, depth + 1);
            }
            if SOURCES.contains(&m.name) {
                return true;
            }
            if let Some((_, n)) = STR_PATTERN_SOURCES.iter().find(|(name, _)| *name == m.name) {
                return m.args.len() == *n
                    && (m.args.last().is_some_and(|a| is_str_pattern_literal(*a))
                        || expr_std_d(ctx, m.receiver, depth + 1)
                            .is_some_and(|t| t.std.is_string() || t.std.is_sequence()));
            }
            false
        }
        "identifier" => {
            let Some(b) = scope::binding_of(ctx, e) else { return false };
            if let Some(t) = b.ty {
                return is_iterator_type(ctx, t, e);
            }
            b.kind == scope::BindingKind::Let && b.init.is_some_and(|i| is_iterator_d(ctx, i, depth + 1))
        }
        "field_expression" => field_type(ctx, e).is_some_and(|t| is_iterator_type(ctx, t, e)),
        _ => false,
    }
}

const ITER_TRAITS: &[&str] = &["Iterator", "DoubleEndedIterator", "ExactSizeIterator", "FusedIterator"];

/// Std iterator structs (last path segment), for typed bindings (`it: std::slice::Iter<u8>`).
const ITER_TYPES: &[&str] = &[
    "Iter",
    "IterMut",
    "IntoIter",
    "Chars",
    "CharIndices",
    "Bytes",
    "Lines",
    "Split",
    "SplitN",
    "SplitWhitespace",
    "SplitTerminator",
    "Range",
    "RangeInclusive",
    "RangeFrom",
    "Peekable",
    "Enumerate",
    "Rev",
    "Skip",
    "Take",
    "Zip",
    "Chain",
    "Cycle",
    "Map",
    "Filter",
    "FilterMap",
    "FlatMap",
    "Flatten",
    "StepBy",
    "Keys",
    "Values",
    "Drain",
    "Args",
    "ArgsOs",
    "Repeat",
    "Once",
    "Windows",
    "Chunks",
];

/// Whether a trait path names one of the std iterator traits.
fn is_iter_trait(ctx: &Ctx<'_>, t: Node<'_>) -> bool {
    let base = if t.kind() == "generic_type" { t.child_by_field_name("type") } else { Some(t) };
    let Some(base) = base else { return false };
    let path = path_text(ctx, base);
    let resolved = resolve(ctx, &path);
    let last = last_segment(&resolved);
    ITER_TRAITS.contains(&last) && (resolved == last || resolved.starts_with("std::") || resolved.starts_with("core::"))
}

/// Whether a type node is an iterator type.
pub fn is_iterator_type(ctx: &Ctx<'_>, ty: Node<'_>, at: Node<'_>) -> bool {
    match ty.kind() {
        "abstract_type" | "dynamic_type" => ty.child_by_field_name("trait").is_some_and(|t| is_iter_trait(ctx, t)),
        "reference_type" => {
            let mut c = ty.walk();
            ty.children(&mut c).any(|ch| ch.kind() == "mutable_specifier")
                && ty.child_by_field_name("type").is_some_and(|t| is_iterator_type(ctx, t, at))
        }
        "generic_type" | "scoped_type_identifier" | "type_identifier" => {
            let base = if ty.kind() == "generic_type" { ty.child_by_field_name("type") } else { Some(ty) };
            let Some(base) = base else { return false };
            let path = resolve(ctx, &path_text(ctx, base));
            if is_std(&path, "boxed::Box") {
                return ty
                    .child_by_field_name("type_arguments")
                    .and_then(|a| type_args(a).into_iter().next())
                    .is_some_and(|t| is_iterator_type(ctx, t, at));
            }
            if (path.starts_with("std::") || path.starts_with("core::") || path.starts_with("alloc::"))
                && ITER_TYPES.contains(&last_segment(&path))
            {
                return true;
            }
            ty.kind() == "type_identifier" && type_param_is_iterator(ctx, ctx.text(ty), at)
        }
        _ => false,
    }
}

/// Whether `name` is a type parameter of the function enclosing `at` bounded by an iterator
/// trait (`<I: Iterator>` or `where I: Iterator`).
fn type_param_is_iterator(ctx: &Ctx<'_>, name: &str, at: Node<'_>) -> bool {
    let Some(f) = ctx.enclosing_fn_item(at) else { return false };
    let bounded = |bounds: Node<'_>| named(bounds).into_iter().any(|b| is_iter_trait(ctx, b));
    if let Some(tps) = f.child_by_field_name("type_parameters") {
        for tp in named(tps) {
            if tp.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
                && tp.child_by_field_name("bounds").is_some_and(bounded)
            {
                return true;
            }
        }
    }
    let mut c = f.walk();
    let wc = f.children(&mut c).find(|ch| ch.kind() == "where_clause");
    wc.is_some_and(|wc| {
        named(wc).into_iter().any(|p| {
            p.kind() == "where_predicate"
                && p.child_by_field_name("left").is_some_and(|l| ctx.text(l) == name)
                && p.child_by_field_name("bounds").is_some_and(bounded)
        })
    })
}

/// What the items of an iterator (or the value of an `Option`) are known to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Items {
    /// References (`&T`, `T` unknown).
    Ref,
    /// References to a known std type (`&String`, `&Vec<T>`).
    RefTo(Std),
    /// String slices (`&str`).
    Str,
}

/// `Ref`, or `RefTo` when the referenced (element) type is a `String` or a `Vec`.
fn ref_to(ctx: &Ctx<'_>, elem: Option<Node<'_>>) -> Items {
    match elem.and_then(|e| type_std(ctx, e)) {
        Some(t) if t.refs == 0 && matches!(t.std, Std::String | Std::Vec) => Items::RefTo(t.std),
        _ => Items::Ref,
    }
}

/// Item kind of an iterator chain, when the source tells it: `.iter()` on a sequence or set,
/// `.keys()`/`.values()` on a map, `str` splitting methods, slice windows and chunks.
pub fn iter_items(ctx: &Ctx<'_>, e: Node<'_>) -> Option<Items> {
    iter_items_d(ctx, e, 0)
}

fn iter_items_d(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> Option<Items> {
    if depth > MAX_DEPTH {
        return None;
    }
    let e = strip_parens(e);
    let m = method_call(ctx, e)?;
    let recv = || expr_std(ctx, m.receiver);
    match (m.name, m.args.len()) {
        (name, _) if SAME_ITEMS.contains(&name) => iter_items_d(ctx, m.receiver, depth + 1),
        ("iter", 0) => {
            let t = recv().filter(|t| t.std.iter_yields_refs())?;
            Some(if matches!(t.std, Std::Option | Std::Result) { Items::Ref } else { ref_to(ctx, t.elem) })
        }
        ("keys", 0) => recv().filter(|t| t.std.is_map()).map(|t| ref_to(ctx, t.elem)),
        ("values", 0) => recv().filter(|t| t.std.is_map()).map(|_| Items::Ref),
        ("split_whitespace" | "split_ascii_whitespace", 0) => Some(Items::Str),
        ("lines", 0) => recv().filter(|t| t.std.is_string()).map(|_| Items::Str),
        ("windows" | "chunks" | "chunks_exact" | "rchunks" | "rchunks_exact", 1) => {
            recv().filter(|t| t.std.is_sequence()).map(|_| Items::Ref)
        }
        (name, n) if STR_PATTERN_SOURCES.iter().any(|(s, k)| *s == name && *k == n) => {
            let r = recv();
            if r.is_some_and(|t| t.std.is_string()) || m.args.last().is_some_and(|a| is_str_pattern_literal(*a)) {
                Some(Items::Str)
            } else if r.is_some_and(|t| t.std.is_sequence())
                && matches!(name, "split" | "rsplit" | "splitn" | "rsplitn")
            {
                Some(Items::Ref)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Value kind of an `Option` (or `Result`) produced by a method chain: `x.as_ref()`,
/// `x.as_deref()` (any receiver), `.get(..)`, `.first()`, `.last()` on a known collection.
pub fn option_items(ctx: &Ctx<'_>, e: Node<'_>) -> Option<Items> {
    let e = strip_parens(e);
    let m = method_call(ctx, e)?;
    let recv = || expr_std(ctx, m.receiver);
    let option_elem = || recv().filter(|t| t.refs == 0 && t.std == Std::Option).and_then(|t| t.elem);
    match (m.name, m.args.len()) {
        ("as_ref", 0) => Some(ref_to(ctx, option_elem())),
        ("as_deref", 0) => {
            let elem = option_elem().and_then(|e| type_std(ctx, e));
            Some(if elem.is_some_and(|t| t.refs == 0 && t.std == Std::String) { Items::Str } else { Items::Ref })
        }
        ("get", 1) if strip_parens(m.args[0]).kind() != "range_expression" => {
            let t = recv()?;
            if t.std.is_sequence() || t.std == Std::VecDeque {
                Some(ref_to(ctx, t.elem))
            } else {
                t.std.is_map().then_some(Items::Ref)
            }
        }
        ("first" | "last", 0) => recv().filter(|t| t.std.is_sequence()).map(|t| ref_to(ctx, t.elem)),
        _ => None,
    }
}

/// Whether an expression is a std `Option` or `Result`, from evidence (a typed binding, a
/// constructor, a method chain that produces one).
pub fn is_option_or_result(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    if expr_std(ctx, e).is_some_and(|t| t.refs == 0 && matches!(t.std, Std::Option | Std::Result)) {
        return true;
    }
    option_items(ctx, e).is_some()
}

// ---- blocks ----------------------------------------------------------------------------------

/// The value expression of a closure body: the body itself, or the tail of a block body
/// without statements (`|x| { x.f() }` → `x.f()`).
pub fn closure_value<'t>(body: Node<'t>) -> Node<'t> {
    let mut b = strip_parens(body);
    while b.kind() == "block" && named(b).len() == 1 {
        match block_tail(b) {
            Some(t) => b = strip_parens(t),
            None => break,
        }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::with_ctx;

    fn find<'t>(ctx: &Ctx<'t>, kind: &str, text: &str) -> Node<'t> {
        *ctx.nodes
            .iter()
            .rev()
            .find(|n| n.kind() == kind && ctx.text(**n) == text)
            .unwrap_or_else(|| panic!("{kind} {text}"))
    }

    #[test]
    fn constants() {
        with_ctx("const N: usize = 4;\nfn f(n: usize) { let a = (N - 4, 2 * 3 + 1, -5, 1 << 3, M, n); }", |ctx| {
            let t = find(ctx, "tuple_expression", "(N - 4, 2 * 3 + 1, -5, 1 << 3, M, n)");
            let vals: Vec<Option<i128>> = named(t).into_iter().map(|e| const_int(ctx, e, true)).collect();
            assert_eq!(vals, vec![Some(0), Some(7), Some(-5), Some(8), None, None]);
            assert_eq!(const_int(ctx, named(t)[0], false), None);
        });
    }

    #[test]
    fn std_types() {
        with_ctx(
            "use std::collections::HashMap;\nstruct S { name: String, buf: [u8; 4] }\nimpl S { fn f(&self, a: &&str, m: HashMap<u8, u8>, v: &mut Vec<String>) { a; m; v; self.name; self.buf; v[0]; String::from_utf8_lossy(b); \"x\".to_owned(); format!(\"\"); [0u8; 3]; s.clone(); } }",
            |ctx| {
                let std = |kind: &str, text: &str| expr_std(ctx, find(ctx, kind, text)).map(|t| (t.std, t.refs, t.len));
                assert_eq!(std("identifier", "a"), Some((Std::Str, 2, None)));
                assert_eq!(std("identifier", "m"), Some((Std::HashMap, 0, None)));
                assert_eq!(std("identifier", "v"), Some((Std::Vec, 1, None)));
                assert_eq!(std("field_expression", "self.name"), Some((Std::String, 0, None)));
                assert_eq!(std("field_expression", "self.buf"), Some((Std::Array, 0, Some(4))));
                assert_eq!(std("index_expression", "v[0]"), Some((Std::String, 0, None)));
                assert_eq!(std("call_expression", "String::from_utf8_lossy(b)"), None);
                assert_eq!(std("call_expression", "\"x\".to_owned()"), Some((Std::String, 0, None)));
                assert_eq!(std("macro_invocation", "format!(\"\")"), Some((Std::String, 0, None)));
                assert_eq!(std("array_expression", "[0u8; 3]"), Some((Std::Array, 0, Some(3))));
                assert_eq!(std("call_expression", "s.clone()"), None);
            },
        );
    }

    #[test]
    fn iterators() {
        with_ctx(
            "fn f<I: Iterator<Item = u8>, J>(a: impl Iterator<Item = u8>, b: &mut dyn Iterator<Item = u8>, i: I, j: J, it: std::slice::Iter<u8>, s: &str) where J: DoubleEndedIterator { a; b; i; j; it; let k = v.iter().map(g); k; (0..); ..5; std::iter::repeat(1); s.split(','); x.split(y); x.skip(1); }",
            |ctx| {
                for (kind, text, want) in [
                    ("identifier", "a", true),
                    ("identifier", "b", true),
                    ("identifier", "i", true),
                    ("identifier", "j", true),
                    ("identifier", "it", true),
                    ("identifier", "k", true),
                    ("parenthesized_expression", "(0..)", true),
                    ("range_expression", "..5", false),
                    ("call_expression", "std::iter::repeat(1)", true),
                    ("call_expression", "s.split(',')", true),
                    ("call_expression", "x.split(y)", false),
                    ("call_expression", "x.skip(1)", false),
                ] {
                    let n = ctx.nodes.iter().rev().find(|n| n.kind() == kind && ctx.text(**n) == text).unwrap();
                    assert_eq!(is_iterator(ctx, *n), want, "{text}");
                }
            },
        );
    }
}
