//! Formatting trait implementations should not be recursive (Clippy `recursive_format_impl`).
use crate::helpers_items::{FormatArg, format_string_position, is_std_trait, macro_args, placeholders, std_macro_name};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trait {
    Display,
    Debug,
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["impl_item"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(t) = node.child_by_field_name("trait") else { return };
        let last = type_name(ctx, t);
        let tr = match last {
            "Display" if is_std_trait(ctx, node, "fmt", "Display") => Trait::Display,
            "Debug" if is_std_trait(ctx, node, "fmt", "Debug") => Trait::Debug,
            _ => return,
        };
        let Some(body) = node.child_by_field_name("body") else { return };
        for f in named(body) {
            if f.kind() != "function_item" || f.child_by_field_name("name").is_none_or(|n| ctx.text(n) != "fmt") {
                continue;
            }
            let Some(block) = f.child_by_field_name("body") else { continue };
            for n in ctx.descendants(block) {
                match n.kind() {
                    "macro_invocation" => {
                        if formats_self(ctx, n, tr) {
                            ctx.report(n, message("S7440"));
                        } else if tr == Trait::Display
                            && let Some(at) = to_string_in_args(ctx, n)
                            && !inherent_to_string(ctx)
                        {
                            ctx.report_span(at, message("S7440"));
                        }
                    }
                    "call_expression" if tr == Trait::Display => {
                        if let Some(m) = method_call(ctx, n)
                            && m.name == "to_string"
                            && m.args.is_empty()
                            && m.turbofish.is_none()
                            && m.receiver.kind() == "self"
                            && !inherent_to_string(ctx)
                        {
                            ctx.report(n, message("S7440"));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Whether a std formatting macro formats `self` (or `&self`, `*self`...) with the trait being
/// implemented.
fn formats_self(ctx: &Ctx<'_>, mac: Nd<'_>, tr: Trait) -> bool {
    let Some(name) = std_macro_name(ctx, mac) else { return false };
    let Some(pos) = format_string_position(name) else { return false };
    // The assert family's format string comes after expressions we can't delimit reliably.
    if pos > 1 || matches!(name, "assert" | "debug_assert") {
        return false;
    }
    let args = macro_args(mac);
    // `panic!("{self}")` alone isn't a format string before edition 2021.
    if matches!(name, "panic" | "unreachable" | "todo" | "unimplemented") && args.len() <= pos + 1 {
        return false;
    }
    let Some(fmt) = args.get(pos) else { return false };
    let [lit] = fmt.as_slice() else { return false };
    let Some(s) = string_value(ctx, *lit) else { return false };
    let Some(phs) = placeholders(&s) else { return false };
    let rest = &args[pos + 1..];
    let named_arg = |name: &str| {
        rest.iter()
            .find(|a| a.len() >= 2 && a[0].kind() == "identifier" && ctx.text(a[0]) == name && a[1].kind() == "=")
    };
    for ph in phs {
        let matches_trait = match tr {
            Trait::Display => ph.display,
            Trait::Debug => ph.debug,
        };
        if !matches_trait {
            continue;
        }
        let is_self = match &ph.arg {
            FormatArg::Index(i) => rest.get(*i).is_some_and(|a| {
                let value = if a.len() >= 2 && a[1].kind() == "=" { &a[2..] } else { &a[..] };
                is_self_ref(ctx, value)
            }),
            FormatArg::Name(n) => match named_arg(n) {
                Some(a) => is_self_ref(ctx, &a[2..]),
                None => n == "self",
            },
        };
        if is_self {
            return true;
        }
    }
    false
}

/// `self.to_string()` in the arguments of a std formatting macro (macro arguments are tokens).
fn to_string_in_args(ctx: &Ctx<'_>, mac: Nd<'_>) -> Option<Span> {
    let name = std_macro_name(ctx, mac)?;
    let pos = format_string_position(name)?;
    for arg in macro_args(mac).iter().skip(pos + 1) {
        for w in arg.windows(4) {
            if w[0].kind() == "self"
                && ctx.text(w[1]) == "."
                && ctx.text(w[2]) == "to_string"
                && w[3].kind() == "token_tree"
                && ctx.text(w[3]).chars().filter(|c| !c.is_whitespace()).eq("()".chars())
            {
                return Some(Span::new(w[0].start_byte() as u32, w[3].end_byte() as u32));
            }
        }
    }
    None
}

/// Tokens `self` preceded only by `&`, `&&`, `*` or `mut`.
fn is_self_ref(ctx: &Ctx<'_>, toks: &[Nd<'_>]) -> bool {
    let Some((last, prefix)) = toks.split_last() else { return false };
    last.kind() == "self" && prefix.iter().all(|t| matches!(ctx.text(*t), "&" | "&&" | "*" | "mut"))
}

/// Whether the file declares an inherent `to_string` method (then `self.to_string()` may not be
/// `ToString`'s).
fn inherent_to_string(ctx: &Ctx<'_>) -> bool {
    ctx.nodes.iter().any(|n| {
        n.kind() == "function_item"
            && n.child_by_field_name("name").is_some_and(|id| ctx.text(id) == "to_string")
            && enclosing_impl(ctx, *n).is_some_and(|(_, tr)| tr.is_none())
    })
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn recursive_format_impl() {
        check(
            "S7440",
            r#"
use std::fmt;
use std::fmt::{Debug, Display, Formatter};
struct A;
impl fmt::Display for A {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_string()) // Noncompliant {{Refactor this formatting implementation to avoid infinite recursion.}}
    }
}
struct B;
impl Display for B {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "{}", self) // Noncompliant
    }
}
struct C;
impl Debug for C {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "{:?}", &self)?; // Noncompliant
        write!(f, "{}", 1)?;
        writeln!(f, "{:#?} {}", *self, 1)?; // Noncompliant
        write!(f, "{self:?}")?; // Noncompliant
        write!(f, "{x:?}", x = self)?; // Noncompliant
        write!(f, "{0:?} {0:?}", self)?; // Noncompliant
        write!(f, "{:.*} {:?}", 2, 1.0, self)?; // Noncompliant
        write!(f, "{:.*} {:?}", 2, self, 1.0)?;
        write!(f, "{{}} {:?}", self.0)?;
        let s = format!("{:?}", self); // Noncompliant
        f.write_str(&format!("{:?}", self)) // Noncompliant
    }
}
struct D(u8);
impl fmt::Display for D {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)?;
        write!(f, "{:?}", self)?;
        let s = (*self).to_string();
        let t = self.to_string(); // Noncompliant
        let c = || self.to_string(); // Noncompliant
        println!("{}", self); // Noncompliant
        write!(f, "{}", &&self)?; // Noncompliant
        write!(f, "{:>5}", self)?; // Noncompliant
        write!(f, "{:x}", self)?;
        write!(f, "{:.*} {:?}", 2, self, 1.0)?; // Noncompliant
        write!(f, "{}", &self.to_string())?; // Noncompliant
        write!(f, "{}", self.to_string().len())?; // Noncompliant
        write!(f, "{}", self.0.to_string())?;
        write!(f, "{self}") // Noncompliant
    }
}
impl fmt::Debug for D {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self)?;
        write!(f, "{:x?}", self)?; // Noncompliant
        if f.alternate() {
            panic!("{:?}", self); // Noncompliant
        }
        Ok(())
    }
}
struct E;
impl fmt::LowerHex for E {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:x}", self)
    }
}
impl my::Display for E {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self)
    }
}
impl E {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self)
    }
}
"#,
        );
    }

    #[test]
    fn inherent_to_string_is_not_recursive() {
        check(
            "S7440",
            r#"
use std::fmt;
struct A;
impl A {
    fn to_string(&self) -> String { String::new() }
}
impl fmt::Display for A {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string())
    }
}
"#,
        );
    }
}
