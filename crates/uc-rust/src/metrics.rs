//! Size and complexity metrics for Rust (sonar-rust definitions), and CPD tokens.
//!
//! - Lines of code: lines with a token that isn't a comment.
//! - Comment lines: comment lines with something besides whitespace and punctuation.
//! - Functions: `fn` items with a body (methods included, closures not).
//! - Classes: structs and enums.
//! - Statements: expression statements, `let` declarations and empty statements.
//! - Cyclomatic complexity: 1 per non-empty function body, `if`, `loop`, `while`, `for`, closure,
//!   `&&`/`||`, and match arm whose value isn't an empty block.

use std::sync::LazyLock;

use uc_core::{CpdToken, FileMetrics};
use xxhash_rust::xxh3::xxh3_64;

use crate::{Ctx, cognitive};

const STMT: u8 = 1;
const BRANCH: u8 = 2;
const FUNC: u8 = 4;
const BINARY: u8 = 8;
const CLASS: u8 = 16;
const ARM: u8 = 32;

/// Per kind id: classification flags for the metrics pass.
static FLAGS: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let lang = &*crate::LANGUAGE;
    (0..lang.node_kind_count() as u16)
        .map(|id| {
            if !lang.node_kind_is_named(id) {
                return 0;
            }
            match lang.node_kind_for_id(id).unwrap_or("") {
                "expression_statement" | "let_declaration" | "empty_statement" => STMT,
                "if_expression" | "loop_expression" | "while_expression" | "for_expression" | "closure_expression" => {
                    BRANCH
                }
                "function_item" => FUNC,
                "binary_expression" => BINARY,
                "struct_item" | "enum_item" => CLASS,
                "match_arm" => ARM,
                _ => 0,
            }
        })
        .collect()
});

/// A block with something in it (comments don't count), or any other expression.
/// A field that is not an empty block. As in sonar-rust, a block holding only a comment is not
/// empty.
fn non_empty(n: Option<tree_sitter::Node<'_>>) -> bool {
    n.is_some_and(|n| n.kind() != "block" || n.named_child_count() > 0)
}

/// Nodes inside a syntax error that tree-sitter attached as an "extra" node (like a comment):
/// sonar-rust doesn't descend into extra nodes, so their contents count for no metric. Empty
/// when the file parsed cleanly.
pub(crate) fn hidden(ctx: &Ctx<'_>) -> Vec<bool> {
    if !ctx.root.has_error() {
        return Vec::new();
    }
    let mut hidden = vec![false; ctx.nodes.len()];
    for k in 1..ctx.nodes.len() {
        let p = ctx.parents[k] as usize;
        let parent = ctx.nodes[p];
        hidden[k] = hidden[p] || (parent.is_extra() && !matches!(parent.kind(), "line_comment" | "block_comment"));
    }
    hidden
}

pub fn compute(ctx: &Ctx<'_>) -> FileMetrics {
    let hidden = hidden(ctx);
    let is_hidden = |k: usize| hidden.get(k).copied().unwrap_or(false);
    let lines = ctx.lines;
    let n = lines.line_count() as usize;
    // Lines of code, as sonar-rust counts them: lines spanned by a token (missing tokens of syntax
    // errors included). A raw string's token is its content, so the line of an `r"` that ends with
    // the opening line doesn't count; a file without tokens counts its last line.
    let mut code = vec![false; n + 2];
    let mut mark = |t: tree_sitter::Node<'_>| {
        for l in t.start_position().row..=t.end_position().row.min(n) {
            code[l + 1] = true;
        }
    };
    for (k, &t) in ctx.nodes.iter().enumerate() {
        if is_hidden(k) {
            continue;
        }
        match t.kind() {
            "line_comment" | "block_comment" => {}
            "raw_string_literal" => t.children(&mut t.walk()).filter(|c| c.child_count() == 0).for_each(&mut mark),
            "string_literal" | "char_literal" => mark(t),
            _ if t.child_count() == 0 && !t.is_extra() => mark(t),
            _ => {}
        }
    }
    let mut comment = vec![false; n + 2];
    for c in &ctx.comments {
        if ctx.idx(*c).is_some_and(|k| is_hidden(k as usize)) {
            continue;
        }
        let first = c.start_position().row + 1;
        for (i, part) in ctx.text(*c).split('\n').enumerate() {
            if part.chars().any(|ch| !(ch.is_whitespace() || ch.is_ascii_punctuation())) {
                comment[first + i] = true;
            }
        }
    }
    let mut m = FileMetrics { lines: n as u32, ..FileMetrics::default() };
    let mut exec = Vec::new();
    let flags = &*FLAGS;
    for (k, node) in ctx.nodes.iter().enumerate() {
        let f = flags.get(node.kind_id() as usize).copied().unwrap_or(0);
        if f == 0 || !node.is_named() || is_hidden(k) {
            continue;
        }
        match f {
            STMT => {
                m.statements += 1;
                exec.push(node.start_position().row as u32 + 1);
            }
            BRANCH => m.complexity += 1,
            FUNC => {
                m.functions += 1;
                if non_empty(node.child_by_field_name("body")) {
                    m.complexity += 1;
                }
            }
            BINARY => {
                if node.child_by_field_name("operator").is_some_and(|o| matches!(o.kind(), "&&" | "||")) {
                    m.complexity += 1;
                }
            }
            CLASS => m.classes += 1,
            ARM if non_empty(node.child_by_field_name("value")) => m.complexity += 1,
            _ => {}
        }
    }
    m.cognitive_complexity = cognitive::file_complexity(ctx);
    m.ncloc = code.iter().filter(|&&b| b).count() as u32;
    m.comment_lines = comment.iter().filter(|&&b| b).count() as u32;
    m.code_lines = (1..=n as u32).filter(|&l| code[l as usize]).collect();
    exec.sort_unstable();
    exec.dedup();
    m.executable_lines = exec;
    m
}

/// CPD tokens: every token but `use` declarations and attributes (every file starts with them);
/// string and character literals are normalized, like other Sonar analyzers.
/// Duplication tokens, as sonar-rust makes them: every token except comments, numbers as
/// `NUMBER`, string contents as `STRING` (the quotes and escape sequences of a string are tokens
/// of their own, a raw string is one `STRING`), and nothing of `#[cfg(test)]` items.
pub fn cpd_tokens(ctx: &Ctx<'_>) -> Vec<CpdToken> {
    const NUMBER: u32 = 0x4e55_4d42;
    const STRING: u32 = 0x5354_5221;
    let mut skip: Vec<(usize, usize)> = Vec::new();
    for &n in &ctx.nodes {
        if n.kind() == "attribute_item" && ctx.text(n).chars().filter(|c| !c.is_whitespace()).eq("#[cfg(test)]".chars())
        {
            let mut item = n.next_named_sibling();
            while let Some(i) = item
                && matches!(i.kind(), "attribute_item" | "line_comment" | "block_comment")
            {
                item = i.next_named_sibling();
            }
            skip.push((n.start_byte(), item.map_or(n.end_byte(), |i| i.end_byte())));
        }
    }
    let hash = |text: &str| xxh3_64(text.as_bytes()) as u32;
    let line = |n: tree_sitter::Node<'_>| n.start_position().row as u32 + 1;
    let mut out = Vec::with_capacity(ctx.leaves.len());
    let mut s = 0;
    for &i in &ctx.leaves {
        let t = ctx.nodes[i as usize];
        while s < skip.len() && skip[s].1 <= t.start_byte() {
            s += 1;
        }
        if skip[s..].iter().take_while(|r| r.0 <= t.start_byte()).any(|r| t.end_byte() <= r.1) || t.is_error() {
            continue;
        }
        match t.kind() {
            "integer_literal" | "float_literal" => out.push(CpdToken { hash: NUMBER, line: line(t) }),
            "raw_string_literal" => out.push(CpdToken { hash: STRING, line: line(t) }),
            "string_literal" => {
                for c in t.children(&mut t.walk()) {
                    let h = if c.kind() == "string_content" { STRING } else { hash(ctx.text(c)) };
                    out.push(CpdToken { hash: h, line: line(c) });
                }
            }
            _ => out.push(CpdToken { hash: hash(ctx.text(t)), line: line(t) }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{FileOptions, RustRules, analyze};

    fn metrics(src: &str) -> uc_core::FileMetrics {
        let rules = RustRules::new(|_| None);
        let r = analyze("x.rs", src, false, &rules, &FileOptions::default());
        assert!(r.parse_error.is_none(), "{:?}", r.parse_error);
        r.metrics
    }

    #[test]
    fn cpd() {
        let src = "use a::b;\nfn main() {\n    let s = \"fo\\no\";\n    '\"';\n    42;\n    3.14;\n    r\"\nbar\n\";\n}\n#[cfg(test)]\n#[allow(x)]\nmod tests {\n    fn t() {}\n}\nfn bar() {}\n";
        let rules = RustRules::new(|_| None);
        let r = analyze("x.rs", src, false, &rules, &FileOptions::default());
        let lines: Vec<u32> = r.cpd.iter().map(|t| t.line).collect();
        // use a :: b ; | fn main ( ) { | let s = " STRING \n STRING " ; | '"' ; | NUMBER ; | NUMBER ; | STRING ; | } | fn bar ( ) { }
        assert_eq!(
            lines,
            [
                1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 9, 10, 16, 16, 16, 16,
                16, 16
            ]
        );
        assert_eq!(r.cpd[23].hash, r.cpd[21].hash, "numbers are normalized");
        assert_eq!(r.cpd[14].hash, r.cpd[16].hash, "string contents are normalized");
    }

    #[test]
    fn sizes() {
        let m = metrics("\n/* Hello */\nfn main() {\n    let x = \"foo\"; // Set 'x' to 'foo'\n}\n");
        assert_eq!((m.ncloc, m.comment_lines, m.functions, m.statements, m.classes), (3, 2, 1, 1, 0));
        assert_eq!(m.complexity, 1);
        let m = metrics("///\n/// Doc\n///\nfn main() {}\n// ----\n");
        assert_eq!(m.comment_lines, 1);
        assert_eq!(m.complexity, 0, "empty body");
        let m = metrics("struct A; enum B { X } trait T { fn f(&self); }\nimpl T for A { fn f(&self) { g(); } }\n");
        assert_eq!((m.classes, m.functions, m.statements), (2, 1, 1));
    }

    #[test]
    fn complexity() {
        assert_eq!(metrics("fn f() { a && b || c }").complexity, 3);
        assert_eq!(metrics("fn f() { if x { 1 } else if y { 2 } else { 3 } }").complexity, 3);
        assert_eq!(metrics("fn f() { match x { 1 => 42, 2 => {}, _ => 45 } }").complexity, 3);
        assert_eq!(metrics("fn f() { loop {} while a {} for i in x {} let c = |x| x; }").complexity, 5);
    }
}
