//! Field init shorthand should be used (Clippy `redundant_field_names`).
use crate::helpers_items::ident_name;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["field_initializer"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let (Some(field), Some(value)) = (node.child_by_field_name("field"), node.child_by_field_name("value")) else {
            return;
        };
        // `a: a`; not `0: a` (tuple index), `a: (a)` or `a: self::a`.
        if field.kind() == "field_identifier"
            && value.kind() == "identifier"
            && ident_name(ctx.text(field)) == ident_name(ctx.text(value))
        {
            ctx.report_span(Span::new(field.start_byte() as u32, value.end_byte() as u32), message("S3498"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn redundant_field_names() {
        check(
            "S3498",
            r#"
struct S { a: u8, b: u8, r#type: u8 }
struct T(u8);
enum E { V { a: u8 } }
macro_rules! mk { ($a:ident) => { S { a: $a, b: 0, r#type: 0 } } }
fn f(a: u8, b: u8) -> S {
    let r#type = 1;
    let _ = S { a: a, b, r#type: r#type }; // Noncompliant 2
    let _ = S {
        a: a, // Noncompliant {{Use the field init shorthand syntax.}}
        b: b, // Noncompliant
        r#type,
    };
    let _ = E::V { a: a }; // Noncompliant
    let _ = T { 0: a };
    let _ = mk!(a);
    let _ = S { a: (a), b: b as u8, r#type };
    let S { a: a, .. } = S { a, b, r#type };
    let _ = S { a: self::C, b: C, r#type };
    S { a: a, ..S { a, b, r#type } } // Noncompliant
}
const C: u8 = 1;
"#,
        );
    }
}
