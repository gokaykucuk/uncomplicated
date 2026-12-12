# Writing Rust rules

Rust rules live in `crates/uc-rust/src/rules/`. `build.rs` discovers them: `sNNNN.rs` implements
the Sonar rule `SNNNN` from `catalog/rust.json`; `urNNNN.rs` implements our own rule `URNNNN`
from `catalog/rust_extra.json` (rules beyond Sonar's Rust analyzer). There is no registry to edit.

## Sonar's Rust rules are Clippy lints

Apart from S2260 (syntax errors) and S3776 (cognitive complexity), every rule in
`catalog/rust.json` is a Clippy lint that sonar-rust maps to a Sonar key.
`crates/uc-rust/src/lints.rs` lists them: the lint name, its group and the message Sonar
reports. So the spec of a rule is the Clippy lint: its documentation
(`cargo clippy --explain <lint>`), its source in rust-clippy (`clippy_lints/src/`), and above all
what `cargo clippy` actually reports. Clippy sees type-checked, macro-expanded code; `unc` sees
the syntax tree. Implement the part of the lint the syntax decides, and stay silent where Clippy
would need a type: a missed issue is better than a false one.

- **Message:** always `message(KEY)` (Sonar's text for the lint, from `lints.rs`).
- **Location:** Clippy's primary span. Check it with
  `cargo clippy --message-format=json -- -A clippy::all -W clippy::<lint>` on a scratch crate.
- **Test code:** `#[cfg(test)]` items and statements, `#[test]` functions, and files of modules
  declared in test code (`#[cfg(test)] mod tests;`) are test code; issues of rules scoped to main
  code are dropped there automatically.
- **Suppressions** are handled for you: `#[allow(clippy::<lint>)]`, `#[expect(...)]`, the lint's
  group or `clippy::all` on an enclosing item or on the crate root (`#![allow]` in `lib.rs` or
  `main.rs` covers the crate's modules), `[lints.clippy]` in `Cargo.toml`, and `NOSONAR`. An allow
  on another statement the issue involves is not seen: check it with `suppress::allows`.

## Shape of a rule

```rust
//! <title>
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    /// tree-sitter-rust named node kinds `run` is called for (node-types.json of tree-sitter-rust 0.24).
    fn interests(&self) -> &'static [&'static str] {
        &["binary_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        // ...
        ctx.report(node, message("S1764"));
    }

    /// Optional whole-file pass.
    fn run_once(&self, ctx: &Ctx<'_>) {}
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn rule() {
        check("S1764", r#"
fn f(a: i32) -> bool {
    a == a // Noncompliant
}
"#);
    }
}
```

`Nd<'t>` is a `tree_sitter::Node`. The engine walks every node once and dispatches named nodes
to subscribed rules. A file with a syntax error is still analyzed, but issues inside the items
that contain the error are dropped.

## Context and helpers

- Reporting: `ctx.report(node, msg)`, `ctx.report_span(span, msg)`,
  `ctx.report_with(node, msg, [(span(n), Some(msg))])`, `ctx.report_issue(span, msg, secondaries, gap)`.
- Tree: `ctx.parent(n)`, `ctx.ancestors(n)`, `ctx.descendants(n)`, `ctx.enclosing_function(n)`
  (fn or closure), `ctx.enclosing_fn_item(n)`, `ctx.named_children(n)`, `ctx.nodes` (pre-order),
  `ctx.root`, `ctx.in_test_code(n)`.
- Text/tokens: `ctx.text(n)`, `ctx.line(n)`, `ctx.tokens_in(n)`, `ctx.same_tokens(a, b)`
  (same tokens ignoring whitespace and comments), `ctx.comments`.
- `helpers`: `strip_parens`, `named`, `binary_op`, `operands`, `unary`, `method_call` (receiver,
  name, args, turbofish), `call_path` (a path call's function resolved through `use` and the
  prelude: `transmute(x)` → `std::mem::transmute`), `is_std(path, "mem::transmute")`,
  `macro_name`, `int_value`, `float_value`, `literal_suffix`, `string_value`, `int_bounds`,
  `is_unit`, `block_items`, `block_tail`, `block_value` (the tail, including a block-like
  `if`/`match`), `has_side_effects`, `is_pub`, `is_unsafe_fn`, `in_unsafe`, `fn_params`, `self_param`, `type_name`, `derives`, `has_attribute`,
  `enclosing_impl`.
- `scope`: `lookup(ctx, name, at)` / `binding_of(ctx, ident)` find the `let`, parameter or
  pattern a name refers to (with its declared type, initializer and mutability);
  `infer_type(ctx, expr)` gives an expression's type when the syntax tells it (suffixed literals,
  casts, `String::new()`, `format!`, typed bindings...).
- Topic helpers, one module per rule family; look there before writing a new one:
  `helpers_ops` (Clippy's `SpanlessEq` as `same_value`, constant evaluation with the file's
  `const` items, numeric literals, bit masks), `helpers_cmp` (evident primitive types, a call's
  function in the same file, constant comparisons), `helpers_flow` (`if` chains, statements and
  tails, diverging macros, drop-free types), `helpers_loops` (never-loop flow, unit values, a
  file index of signatures), `helpers_std` (iterator and collection evidence, ranges),
  `helpers_api` (`evident_type` from constructors, bindings, fields and bounds; regex syntax),
  `helpers_unsafe` (a small type model with layouts, transmutes, null pointers), `helpers_items`
  (signatures, attributes, format strings), `taint` (sources, sanitizers and sinks of the `UR`
  rules).
- Per-file tables (the file's `const` items, local types): build them once in `run_once`, never
  per node. `run_once` and `run` run on the same thread for a file, so a `thread_local` reset in
  `run_once` is safe (see `helpers_ops::reset_const_items`).
- Grammar: `~/.cargo/registry/src/index.crates.io-*/tree-sitter-rust-0.24.2/src/node-types.json`.
  Method calls are `call_expression` with a `field_expression` function. Macro arguments are
  unparsed `token_tree`s: code inside `println!`, `assert!` or `vec!` is not visible to rules.
  A block's last `if`/`match`/`loop`/`{}` without `;` is an `expression_statement`, not a tail:
  use `block_value`. Files pulled in with `include!` can have statements directly under
  `source_file`; statement rules should require a block parent. `..=end` parses as an
  assignment and `-1..-5` as `(-1..) - 5`. `test_util::sexp(code)` prints a tree.

## Behaviour, performance, tests

Narrowest `interests`, no per-node regex compilation, no quadratic scans. Every rule has tests
with compliant and noncompliant code next to it; run them with
`cargo test -p uc-rust rules::s1764`. Then run the rule on real crates and read every issue:

```bash
UNC_RUST_CORPUS=~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f UNC_RUST_RULES=S1764 \
  cargo test -p uc-rust corpus -- --ignored --nocapture
```

The corpus test analyzes files one by one, without crate context: crate-root allows and test
modules declared in other files aren't applied, and the edition is unknown. Then compare with
Clippy on crates that build, per rule (`unc_only` lines are the ones to read):

```bash
python3 tools/parity_rust.py --unc target/release/unc --rules S1764 --all-targets ../ripgrep
```

## Crate-level rules

S7417, S7424, S7458 and S7461 pair a `#[derive]` with a manual `impl` that may live in another
file. They run in `crates/uc-engine/src/rustcrate.rs` after per-file analysis, from each file's
`RustSummary` (`crates/uc-rust/src/summary.rs`), grouped by crate (the directory of the nearest
`Cargo.toml`). They have catalog entries but no `rules/` file.
