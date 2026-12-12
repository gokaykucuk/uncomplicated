//! C-like enums should not have unportable variants (Clippy `enum_clike_unportable_variant`).
use crate::helpers_items::{attribute_list, const_int};
use crate::prelude::*;
use crate::suppress::{attribute_path, outer_attributes};

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["enum_item"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(body) = node.child_by_field_name("body") else { return };
        let variants: Vec<Nd<'_>> = named(body).into_iter().filter(|v| v.kind() == "enum_variant").collect();
        if !variants.iter().any(|v| v.child_by_field_name("value").is_some()) {
            return;
        }
        // The discriminant type: `repr(isize)`/`repr(usize)`, or `isize` without an integer repr.
        let mut usize_repr = false;
        for a in outer_attributes(node) {
            match attribute_path(ctx, a) {
                "repr" => {
                    for e in attribute_list(ctx, a).unwrap_or_default() {
                        match e.as_str() {
                            "usize" => usize_repr = true,
                            "isize" | "C" | "Rust" => {}
                            e if crate::helpers::INT_TYPES.contains(&e) => return,
                            _ => {}
                        }
                    }
                }
                // A conditional `repr` may set another type.
                "cfg_attr" if ctx.text(a).contains("repr") => return,
                _ => {}
            }
        }
        for v in variants {
            let Some(value) = v.child_by_field_name("value") else { continue };
            let Some(val) = const_int(ctx, value) else { continue };
            let unportable = if usize_repr {
                val > u32::MAX as i128
            } else {
                // As an `isize` on a 64-bit target.
                let wrapped = (val as i64) as i128;
                i32::try_from(wrapped).is_err()
            };
            if unportable {
                ctx.report(v, message("S7426"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn enum_clike_unportable_variant() {
        check(
            "S7426",
            r#"
#[repr(usize)]
enum U {
    A = 0,
    B = 0x2_0000_0000, // Noncompliant {{Replace this `repr(isize/usize)` with a portable type.}}
    C = u32::MAX as usize,
    D = u32::MAX as usize + 1, // Noncompliant
    E = 1 << 34, // Noncompliant
    F,
}
#[repr(isize)]
enum I {
    A = -1,
    B = 0x8000_0000, // Noncompliant
    C = -0x8000_0001, // Noncompliant
    D = i32::MIN as isize,
    E = isize::MAX, // Noncompliant
    F = 0x7fff_ffff,
}
enum NoRepr {
    A = 0x1_0000_0000, // Noncompliant
    B = 3,
}
#[repr(C)]
enum ReprC {
    A = 0x1_0000_0000, // Noncompliant
}
#[repr(i64)]
enum I64 {
    A = 0x1_0000_0000,
}
#[repr(u64)]
enum U64 {
    A = 0x1_0000_0000,
}
const BIG: usize = 1 << 40;
#[repr(usize)]
enum K {
    A = BIG, // Noncompliant
    B = 0x7fff_ffff,
    C,
    D = OTHER,
    E = f(),
}
#[repr(usize)]
enum WithData { A(u8) = 0x1_0000_0000, B } // Noncompliant
#[cfg_attr(target_pointer_width = "64", repr(u64))]
enum Conditional {
    A = 0x1_0000_0000,
}
"#,
        );
    }
}
