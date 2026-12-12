//! Functions should not return mutable references from immutable parameters
//! (`clippy::mut_from_ref`).
//!
//! A function whose return type contains `&'a mut T` while the parameters with lifetime `'a`
//! (after elision: `&self`'s, or the only input lifetime) are all shared references: `&self ->
//! &mut T`, `fn f(x: &T) -> &mut U`. Not reported when a parameter has `&'a mut` or a type with
//! `'a` among its arguments (`Foo<'a>`), for trait implementations (the trait decides), and for
//! functions with a body unless they are `unsafe` or contain an `unsafe` block (closures and
//! macro arguments included). Reported on the `&mut` type.
use crate::helpers_unsafe::has_modifier;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// A lifetime position: named (`'a`), elided (a unique `&T` or `'_`), or `self`'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region<'t> {
    Named(&'t str),
    Elided(usize),
}

/// A lifetime in a type: its region and whether it belongs to `&` (`Some(false)`), `&mut`
/// (`Some(true)`) or a generic argument (`None`).
struct Lt<'t> {
    region: Region<'t>,
    mutable: Option<bool>,
    node: Nd<'t>,
}

/// Lifetimes of a type, not looking into `impl Trait`, `dyn Trait` bounds and function types
/// (their lifetimes are their own).
fn lifetimes<'t>(ctx: &Ctx<'t>, t: Nd<'t>, out: &mut Vec<Lt<'t>>) {
    match t.kind() {
        "function_type" | "abstract_type" | "bounded_type" | "dynamic_type" => {}
        "reference_type" => {
            let mut c = t.walk();
            let lt = t.children(&mut c).find(|ch| ch.kind() == "lifetime");
            let region = match lt.map(|l| ctx.text(l)) {
                Some(l) if l != "'_" => Region::Named(l),
                _ => Region::Elided(t.id()),
            };
            let mut c = t.walk();
            let mutable = t.children(&mut c).any(|ch| ch.kind() == "mutable_specifier");
            out.push(Lt { region, mutable: Some(mutable), node: t });
            if let Some(inner) = t.child_by_field_name("type") {
                lifetimes(ctx, inner, out);
            }
        }
        "lifetime" => {
            let l = ctx.text(t);
            let region = if l == "'_" { Region::Elided(t.id()) } else { Region::Named(l) };
            out.push(Lt { region, mutable: None, node: t });
        }
        _ => {
            for c in named(t) {
                lifetimes(ctx, c, out);
            }
        }
    }
}

/// Lifetimes of the inputs, `self` included.
fn input_lifetimes<'t>(ctx: &Ctx<'t>, f: Nd<'t>) -> Option<(Vec<Lt<'t>>, Option<Region<'t>>)> {
    let ps = f.child_by_field_name("parameters")?;
    let mut out = Vec::new();
    let mut self_region = None;
    for p in named(ps) {
        match p.kind() {
            "self_parameter" => {
                let mut c = p.walk();
                let children: Vec<Nd<'t>> = p.children(&mut c).collect();
                if children.iter().any(|ch| ch.kind() == "&") {
                    let region = match children.iter().find(|ch| ch.kind() == "lifetime").map(|l| ctx.text(*l)) {
                        Some(l) if l != "'_" => Region::Named(l),
                        _ => Region::Elided(p.id()),
                    };
                    let mutable = children.iter().any(|ch| ch.kind() == "mutable_specifier");
                    out.push(Lt { region, mutable: Some(mutable), node: p });
                    self_region = Some(region);
                }
            }
            "parameter" => {
                let ty = p.child_by_field_name("type")?;
                let start = out.len();
                lifetimes(ctx, ty, &mut out);
                if p.child_by_field_name("pattern").is_some_and(|pt| pt.kind() == "self") {
                    // `self: &Self` is `&self`; other `self` types make elision unclear.
                    if ty.kind() != "reference_type" {
                        return None;
                    }
                    self_region = Some(out[start].region);
                }
            }
            _ => return None,
        }
    }
    Some((out, self_region))
}

/// Whether a function body contains an `unsafe` block (closures included, nested items not),
/// or an `unsafe` token in a macro's arguments.
fn contains_unsafe(ctx: &Ctx<'_>, f: Nd<'_>, body: Nd<'_>) -> bool {
    ctx.descendants(body).any(|d| match d.kind() {
        "unsafe_block" => ctx.enclosing_fn_item(d) == Some(f),
        "unsafe" => ctx.parent(d).is_some_and(|p| p.kind() == "token_tree") && ctx.enclosing_fn_item(d) == Some(f),
        _ => false,
    })
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["function_item", "function_signature_item"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(ret) = node.child_by_field_name("return_type") else { return };
        if !ctx.text(ret).contains("mut") {
            return;
        }
        let mut outputs = Vec::new();
        lifetimes(ctx, ret, &mut outputs);
        if !outputs.iter().any(|o| o.mutable == Some(true)) {
            return;
        }
        let Some((inputs, self_region)) = input_lifetimes(ctx, node) else { return };
        // The lifetime elided output lifetimes get: `self`'s, or the only input lifetime.
        let elided_target = self_region.or_else(|| {
            let first = inputs.first()?.region;
            let all_named_same = matches!(first, Region::Named(_)) && inputs.iter().all(|l| l.region == first);
            (all_named_same || inputs.len() == 1).then_some(first)
        });
        // Mutable output references whose lifetime only shared input references have.
        let mut found: Vec<(Nd<'_>, Vec<Span>)> = Vec::new();
        for out in outputs.iter().filter(|o| o.mutable == Some(true)) {
            let region = match out.region {
                Region::Named("'static") => continue,
                Region::Named(n) => Region::Named(n),
                Region::Elided(_) => match elided_target {
                    Some(r) => r,
                    None => continue,
                },
            };
            let same: Vec<&Lt<'_>> = inputs.iter().filter(|l| l.region == region).collect();
            if !same.is_empty() && same.iter().all(|l| l.mutable == Some(false)) {
                found.push((out.node, same.iter().map(|l| span(l.node)).collect()));
            }
        }
        if found.is_empty() {
            return;
        }
        let owner = ctx.parent(node).filter(|l| l.kind() == "declaration_list").and_then(|l| ctx.parent(l));
        match node.kind() {
            // Required trait methods: the signature alone.
            "function_signature_item" => {
                if !owner.is_some_and(|o| o.kind() == "trait_item") {
                    return;
                }
            }
            _ => {
                if owner.is_some_and(|o| o.kind() == "impl_item" && o.child_by_field_name("trait").is_some())
                    || has_modifier(ctx, node, "async")
                {
                    return;
                }
                let Some(body) = node.child_by_field_name("body") else { return };
                if !is_unsafe_fn(ctx, node) && !contains_unsafe(ctx, node, body) {
                    return;
                }
            }
        }
        for (out, inputs) in found {
            ctx.report_with(out, message("S7453"), inputs.into_iter().map(|s| (s, None)));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn mut_from_ref() {
        check(
            "S7453",
            r#"
use std::cell::UnsafeCell;

pub struct S { c: UnsafeCell<u8> }
pub struct W<'a>(&'a u8);

impl S {
    pub fn m1(&self) -> &mut u8 { unsafe { &mut *self.c.get() } } // Noncompliant {{Declare this parameter as mutable.}}
    pub unsafe fn m3(&self) -> &mut u8 { todo!() } // Noncompliant
    pub fn m5(&self, x: &mut u8) -> &mut u8 { unsafe { &mut *self.c.get() } } // Noncompliant
    pub fn m7<'a, 'b>(&'a self, x: &'b u8) -> &'b mut u8 { unsafe { todo!() } } // Noncompliant
    pub fn m8(&self) -> Option<&mut u8> { unsafe { Some(&mut *self.c.get()) } } // Noncompliant
    pub fn m9(&self) -> (&u8, &mut u8) { unsafe { todo!() } } // Noncompliant
    pub fn m12(&self) -> &mut u8 { let f = || unsafe { 1 }; todo!() } // Noncompliant
    pub fn m13(self: &Self) -> &mut u8 { unsafe { todo!() } } // Noncompliant
    pub fn m15(&self) -> Box<&mut u8> { unsafe { todo!() } } // Noncompliant
    pub fn m16(&self) -> &mut &u8 { unsafe { todo!() } } // Noncompliant
    pub fn m17(&self) -> &mut u8 { m!(unsafe { x }) } // Noncompliant
    pub fn m18<'a>(&'a self) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
    pub fn m19<'a>(&'a self, w: &'a u8) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
}

pub fn f1(x: &u8) -> &mut u8 { unsafe { todo!() } } // Noncompliant
pub fn f2<'a>(x: &'a u8, y: &u8) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
pub fn f4(x: &[u8]) -> &mut [u8] { unsafe { todo!() } } // Noncompliant
pub fn f5(x: &Vec<u8>) -> &mut u8 { unsafe { todo!() } } // Noncompliant
pub fn f6<'a>(x: &'a &'a u8) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
pub fn f8<'a>(x: &'a u8, y: &'a u8) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
pub fn f10<T>(x: &T) -> &mut T { unsafe { todo!() } } // Noncompliant
pub fn f12(x: &str) -> &mut str { unsafe { todo!() } } // Noncompliant
pub fn f13(x: &dyn Fn()) -> &mut u8 { unsafe { todo!() } } // Noncompliant
pub fn f15(x: &u8, f: fn(&u8) -> &mut u8) -> &mut u8 { unsafe { todo!() } } // Noncompliant
pub fn h1<'a>(x: &'a u8) -> Option<(&'a mut u8, &'a u8)> { unsafe { todo!() } } // Noncompliant
pub fn h2(x: &'_ u8) -> &'_ mut u8 { unsafe { todo!() } } // Noncompliant
pub fn h4<'a>(x: &'a u8) -> &'a mut [&'a mut u8] { unsafe { todo!() } } // Noncompliant 2
pub fn h6<'a>(x: &'a dyn Fn(&u8)) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
pub fn h7<'a, T: 'a>(x: &'a T) -> &'a mut T { unsafe { todo!() } } // Noncompliant
pub fn h9<'a>(x: Box<&'a u8>) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
pub fn h10<'a>(x: &'a u8, f: impl Fn(&'a u8)) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant

impl<'a> W<'a> {
    pub fn g1(&self) -> &'a mut u8 { unsafe { todo!() } }
    pub fn g2(&'a self) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
    pub fn g3(&self, x: &'a u8) -> &'a mut u8 { unsafe { todo!() } } // Noncompliant
}

pub trait T {
    fn t1(&self) -> &mut u8; // Noncompliant
    fn t2(&self) -> &mut u8 { unsafe { todo!() } } // Noncompliant
    fn t3(&self) -> &mut u8 { todo!() }
    unsafe fn t4(&self) -> &mut u8; // Noncompliant
}

pub struct Q;
impl T for Q {
    fn t1(&self) -> &mut u8 { unsafe { todo!() } }
    fn t2(&self) -> &mut u8 { todo!() }
    fn t3(&self) -> &mut u8 { todo!() }
    unsafe fn t4(&self) -> &mut u8 { todo!() }
}

impl S {
    // No unsafe code.
    pub fn n2(&self) -> &mut u8 { todo!() }
    // A mutable input with the output's lifetime.
    pub fn n4(&mut self) -> &mut u8 { unsafe { &mut *self.c.get() } }
    pub fn n6<'a>(&'a self, x: &'a mut u8) -> &'a mut u8 { unsafe { &mut *self.c.get() } }
    // A type with the output's lifetime.
    pub fn n10<'a>(&self, w: W<'a>) -> &'a mut u8 { unsafe { todo!() } }
    pub fn n11<'a>(&self, w: W<'a>, x: &'a u8) -> &'a mut u8 { unsafe { todo!() } }
    // `'static` and opaque types.
    pub fn n14(&self) -> &'static mut u8 { unsafe { todo!() } }
    pub fn n15<'a>(&'a self) -> impl Iterator<Item = &'a mut u8> { unsafe { std::iter::empty() } }
    // The `self` type decides elision.
    pub fn n16(self: Box<Self>) -> &'static mut u8 { unsafe { todo!() } }
    // Shared output.
    pub fn n17(&self) -> &u8 { unsafe { todo!() } }
    pub fn n18(&self) -> *mut u8 { unsafe { todo!() } }
}
pub fn n7<'a>(x: &'a W<'a>) -> &'a mut u8 { unsafe { todo!() } }
pub fn n9(x: &u8) -> &mut u8 { fn g() { unsafe {} } todo!() }
pub fn n12(x: &u8) -> Box<dyn Fn(&u8) -> &mut u8> { unsafe { todo!() } }

unsafe extern "C" {
    fn ext(x: &u8) -> &mut u8;
}
"#,
        );
    }
}
