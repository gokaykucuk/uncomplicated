//! Invisible Unicode characters should not be used (Clippy `invisible_characters`).
use crate::helpers_items::{format_string_position, macro_args, std_macro_name};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Zero width space, soft hyphen, word joiner: the characters Clippy flags.
const INVISIBLE: [char; 3] = ['\u{200B}', '\u{AD}', '\u{2060}'];

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["string_literal", "raw_string_literal", "char_literal"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let text = ctx.text(node);
        // Byte strings can't hold them; Clippy doesn't look at C strings.
        if text.is_ascii() || text.starts_with(['b', 'c']) || !text.contains(INVISIBLE) {
            return;
        }
        if is_expression(ctx, node) {
            ctx.report(node, message("S2479"));
        }
    }
}

/// Whether a literal is an expression Clippy sees: not a pattern, an attribute argument or an
/// ABI, and inside a macro call only where std macros keep it as an expression.
fn is_expression(ctx: &Ctx<'_>, lit: Nd<'_>) -> bool {
    let Some(parent) = ctx.parent(lit) else { return false };
    if parent.kind() == "token_tree" {
        return in_macro_expression(ctx, lit, parent);
    }
    if parent.kind().ends_with("_pattern") || matches!(parent.kind(), "extern_modifier" | "attribute" | "macro_rule") {
        return false;
    }
    if matches!(parent.kind(), "let_condition" | "let_declaration" | "for_expression")
        && parent.child_by_field_name("pattern").is_some_and(|p| p.id() == lit.id())
    {
        return false;
    }
    !ctx.ancestors(lit).any(|a| matches!(a.kind(), "attribute_item" | "inner_attribute_item"))
}

/// A literal in the arguments of a std macro: `vec!` elements, `assert!` conditions and operands,
/// formatting arguments, and format strings without placeholders (those stay plain literals).
/// Nested `(..)`/`[..]` groups are expressions too; `{..}` groups and nested macros are skipped.
fn in_macro_expression(ctx: &Ctx<'_>, lit: Nd<'_>, tt: Nd<'_>) -> bool {
    // Climb to the macro's own token tree.
    let (mut top, mut child) = (tt, lit);
    let mac = loop {
        let Some(p) = ctx.parent(top) else { return false };
        if p.kind() == "macro_invocation" {
            break p;
        }
        let group = ctx.text(top);
        let after_bang = top.prev_sibling().is_some_and(|s| ctx.text(s) == "!");
        if p.kind() != "token_tree" || after_bang || !(group.starts_with('(') || group.starts_with('[')) {
            return false;
        }
        (top, child) = (p, top);
    };
    let Some(name) = std_macro_name(ctx, mac) else { return false };
    let args = macro_args(mac);
    let Some(arg) = args.iter().position(|a| a.iter().any(|n| n.id() == child.id())) else { return false };
    if name == "vec" {
        return true;
    }
    let Some(fmt) = format_string_position(name) else { return false };
    if arg == fmt {
        // The format string itself: kept as a literal when it has no placeholders.
        return args[arg].len() == 1 && child.id() == lit.id() && !ctx.text(lit).contains(['{', '}']);
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn invisible_characters() {
        check(
            "S2479",
            "
const A: &str = \"a\u{200B}b\"; // Noncompliant {{Remove this invisible character from this literal.}}
const B: &str = \"a\u{AD}b\"; // Noncompliant
const C: &str = \"a\u{2060}b\"; // Noncompliant
const D: &str = \"a\u{200C}b\";
const E: &str = \"a\u{FEFF}b\";
const F: &str = \"a\u{200D}b\";
const G: char = '\u{200B}'; // Noncompliant
const H: &str = r\"a\u{200B}b\"; // Noncompliant
const I: &str = r#\"a\u{200B}b\"#; // Noncompliant
const J: &str = \"a\\u{200B}b\";
const K: &str = \"plain é\";
fn f(s: &str, w: &mut String) {
    println!(\"x\u{200B}y\"); // Noncompliant
    println!(\"x\u{200B}y {}\", 1);
    let v = vec![\"x\u{200B}y\"]; // Noncompliant
    assert_eq!(s, \"x\u{200B}y\"); // Noncompliant
    let _ = write!(w, \"x\u{200B}y\"); // Noncompliant
    let _ = write!(w, \"x\u{200B}y {}\", 1);
    eprintln!(\"{}\", \"x\u{200B}y\"); // Noncompliant
    my_macro!(\"x\u{200B}y\");
    let _ = matches!(s, \"x\u{200B}y\");
    assert!(s == \"x\u{200B}y\"); // Noncompliant
    assert!(s.is_empty(), \"m\u{200B}\"); // Noncompliant
    assert_eq!(s, \"x\", \"m\u{200B}\"); // Noncompliant
    let v = vec![(\"x\u{200B}\", 1)]; // Noncompliant
    let v = std::vec![\"x\u{200B}\"]; // Noncompliant
    let v = vec![format!(\"{}\u{200B}\", 1)];
    assert!(match s { \"x\u{200B}\" => true, _ => false });
    match s {
        \"p\u{200B}q\" => {}
        _ => {}
    }
    if let \"p\u{200B}q\" = s {}
    let t = (\"x\u{200B}y\", 1); // Noncompliant
    let c = ['\u{200B}', 'a']; // Noncompliant
}
#[doc = \"doc\u{200B}x\"]
fn g() {}
/// doc comment \u{200B}
fn h() {}
#[cfg(test)]
mod tests {
    const T: &str = \"a\u{200B}b\";
}
",
        );
    }
}
