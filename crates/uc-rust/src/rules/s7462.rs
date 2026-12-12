//! `mem::uninitialized` and `mem::zeroed()` should not be used to replace values
//! (`clippy::mem_replace_with_uninit`).
//!
//! `mem::replace(dest, mem::uninitialized())`, `mem::replace(dest, MaybeUninit::...().assume_init())`
//! and `mem::replace(dest, mem::zeroed())` when the replaced type (from a turbofish or the
//! destination's type) is known not to be a primitive: references, pointers, arrays, tuples, std
//! types, types of the file, generic parameters.
use crate::helpers_unsafe::{
    Ty, args, callee_name, expr_ty, is_type_param, local_enum, local_struct, std_call, turbofish_tys,
};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// A `MaybeUninit` value: a `MaybeUninit::...()` call or a binding of one.
fn is_maybe_uninit(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    let e = strip_parens(e);
    if e.kind() == "call_expression" {
        return std_call(ctx, e).is_some_and(|p| p.starts_with("mem::MaybeUninit::"));
    }
    expr_ty(ctx, e).is_some_and(|t| t.name() == Some("MaybeUninit"))
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if callee_name(ctx, node) != Some("replace") || std_call(ctx, node).as_deref() != Some("mem::replace") {
            return;
        }
        let a = args(node);
        let [dest, src] = a[..] else { return };
        let src = strip_parens(src);
        if let Some(m) = method_call(ctx, src) {
            if m.name == "assume_init" && m.args.is_empty() && is_maybe_uninit(ctx, m.receiver) {
                ctx.report(node, message("S7462"));
            }
            return;
        }
        if src.kind() != "call_expression" || !args(src).is_empty() {
            return;
        }
        match std_call(ctx, src).as_deref() {
            Some("mem::uninitialized") => ctx.report(node, message("S7462")),
            Some("mem::zeroed") => {
                let ty = turbofish_tys(ctx, src)
                    .into_iter()
                    .next()
                    .filter(Ty::is_known)
                    .or_else(|| expr_ty(ctx, dest).and_then(|t| t.deref().cloned()));
                if ty.is_some_and(|t| not_primitive(ctx, &t, node)) {
                    ctx.report(node, message("S7462"));
                }
            }
            _ => {}
        }
    }
}

/// Std types that aren't primitives.
const STD_TYPES: &[&str] = &[
    "Vec",
    "String",
    "Box",
    "Option",
    "Result",
    "Rc",
    "Arc",
    "Cell",
    "RefCell",
    "NonNull",
    "HashMap",
    "HashSet",
    "BTreeMap",
    "BTreeSet",
    "VecDeque",
    "BinaryHeap",
    "PathBuf",
    "OsString",
    "CString",
    "File",
    "Mutex",
    "RwLock",
];

/// Whether `t` is known not to be a primitive: references, pointers, arrays, tuples, std types,
/// types of the file and generic parameters. Other names may be aliases of primitives (`c_int`).
fn not_primitive(ctx: &Ctx<'_>, t: &Ty, at: Nd<'_>) -> bool {
    match t {
        Ty::Ref { .. } | Ty::Ptr { .. } | Ty::Slice(_) | Ty::Array(..) | Ty::Tuple(_) | Ty::FnPtr | Ty::Dyn => true,
        Ty::Named(n, _) => {
            !t.is_primitive()
                && (STD_TYPES.contains(&n.as_str())
                    || is_type_param(ctx, n, at)
                    || local_struct(ctx, n).is_some_and(|s| s.kind() != "type_item")
                    || local_enum(ctx, n).is_some())
        }
        Ty::Unknown => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn mem_replace_with_uninit() {
        check(
            "S7462",
            r#"
use std::mem::{self, MaybeUninit};

fn f(v: &mut Vec<u8>, n: &mut u32, s: &mut String) {
    unsafe {
        let _ = mem::replace(v, mem::uninitialized()); // Noncompliant {{Replace this value with a safer alternative to avoid undefined behavior.}}
        let _ = mem::replace(v, mem::zeroed()); // Noncompliant
        let _ = mem::replace(v, MaybeUninit::uninit().assume_init()); // Noncompliant
        let _ = mem::replace(n, mem::uninitialized()); // Noncompliant
        let _ = std::mem::replace(s, std::mem::zeroed()); // Noncompliant
        let _ = mem::replace(v, MaybeUninit::zeroed().assume_init()); // Noncompliant
        let m = MaybeUninit::<String>::uninit();
        let _ = mem::replace(s, m.assume_init()); // Noncompliant
        let _ = mem::replace(n, MaybeUninit::uninit().assume_init()); // Noncompliant
        let mut y: Vec<u8> = Vec::new();
        let _ = mem::replace(&mut y, mem::zeroed()); // Noncompliant
        let _ = mem::replace(&mut y, mem::zeroed::<Vec<u8>>()); // Noncompliant
        let mut z: (u8, u8) = (0, 0);
        let _ = mem::replace(&mut z, mem::zeroed()); // Noncompliant
        let mut w: *const u8 = std::ptr::null();
        let _ = mem::replace(&mut w, mem::zeroed()); // Noncompliant
        let _ = mem::replace(&mut self.field, mem::zeroed());
    }
}

fn generic<T>(t: &mut T, c: &mut c_int, e: &mut E) {
    unsafe {
        let _ = mem::replace(t, mem::zeroed()); // Noncompliant
        let _ = mem::replace(e, mem::zeroed()); // Noncompliant
        // Possibly an alias of a primitive.
        let _ = mem::replace(c, mem::zeroed());
    }
}

enum E { A, B }

struct Fields { f: u32, g: String }

impl Fields {
    fn fields(&mut self) {
        unsafe {
            let _ = mem::replace(&mut self.f, mem::zeroed());
            let _ = mem::replace(&mut self.g, mem::zeroed()); // Noncompliant
        }
    }
}

fn ok(n: &mut u32, s: &mut String) {
    unsafe {
        // Zeroed primitives are fine.
        let _ = mem::replace(n, mem::zeroed());
        let mut x: u8 = 0;
        let _ = mem::replace(&mut x, mem::zeroed());
        let _ = mem::replace(&mut x, mem::zeroed::<u8>());
        let _ = mem::replace(s, Default::default());
        let _ = mem::take(s);
        let _ = mem::replace(s, String::new());
        let _ = mem::replace(s, other.assume_init());
    }
}
"#,
        );
    }
}
