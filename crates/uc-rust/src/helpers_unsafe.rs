//! Helpers for rules about unsafe code, raw pointers, transmutes and memory.
//!
//! A small model of types (`Ty`) read from type syntax, with their layouts on a 64-bit target;
//! the type of an expression, or the type its context expects, when the syntax spells it out;
//! null pointer expressions; and what is known to be unsafe to call. Everything answers `None`
//! (or `false`) when the syntax doesn't tell.

use tree_sitter::Node;

use crate::Ctx;
use crate::helpers::{
    FLOAT_TYPES, INT_TYPES, block_tail, call_path, call_turbofish, int_value, literal_suffix, method_call, named,
    strip_parens, type_args, unary,
};
use crate::scope;

// ---- types -----------------------------------------------------------------------------------

/// A type as written in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    /// A primitive or path type: its last path segment and its type arguments (`Vec<u8>` →
    /// `Named("Vec", [u8])`). Unsuffixed literals are `{integer}` and `{float}`.
    Named(String, Vec<Ty>),
    Ref {
        mutable: bool,
        inner: Box<Ty>,
    },
    Ptr {
        mutable: bool,
        inner: Box<Ty>,
    },
    Slice(Box<Ty>),
    /// `[T; N]`, with `N` when it's an integer literal.
    Array(Box<Ty>, Option<u64>),
    /// Tuples; `()` is the empty tuple.
    Tuple(Vec<Ty>),
    /// A function pointer (`fn(u8) -> u8`, `unsafe extern "C" fn()`).
    FnPtr,
    /// A trait object (`dyn Trait`).
    Dyn,
    /// `_`, `impl Trait`, `!`, qualified paths...
    Unknown,
}

/// Size and alignment in bytes.
pub type Layout = (u64, u64);

impl Ty {
    pub fn named(name: &str) -> Ty {
        Ty::Named(name.to_string(), Vec::new())
    }

    /// Name of a `Named` type.
    pub fn name(&self) -> Option<&str> {
        match self {
            Ty::Named(n, _) => Some(n),
            _ => None,
        }
    }

    /// Type arguments of a `Named` type.
    pub fn args(&self) -> &[Ty] {
        match self {
            Ty::Named(_, a) => a,
            _ => &[],
        }
    }

    pub fn is_known(&self) -> bool {
        !matches!(self, Ty::Unknown) && self.name() != Some("_")
    }

    pub fn is_int(&self) -> bool {
        self.name().is_some_and(|n| n == "{integer}" || INT_TYPES.contains(&n))
    }

    pub fn is_float(&self) -> bool {
        self.name().is_some_and(|n| n == "{float}" || FLOAT_TYPES.contains(&n))
    }

    /// `bool`, `char`, integers and floats.
    pub fn is_primitive(&self) -> bool {
        self.is_int() || self.is_float() || matches!(self.name(), Some("bool" | "char"))
    }

    /// What a reference or raw pointer points to.
    pub fn pointee(&self) -> Option<&Ty> {
        match self {
            Ty::Ref { inner, .. } | Ty::Ptr { inner, .. } => Some(inner),
            _ => None,
        }
    }

    /// What `*e` gives for an `e` of this type: references, raw pointers and `Box`es.
    pub fn deref(&self) -> Option<&Ty> {
        match self {
            Ty::Ref { inner, .. } | Ty::Ptr { inner, .. } => Some(inner),
            Ty::Named(n, a) if n == "Box" && !a.is_empty() => Some(&a[0]),
            _ => None,
        }
    }

    /// Element type of a raw pointer to a slice (`*const [T]` → `T`).
    pub fn raw_slice_elem(&self) -> Option<&Ty> {
        match self {
            Ty::Ptr { inner, .. } => match &**inner {
                Ty::Slice(e) => Some(e),
                _ => None,
            },
            _ => None,
        }
    }

    /// Size and alignment on a 64-bit target, for primitives, pointers, arrays, tuples and a few
    /// std types. `None` when unknown (user types, generic parameters...).
    pub fn layout(&self) -> Option<Layout> {
        match self {
            Ty::Named(n, args) => {
                let prim = match n.as_str() {
                    "u8" | "i8" | "bool" => Some((1, 1)),
                    "u16" | "i16" | "f16" => Some((2, 2)),
                    "u32" | "i32" | "f32" | "char" => Some((4, 4)),
                    "u64" | "i64" | "f64" | "usize" | "isize" => Some((8, 8)),
                    "u128" | "i128" | "f128" => Some((16, 16)),
                    _ => None,
                };
                if prim.is_some() {
                    return prim;
                }
                if let Some(int) = n.strip_prefix("NonZero")
                    && !int.is_empty()
                {
                    return Ty::named(&int.to_ascii_lowercase()).layout();
                }
                match (n.as_str(), args.first()) {
                    (
                        "NonZero" | "Wrapping" | "Saturating" | "Cell" | "UnsafeCell" | "ManuallyDrop" | "MaybeUninit",
                        Some(a),
                    ) => a.layout(),
                    ("Box" | "NonNull" | "Rc" | "Arc", Some(a)) => pointer_layout(a),
                    ("Vec" | "String", _) => Some((24, 8)),
                    ("PhantomData" | "PhantomPinned", _) => Some((0, 1)),
                    ("Option", Some(a)) => match a {
                        Ty::Ref { inner, .. } => pointer_layout(inner),
                        Ty::FnPtr => Some((8, 8)),
                        Ty::Named(m, b) if matches!(m.as_str(), "Box" | "NonNull" | "Rc" | "Arc") && !b.is_empty() => {
                            pointer_layout(&b[0])
                        }
                        _ => None,
                    },
                    _ => None,
                }
            }
            Ty::Ref { inner, .. } | Ty::Ptr { inner, .. } => pointer_layout(inner),
            Ty::Array(e, Some(n)) => e.layout().map(|(s, a)| (s * n, a)),
            Ty::Tuple(ts) => {
                // Rust orders tuple fields by alignment: no padding but at the end.
                let mut size = 0;
                let mut align = 1;
                for t in ts {
                    let (s, a) = t.layout()?;
                    size += s;
                    align = align.max(a);
                }
                Some((size.div_ceil(align) * align, align))
            }
            Ty::FnPtr => Some((8, 8)),
            _ => None,
        }
    }
}

/// Layout of a pointer to `pointee`: fat for slices, `str` and trait objects.
fn pointer_layout(pointee: &Ty) -> Option<Layout> {
    match pointee {
        Ty::Slice(_) | Ty::Dyn => Some((16, 8)),
        Ty::Named(n, _) if matches!(n.as_str(), "str" | "CStr" | "OsStr" | "Path") => Some((16, 8)),
        Ty::Unknown => None,
        _ => Some((8, 8)),
    }
}

/// The `Ty` of a type node.
pub fn ty(ctx: &Ctx<'_>, n: Node<'_>) -> Ty {
    match n.kind() {
        "primitive_type" => Ty::named(ctx.text(n)),
        "type_identifier" => match ctx.text(n) {
            "_" => Ty::Unknown,
            t => Ty::named(t),
        },
        "scoped_type_identifier" => n.child_by_field_name("name").map_or(Ty::Unknown, |m| Ty::named(ctx.text(m))),
        "generic_type" => {
            let Some(base) = n.child_by_field_name("type") else { return Ty::Unknown };
            let name = match base.kind() {
                "type_identifier" => ctx.text(base),
                "scoped_type_identifier" => base.child_by_field_name("name").map_or("", |m| ctx.text(m)),
                _ => return Ty::Unknown,
            };
            let args = n
                .child_by_field_name("type_arguments")
                .map(|a| type_args(a).into_iter().filter(|t| t.kind() != "type_binding").map(|t| ty(ctx, t)).collect())
                .unwrap_or_default();
            Ty::Named(name.to_string(), args)
        }
        "reference_type" | "pointer_type" => {
            let mutable = has_child(n, "mutable_specifier");
            let inner = Box::new(n.child_by_field_name("type").map_or(Ty::Unknown, |t| ty(ctx, t)));
            if n.kind() == "reference_type" { Ty::Ref { mutable, inner } } else { Ty::Ptr { mutable, inner } }
        }
        "array_type" => {
            let elem = Box::new(n.child_by_field_name("element").map_or(Ty::Unknown, |t| ty(ctx, t)));
            match n.child_by_field_name("length") {
                Some(l) => Ty::Array(elem, int_value(ctx, l).and_then(|v| u64::try_from(v).ok())),
                None => Ty::Slice(elem),
            }
        }
        "tuple_type" => Ty::Tuple(named(n).into_iter().map(|t| ty(ctx, t)).collect()),
        "unit_type" => Ty::Tuple(Vec::new()),
        "function_type" if n.child_by_field_name("trait").is_none() => Ty::FnPtr,
        "dynamic_type" => Ty::Dyn,
        _ => Ty::Unknown,
    }
}

fn has_child(n: Node<'_>, kind: &str) -> bool {
    let mut c = n.walk();
    n.children(&mut c).any(|ch| ch.kind() == kind)
}

// ---- items of the file -----------------------------------------------------------------------

/// Items declared at the top level of the file and in its inline modules (not inside functions).
pub fn file_items<'t>(ctx: &Ctx<'t>) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    let mut stack = vec![ctx.root];
    while let Some(n) = stack.pop() {
        for c in named(n) {
            if c.kind() == "mod_item"
                && let Some(body) = c.child_by_field_name("body")
            {
                stack.push(body);
            }
            out.push(c);
        }
    }
    out
}

/// The struct (or union) item of this file named `name`, when there is exactly one.
pub fn local_struct<'t>(ctx: &Ctx<'t>, name: &str) -> Option<Node<'t>> {
    let mut found = None;
    for it in file_items(ctx) {
        if matches!(it.kind(), "struct_item" | "union_item" | "enum_item" | "type_item")
            && it.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
        {
            if found.is_some() || it.kind() == "enum_item" || it.kind() == "type_item" {
                return None;
            }
            found = Some(it);
        }
    }
    found
}

/// The enum of this file named `name`, when it is the only type item with that name.
pub fn local_enum<'t>(ctx: &Ctx<'t>, name: &str) -> Option<Node<'t>> {
    let mut found = None;
    for it in file_items(ctx) {
        if matches!(it.kind(), "struct_item" | "union_item" | "enum_item" | "type_item")
            && it.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
        {
            if found.is_some() || it.kind() != "enum_item" {
                return None;
            }
            found = Some(it);
        }
    }
    found
}

/// Field types of a struct or union item (named or tuple fields); empty for unit structs.
fn struct_fields<'t>(s: Node<'t>) -> Vec<(Option<Node<'t>>, Node<'t>)> {
    let Some(body) = s.child_by_field_name("body") else { return Vec::new() };
    match body.kind() {
        "field_declaration_list" => named(body)
            .into_iter()
            .filter(|f| f.kind() == "field_declaration")
            .filter_map(|f| Some((f.child_by_field_name("name"), f.child_by_field_name("type")?)))
            .collect(),
        "ordered_field_declaration_list" => {
            let mut c = body.walk();
            body.children_by_field_name("type", &mut c).map(|t| (None, t)).collect()
        }
        _ => Vec::new(),
    }
}

/// Whether `name` is a type parameter of an item enclosing `at`.
pub fn is_type_param(ctx: &Ctx<'_>, name: &str, at: Node<'_>) -> bool {
    ctx.ancestors(at).any(|a| {
        a.child_by_field_name("type_parameters").is_some_and(|tp| {
            named(tp).into_iter().any(|p| {
                p.kind() == "type_parameter" && p.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
            })
        })
    })
}

/// Whether a type is zero-sized: `()`, `[T; 0]`, `PhantomData`, tuples and arrays of those,
/// and unit structs of this file.
pub fn is_zst(ctx: &Ctx<'_>, t: &Ty) -> bool {
    match t {
        Ty::Tuple(ts) => ts.iter().all(|t| is_zst(ctx, t)),
        Ty::Array(_, Some(0)) => true,
        Ty::Array(e, _) => is_zst(ctx, e),
        Ty::Named(n, args) => {
            matches!(n.as_str(), "PhantomData" | "PhantomPinned")
                || (args.is_empty()
                    && !t.is_primitive()
                    && !n.starts_with("c_")
                    && !matches!(n.as_str(), "str" | "String" | "Self" | "T" | "U" | "V" | "K")
                    && local_struct(ctx, n).is_some_and(|s| s.kind() == "struct_item" && struct_fields(s).is_empty()))
        }
        _ => false,
    }
}

/// Whether leaving a value of this type uninitialized is valid, like Clippy's
/// `is_uninit_value_valid_for_ty`: zero-sized types, `MaybeUninit`, and arrays, tuples and
/// structs of those. `None` when unknown.
pub fn uninit_valid(ctx: &Ctx<'_>, t: &Ty, at: Node<'_>) -> Option<bool> {
    uninit_valid_d(ctx, t, at, 0)
}

fn uninit_valid_d(ctx: &Ctx<'_>, t: &Ty, at: Node<'_>, depth: u32) -> Option<bool> {
    if depth > 4 {
        return None;
    }
    if is_zst(ctx, t) {
        return Some(true);
    }
    let all = |ts: &mut dyn Iterator<Item = Option<bool>>| {
        let mut unknown = false;
        for v in ts {
            match v {
                Some(false) => return Some(false),
                None => unknown = true,
                Some(true) => {}
            }
        }
        if unknown { None } else { Some(true) }
    };
    match t {
        Ty::Ref { .. } | Ty::Ptr { .. } | Ty::FnPtr => Some(false),
        Ty::Array(e, _) => uninit_valid_d(ctx, e, at, depth + 1),
        Ty::Tuple(ts) => all(&mut ts.iter().map(|t| uninit_valid_d(ctx, t, at, depth + 1))),
        Ty::Named(n, args) => {
            if n == "MaybeUninit" {
                return Some(true);
            }
            if t.is_primitive()
                || n.starts_with("NonZero")
                || matches!(
                    n.as_str(),
                    "str"
                        | "Vec"
                        | "String"
                        | "Box"
                        | "Option"
                        | "Result"
                        | "NonNull"
                        | "Rc"
                        | "Arc"
                        | "HashMap"
                        | "HashSet"
                        | "BTreeMap"
                        | "BTreeSet"
                        | "VecDeque"
                )
            {
                return Some(false);
            }
            if args.is_empty() && is_type_param(ctx, n, at) {
                return Some(false);
            }
            match local_struct(ctx, n) {
                Some(s) if s.kind() == "struct_item" && s.child_by_field_name("type_parameters").is_none() => {
                    let fields = struct_fields(s);
                    all(&mut fields.iter().map(|(_, f)| uninit_valid_d(ctx, &ty(ctx, *f), at, depth + 1)))
                }
                _ => {
                    if local_enum(ctx, n).is_some_and(|e| enum_variants(e).len() > 1) {
                        Some(false)
                    } else {
                        None
                    }
                }
            }
        }
        _ => None,
    }
}

/// Variants of an enum item.
pub fn enum_variants<'t>(e: Node<'t>) -> Vec<Node<'t>> {
    e.child_by_field_name("body")
        .map(|b| named(b).into_iter().filter(|v| v.kind() == "enum_variant").collect())
        .unwrap_or_default()
}

/// Type of field `field` of the struct `ty_name` of this file.
pub fn struct_field_ty(ctx: &Ctx<'_>, ty_name: &str, field: &str) -> Option<Ty> {
    let s = local_struct(ctx, ty_name)?;
    struct_fields(s).into_iter().find(|(n, _)| n.is_some_and(|n| ctx.text(n) == field)).map(|(_, t)| ty(ctx, t))
}

// ---- paths -----------------------------------------------------------------------------------

/// Path of a call to a std item without its `std::`/`core::`/`alloc::` prefix
/// (`ptr::null`, `mem::MaybeUninit::uninit`), resolved through imports. `size_of` and
/// `size_of_val`, in the prelude since Rust 1.80, are `mem::size_of` and `mem::size_of_val`.
pub fn std_call(ctx: &Ctx<'_>, call: Node<'_>) -> Option<String> {
    let p = call_path(ctx, call)?;
    for pre in ["std::", "core::", "alloc::"] {
        if let Some(r) = p.strip_prefix(pre) {
            // `core::intrinsics::transmute` is `mem::transmute`.
            return Some(if r == "intrinsics::transmute" { "mem::transmute".to_string() } else { r.to_string() });
        }
    }
    match p.as_str() {
        "size_of" | "size_of_val" | "align_of" | "align_of_val" => Some(format!("mem::{p}")),
        _ => None,
    }
}

/// Last segment of a path call's function (`transmute` for `mem::transmute::<A, B>(x)`), as
/// written: a cheap filter before `std_call` (functions imported under another name are missed).
pub fn callee_name<'c>(ctx: &'c Ctx<'_>, call: Node<'_>) -> Option<&'c str> {
    let mut f = call.child_by_field_name("function")?;
    if f.kind() == "generic_function" {
        f = f.child_by_field_name("function")?;
    }
    match f.kind() {
        "identifier" => Some(ctx.text(f)),
        "scoped_identifier" => Some(ctx.text(f.child_by_field_name("name")?)),
        _ => None,
    }
}

/// Name of the method of a method call (`a.b::<T>(c)` → `b`). A cheap filter before
/// `method_call`.
pub fn method_name<'c>(ctx: &'c Ctx<'_>, call: Node<'_>) -> Option<&'c str> {
    let mut f = call.child_by_field_name("function")?;
    if f.kind() == "generic_function" {
        f = f.child_by_field_name("function")?;
    }
    (f.kind() == "field_expression").then(|| f.child_by_field_name("field").map(|n| ctx.text(n)))?
}

/// Type arguments written on the type segment of a path call (`Vec::<u8>::new()` → [u8]).
pub fn path_type_args<'t>(ctx: &Ctx<'t>, call: Node<'t>) -> Vec<Ty> {
    let Some(mut f) = call.child_by_field_name("function") else { return Vec::new() };
    if f.kind() == "generic_function" {
        let Some(g) = f.child_by_field_name("function") else { return Vec::new() };
        f = g;
    }
    if f.kind() != "scoped_identifier" {
        return Vec::new();
    }
    match f.child_by_field_name("path") {
        Some(p) if p.kind() == "generic_type" => p
            .child_by_field_name("type_arguments")
            .map(|a| type_args(a).into_iter().map(|t| ty(ctx, t)).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Turbofish types of a path call (`transmute::<A, B>(x)` → [A, B]).
pub fn turbofish_tys(ctx: &Ctx<'_>, call: Node<'_>) -> Vec<Ty> {
    call_turbofish(call).map(|t| type_args(t).into_iter().map(|t| ty(ctx, t)).collect()).unwrap_or_default()
}

/// Arguments of a call.
pub fn args<'t>(call: Node<'t>) -> Vec<Node<'t>> {
    crate::helpers::call_args(call)
}

// ---- expression types ------------------------------------------------------------------------

/// Type of an expression when the syntax tells it: literals, casts, references, typed bindings
/// (or their initializers), `ptr::null::<T>()`, `x.as_ptr()` on a typed slice, `Vec::<T>::new()`,
/// `MaybeUninit::<T>::uninit()`, `self.field` of a struct of this file...
pub fn expr_ty(ctx: &Ctx<'_>, e: Node<'_>) -> Option<Ty> {
    expr_ty_d(ctx, e, 0)
}

fn expr_ty_d(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> Option<Ty> {
    if depth > 6 {
        return None;
    }
    let e = strip_parens(e);
    let known = |t: Ty| t.is_known().then_some(t);
    match e.kind() {
        "type_cast_expression" => known(ty(ctx, e.child_by_field_name("type")?)),
        "integer_literal" => Some(Ty::named(literal_suffix(ctx, e).unwrap_or("{integer}"))),
        "float_literal" => Some(Ty::named(literal_suffix(ctx, e).unwrap_or("{float}"))),
        "char_literal" => Some(Ty::named(if ctx.text(e).starts_with('b') { "u8" } else { "char" })),
        "boolean_literal" => Some(Ty::named("bool")),
        "string_literal" | "raw_string_literal" if !ctx.text(e).starts_with(['b', 'c']) => {
            Some(Ty::Ref { mutable: false, inner: Box::new(Ty::named("str")) })
        }
        "reference_expression" => {
            let inner = expr_ty_d(ctx, e.child_by_field_name("value")?, depth + 1)?;
            Some(Ty::Ref { mutable: has_child(e, "mutable_specifier"), inner: Box::new(inner) })
        }
        "unary_expression" => {
            let (op, inner) = unary(e)?;
            let t = expr_ty_d(ctx, inner, depth + 1)?;
            match op {
                "*" => t.deref().cloned(),
                "-" if t.is_int() || t.is_float() => Some(t),
                _ => None,
            }
        }
        "identifier" => {
            let b = scope::binding_of(ctx, e)?;
            if let Some(t) = b.ty {
                return known(ty(ctx, t));
            }
            expr_ty_d(ctx, b.init?, depth + 1)
        }
        "block" => expr_ty_d(ctx, tail(e)?, depth + 1),
        "unsafe_block" => expr_ty_d(ctx, named(e).into_iter().next()?, depth + 1),
        "field_expression" => {
            let value = e.child_by_field_name("value")?;
            let field = ctx.text(e.child_by_field_name("field")?);
            let owner = if value.kind() == "self" {
                let imp = ctx.ancestors(e).find(|a| a.kind() == "impl_item")?;
                ty(ctx, imp.child_by_field_name("type")?)
            } else {
                let t = expr_ty_d(ctx, value, depth + 1)?;
                match t {
                    Ty::Ref { inner, .. } => *inner,
                    t => t,
                }
            };
            struct_field_ty(ctx, owner.name()?, field)
        }
        "call_expression" => call_ty(ctx, e, depth),
        _ => None,
    }
}

fn call_ty(ctx: &Ctx<'_>, call: Node<'_>, depth: u32) -> Option<Ty> {
    if let Some(m) = method_call(ctx, call) {
        let recv = || expr_ty_d(ctx, m.receiver, depth + 1);
        return match (m.name, m.args.len()) {
            ("as_ptr", 0) => elem_ptr(&recv()?, false),
            ("as_mut_ptr", 0) => elem_ptr(&recv()?, true),
            ("cast", 0) => match recv()? {
                Ty::Ptr { mutable, .. } => {
                    let to = m.turbofish.map(|t| type_args(t)).and_then(|a| a.first().map(|t| ty(ctx, *t)));
                    Some(Ty::Ptr { mutable, inner: Box::new(to.unwrap_or(Ty::Unknown)) })
                }
                _ => None,
            },
            ("cast_mut" | "cast_const", 0) => match recv()? {
                Ty::Ptr { inner, .. } => Some(Ty::Ptr { mutable: m.name == "cast_mut", inner }),
                _ => None,
            },
            (
                "add" | "sub" | "offset" | "wrapping_add" | "wrapping_sub" | "wrapping_offset" | "byte_add"
                | "byte_sub" | "byte_offset",
                1,
            ) => match recv()? {
                t @ Ty::Ptr { .. } => Some(t),
                t if t.name() == Some("NonNull") => Some(t),
                _ => None,
            },
            ("clone", 0) => recv().filter(|t| !matches!(t, Ty::Ref { .. })),
            ("assume_init", 0) => match recv()? {
                Ty::Named(n, a) if n == "MaybeUninit" => a.into_iter().next().filter(Ty::is_known),
                _ => None,
            },
            _ => None,
        };
    }
    let path = std_call(ctx, call)?;
    let tf = turbofish_tys(ctx, call).into_iter().next().unwrap_or(Ty::Unknown);
    let first_arg = || args(call).first().and_then(|a| expr_ty_d(ctx, *a, depth + 1));
    let generic = |name: &str| {
        let a = path_type_args(ctx, call);
        Some(Ty::Named(name.to_string(), if a.is_empty() { vec![Ty::Unknown] } else { a }))
    };
    match path.as_str() {
        "ptr::null" | "ptr::null_mut" => Some(Ty::Ptr { mutable: path.ends_with("_mut"), inner: Box::new(tf) }),
        "ptr::slice_from_raw_parts" | "ptr::slice_from_raw_parts_mut" => {
            let elem = if tf.is_known() { tf } else { first_arg()?.pointee()?.clone() };
            Some(Ty::Ptr { mutable: path.ends_with("_mut"), inner: Box::new(Ty::Slice(Box::new(elem))) })
        }
        "mem::MaybeUninit::uninit" | "mem::MaybeUninit::zeroed" => generic("MaybeUninit"),
        "vec::Vec::new" | "vec::Vec::with_capacity" => generic("Vec"),
        "ptr::NonNull::dangling" => generic("NonNull"),
        "mem::size_of" | "mem::size_of_val" | "mem::align_of" | "mem::align_of_val" => Some(Ty::named("usize")),
        _ => None,
    }
}

/// `*const T` (or `*mut T`) for `as_ptr()` (`as_mut_ptr()`) on slices, arrays, `Vec`s, strings.
fn elem_ptr(recv: &Ty, mutable: bool) -> Option<Ty> {
    let mut t = recv;
    while let Ty::Ref { inner, .. } = t {
        t = inner;
    }
    let elem = match t {
        Ty::Slice(e) | Ty::Array(e, _) => (**e).clone(),
        Ty::Named(n, a) if n == "Vec" && !a.is_empty() => a[0].clone(),
        Ty::Named(n, a) if n == "Box" && !a.is_empty() => match &a[0] {
            Ty::Slice(e) => (**e).clone(),
            _ => return None,
        },
        Ty::Named(n, _) if n == "str" || n == "String" => Ty::named("u8"),
        _ => return None,
    };
    elem.is_known().then(|| Ty::Ptr { mutable, inner: Box::new(elem) })
}

/// The tail expression of a block (its value), including a trailing block-like expression
/// statement without `;` (`{ a; unsafe { b } }` → `unsafe { b }`).
pub fn tail(block: Node<'_>) -> Option<Node<'_>> {
    let last = *named(block).last()?;
    if last.kind() == "expression_statement" {
        let mut c = last.walk();
        let semi = last.children(&mut c).any(|ch| ch.kind() == ";");
        return if semi { None } else { named(last).into_iter().next() };
    }
    block_tail(block)
}

/// Climbs from `n` to the expression that uses its value, through parentheses, `unsafe` blocks
/// and blocks whose tail it is. Returns (that expression, its child on the way).
pub fn value_user<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    let mut cur = n;
    loop {
        let p = ctx.parent(cur)?;
        match p.kind() {
            "parenthesized_expression" | "unsafe_block" => cur = p,
            "expression_statement" => {
                let block = ctx.parent(p)?;
                if block.kind() != "block" || tail(block) != Some(cur) {
                    return Some((p, cur));
                }
                cur = block;
            }
            "block" if tail(p) == Some(cur) => cur = p,
            _ => return Some((p, cur)),
        }
    }
}

/// The type the context of `e` expects, when the syntax spells it out: the declared type of a
/// `let`, the return type of the function whose value `e` is (through blocks and `unsafe`
/// blocks), the pointee of `mem::replace`'s first argument for its second argument.
pub fn expected_ty(ctx: &Ctx<'_>, e: Node<'_>) -> Option<Ty> {
    let known = |t: Ty| t.is_known().then_some(t);
    let (p, cur) = value_user(ctx, e)?;
    match p.kind() {
        "let_declaration" if p.child_by_field_name("value") == Some(cur) => {
            known(ty(ctx, p.child_by_field_name("type")?))
        }
        "return_expression" => fn_return_ty(ctx, p),
        "function_item" if p.child_by_field_name("body") == Some(cur) => {
            known(ty(ctx, p.child_by_field_name("return_type")?))
        }
        "arguments" => {
            let call = ctx.parent(p)?;
            let a = args(call);
            if a.len() == 2 && a[1] == cur && std_call(ctx, call).as_deref() == Some("mem::replace") {
                return expr_ty(ctx, a[0])?.deref().filter(|t| t.is_known()).cloned();
            }
            None
        }
        _ => None,
    }
}

/// Return type of the function a `return` belongs to (`()` when not written).
fn fn_return_ty(ctx: &Ctx<'_>, at: Node<'_>) -> Option<Ty> {
    let f = ctx.enclosing_function(at)?;
    match f.child_by_field_name("return_type") {
        Some(t) => {
            let t = ty(ctx, t);
            t.is_known().then_some(t)
        }
        None if f.kind() == "function_item" => Some(Ty::Tuple(Vec::new())),
        None => None,
    }
}

// ---- transmute -------------------------------------------------------------------------------

/// A call to `std::mem::transmute` with its argument and the types it converts between, when
/// written in a turbofish or, failing that, readable from the argument and the context.
pub struct Transmute<'t> {
    pub call: Node<'t>,
    pub arg: Node<'t>,
    pub from: Option<Ty>,
    pub to: Option<Ty>,
}

pub fn transmute<'t>(ctx: &Ctx<'t>, call: Node<'t>) -> Option<Transmute<'t>> {
    if call.kind() != "call_expression"
        || callee_name(ctx, call) != Some("transmute")
        || std_call(ctx, call).as_deref() != Some("mem::transmute")
    {
        return None;
    }
    let a = args(call);
    if a.len() != 1 {
        return None;
    }
    let tf = turbofish_tys(ctx, call);
    let from = tf.first().filter(|t| t.is_known()).cloned().or_else(|| expr_ty(ctx, a[0]));
    let to = tf.get(1).filter(|t| t.is_known()).cloned().or_else(|| expected_ty(ctx, call));
    Some(Transmute { call, arg: a[0], from, to })
}

// ---- null pointers ---------------------------------------------------------------------------

/// `ptr::null()` (`Some(false)`) or `ptr::null_mut()` (`Some(true)`), turbofish or not.
pub fn null_call(ctx: &Ctx<'_>, e: Node<'_>) -> Option<bool> {
    let e = strip_parens(e);
    if e.kind() != "call_expression" || !matches!(callee_name(ctx, e), Some("null" | "null_mut")) || !args(e).is_empty()
    {
        return None;
    }
    match std_call(ctx, e)?.as_str() {
        "ptr::null" => Some(false),
        "ptr::null_mut" => Some(true),
        _ => None,
    }
}

/// The only expression of a block without statements (`{ x }`, `unsafe { x }`, `const { x }`).
pub fn sole_tail(n: Node<'_>) -> Option<Node<'_>> {
    let block = match n.kind() {
        "block" => n,
        "unsafe_block" => named(n).into_iter().next()?,
        "const_block" => n.child_by_field_name("body")?,
        _ => return None,
    };
    let items = named(block);
    (items.len() == 1).then(|| tail(block))?
}

/// An integer literal `0` (any suffix).
pub fn is_zero_literal(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    let e = strip_parens(e);
    e.kind() == "integer_literal" && int_value(ctx, e) == Some(0)
}

/// Value and declared type of the `const` item `name` of this file, when `e` is a plain
/// identifier that isn't a local binding.
pub fn local_const<'t>(ctx: &Ctx<'t>, e: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    let e = strip_parens(e);
    if e.kind() != "identifier" || scope::binding_of(ctx, e).is_some() {
        return None;
    }
    let name = ctx.text(e);
    let mut found = None;
    for it in file_items(ctx) {
        if it.kind() == "const_item" && it.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name) {
            if found.is_some() {
                return None;
            }
            found = Some((it.child_by_field_name("value")?, it.child_by_field_name("type")?));
        }
    }
    found
}

/// Whether an expression is a constant zero integer: `0`, `usize::MIN`, or a `const` of this file
/// with such a value.
pub fn const_zero_int(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> bool {
    let e = strip_parens(e);
    if is_zero_literal(ctx, e) {
        return true;
    }
    if depth < 3 {
        if let Some(t) = sole_tail(e) {
            return const_zero_int(ctx, t, depth + 1);
        }
        if let Some((v, _)) = local_const(ctx, e) {
            return const_zero_int(ctx, v, depth + 1);
        }
    }
    if e.kind() == "scoped_identifier" {
        let t = ctx.text(e);
        return t.strip_suffix("::MIN").is_some_and(|ty| ty.starts_with('u') && INT_TYPES.contains(&ty));
    }
    false
}

/// Whether a constant expression (a `const` initializer) is a null raw pointer: `ptr::null()`,
/// `ptr::null_mut()`, `0 as *const T`, through casts and blocks.
pub fn const_null_ptr(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> bool {
    let e = strip_parens(e);
    if depth > 4 {
        return false;
    }
    if null_call(ctx, e).is_some() {
        return true;
    }
    if let Some(t) = sole_tail(e) {
        return const_null_ptr(ctx, t, depth + 1);
    }
    if e.kind() == "type_cast_expression"
        && let Some(v) = e.child_by_field_name("value")
    {
        return const_zero_int(ctx, v, depth + 1) || const_null_ptr(ctx, v, depth + 1);
    }
    if let Some((v, t)) = local_const(ctx, e) {
        return matches!(ty(ctx, t), Ty::Ptr { .. }) && const_null_ptr(ctx, v, depth + 1);
    }
    false
}

/// Whether `e` is a constant of this file holding a null raw pointer.
pub fn null_ptr_const(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    local_const(ctx, e).is_some_and(|(v, t)| matches!(ty(ctx, t), Ty::Ptr { .. }) && const_null_ptr(ctx, v, 1))
}

// ---- unsafe calls ----------------------------------------------------------------------------

/// Methods of raw pointers that are `unsafe` to call.
pub const UNSAFE_PTR_METHODS: &[&str] = &[
    "add",
    "sub",
    "offset",
    "byte_add",
    "byte_sub",
    "byte_offset",
    "offset_from",
    "byte_offset_from",
    "offset_from_unsigned",
    "byte_offset_from_unsigned",
    "read",
    "read_volatile",
    "read_unaligned",
    "write",
    "write_volatile",
    "write_unaligned",
    "write_bytes",
    "replace",
    "swap",
    "as_ref",
    "as_mut",
    "as_uninit_ref",
    "as_uninit_mut",
    "as_uninit_slice",
    "as_uninit_slice_mut",
    "copy_to",
    "copy_from",
    "copy_to_nonoverlapping",
    "copy_from_nonoverlapping",
    "drop_in_place",
    "get_unchecked",
    "get_unchecked_mut",
];

/// std functions (paths without `std::`) that are `unsafe` and take pointers.
const UNSAFE_STD_FNS: &[&str] = &[
    "ptr::read",
    "ptr::read_unaligned",
    "ptr::read_volatile",
    "ptr::write",
    "ptr::write_unaligned",
    "ptr::write_volatile",
    "ptr::write_bytes",
    "ptr::replace",
    "ptr::swap",
    "ptr::swap_nonoverlapping",
    "ptr::copy",
    "ptr::copy_nonoverlapping",
    "ptr::drop_in_place",
    "ptr::NonNull::new_unchecked",
    "slice::from_raw_parts",
    "slice::from_raw_parts_mut",
    "str::from_raw_parts",
    "str::from_raw_parts_mut",
    "mem::transmute",
    "boxed::Box::from_raw",
    "rc::Rc::from_raw",
    "rc::Rc::increment_strong_count",
    "rc::Rc::decrement_strong_count",
    "sync::Arc::from_raw",
    "sync::Arc::increment_strong_count",
    "sync::Arc::decrement_strong_count",
    "ffi::CStr::from_ptr",
    "ffi::c_str::CStr::from_ptr",
    "ffi::CString::from_raw",
    "ffi::c_str::CString::from_raw",
    "string::String::from_raw_parts",
    "vec::Vec::from_raw_parts",
    "alloc::dealloc",
    "alloc::realloc",
];

/// Whether the path of a call names a std function known to be `unsafe`, or a function of the
/// `libc` crate (all `extern` functions).
pub fn is_unsafe_std_call(ctx: &Ctx<'_>, call: Node<'_>) -> bool {
    if let Some(p) = std_call(ctx, call) {
        return UNSAFE_STD_FNS.contains(&p.as_str());
    }
    call_path(ctx, call).is_some_and(|p| p.starts_with("libc::"))
}

/// Names of the functions of this file that are `unsafe` to call (`unsafe fn`s and functions
/// of `extern` blocks), minus names also used by safe functions.
pub fn local_unsafe_fns(ctx: &Ctx<'_>) -> rustc_hash::FxHashSet<String> {
    let mut unsafe_fns = rustc_hash::FxHashSet::default();
    let mut safe_fns = rustc_hash::FxHashSet::default();
    for &n in &ctx.nodes {
        let (is_fn, unsafe_) = match n.kind() {
            "function_item" => (true, crate::helpers::is_unsafe_fn(ctx, n)),
            "function_signature_item" => {
                let foreign = ctx.parent(n).and_then(|l| ctx.parent(l)).is_some_and(|m| m.kind() == "foreign_mod_item");
                let safe = has_modifier(ctx, n, "safe");
                (true, crate::helpers::is_unsafe_fn(ctx, n) || (foreign && !safe))
            }
            _ => (false, false),
        };
        if is_fn && let Some(name) = n.child_by_field_name("name") {
            if unsafe_ { &mut unsafe_fns } else { &mut safe_fns }.insert(ctx.text(name).to_string());
        }
    }
    unsafe_fns.retain(|n| !safe_fns.contains(n));
    unsafe_fns
}

/// Whether a function item's modifiers include `word` (`async`, `safe`, `const`...).
pub fn has_modifier(ctx: &Ctx<'_>, f: Node<'_>, word: &str) -> bool {
    let mut c = f.walk();
    f.children(&mut c).any(|ch| ch.kind() == "function_modifiers" && ctx.text(ch).split_whitespace().any(|w| w == word))
}
