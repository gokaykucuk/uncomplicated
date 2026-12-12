//! Underscores should be used to make large numbers readable (`clippy::unreadable_literal`).
//!
//! Clippy's digit-grouping check (`literal_representation`), default configuration: an integer
//! part or a fraction of more than 5 digits without `_` separators (`1234567`, `0.123456`,
//! `0xFFFFFF`, `0b101010`). Hexadecimal, octal and binary literals with consistent groups larger
//! than 5 digits are unreadable too (`0xFFFFFF_FFFFFF`). Not reported: UUID-shaped hexadecimal
//! literals (8-4-4-4-12 groups), exponents, literals with a mistyped suffix (`S7454`), literals in
//! attributes and `macro_rules!` definitions. In macro arguments, only literals of macros known to
//! take expressions (`println!`, `assert*!`, `vec!`, `log` macros...) are checked: another macro's
//! tokens may never become an expression (DSLs, `stringify!`).
use crate::helpers_ops::{NumLit, Radix, is_mistyped_suffix, literal_is_expression, num_lit};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

enum Grouping {
    Unreadable,
    /// Another digit-grouping lint (inconsistent, large or unusual groups).
    Other,
}

/// Clippy's `get_group_size` (Rust 1.99): the size of the digit groups (`None` when ungrouped).
fn group_size<'a>(groups: impl Iterator<Item = &'a str>, radix: Radix) -> Result<Option<usize>, Grouping> {
    let mut groups = groups.map(str::len);
    let first = groups.next().unwrap_or(0);
    if radix != Radix::Decimal
        && let Some(second) = groups.next()
        && (!groups.all(|g| g == second) || first > second)
    {
        return Err(Grouping::Other);
    }
    if let Some(second) = groups.next() {
        if !groups.all(|g| g == second) || first > second || second > 4 {
            Err(Grouping::Other)
        } else {
            Ok(Some(second))
        }
    } else if first > 5 {
        Err(Grouping::Unreadable)
    } else {
        Ok(None)
    }
}

fn is_uuid(lit: &NumLit<'_>) -> bool {
    lit.radix == Radix::Hexadecimal
        && lit.fraction.is_none()
        && lit.integer.split('_').map(str::len).eq([8, 4, 4, 4, 12])
}

fn unreadable(lit: &NumLit<'_>) -> bool {
    if is_mistyped_suffix(lit) || is_uuid(lit) {
        return false;
    }
    match group_size(lit.integer.split('_'), lit.radix) {
        Err(Grouping::Unreadable) => true,
        Err(Grouping::Other) => false,
        Ok(_) => {
            lit.fraction.is_some_and(|f| matches!(group_size(f.rsplit('_'), lit.radix), Err(Grouping::Unreadable)))
        }
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["integer_literal", "float_literal"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        // At least 6 digits in a row somewhere.
        if ctx.text(node).len() < 6 {
            return;
        }
        let Some(lit) = num_lit(ctx, node) else { return };
        if unreadable(&lit) && literal_is_expression(ctx, node) {
            ctx.report(node, message("S2148"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn unreadable_literal() {
        check(
            "S2148",
            r#"
fn f(x: u64) {
    let _ = 123456; // Noncompliant {{Use underscore delimiters to make the literal easier to read.}}
    let _ = 1234567; // Noncompliant
    let _ = 1234567u64; // Noncompliant
    let _ = 1234567_u64; // Noncompliant
    let _ = 0x123456; // Noncompliant
    let _ = 0xFFFFFF_FFFFFF; // Noncompliant
    let _ = 0b101010; // Noncompliant
    let _ = 0b10101010_10101010; // Noncompliant
    let _ = 0o1234567; // Noncompliant
    let _ = 1.234567; // Noncompliant
    let _ = 123456.0; // Noncompliant
    let _ = 0.000001; // Noncompliant
    let _ = 12345.678901; // Noncompliant
    let _ = -1234567; // Noncompliant
    let _ = 1234567f32; // Noncompliant
    let _ = 1234567.0f64; // Noncompliant
    let _ = 0xABCDEFu32; // Noncompliant
    let _ = 0b1111111u8; // Noncompliant
    let _ = 0.1234567e10; // Noncompliant
    let _ = 1234567e3; // Noncompliant
    println!("{}", 1234567); // Noncompliant
    match x { 1234567 => {} _ => {} } // Noncompliant
    assert_relative_eq!(1234567.0, y); // Noncompliant
    log::info!("{}", 1234567); // Noncompliant
    thread_local! { static X: u32 = 2345678; } // Noncompliant
    let _ = [0u8; 1234567]; // Noncompliant
}

const C: u64 = 9999999; // Noncompliant
enum E { A = 1000000 } // Noncompliant

fn compliant(t: (u8, u8)) {
    let _ = 12345;
    let _ = 1_234_567;
    let _ = 0x12345;
    let _ = 0xFFFF_FFFF;
    let _ = 0b1010_1010;
    let _ = 1.23456;
    let _ = 1.234_567;
    let _ = 1e1234567;
    let _ = 1.0e10;
    let _ = 1234_5678; // large digit groups: another lint
    let _ = 12_345678; // large digit groups
    let _ = 1234567_; // inconsistent grouping
    let _ = 123456_8; // inconsistent grouping
    let _ = 0x12345678_9abc_def0_1234_56789abcdef0u128; // UUID
    let _ = 1234567_32; // mistyped suffix (S7454)
    let _ = t.0;
    quote! { 1234567 };
    stringify!(1234567);
    bitmaps! { 00001011 => 48 } // a DSL: the macro reads the digits
    my_macro!(1234567); // unknown macro: may not be an expression
    println!("{}", stringify!(1234567));
    println!("{}", (1, 2).0);
}

#[repr(align(1048576))]
struct A;

macro_rules! m { () => { 1234567 }; }
"#,
        );
    }
}
