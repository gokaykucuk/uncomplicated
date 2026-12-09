//! Redundant casts should be avoided (Clippy `unnecessary_cast`).
//!
//! Without types, two parts of the lint are implemented: casts of numeric literals (`1 as u32`,
//! `1.0 as f32`, `5u8 as u8`, `3 as f64` when the value fits the mantissa) and casts to the type
//! the operand evidently already has (`x as u32` with `x: u32`, `p as *const u8` with
//! `p: *const u8`). Like Clippy, a same-type cast is not reported when the operand may involve a
//! type alias: a function of another crate (or one that can't be resolved), a function returning
//! a non-primitive type, a macro, or a local whose type isn't spelled out.
use crate::helpers_cmp::{called_fn, is_float, is_int, item_scopes, prim_type, prim_type_node};
use crate::prelude::*;
use crate::scope::BindingKind;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["type_cast_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let (Some(value), Some(ty)) = (node.child_by_field_name("value"), node.child_by_field_name("type")) else {
            return;
        };
        let inner = strip_parens(value);
        if ty.kind() == "pointer_type" {
            if same_pointer_type(ctx, inner, ty) {
                ctx.report(node, message("S4325"));
            }
            return;
        }
        let Some(to) = prim_type_node(ctx, ty) else { return };
        if let Some(lit) = numeric_literal(inner) {
            // Other literal casts (`1u8 as u32`, `1.5 as i32`) change the type.
            if literal_cast(ctx, lit, to) {
                ctx.report(node, message("S4325"));
            }
            return;
        }
        if prim_type(ctx, inner) == Some(to) && alias_free(ctx, inner, 0) && !inference_sensitive(ctx, inner) {
            ctx.report(node, message("S4325"));
        }
    }
}

/// A numeric literal, or its negation / bitwise negation (`-1`, `!0`).
fn numeric_literal(e: Nd<'_>) -> Option<Nd<'_>> {
    let lit = match unary(e) {
        Some(("-" | "!", inner)) => strip_parens(inner),
        Some(_) => return None,
        None => e,
    };
    matches!(lit.kind(), "integer_literal" | "float_literal").then_some(lit)
}

/// Whether casting the literal `lit` (possibly negated) to `to` is unnecessary.
fn literal_cast(ctx: &Ctx<'_>, lit: Nd<'_>, to: &str) -> bool {
    let suffix = literal_suffix(ctx, lit);
    if lit.kind() == "integer_literal" {
        let text = ctx.text(lit);
        let decimal = !matches!(text.get(..2), Some("0x" | "0X" | "0o" | "0O" | "0b" | "0B"));
        // An integer literal cast to a float that represents it exactly: `3 as f64` → `3_f64`
        // (any suffix; Clippy skips `0`).
        if decimal && let Some(mantissa) = mantissa_bits(to) {
            let bits = int_value(ctx, lit).map_or(0, |v| 128 - v.unsigned_abs().leading_zeros());
            return bits != 0 && bits <= mantissa;
        }
        return match suffix {
            None => is_int(to),
            Some(s) => s == to,
        };
    }
    match suffix {
        None => is_float(to),
        Some(s) => s == to,
    }
}

fn mantissa_bits(ty: &str) -> Option<u32> {
    match ty {
        "f32" => Some(23),
        "f64" => Some(52),
        _ => None,
    }
}

/// `p as *const u8` where `p` is a parameter or `let` declared `*const u8`, or a cast to
/// `*const u8` (primitive pointee: Clippy ignores aliased and inferred pointees).
fn same_pointer_type(ctx: &Ctx<'_>, e: Nd<'_>, ty: Nd<'_>) -> bool {
    let Some(pointee) = ty.child_by_field_name("type") else { return false };
    if prim_type_node(ctx, pointee).is_none() {
        return false;
    }
    let norm = |n: Nd<'_>| ctx.text(n).split_whitespace().collect::<String>();
    let decl = match e.kind() {
        "identifier" => scope::binding_of(ctx, e).and_then(|b| b.ty),
        "type_cast_expression" => e.child_by_field_name("type"),
        _ => None,
    };
    decl.is_some_and(|d| d.kind() == "pointer_type" && norm(d) == norm(ty)) && alias_free(ctx, e, 0)
}

/// Clippy skips casts whose operand might have a type alias type: a call of a free function
/// (`DefKind::Fn`), or a local whose `let` has an alias type or such an initializer. Macros are
/// opaque, so they count as calls. Closures are not looked into.
fn alias_free(ctx: &Ctx<'_>, e: Nd<'_>, depth: u32) -> bool {
    if depth > 4 {
        return false;
    }
    let mut stack = vec![e];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "closure_expression" => continue,
            "macro_invocation" => return false,
            "call_expression" => {
                let Some(mut f) = n.child_by_field_name("function") else { return false };
                if f.kind() == "generic_function" {
                    match f.child_by_field_name("function") {
                        Some(g) => f = g,
                        None => return false,
                    }
                }
                // A function of this crate is fine unless its return type is an alias (Clippy
                // gives up on functions of other crates). Declared in this file: its return type
                // is checked; imported by name from `crate::`, `super::` or `self::`: assumed fine.
                let local_fn_ok = f.kind() == "identifier"
                    && match called_fn(ctx, n) {
                        Some(d) => d.child_by_field_name("return_type").is_none_or(|t| plain_type(ctx, t)),
                        None => imported_from_crate(ctx, f, ctx.text(f)),
                    };
                if matches!(f.kind(), "identifier" | "scoped_identifier") && !local_fn_ok && !is_ctor_or_assoc(ctx, f) {
                    return false;
                }
                // The callee path itself was judged; look at the arguments (and a method
                // call's receiver).
                if let Some(args) = n.child_by_field_name("arguments") {
                    stack.push(args);
                }
                if f.kind() == "field_expression" {
                    stack.push(f);
                }
                continue;
            }
            "identifier" if is_value_position(ctx, n) => {
                if !local_alias_free(ctx, n, depth) {
                    return false;
                }
            }
            "scoped_identifier" if is_value_position(ctx, n) => {
                // `u32::MAX`, `Foo::BAR` are constants; `module::function` may be a fn item.
                if !last_segment(ctx.text(n)).starts_with(|c: char| c.is_ascii_uppercase()) {
                    return false;
                }
                continue;
            }
            _ => {}
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    true
}

/// An identifier or path used as a value (not a field name, a path segment or a callee).
fn is_value_position(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    ctx.parent(n).is_none_or(|p| !matches!(p.kind(), "scoped_identifier" | "generic_function" | "macro_invocation"))
}

/// A constructor (`Some(x)`, a tuple struct of this file, `Enum::Variant(x)`) or an associated
/// function (`u32::from`, `Foo::new`, `Self::f`): not a free function. `module::Name(x)` may be
/// an FFI function, so it doesn't count.
fn is_ctor_or_assoc(ctx: &Ctx<'_>, f: Nd<'_>) -> bool {
    let text: String = ctx.text(f).split_whitespace().collect();
    let segs: Vec<&str> = text.trim_start_matches("::").split("::").collect();
    let upper = |s: &str| s.starts_with(|c: char| c.is_ascii_uppercase());
    match segs.as_slice() {
        [name] => matches!(*name, "Some" | "Ok" | "Err") || is_local_tuple_struct(ctx, f, name),
        [.., ty, _] => upper(ty) || crate::helpers_cmp::prim_name(ty).is_some() || *ty == "str",
        _ => false,
    }
}

/// A tuple struct `name` declared in this file.
fn is_local_tuple_struct(ctx: &Ctx<'_>, at: Nd<'_>, name: &str) -> bool {
    ctx.ancestors(at).filter(|a| matches!(a.kind(), "block" | "declaration_list" | "source_file")).any(|scope| {
        helpers::named(scope).into_iter().any(|i| {
            i.kind() == "struct_item"
                && i.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
                && i.child_by_field_name("body").is_some_and(|b| b.kind() == "ordered_field_declaration_list")
        })
    })
}

/// Whether `name` is brought into scope by a `use crate::..`, `use super::..` or `use self::..`
/// naming it (not by a glob).
fn imported_from_crate(ctx: &Ctx<'_>, at: Nd<'_>, name: &str) -> bool {
    item_scopes(ctx, at).any(|scope| {
        helpers::named(scope).into_iter().any(|u| {
            let Some(arg) = (u.kind() == "use_declaration").then(|| u.child_by_field_name("argument")).flatten() else {
                return false;
            };
            let root: String = ctx.text(arg).split_whitespace().collect();
            ["crate::", "super::", "self::"].iter().any(|p| root.starts_with(p)) && imports_name(ctx, arg, name)
        })
    })
}

/// Whether the use tree `arg` binds `name`: a leaf of a path or a list, or an `as` alias.
fn imports_name(ctx: &Ctx<'_>, arg: Nd<'_>, name: &str) -> bool {
    let mut stack = vec![arg];
    while let Some(n) = stack.pop() {
        if n.kind() == "identifier" && ctx.text(n) == name {
            let Some(p) = ctx.parent(n) else { continue };
            let leaf = match p.kind() {
                "use_list" => true,
                "use_as_clause" => p.child_by_field_name("alias") == Some(n),
                "scoped_identifier" => {
                    p.child_by_field_name("name") == Some(n)
                        && ctx.parent(p).is_some_and(|g| {
                            g.child_by_field_name("path") != Some(p)
                                && !(g.kind() == "use_as_clause" && g.child_by_field_name("alias").is_some())
                        })
                }
                _ => false,
            };
            if leaf {
                return true;
            }
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    false
}

/// A local's declared type and initializer don't involve a type alias; parameters, pattern
/// bindings and constants are fine; an unknown lowercase name may be a fn item.
fn local_alias_free(ctx: &Ctx<'_>, ident: Nd<'_>, depth: u32) -> bool {
    let name = ctx.text(ident);
    let Some(b) = scope::binding_of(ctx, ident) else {
        return crate::helpers_cmp::is_const_name(name);
    };
    if b.kind != BindingKind::Let {
        return true;
    }
    if let Some(t) = b.ty
        && !plain_type(ctx, t)
    {
        return false;
    }
    match b.init {
        Some(init) => alias_free(ctx, init, depth + 1),
        // `let (a, b) = ...` or `let x;`: the binding isn't the whole pattern.
        None => b.decl.child_by_field_name("value").is_none_or(|v| alias_free(ctx, v, depth + 1)),
    }
}

/// A declared type that can't be a type alias: primitives, references, pointers, arrays,
/// tuples, and well-known std types.
fn plain_type(ctx: &Ctx<'_>, t: Nd<'_>) -> bool {
    match t.kind() {
        "primitive_type" | "reference_type" | "pointer_type" | "array_type" | "tuple_type" | "unit_type" => true,
        "generic_type" | "type_identifier" | "scoped_type_identifier" => matches!(
            type_name(ctx, t),
            "Vec" | "String" | "Option" | "Box" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "VecDeque"
        ),
        _ => false,
    }
}

/// Clippy keeps a same-type cast whose removal could change how an `Ord::min`-like trait
/// method with an unsuffixed literal argument is inferred.
fn inference_sensitive(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    method_call(ctx, e).is_some_and(|m| {
        matches!(m.name, "min" | "max" | "clamp")
            && m.args
                .iter()
                .any(|a| matches!(a.kind(), "integer_literal" | "float_literal") && literal_suffix(ctx, *a).is_none())
    })
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn literals() {
        check(
            "S4325",
            r#"
const C: u32 = 1 as u32; // Noncompliant {{Remove this unnecessary cast.}}
enum E { A = 1 as isize } // Noncompliant

fn f() {
    let a = 1 as u32; // Noncompliant
    let b = 1 as f64; // Noncompliant
    let c = 1.5 as f32; // Noncompliant
    let d = 1u32 as u32; // Noncompliant
    let e = 1i32 as f64; // Noncompliant
    let g = (1) as u32; // Noncompliant
    let h = -1 as i32; // Noncompliant
    let i = !0 as u32; // Noncompliant
    let j = 1e3 as f64; // Noncompliant
    let k = 1.0f64 as f64; // Noncompliant
    let l = 2_u64.pow(3 as u32); // Noncompliant
    let m = [0u8; 4 as usize]; // Noncompliant
    let n = -1 as f64; // Noncompliant
    let o = 2147483647 as f64; // Noncompliant
    let p = 16777215 as f64; // Noncompliant
    let q = 1 as u32 as u64; // Noncompliant

    let ok1 = 1u8 as u32;
    let ok2 = 0x10 as f32;
    let ok3 = 16777217 as f32;
    let ok4 = 16777215 as f32;
    let ok5 = 1.5 as i32;
    let ok6 = 1.0f32 as f64;
    let ok7 = 0 as f64;
    let ok8 = 1 as MyU32;
    let ok9 = 'a' as u32;
    let ok10 = 0b1 as f64;
    let ok11 = 9007199254740993i64 as f64;
    let ok12 = 0 as *const u8;
    let ok13 = 1 as char;
}
"#,
        );
    }

    #[test]
    fn same_type() {
        check(
            "S4325",
            r#"
type MyU32 = u32;
struct S { n: u32, v: Vec<u8>, a: MyU32 }

impl S {
    fn m(&self) -> u32 {
        let x = self.n as u32; // Noncompliant
        let y = self.v.len() as usize; // Noncompliant
        self.a as u32
    }
}

fn f(x: u32, y: MyU32, p: *const u8, q: *mut u8, fl: f64, b: bool, r: &u32, v: &[u8], s: &str) {
    let _ = x as u32; // Noncompliant
    let _ = (x) as u32; // Noncompliant
    let _ = p as *const u8; // Noncompliant
    let _ = q as *mut u8; // Noncompliant
    let _ = fl as f64; // Noncompliant
    let _ = b as bool; // Noncompliant
    let _ = *r as u32; // Noncompliant
    let _ = v.len() as usize; // Noncompliant
    let _ = s.len() as usize; // Noncompliant
    let a = 5u32;
    let _ = a as u32; // Noncompliant
    let g = x as u32; // Noncompliant
    let _ = g as u32; // Noncompliant
    let _ = (x + 1) as u32; // Noncompliant
    let _ = x.wrapping_add(1) as u32; // Noncompliant
    let _ = u32::MAX as u32; // Noncompliant
    let _ = x as u32 as u32; // Noncompliant 2
    let _ = 0 as *const u8 as *const u8; // Noncompliant
    let k = |z: u32| z as u32; // Noncompliant

    let _ = y as u32;
    let _ = x as u64;
    let _ = p as *const _;
    let _ = p as *mut u8;
    let d = ext();
    let _ = d as u32;
    let e: u32 = std::process::id();
    let _ = e as u32;
    let h = ext() as u32;
    let _ = h as u32;
    let _ = ext() as u32;
    let _ = libc::getpid() as i32;
    let z = 5;
    let _ = z as u32;
    let _ = r as u32;
    let _ = x.min(1) as u32;
    let _ = self_len.len() as usize;
    let w: MyU32 = 3;
    let _ = w as u32;
    let _ = (1 + 2) as u32;
    let _ = x as MyU32;
}

fn local() -> u32 {
    1
}

fn local_alias() -> MyU32 {
    1
}

impl S {
    fn width(&self) -> u32 {
        self.n
    }
    fn count() -> usize {
        0
    }
    fn uses(&self) {
        let _ = self.width() as u32; // Noncompliant
        let _ = Self::count() as usize; // Noncompliant
        let _ = S::count() as usize; // Noncompliant
        let _ = self.height() as u32;
    }
}

fn calls() {
    let _ = local() as u32; // Noncompliant
    let a = local();
    let _ = a as u32; // Noncompliant
    let _ = local_alias() as u32;
    let b: u32 = local_alias();
    let _ = b as u32;
    let _ = other_crate_fn() as u32;
    let c: u32 = GetLastError();
    let _ = c as u32;
    let d: u32 = winapi::GetLastError();
    let _ = d as u32;
    let e: u32 = Some(local()).unwrap();
    let _ = e as u32; // Noncompliant
    let g: u32 = P(local()).0;
    let _ = g as u32; // Noncompliant
    let h: u32 = Log2(1);
    let _ = h as u32; // Noncompliant
    let i: u32 = helper(1);
    let _ = i as u32; // Noncompliant
    let j: u32 = Renamed(1);
    let _ = j as u32; // Noncompliant
    let k: u32 = Original(1);
    let _ = k as u32;
    let m: u32 = Globbed(1);
    let _ = m as u32;
    let o: u32 = GetLastError();
    let _ = o as u32;
}

use super::util::{Log2, helper};
use crate::other::Original as Renamed;
use crate::globbed::*;
use winapi::GetLastError;

struct P(u32);

fn fields(s: &S, t: S, o: &Other) {
    let _ = s.n as u32; // Noncompliant
    let _ = t.v.len() as usize; // Noncompliant
    let _ = s.a as u32;
    let _ = o.n as u32;
}

fn g(x: std::primitive::u32, c: core::ffi::c_int) -> u32 {
    let _ = c as i32;
    x as u32 // Noncompliant
}
"#,
        );
    }
}
