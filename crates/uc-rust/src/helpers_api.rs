//! Helpers for rules about std APIs: regexes, I/O, files, environment, locks, printing.
//!
//! Without a type checker, the type of a receiver comes from local evidence only (`evident_type`):
//! the constructor call it comes from (`io::stdout()`, `File::create(p)?`, `Mutex::new(x)`), the
//! declared type of its binding, of the `self` field or of the static it names, and the trait
//! bounds of a generic parameter (`W: io::Write`, `impl Read`, `dyn Write`). Paths are resolved
//! through the file's imports, with `core::`/`alloc::` spelled `std::`.

use tree_sitter::Node;

use crate::Ctx;
use crate::helpers::{
    call_path, first_named, last_segment, method_call, named, path_text, resolve, strip_parens, unary,
};
use crate::scope::{self, BindingKind};

/// Name of the method a `call_expression` calls (`a.b(c)`, `a.b::<T>(c)` → `b`), without
/// allocating: a cheap filter before `method_call`.
pub fn method_name<'t>(ctx: &Ctx<'t>, call: Node<'_>) -> Option<&'t str> {
    let mut f = call.child_by_field_name("function")?;
    if f.kind() == "generic_function" {
        f = f.child_by_field_name("function")?;
    }
    if f.kind() != "field_expression" {
        return None;
    }
    f.child_by_field_name("field").map(|n| ctx.text(n))
}

/// `core::x` and `alloc::x` → `std::x`.
fn norm(path: String) -> String {
    for p in ["core::", "alloc::"] {
        if let Some(rest) = path.strip_prefix(p) {
            return format!("std::{rest}");
        }
    }
    path
}

/// Resolved path of a path node (`io::Write` → `std::io::Write`), generic arguments removed.
pub fn resolved_path(ctx: &Ctx<'_>, n: Node<'_>) -> String {
    norm(resolve(ctx, &path_text(ctx, n)))
}

/// What the syntax says about the type of an expression.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Evident {
    /// Resolved path of the type, references and smart pointers (`Box`, `Rc`, `Arc`) peeled:
    /// `std::fs::File`. Empty for trait objects, `impl Trait` and generic parameters.
    pub path: String,
    /// Resolved trait bounds of a trait object, `impl Trait` or generic parameter.
    pub bounds: Vec<String>,
    /// Whether the expression is a reference or smart pointer to the type rather than a value.
    pub by_ref: bool,
}

impl Evident {
    fn path(path: impl Into<String>) -> Self {
        Self { path: path.into(), ..Self::default() }
    }

    /// Whether the type is one of these paths.
    pub fn is(&self, paths: &[&str]) -> bool {
        !self.path.is_empty() && paths.contains(&self.path.as_str())
    }

    /// Whether one of the bounds is one of these trait paths.
    pub fn bound_by(&self, traits: &[&str]) -> bool {
        self.bounds.iter().any(|b| traits.contains(&b.as_str()))
    }
}

/// Types that dereference to their first type argument.
const SMART_POINTERS: &[&str] = &[
    "std::boxed::Box",
    "std::rc::Rc",
    "std::sync::Arc",
    "std::sync::LazyLock",
    "std::cell::LazyCell",
    "once_cell::sync::Lazy",
    "once_cell::unsync::Lazy",
];

/// The type of an expression when local evidence tells it.
pub fn evident_type(ctx: &Ctx<'_>, e: Node<'_>) -> Option<Evident> {
    expr_type(ctx, e, 0)
}

fn expr_type(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> Option<Evident> {
    if depth > 6 {
        return None;
    }
    let e = strip_parens(e);
    match e.kind() {
        "reference_expression" => {
            let mut t = expr_type(ctx, e.child_by_field_name("value")?, depth + 1)?;
            t.by_ref = true;
            Some(t)
        }
        "unary_expression" => {
            let (op, inner) = unary(e)?;
            if op != "*" {
                return None;
            }
            let mut t = expr_type(ctx, inner, depth + 1)?;
            t.by_ref = false;
            Some(t)
        }
        "identifier" => match scope::binding_of(ctx, e) {
            Some(b) => {
                if let Some(ty) = b.ty {
                    return type_info(ctx, ty, Some(e));
                }
                match (b.kind, b.init) {
                    (BindingKind::Let, Some(init)) => expr_type(ctx, init, depth + 1),
                    _ => None,
                }
            }
            None => item_type(ctx, ctx.text(e), e),
        },
        "field_expression" => field_type(ctx, e),
        "try_expression" => ok_type(ctx, first_named(e)?, depth + 1),
        "call_expression" => call_type(ctx, e, depth),
        _ => None,
    }
}

/// Type of a call's value: constructors (`T::new`, `io::stdout()`), builders, `unwrap`.
fn call_type(ctx: &Ctx<'_>, call: Node<'_>, depth: u32) -> Option<Evident> {
    if let Some(p) = call_path(ctx, call) {
        let p = norm(p);
        let ty = match p.as_str() {
            "std::io::stdin" => "std::io::Stdin",
            "std::io::stdout" => "std::io::Stdout",
            "std::io::stderr" => "std::io::Stderr",
            "std::io::sink" => "std::io::Sink",
            "std::io::empty" => "std::io::Empty",
            "std::fs::File::options" => "std::fs::OpenOptions",
            "tokio::fs::File::options" => "tokio::fs::OpenOptions",
            "parking_lot::const_mutex" => "parking_lot::Mutex",
            "parking_lot::const_rwlock" => "parking_lot::RwLock",
            "parking_lot::const_fair_mutex" => "parking_lot::FairMutex",
            _ => {
                let (owner, f) = p.rsplit_once("::")?;
                if !matches!(f, "new" | "default" | "with_capacity" | "from_mode") {
                    return None;
                }
                if !last_segment(owner).starts_with(|c: char| c.is_ascii_uppercase()) {
                    return None;
                }
                if SMART_POINTERS.contains(&owner) {
                    let arg = *crate::helpers::call_args(call).first()?;
                    let mut t = expr_type(ctx, arg, depth + 1)?;
                    t.by_ref = true;
                    return Some(t);
                }
                return Some(Evident::path(owner));
            }
        };
        return Some(Evident::path(ty));
    }
    let m = method_call(ctx, call)?;
    match (m.name, m.args.len()) {
        ("unwrap", 0) | ("expect", 1) => ok_type(ctx, m.receiver, depth + 1),
        ("clone", 0) => expr_type(ctx, m.receiver, depth + 1).map(|t| Evident { by_ref: false, ..t }),
        ("lock", 0) => {
            let t = expr_type(ctx, m.receiver, depth + 1)?;
            let lock = match t.path.as_str() {
                "std::io::Stdout" => "std::io::StdoutLock",
                "std::io::Stderr" => "std::io::StderrLock",
                "std::io::Stdin" => "std::io::StdinLock",
                _ => return None,
            };
            Some(Evident::path(lock))
        }
        ("permissions", 0) => {
            let t = expr_type(ctx, m.receiver, depth + 1)?;
            t.is(&["std::fs::Metadata"]).then(|| Evident::path("std::fs::Permissions"))
        }
        // Builder methods return `&mut Self`.
        (
            "read" | "write" | "append" | "truncate" | "create" | "create_new" | "mode" | "custom_flags" | "recursive",
            1,
        ) => {
            let t = expr_type(ctx, m.receiver, depth + 1)?;
            let ok = match m.name {
                "mode" => t.is(&["std::fs::OpenOptions", "tokio::fs::OpenOptions", "std::fs::DirBuilder"]),
                "recursive" => t.is(&["std::fs::DirBuilder"]),
                _ => t.is(&["std::fs::OpenOptions", "tokio::fs::OpenOptions"]),
            };
            ok.then_some(Evident { by_ref: true, ..t })
        }
        _ => None,
    }
}

/// Type of the `Ok` value of a fallible call (`File::create(p)` → `File`), seen through `.await`.
fn ok_type(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> Option<Evident> {
    let mut e = strip_parens(e);
    if e.kind() == "await_expression" {
        e = strip_parens(first_named(e)?);
    }
    if let Some(p) = call_path(ctx, e) {
        let ty = match norm(p).as_str() {
            "std::fs::File::open" | "std::fs::File::create" | "std::fs::File::create_new" => "std::fs::File",
            "std::net::TcpStream::connect" | "std::net::TcpStream::connect_timeout" => "std::net::TcpStream",
            "std::os::unix::net::UnixStream::connect" => "std::os::unix::net::UnixStream",
            "std::fs::metadata" | "std::fs::symlink_metadata" => "std::fs::Metadata",
            "tokio::fs::File::open" | "tokio::fs::File::create" => "tokio::fs::File",
            "tokio::net::TcpStream::connect" => "tokio::net::TcpStream",
            "tokio::net::UnixStream::connect" => "tokio::net::UnixStream",
            _ => return None,
        };
        return Some(Evident::path(ty));
    }
    let m = method_call(ctx, e)?;
    match (m.name, m.args.len()) {
        ("open", 1) => {
            let t = expr_type(ctx, m.receiver, depth + 1)?;
            match t.path.as_str() {
                "std::fs::OpenOptions" => Some(Evident::path("std::fs::File")),
                "tokio::fs::OpenOptions" => Some(Evident::path("tokio::fs::File")),
                _ => None,
            }
        }
        ("try_clone", 0) => {
            let t = expr_type(ctx, m.receiver, depth + 1)?;
            t.is(&["std::fs::File", "std::net::TcpStream", "std::os::unix::net::UnixStream"])
                .then(|| Evident::path(t.path))
        }
        ("metadata" | "symlink_metadata", 0) => Some(Evident::path("std::fs::Metadata")),
        _ => None,
    }
}

/// Type of `self.field` (or `self.0`), from the struct declared in this file.
fn field_type(ctx: &Ctx<'_>, fe: Node<'_>) -> Option<Evident> {
    let value = strip_parens(fe.child_by_field_name("value")?);
    if value.kind() != "self" {
        return None;
    }
    let field = fe.child_by_field_name("field")?;
    let f = ctx.enclosing_fn_item(fe)?;
    let (imp, _) = crate::helpers::enclosing_impl(ctx, f)?;
    let self_ty = crate::helpers::type_name(ctx, imp.child_by_field_name("type")?);
    let st = find_item(ctx, &["struct_item"], self_ty)?;
    let body = st.child_by_field_name("body")?;
    let ty = match body.kind() {
        "field_declaration_list" => named(body)
            .into_iter()
            .filter(|d| d.kind() == "field_declaration")
            .find(|d| d.child_by_field_name("name").is_some_and(|n| ctx.text(n) == ctx.text(field)))?
            .child_by_field_name("type")?,
        "ordered_field_declaration_list" => {
            let i: usize = ctx.text(field).parse().ok()?;
            let mut c = body.walk();
            body.children_by_field_name("type", &mut c).nth(i)?
        }
        _ => return None,
    };
    let mut t = type_info(ctx, ty, None)?;
    // `struct S<W> { w: W }` with the bound on the impl: `impl<W: Write> S<W>`.
    if t.path.is_empty() && t.bounds.is_empty() && ty.kind() == "type_identifier" {
        t.bounds = generic_bounds(ctx, fe, ctx.text(ty))?;
    }
    Some(t)
}

/// Type of a `static` or `const` declared in this file (upper-case names only).
fn item_type(ctx: &Ctx<'_>, name: &str, at: Node<'_>) -> Option<Evident> {
    if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return None;
    }
    let item = find_item(ctx, &["static_item", "const_item"], name)?;
    type_info(ctx, item.child_by_field_name("type")?, Some(at))
}

/// An item of one of these kinds declared with this name at the top level of the file or of an
/// inline module.
pub fn find_item<'t>(ctx: &Ctx<'t>, kinds: &[&str], name: &str) -> Option<Node<'t>> {
    fn walk<'t>(ctx: &Ctx<'t>, list: Node<'t>, kinds: &[&str], name: &str) -> Option<Node<'t>> {
        for it in named(list) {
            if kinds.contains(&it.kind()) && it.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name) {
                return Some(it);
            }
            if it.kind() == "mod_item"
                && let Some(body) = it.child_by_field_name("body")
                && let Some(found) = walk(ctx, body, kinds, name)
            {
                return Some(found);
            }
        }
        None
    }
    walk(ctx, ctx.root, kinds, name)
}

/// What a type node says: its resolved path, or the bounds of a trait object, `impl Trait` or
/// generic parameter. `at` is a use site whose enclosing items may declare the generic parameter.
pub fn type_info(ctx: &Ctx<'_>, ty: Node<'_>, at: Option<Node<'_>>) -> Option<Evident> {
    match ty.kind() {
        "reference_type" | "pointer_type" => {
            let mut t = type_info(ctx, ty.child_by_field_name("type")?, at)?;
            t.by_ref = true;
            Some(t)
        }
        "generic_type" => {
            let base = resolved_path(ctx, ty.child_by_field_name("type")?);
            if SMART_POINTERS.contains(&base.as_str()) {
                let args = ty.child_by_field_name("type_arguments")?;
                let inner = crate::helpers::type_args(args).into_iter().next()?;
                let mut t = type_info(ctx, inner, at)?;
                t.by_ref = true;
                return Some(t);
            }
            Some(Evident::path(base))
        }
        "type_identifier" => {
            let name = ctx.text(ty);
            if let Some(bounds) = generic_bounds(ctx, ty, name) {
                return Some(Evident { bounds, ..Evident::default() });
            }
            if let Some(at) = at
                && let Some(bounds) = generic_bounds(ctx, at, name)
            {
                return Some(Evident { bounds, ..Evident::default() });
            }
            Some(Evident::path(resolved_path(ctx, ty)))
        }
        "scoped_type_identifier" => Some(Evident::path(resolved_path(ctx, ty))),
        "abstract_type" | "dynamic_type" => {
            let t = ty.child_by_field_name("trait")?;
            Some(Evident { bounds: bound_paths(ctx, t), ..Evident::default() })
        }
        // `impl Read + Send`; `&mut dyn Write + Send` parses as `(&mut dyn Write) + Send`.
        "bounded_type" => {
            let mut t = Evident::default();
            for c in named(ty) {
                match c.kind() {
                    "dynamic_type" | "abstract_type" | "reference_type" => {
                        let inner = type_info(ctx, c, at)?;
                        t.bounds.extend(inner.bounds);
                        t.by_ref |= inner.by_ref;
                    }
                    _ => t.bounds.extend(bound_paths(ctx, c)),
                }
            }
            Some(t)
        }
        // `&mut (impl Write + Unpin)`.
        "tuple_type" => match named(ty)[..] {
            [only] => type_info(ctx, only, at),
            _ => None,
        },
        _ => None,
    }
}

/// Resolved trait paths of a bound (`io::Write + Send` → [`std::io::Write`, `Send`]).
fn bound_paths(ctx: &Ctx<'_>, b: Node<'_>) -> Vec<String> {
    match b.kind() {
        "trait_bounds" | "bounded_type" => named(b).into_iter().flat_map(|c| bound_paths(ctx, c)).collect(),
        "type_identifier" | "scoped_type_identifier" => vec![resolve_trait(ctx, b)],
        "generic_type" => b.child_by_field_name("type").map(|t| vec![resolve_trait(ctx, t)]).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Resolves a trait path; a bare `Read`, `Write` or `BufRead` that no `use` names comes from
/// `std::io` when the file glob-imports `std::io::prelude::*` or `std::io::*`.
fn resolve_trait(ctx: &Ctx<'_>, t: Node<'_>) -> String {
    let p = resolved_path(ctx, t);
    if matches!(p.as_str(), "Read" | "Write" | "BufRead") && glob_imports_io(ctx) {
        return format!("std::io::{p}");
    }
    p
}

fn glob_imports_io(ctx: &Ctx<'_>) -> bool {
    named(ctx.root).into_iter().filter(|n| n.kind() == "use_declaration").any(|u| {
        let t: String = ctx.text(u).chars().filter(|c| !c.is_whitespace()).collect();
        let t = t.trim_start_matches("pub").trim_start_matches("use").trim_start_matches("::");
        matches!(t, "std::io::prelude::*;" | "std::io::*;")
    })
}

/// Bounds of the generic parameter `name` declared by an item enclosing `at` (its own bounds and
/// those of `where` clauses). `None` when no enclosing item declares it.
pub fn generic_bounds(ctx: &Ctx<'_>, at: Node<'_>, name: &str) -> Option<Vec<String>> {
    for anc in std::iter::once(at).chain(ctx.ancestors(at)) {
        if !matches!(
            anc.kind(),
            "function_item" | "function_signature_item" | "impl_item" | "struct_item" | "enum_item" | "trait_item"
        ) {
            continue;
        }
        let mut found = false;
        let mut bounds = Vec::new();
        if let Some(tps) = anc.child_by_field_name("type_parameters") {
            for tp in named(tps) {
                if tp.kind() == "type_parameter" && tp.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name)
                {
                    found = true;
                    if let Some(b) = tp.child_by_field_name("bounds") {
                        bounds.extend(bound_paths(ctx, b));
                    }
                }
            }
        }
        if found {
            for wc in named(anc).into_iter().filter(|c| c.kind() == "where_clause") {
                for wp in named(wc) {
                    if wp.child_by_field_name("left").is_some_and(|l| ctx.text(l) == name)
                        && let Some(b) = wp.child_by_field_name("bounds")
                    {
                        bounds.extend(bound_paths(ctx, b));
                    }
                }
            }
            return Some(bounds);
        }
    }
    None
}

/// The statements of a block whose value is discarded with `;` (HIR's `StmtKind::Semi`), and its
/// tail expression: (expression, is_tail). Block-like statements without `;` (`if c {}` followed
/// by more statements) are neither.
pub fn semi_statements_and_tail<'t>(block: Node<'t>) -> Vec<(Node<'t>, bool)> {
    let items = named(block);
    let mut out = Vec::new();
    for (i, s) in items.iter().enumerate() {
        let last = i + 1 == items.len();
        if s.kind() == "expression_statement" {
            let Some(e) = first_named(*s) else { continue };
            let semi = s.child(s.child_count().saturating_sub(1)).is_some_and(|c| c.kind() == ";")
                || items.get(i + 1).is_some_and(|n| n.kind() == "empty_statement");
            if semi {
                out.push((e, false));
            } else if last {
                out.push((e, true));
            }
        } else if last
            && !s.kind().ends_with("_statement")
            && !s.kind().ends_with("_item")
            && s.kind() != "let_declaration"
        {
            out.push((*s, true));
        }
    }
    out
}

/// Whether `n` is in a statement compiled only for tests (`#[cfg(test)] println!(..);`). Items
/// under `#[cfg(test)]` are already test code for the framework; statements are not.
pub fn in_cfg_test_statement(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    ctx.ancestors(n).filter(|a| matches!(a.kind(), "expression_statement" | "let_declaration")).any(|s| {
        crate::suppress::outer_attributes(s).iter().any(|a| {
            let body = crate::suppress::attribute_body(ctx, *a);
            body.starts_with("cfg(")
                && !body.contains("not(")
                && body.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|t| t == "test")
        })
    })
}

/// Whether a file is (part of) a Cargo build script: `build.rs` outside `src/`, or a file under
/// a top-level `build/` directory.
pub fn is_build_script(path: &str) -> bool {
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let Some((file, dirs)) = parts.split_last() else { return false };
    if dirs.contains(&"src") {
        return false;
    }
    *file == "build.rs" || dirs.contains(&"build")
}

/// Result of checking a regex pattern the way Clippy's `invalid_regex` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexError {
    /// Line (0-based) and column (0-based, in chars) in the pattern, and the length (in chars)
    /// the error points at; `None` when the message doesn't locate it.
    pub at: Option<(usize, usize, usize)>,
}

/// Checks a pattern's syntax: `Some` when `regex::Regex::new` (`bytes`: `regex::bytes::Regex::new`)
/// would fail with a syntax error. Patterns that are only too big to compile pass.
pub fn regex_syntax_error(pattern: &str, bytes: bool) -> Option<RegexError> {
    // A tiny size limit stops compilation early; syntax errors come before it.
    let res = if bytes {
        regex::bytes::RegexBuilder::new(pattern).size_limit(1 << 12).build().err()
    } else {
        regex::RegexBuilder::new(pattern).size_limit(1 << 12).build().err()
    };
    match res? {
        regex::Error::Syntax(msg) => Some(RegexError { at: locate_regex_error(&msg, pattern) }),
        _ => None,
    }
}

/// Position of the first `^^^` marker of a regex-syntax error message, mapped back to the
/// pattern: (line, column, length), 0-based, in chars.
fn locate_regex_error(msg: &str, pattern: &str) -> Option<(usize, usize, usize)> {
    let multi = pattern.contains('\n');
    let width = if multi { pattern.lines().count().to_string().len() } else { 0 };
    let padding = if multi { 2 + width } else { 4 };
    let mut line = 0usize;
    for l in msg.lines() {
        if multi
            && let Some((num, _)) = l.split_once(": ")
            && let Ok(n) = num.trim_start().parse::<usize>()
            && num.len() == width
        {
            line = n - 1;
            continue;
        }
        if l.contains('^') && l.chars().all(|c| c == ' ' || c == '^') {
            let first = l.find('^')?;
            let len = l[first..].chars().take_while(|c| *c == '^').count();
            return Some((line, first.checked_sub(padding)?, len));
        }
        // Errors spanning lines: "on line 2 (column 3) through line 4 (column 1)".
        if let Some(rest) = l.strip_prefix("on line ")
            && let Some((n, rest)) = rest.split_once(" (column ")
            && let Some((c, _)) = rest.split_once(')')
        {
            return Some((n.parse::<usize>().ok()? - 1, c.parse::<usize>().ok()? - 1, 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::with_ctx;

    #[test]
    fn regexes() {
        assert_eq!(regex_syntax_error("ok", false), None);
        assert_eq!(regex_syntax_error("a{1000000}", false), None);
        assert_eq!(regex_syntax_error(r"\w{1000}{1000}", false), None);
        assert_eq!(regex_syntax_error("(", false), Some(RegexError { at: Some((0, 0, 1)) }));
        assert_eq!(regex_syntax_error("ab[c-", false), Some(RegexError { at: Some((0, 2, 1)) }));
        assert_eq!(regex_syntax_error(r"(?-u)\xFF", false), Some(RegexError { at: Some((0, 5, 4)) }));
        assert_eq!(regex_syntax_error(r"(?-u)\xFF", true), None);
        assert_eq!(regex_syntax_error(r"\p{Greek}\d\w", false), None);
        assert_eq!(regex_syntax_error(r"\p{Foo}", false), Some(RegexError { at: Some((0, 0, 7)) }));
        assert_eq!(regex_syntax_error("(?x)\n  abc\n  (\n", false), Some(RegexError { at: Some((2, 2, 1)) }));
        let p = "(?x)\n".repeat(12) + "a{2,1}";
        assert_eq!(regex_syntax_error(&p, false), Some(RegexError { at: Some((12, 1, 5)) }));
    }

    #[test]
    fn types() {
        let code = r#"
use std::io::{self, Write};
use std::fs::{File, OpenOptions};
use std::sync::Arc;
use parking_lot::Mutex;
static LOCK: Mutex<()> = parking_lot::const_mutex(());
struct S<W> { w: W, m: Arc<Mutex<u8>> }
impl<W: Write> S<W> {
    fn f<R: io::Read, T>(&mut self, r: &mut R, d: &mut dyn Write, i: impl io::BufRead + Send, t: T, p: Box<File>) where T: Write {
        let a = io::stdout();
        let b = File::create("x")?;
        let c = OpenOptions::new().read(true).open("p").unwrap();
        let d2 = Arc::new(Mutex::new(1));
        let e = std::fs::metadata("p")?.permissions();
        let g = io::stdin().lock();
        use_(r, d, i, t, p, a, b, c, d2, e, g, self.w, self.m, LOCK);
    }
}
"#;
        with_ctx(code, |ctx| {
            let call = ctx.nodes.iter().rev().find(|n| n.kind() == "call_expression").unwrap();
            let got: Vec<String> = crate::helpers::call_args(*call)
                .into_iter()
                .map(|a| match evident_type(ctx, a) {
                    Some(t) if t.path.is_empty() => format!("{:?}{}", t.bounds, if t.by_ref { "&" } else { "" }),
                    Some(t) => format!("{}{}", t.path, if t.by_ref { "&" } else { "" }),
                    None => "?".into(),
                })
                .collect();
            assert_eq!(
                got,
                vec![
                    "[\"std::io::Read\"]&",
                    "[\"std::io::Write\"]&",
                    "[\"std::io::BufRead\", \"Send\"]",
                    "[\"std::io::Write\"]",
                    "std::fs::File&",
                    "std::io::Stdout",
                    "std::fs::File",
                    "std::fs::File",
                    "parking_lot::Mutex&",
                    "std::fs::Permissions",
                    "std::io::StdinLock",
                    "[\"std::io::Write\"]",
                    "parking_lot::Mutex&",
                    "parking_lot::Mutex",
                ]
            );
        });
    }

    #[test]
    fn statements() {
        with_ctx("fn f() { a(); if x {} b; if y {}; match z {} }", |ctx| {
            let body = ctx.nodes.iter().find(|n| n.kind() == "block").unwrap();
            let got: Vec<(&str, bool)> =
                semi_statements_and_tail(*body).into_iter().map(|(e, t)| (ctx.text(e), t)).collect();
            assert_eq!(got, vec![("a()", false), ("b", false), ("if y {}", false), ("match z {}", true)]);
        });
        assert!(
            is_build_script("build.rs") && is_build_script("foo-1.0/build.rs") && is_build_script("x/build/main.rs")
        );
        assert!(
            !is_build_script("src/build.rs")
                && !is_build_script("foo/src/bin/build.rs")
                && !is_build_script("src/lib.rs")
        );
    }
}
