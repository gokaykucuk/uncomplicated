//! `MaybeUninit::uninit().assume_init()` should not be used (`clippy::uninit_assumed_init`).
//!
//! `MaybeUninit::uninit().assume_init()` where the type is one an uninitialized value is invalid
//! for (anything but zero-sized types, `MaybeUninit` and arrays, tuples and structs of those):
//! primitives, references, pointers, std containers, generic parameters, structs of the file
//! with such fields. The type must be readable: `MaybeUninit::<T>::uninit()`, a `let` type, the
//! function's return type, or `mem::replace`'s destination.
use crate::helpers_unsafe::{Ty, expected_ty, method_name, path_type_args, std_call, uninit_valid};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if method_name(ctx, node) != Some("assume_init") {
            return;
        }
        let Some(m) = method_call(ctx, node) else { return };
        if m.name != "assume_init" || !m.args.is_empty() {
            return;
        }
        let recv = strip_parens(m.receiver);
        if recv.kind() != "call_expression"
            || !call_args(recv).is_empty()
            || std_call(ctx, recv).as_deref() != Some("mem::MaybeUninit::uninit")
        {
            return;
        }
        let ty = path_type_args(ctx, recv).into_iter().next().filter(Ty::is_known).or_else(|| expected_ty(ctx, node));
        if ty.is_some_and(|t| uninit_valid(ctx, &t, node) == Some(false)) {
            ctx.report(node, message("S7425"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn uninit_assumed_init() {
        check(
            "S7425",
            r#"
use std::marker::PhantomData;
use std::mem::{self, MaybeUninit};

struct Unit;
struct Holder { a: [MaybeUninit<u8>; 4] }
struct Plain { a: u8 }

fn f<T>(v: &mut Vec<u8>) -> u32 {
    unsafe {
        let _: u8 = MaybeUninit::uninit().assume_init(); // Noncompliant {{Prevent undefined behavior by not using `MaybeUninit::uninit().assume_init()`.}}
        let _ = MaybeUninit::<u32>::uninit().assume_init(); // Noncompliant
        let _: Plain = MaybeUninit::uninit().assume_init(); // Noncompliant
        let _: T = MaybeUninit::uninit().assume_init(); // Noncompliant
        let _: [u8; 4] = MaybeUninit::uninit().assume_init(); // Noncompliant
        let _: &u8 = mem::MaybeUninit::uninit().assume_init(); // Noncompliant
        let _: (MaybeUninit<u8>, u8) = MaybeUninit::uninit().assume_init(); // Noncompliant
        let _ = mem::replace(v, MaybeUninit::uninit().assume_init()); // Noncompliant
        let _: u32 = std::mem::MaybeUninit::uninit() // Noncompliant
            .assume_init();
        MaybeUninit::uninit().assume_init() // Noncompliant
    }
}

fn ok() {
    unsafe {
        let _: [MaybeUninit<u8>; 4] = MaybeUninit::uninit().assume_init();
        let _: [[MaybeUninit<u8>; 2]; 2] = MaybeUninit::uninit().assume_init();
        let _: MaybeUninit<u8> = MaybeUninit::uninit().assume_init();
        let _: (MaybeUninit<u8>, MaybeUninit<u32>) = MaybeUninit::uninit().assume_init();
        let _: () = MaybeUninit::uninit().assume_init();
        let _: [u8; 0] = MaybeUninit::uninit().assume_init();
        let _: Holder = MaybeUninit::uninit().assume_init();
        let _: Unit = MaybeUninit::uninit().assume_init();
        let _: PhantomData<u8> = MaybeUninit::uninit().assume_init();
        // Zeroed, or not a direct `uninit()` call.
        let _: u8 = MaybeUninit::zeroed().assume_init();
        let x = MaybeUninit::<u8>::uninit();
        let _: u8 = x.assume_init();
        // Unknown types.
        let _: Opaque2 = MaybeUninit::uninit().assume_init();
        let _ = MaybeUninit::uninit().assume_init();
    }
}
"#,
        );
    }
}
