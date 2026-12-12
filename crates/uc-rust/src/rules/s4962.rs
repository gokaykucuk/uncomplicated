//! "std::ptr::null" should be used to denote the null pointer (Clippy `zero_ptr`).
use crate::prelude::*;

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
        // `0 as *const T` / `0 as *mut T`: any integer literal zero, suffixed or not.
        let (Some(value), Some(ty)) = (node.child_by_field_name("value"), node.child_by_field_name("type")) else {
            return;
        };
        let value = strip_parens(value);
        if ty.kind() == "pointer_type" && value.kind() == "integer_literal" && int_value(ctx, value) == Some(0) {
            ctx.report(node, message("S4962"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn zero_ptr() {
        check(
            "S4962",
            r#"
const NULL: *const u8 = 0 as *const u8; // Noncompliant {{Use `ptr::null()` instead of `0 as` to cast to a null pointer.}}

fn f() {
    let a = 0 as *const u32; // Noncompliant
    let b = 0 as *mut u32; // Noncompliant
    let c = 0usize as *const u8; // Noncompliant
    let d = 0x0 as *mut u8; // Noncompliant
    let e = (0) as *const u8; // Noncompliant
    let g = 0 as *const _; // Noncompliant
    let h = 0 as *const u8 as *const u8; // Noncompliant

    let ok1 = std::ptr::null::<u32>();
    let ok2 = 1 as *const u8;
    let ok3 = 0 as usize;
    let ok4 = x as *const u8;
    let ok5 = -0 as isize;
    let ok6 = &0 as *const i32;
}
"#,
        );
    }
}
