//! Rust source files should not have syntax errors. Reported by `analyze` when the file doesn't
//! parse; this registers the rule.
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn syntax_errors() {
        let r = run("S2260", "fn main() {\n    let x = ;\n}\n");
        assert!(r.parse_error.as_deref().is_some_and(|e| e.starts_with("recovered")));
        assert_eq!(r.issues.len(), 1);
        assert_eq!(r.issues[0].loc.line, 2);
        assert_eq!(r.issues[0].message, "A syntax error occurred during parsing.");
        let r = run("S2260", "fn main() {\n    foo(\n}\n");
        assert_eq!(r.issues.len(), 1, "{:?}", r.issues);
        assert!(r.issues[0].message.starts_with("A syntax error occurred during parsing"));
        check("S2260", "fn main() { let x = 1; }\n");
        // Every error is reported (sonar-rust's own test case).
        let r = run("S2260", "\nfn main() {\n    let x = 42\n}\n\nfn\n");
        let got: Vec<(u32, u32, u32, &str)> =
            r.issues.iter().map(|i| (i.loc.line, i.loc.col, i.loc.end_col, i.message.as_str())).collect();
        assert_eq!(
            got,
            [
                (3, 12, 14, "A syntax error occurred during parsing: missing \";\"."),
                (6, 0, 2, "A syntax error occurred during parsing."),
            ]
        );
        // Edition 2015 `try!` parses.
        check("S2260", "fn f() -> Result<(), E> { let x = try!(g()); Ok(()) }\n");
    }
}
