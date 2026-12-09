//! Cognitive Complexity of functions should not be too high.
use crate::cognitive::{file_increments, total};
use crate::prelude::*;

pub struct Rule {
    threshold: u32,
}

impl Rule {
    pub fn new(p: &Params) -> Self {
        Self { threshold: p.u32("threshold", 15) }
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["function_item"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        // Nested functions count toward their outermost function.
        if ctx.enclosing_fn_item(node).is_some() {
            return;
        }
        // Not inside a syntax error that tree-sitter attached as an extra node (sonar-rust doesn't
        // look there).
        if ctx.ancestors(node).any(|a| a.is_extra()) {
            return;
        }
        let Some(name) = node.child_by_field_name("name") else { return };
        let incs = file_increments(ctx).of(node);
        let complexity = total(incs);
        if complexity <= self.threshold {
            return;
        }
        let secondary = incs
            .iter()
            .map(|i| {
                let msg = if i.nesting == 0 {
                    format!("+{}", i.nesting + 1)
                } else {
                    format!("+{} (incl {} for nesting)", i.nesting + 1, i.nesting)
                };
                (i.span, Some(msg))
            })
            .collect();
        ctx.report_issue(
            span(name),
            format!(
                "Refactor this function to reduce its Cognitive Complexity from {complexity} to the {} allowed.",
                self.threshold
            ),
            secondary,
            Some((complexity - self.threshold) as f32),
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn complexity() {
        check_with(
            "S3776",
            serde_json::json!({"threshold": 3}),
            r#"
fn ok(a: bool, b: bool) {
    if a { // +1
        if b {} // +2
    }
}

fn too_complex(a: bool, b: bool, c: bool) { // Noncompliant {{Refactor this function to reduce its Cognitive Complexity from 8 to the 3 allowed.}}
    if a { // +1
        for x in y { // +2
            if b && c || a {} // +3, +1 (&&), +1 (||)
        }
    }
}

fn labels() { // Noncompliant
    'outer: loop { // +1
        while x { // +2
            break 'outer; // +1
        }
    }
}

fn closures() { // Noncompliant
    let f = |x| {
        if x { // +2 (closure nesting)
            match y { _ => {} } // +3
        }
    };
}

fn nested_fn() {
    fn inner() {
        if a {} // +2 (nested function)
    }
}

fn else_chains(a: bool) { // Noncompliant
    if a {} else if b {} else {} // +1, +1 (else if), +1 (else)
    if a {} // +1
}

impl S {
    fn method(&self) {
        if self.a {}
    }
}
"#,
        );
    }

    #[test]
    fn increments() {
        use crate::cognitive::{increments, total};
        let cases = [
            ("fn f() { if a {} }", 1),
            ("fn f() { if a {} else {} }", 2),
            ("fn f() { if a {} else if b {} }", 2),
            ("fn f() { if a {} else if b {} else {} }", 3),
            ("fn f() { if a { if b {} } }", 3),
            ("fn f() { a && b && c }", 1),
            ("fn f() { a && b || c }", 2),
            ("fn f() { a && (b || c) }", 2),
            ("fn f() { 'a: for x in y { continue 'a; } }", 2),
            ("fn f() { loop { break; } }", 1),
            ("fn f() { let g = || { if a {} }; }", 2),
            ("fn f() { fn g() { if a {} } }", 2),
            ("fn f() { if let Some(x) = y { match x { _ => {} } } }", 3),
        ];
        for (code, want) in cases {
            crate::test_util::with_ctx(code, |ctx| {
                let f = ctx.nodes.iter().find(|n| n.kind() == "function_item").unwrap();
                assert_eq!(total(&increments(ctx, *f)), want, "{code}");
            });
        }
    }
}
