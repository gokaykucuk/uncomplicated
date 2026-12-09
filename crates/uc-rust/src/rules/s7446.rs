//! Functions expecting raw pointer arguments should be marked as unsafe
//! (`clippy::not_unsafe_ptr_arg_deref`).
//!
//! A public function (or method, or provided trait method) that isn't `unsafe` and dereferences
//! one of its raw pointer parameters (`*p`), passes it to a function known to be unsafe
//! (`ptr::read`, `slice::from_raw_parts`, `Box::from_raw`, `libc` functions, `unsafe fn`s and
//! `extern` functions of the file) or calls an unsafe raw pointer method on it (`p.read()`,
//! `p.add(n)`, `p.as_ref()`). Closures inside the function count; nested functions don't.
//! Clippy only reports functions exported from the crate. Whether a module file is public isn't
//! known from the file (most such functions in module files are in private modules, which Clippy
//! skips), so only crate roots are checked (`lib.rs`, `main.rs`, `build.rs`, files of `src/bin`,
//! `examples`, `tests` and `benches`), for `pub` functions whose inline modules, and type and
//! trait when declared in the file, are `pub`.
use rustc_hash::FxHashSet;

use crate::helpers_unsafe::{UNSAFE_PTR_METHODS, is_unsafe_std_call, local_unsafe_fns};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Visibility is exactly `pub`.
fn is_plain_pub(ctx: &Ctx<'_>, item: Nd<'_>) -> bool {
    let mut c = item.walk();
    item.children(&mut c).any(|ch| ch.kind() == "visibility_modifier" && ctx.text(ch) == "pub")
}

/// Whether the inline modules enclosing `n` are all `pub`.
fn modules_public(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    ctx.ancestors(n).filter(|a| a.kind() == "mod_item").all(|m| is_plain_pub(ctx, m))
}

/// Whether a type or trait named `name` declared in this file is private (unknown names are
/// assumed public).
fn declared_private(ctx: &Ctx<'_>, items: &[Nd<'_>], kinds: &[&str], name: &str) -> bool {
    items.iter().any(|it| {
        kinds.contains(&it.kind())
            && it.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
            && !(is_plain_pub(ctx, *it) && modules_public(ctx, *it))
    })
}

/// Whether a function item may be exported from the crate.
fn exported(ctx: &Ctx<'_>, f: Nd<'_>, items: &[Nd<'_>]) -> bool {
    let Some(parent) = ctx.parent(f) else { return false };
    match parent.kind() {
        "source_file" => is_plain_pub(ctx, f),
        "declaration_list" => {
            let Some(owner) = ctx.parent(parent) else { return false };
            if !modules_public(ctx, owner) {
                return false;
            }
            match owner.kind() {
                "mod_item" => is_plain_pub(ctx, f) && is_plain_pub(ctx, owner),
                "trait_item" => is_plain_pub(ctx, owner),
                "impl_item" => {
                    let type_private = owner.child_by_field_name("type").is_some_and(|t| {
                        declared_private(
                            ctx,
                            items,
                            &["struct_item", "enum_item", "union_item", "type_item"],
                            type_name(ctx, t),
                        )
                    });
                    match owner.child_by_field_name("trait") {
                        Some(tr) => !type_private && !declared_private(ctx, items, &["trait_item"], type_name(ctx, tr)),
                        None => is_plain_pub(ctx, f) && !type_private,
                    }
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Names of the raw pointer parameters of a function.
fn raw_ptr_params<'t>(ctx: &Ctx<'t>, f: Nd<'t>) -> Vec<&'t str> {
    fn_params(f)
        .into_iter()
        .filter_map(|(pat, ty)| {
            let pat = if pat.kind() == "mut_pattern" { pat.named_child(0)? } else { pat };
            (pat.kind() == "identifier" && ty?.kind() == "pointer_type").then(|| ctx.text(pat))
        })
        .collect()
}

/// Whether a call's callee is an `unsafe fn` or `extern` function of this file (`f(..)`,
/// `Self::f(..)`).
fn calls_local_unsafe(ctx: &Ctx<'_>, call: Nd<'_>, unsafe_fns: &FxHashSet<String>) -> bool {
    let Some(callee) = call.child_by_field_name("function") else { return false };
    let name = match callee.kind() {
        "identifier" => ctx.text(callee),
        "scoped_identifier" if callee.child_by_field_name("path").is_some_and(|p| ctx.text(p) == "Self") => {
            callee.child_by_field_name("name").map_or("", |n| ctx.text(n))
        }
        _ => return false,
    };
    unsafe_fns.contains(name)
}

/// The uses of raw pointer parameters `params` of `f` that Clippy reports in `body`.
fn unsafe_uses<'t>(
    ctx: &Ctx<'t>,
    f: Nd<'t>,
    params: &[&str],
    body: Nd<'t>,
    unsafe_fns: &mut Option<FxHashSet<String>>,
) -> Vec<Nd<'t>> {
    // A use of one of the parameters (not shadowed).
    let param_use = |e: Nd<'t>| {
        let e = strip_parens(e);
        e.kind() == "identifier"
            && params.contains(&ctx.text(e))
            && scope::binding_of(ctx, e)
                .is_some_and(|b| b.kind == scope::BindingKind::Param && ctx.enclosing_fn_item(b.decl) == Some(f))
    };
    let mut out: Vec<Nd<'t>> = Vec::new();
    for d in ctx.descendants(body) {
        match d.kind() {
            "unary_expression" => {
                if let Some(("*", inner)) = unary(d)
                    && param_use(inner)
                {
                    out.push(strip_parens(inner));
                }
            }
            "call_expression" => {
                if let Some(m) = method_call(ctx, d) {
                    if UNSAFE_PTR_METHODS.contains(&m.name) && param_use(m.receiver) {
                        out.push(strip_parens(m.receiver));
                        out.extend(m.args.iter().filter(|a| param_use(**a)).map(|a| strip_parens(*a)));
                    }
                    continue;
                }
                let args = call_args(d);
                if !args.iter().any(|a| param_use(*a)) {
                    continue;
                }
                if is_unsafe_std_call(ctx, d)
                    || calls_local_unsafe(ctx, d, unsafe_fns.get_or_insert_with(|| local_unsafe_fns(ctx)))
                {
                    out.extend(args.iter().filter(|a| param_use(**a)).map(|a| strip_parens(*a)));
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether a file is the root of a crate (library, binary, example, test or bench target).
fn is_crate_root(path: &str) -> bool {
    let mut parts = path.rsplit(['/', '\\']);
    let file = parts.next().unwrap_or("");
    matches!(file, "lib.rs" | "main.rs" | "build.rs")
        || matches!(parts.next(), Some("bin" | "examples" | "tests" | "benches"))
}

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        if !is_crate_root(ctx.file.path) {
            return;
        }
        let mut unsafe_fns: Option<FxHashSet<String>> = None;
        let mut items: Option<Vec<Nd<'_>>> = None;
        for &f in &ctx.nodes {
            if f.kind() != "function_item" || is_unsafe_fn(ctx, f) {
                continue;
            }
            let params = raw_ptr_params(ctx, f);
            if params.is_empty() {
                continue;
            }
            let items = items.get_or_insert_with(|| crate::helpers_unsafe::file_items(ctx));
            if !exported(ctx, f, items) {
                continue;
            }
            let Some(body) = f.child_by_field_name("body") else { continue };
            for u in unsafe_uses(ctx, f, &params, body, &mut unsafe_fns) {
                ctx.report(u, message("S7446"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;
    use crate::{FileOptions, RustRules, analyze_with};

    /// Checks `// Noncompliant` annotations (issue counts per line) for `code` as `path`.
    fn check_at(path: &str, code: &str) {
        let rules = RustRules::new(|m| (m.key == "S7446").then(uc_core::Params::default));
        let opts = FileOptions { nosonar: true, cpd: false, metrics: false };
        let res = analyze_with(path, code, false, &rules, &opts, &Default::default());
        let mut got: Vec<u32> = res.issues.iter().map(|i| i.loc.line).collect();
        got.sort_unstable();
        let mut want = Vec::new();
        for (i, l) in code.lines().enumerate() {
            if let Some(rest) = l.split("// Noncompliant").nth(1) {
                let n = rest.split_whitespace().next().and_then(|w| w.parse().ok()).unwrap_or(1);
                want.extend(std::iter::repeat_n(i as u32 + 1, n));
            }
        }
        assert_eq!(got, want, "{path}");
        if let Some(i) = res.issues.first() {
            assert_eq!(
                i.message,
                "Mark this function as `unsafe` to indicate that it dereferences raw pointer arguments."
            );
        }
    }

    #[test]
    fn crate_roots() {
        let code = "pub fn a(p: *const u8) -> u8 { unsafe { *p } } // Noncompliant\n";
        for root in ["src/lib.rs", "src/main.rs", "crates/x/src/bin/tool.rs", "examples/demo.rs", "build.rs"] {
            check_at(root, code);
        }
        // Module files may be private modules.
        check("S7446", "pub fn a(p: *const u8) -> u8 { unsafe { *p } }\n");
        check_at("src/sys/mod.rs", "pub fn a(p: *const u8) -> u8 { unsafe { *p } }\n");
    }

    #[test]
    fn not_unsafe_ptr_arg_deref() {
        check_at(
            "src/lib.rs",
            r#"
use std::ptr;

unsafe extern "C" {
    fn ffi(p: *const u8);
}

unsafe fn local_unsafe(p: *const u8) {}
fn local_safe(p: *const u8) {}

pub fn a(p: *const u8) -> u8 { unsafe { *p } } // Noncompliant {{Mark this function as `unsafe` to indicate that it dereferences raw pointer arguments.}}
pub fn b(p: *mut u8) { unsafe { *p = 1; } } // Noncompliant
pub fn f(p: *const u8) -> u8 { unsafe { ptr::read(p) } } // Noncompliant
pub fn g(p: *const u8) { unsafe { ffi(p) } } // Noncompliant
pub fn h(p: *const u8) { unsafe { local_unsafe(p) } } // Noncompliant
pub fn j(p: *const u8) -> u8 { unsafe { p.read() } } // Noncompliant
pub fn k(p: *const u8) -> *const u8 { unsafe { p.add(1) } } // Noncompliant
pub fn n(p: *const u8) -> u8 { let f = || unsafe { *p }; f() } // Noncompliant
pub fn o(p: *const u8, q: *const u8) -> u8 { unsafe { *p + *q } } // Noncompliant 2
pub fn r(p: *const u8) -> Option<&'static u8> { unsafe { p.as_ref() } } // Noncompliant
pub fn s(p: *const u8) -> u8 { unsafe { *p.add(1) } } // Noncompliant
pub fn u(mut p: *const u8) -> u8 { unsafe { *p } } // Noncompliant
pub fn v(p: *const [u8]) -> usize { unsafe { (*p).len() } } // Noncompliant
pub fn w(p: *const u8) -> u8 { unsafe { std::mem::transmute::<*const u8, &u8>(p); 0 } } // Noncompliant
pub fn y(p: *mut u8) -> Box<u8> { unsafe { Box::from_raw(p) } } // Noncompliant
pub fn z(p: *const i8) -> usize { unsafe { libc::strlen(p) } } // Noncompliant
pub extern "C" fn ex(p: *const u8) -> u8 { unsafe { *p } } // Noncompliant

pub struct S;
impl S {
    pub fn m1(&self, p: *const u8) -> u8 { unsafe { *p } } // Noncompliant
    pub fn m3(p: *const u8) -> u8 { unsafe { Self::m4(p) } } // Noncompliant
    pub unsafe fn m4(p: *const u8) -> u8 { unsafe { *p } }
    fn m2(&self, p: *const u8) -> u8 { unsafe { *p } }
}

pub trait T {
    fn t1(&self, p: *const u8) -> u8 { unsafe { *p } } // Noncompliant
    fn t2(&self, p: *const u8) -> u8;
}

impl T for S {
    fn t2(&self, p: *const u8) -> u8 { unsafe { *p } } // Noncompliant
}

pub mod public {
    pub fn pm(p: *const u8) -> u8 { unsafe { *p } } // Noncompliant
    pub(crate) fn pc(p: *const u8) -> u8 { unsafe { *p } }
}

// Not exported.
fn c(p: *const u8) -> u8 { unsafe { *p } }
pub(crate) fn d(p: *const u8) -> u8 { unsafe { *p } }
mod private {
    pub fn pm(p: *const u8) -> u8 { unsafe { *p } }
}
struct Priv;
impl Priv {
    pub fn m1(&self, p: *const u8) -> u8 { unsafe { *p } }
}
trait PrivTrait {
    fn t1(&self, p: *const u8) -> u8 { unsafe { *p } }
}
impl T for Priv {
    fn t2(&self, p: *const u8) -> u8 { unsafe { *p } }
}
pub fn outer() {
    pub fn inner(p: *const u8) -> u8 { unsafe { *p } }
}

// Unsafe, or no unsafe use of the pointer.
pub unsafe fn e(p: *const u8) -> u8 { unsafe { *p } }
pub fn i(p: *const u8) { local_safe(p) }
pub fn l(p: *const u8) -> bool { p.is_null() }
pub fn m(p: *const u8) -> u8 { let p = &1u8; *p }
pub fn t(p: *const u8) -> u8 { let q = p; unsafe { *q } }
pub fn x(p: *const u8) -> Box<u8> { unsafe { Box::from_raw(p as *mut u8) } }
pub fn wa(p: *const u8) -> *const u8 { p.wrapping_add(1) }
pub fn ot(p: *const u8, s: &S) -> u8 { s.read(p) }
pub fn tp<P>(p: P) -> u8 { unsafe { *p } }
"#,
        );
    }
}
