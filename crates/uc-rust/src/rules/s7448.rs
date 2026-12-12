//! Unix permissions should be octal (`clippy::non_octal_unix_permissions`).
//!
//! An integer literal not spelled `0o...` or `0b...` passed to `OpenOptions::mode`,
//! `DirBuilder::mode`, `Permissions::set_mode` or `Permissions::from_mode`. The receiver must
//! evidently be the std type (builder chain, binding, `metadata.permissions()`).
use crate::helpers_api::{evident_type, method_name};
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
        let method = method_name(ctx, node);
        let function = || node.child_by_field_name("function").map(|f| ctx.text(f));
        if !matches!(method, Some("mode" | "set_mode")) && !function().is_some_and(|f| f.ends_with("from_mode")) {
            return;
        }
        let [arg] = call_args(node)[..] else { return };
        let arg = strip_parens(arg);
        if arg.kind() != "integer_literal" || ctx.text(arg).starts_with("0o") || ctx.text(arg).starts_with("0b") {
            return;
        }
        let applies = if let Some(m) = method_call(ctx, node) {
            match m.name {
                "mode" => evident_type(ctx, m.receiver)
                    .is_some_and(|t| t.is(&["std::fs::OpenOptions", "std::fs::DirBuilder"])),
                "set_mode" => evident_type(ctx, m.receiver).is_some_and(|t| t.is(&["std::fs::Permissions"])),
                _ => false,
            }
        } else {
            call_path(ctx, node).is_some_and(|p| {
                p == "std::fs::Permissions::from_mode" || p == "std::os::unix::fs::PermissionsExt::from_mode"
            })
        };
        if applies {
            ctx.report(arg, message("S7448"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn non_octal_permissions() {
        check(
            "S7448",
            r#"
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

fn f(file: &File) -> std::io::Result<()> {
    OpenOptions::new().mode(644); // Noncompliant {{Use octal values to set Unix file permissions.}}
    OpenOptions::new().mode(0x1A4); // Noncompliant
    OpenOptions::new().mode(0); // Noncompliant
    OpenOptions::new().mode(644u32); // Noncompliant
    OpenOptions::new().create(true).write(true).mode(600).open("x")?; // Noncompliant
    File::options().mode(600); // Noncompliant
    let mut o = OpenOptions::new();
    o.mode(644); // Noncompliant
    o.mode(6_44); // Noncompliant
    DirBuilder::new().mode(755); // Noncompliant
    DirBuilder::new().recursive(true).mode(755); // Noncompliant
    let mut perms = fs::metadata("x")?.permissions();
    perms.set_mode(644); // Noncompliant
    let mut p2 = file.metadata()?.permissions();
    p2.set_mode(644); // Noncompliant
    let _ = Permissions::from_mode(644); // Noncompliant
    let _ = fs::Permissions::from_mode(600); // Noncompliant
    let mut p3 = Permissions::from_mode(0o600);
    p3.set_mode(755); // Noncompliant
    Ok(())
}

fn ok(o: &mut OpenOptions, m: u32, header: &mut tar::Header, x: &mut Foo) {
    OpenOptions::new().mode(0o644);
    OpenOptions::new().mode(0b110);
    o.mode(0o600);
    o.mode(m);
    header.set_mode(644); // not std
    x.mode(644); // unknown type
    let _ = cap_std::fs::Permissions::from_mode(644);
}
"#,
        );
    }
}
