//! Intra-procedural taint analysis for the Rust injection rules (UR1060–UR1065).
//!
//! Sources: request data of web handlers — axum extractors (`Path`, `Query`, `Json`, `Form`,
//! `RawQuery`, `RawForm`; a `String`, `Bytes` or `HeaderMap` parameter of a handler), actix-web
//! extractors (`web::Path`, `web::Query`, `web::Json`, `web::Form`; `String` / `Bytes` bodies)
//! and `HttpRequest` accessors (`match_info`, `query_string`, `headers`, `uri`, `cookie`), the
//! parameters a Rocket route names (`/<id>`, `?<q>`, `data = "<form>"`) — and
//! `std::env::args()` (SQL and shell scripts only, like Go's `os.Args`: a CLI that opens the file
//! or runs the program named on its command line is doing its job). A function is a handler when
//! it has an extractor parameter, a route attribute (`#[get(..)]`) or is passed to a routing
//! function (`get(handler)`, `web::post().to(handler)`).
//!
//! Taint flows through `let` bindings and patterns (destructured extractors, tuple and struct
//! patterns typed by the struct definitions of the file), assignments, `+`, `format!` (macro
//! arguments are tokenized, inline `{name}` captures included), `write!`, `push_str`, field
//! access, indexing, string conversions and `Option` / iterator combinators (their closures see
//! the value). It stops at values of non-injectable types (numbers, `bool`, `Uuid`, enums without
//! data), `parse` (unless to a `Url`), unknown functions, and validation: a variable passed to a
//! check in an `if` condition (`if !allowed(&x) { return ...; }`, `if p.starts_with(&root)`) or
//! matched against string literals is clean where the check holds. Statements are processed in
//! source order with strong updates. Precision first: anything unsure is clean.
//!
//! The analysis runs once per file (cached in `Ctx`); each rule reports its own kind of finding.

use memchr::memmem;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;
use uc_core::{Issue, Span};

use crate::Ctx;
use crate::ctx::span;
use crate::helpers::{
    MethodCall, binary_op, call_args, first_named, fn_params, imports, last_segment, macro_name, method_call, named,
    operands, path_text, resolve, string_value, strip_parens, type_args,
};

pub const SQL: u8 = 1;
/// The program run by `Command::new`.
pub const CMD: u8 = 2;
/// The script of `sh -c`.
pub const SHELL: u8 = 4;
pub const PATH: u8 = 8;
pub const REDIRECT: u8 = 16;
pub const SSRF: u8 = 32;
pub const XSS: u8 = 64;
const HTTP: u8 = SQL | CMD | SHELL | PATH | REDIRECT | SSRF | XSS;
const ARGS: u8 = SQL | SHELL;

/// A tainted value reaching a sink.
#[derive(Debug, Clone)]
pub struct Finding {
    /// One of the kind bits.
    pub kind: u8,
    /// The sink argument.
    pub sink: Span,
    /// Where the user-controlled data comes from.
    pub src: Span,
}

/// Findings of the file (computed on first use).
pub fn findings<'a>(ctx: &'a Ctx<'_>) -> &'a [Finding] {
    ctx.taint.get_or_init(|| analyze(ctx))
}

/// Reports the findings of one kind.
pub fn report(ctx: &Ctx<'_>, kind: u8, message: &str) {
    for f in findings(ctx).iter().filter(|f| f.kind == kind) {
        ctx.report_issue(f.sink, message.to_string(), vec![(f.src, Some("User-controlled data.".into()))], None);
    }
}

/// Drops taint issues duplicated by a syntactic rule reporting the same sink. Sonar's Rust rules
/// (Clippy lints) have no injection rule, so there is nothing to drop yet.
pub fn drop_syntactic_duplicates(_issues: &mut Vec<Issue>) {}

// ---- shared with the syntactic security rules ------------------------------------------------

/// Types, modules and traits the file defines: name → byte ranges of the scopes they are
/// visible in (they shadow imported names there).
pub type LocalTypes<'t> = FxHashMap<&'t str, Vec<(usize, usize)>>;

pub fn local_types<'t>(ctx: &Ctx<'t>) -> LocalTypes<'t> {
    let mut out: LocalTypes<'t> = FxHashMap::default();
    for n in &ctx.nodes {
        if matches!(n.kind(), "struct_item" | "enum_item" | "union_item" | "type_item" | "mod_item" | "trait_item")
            && let Some(name) = n.child_by_field_name("name")
        {
            let scope = ctx.parent(*n).unwrap_or(ctx.root);
            out.entry(ctx.text(name)).or_default().push((scope.start_byte(), scope.end_byte()));
        }
    }
    out
}

/// Whether the first segment of the path `raw`, used at `at`, names a type or module the file
/// defines in scope.
pub fn shadowed_path(local: &LocalTypes<'_>, raw: &str, at: Node<'_>) -> bool {
    let first = raw.trim_start_matches("::").split("::").next().unwrap_or("");
    local.get(first).is_some_and(|v| v.iter().any(|&(a, b)| a <= at.start_byte() && at.end_byte() <= b))
}

/// Whether the function of a path call is shadowed by a local definition (`shadowed_path`).
pub fn shadowed(ctx: &Ctx<'_>, call: Node<'_>, local: &LocalTypes<'_>) -> bool {
    let Some(mut f) = call.child_by_field_name("function") else { return false };
    if f.kind() == "generic_function"
        && let Some(g) = f.child_by_field_name("function")
    {
        f = g;
    }
    shadowed_path(local, &path_text(ctx, f), call)
}

// ---- values ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Taint<'t> {
    bits: u8,
    /// A struct, map, tuple or iterator of tainted data (sinks need a scalar: a field, an element).
    container: bool,
    /// An extractor (`web::Path<T>`, `Query<T>`) around a value of type `ty`.
    wrapper: bool,
    /// Declared type of the value, when known (struct fields and tuple elements are looked up).
    ty: Option<Node<'t>>,
    src: Span,
}

/// State of a `process::Command` builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cmd {
    /// A program that isn't a shell, or a shell whose script was seen.
    Prog,
    /// A shell, before its `-c` flag.
    Shell,
    /// A shell after `-c`: the next argument is the script.
    Flag,
}

#[derive(Debug, Clone, Copy)]
enum Val<'t> {
    Clean,
    Taint(Taint<'t>),
    /// An actix-web `HttpRequest` (or an axum `Request`), from the parameter at this span.
    Req(Span),
    /// An HTTP client (`reqwest::Client`, `ureq::Agent`...).
    Client,
    Cmd(Cmd),
    /// An HTTP response builder; `true` once its content type is HTML.
    Resp(bool),
    /// `fs::OpenOptions`.
    Opener,
    /// `sqlx::QueryBuilder`.
    SqlBuilder,
}

impl<'t> Val<'t> {
    fn taint(self) -> Option<Taint<'t>> {
        match self {
            Val::Taint(t) => Some(t),
            _ => None,
        }
    }

    fn is_role(self) -> bool {
        !matches!(self, Val::Clean | Val::Taint(_))
    }
}

fn val(t: Option<Taint<'_>>) -> Val<'_> {
    t.map_or(Val::Clean, Val::Taint)
}

fn scalar(t: Option<Taint<'_>>) -> Option<Taint<'_>> {
    t.map(|t| Taint { container: false, wrapper: false, ty: None, ..t })
}

fn union<'t>(a: Option<Taint<'t>>, b: Option<Taint<'t>>) -> Option<Taint<'t>> {
    match (a, b) {
        (Some(x), Some(y)) => Some(Taint { bits: x.bits | y.bits, ..scalar(Some(x)).unwrap() }),
        (Some(x), None) | (None, Some(x)) => scalar(Some(x)),
        (None, None) => None,
    }
}

fn without(t: Option<Taint<'_>>, bits: u8) -> Option<Taint<'_>> {
    t.map(|t| Taint { bits: t.bits & !bits, ..t }).filter(|t| t.bits != 0)
}

/// Value of an `if`/`match` with these branch values.
fn join<'t>(a: Val<'t>, b: Val<'t>) -> Val<'t> {
    match (a, b) {
        (Val::Taint(x), Val::Taint(y)) => val(union(Some(x), Some(y))),
        (Val::Taint(x), _) | (_, Val::Taint(x)) => Val::Taint(x),
        (Val::Clean, o) => o,
        (o, _) => o,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Can't carry an injection: numbers, `bool`, `Uuid`, enums without data.
    Safe,
    Scalar,
    Container,
}

/// Types whose values can't carry an injection.
const SAFE_TYPES: &str = "Uuid Ulid IpAddr Ipv4Addr Ipv6Addr SocketAddr NaiveDate NaiveDateTime NaiveTime DateTime Date \
    Time OffsetDateTime PrimitiveDateTime Timestamp Duration Decimal BigDecimal NonZeroU8 NonZeroU16 \
    NonZeroU32 NonZeroU64 NonZeroUsize NonZeroI32 NonZeroI64 StatusCode Method Instant SystemTime \
    Month Weekday ObjectId";

/// String-like types.
const SCALAR_TYPES: &str = "String OsString OsStr PathBuf Path Bytes BytesMut HeaderValue Url Uri SmolStr CompactString \
    ArcStr EcoString RawStr";

/// Methods that keep the receiver's value (and shape).
const IDENTITY: &str = "clone to_owned into as_ref as_deref as_mut as_deref_mut borrow borrow_mut deref unwrap expect \
    unwrap_or_default unwrap_unchecked ok ok_or ok_or_else into_owned cloned copied iter into_iter \
    collect to_vec into_vec as_slice filter find inspect take_while skip_while rev skip take step_by \
    peekable fuse flatten by_ref";

/// Methods whose value is a string (or path) made of the receiver.
const TO_SCALAR: &str = "to_string as_str trim trim_start trim_end trim_matches trim_start_matches trim_end_matches \
    to_lowercase to_uppercase to_ascii_lowercase to_ascii_uppercase to_str to_string_lossy as_bytes \
    into_bytes as_os_str into_os_string into_string display value as_path to_path_buf into_path_buf \
    canonicalize strip_prefix strip_suffix get get_mut first last next next_back nth remove concat \
    repeat query host host_str as_string to_vec";

/// Methods whose value is an iterator over parts of the receiver.
const TO_PARTS: &str = "split rsplit splitn rsplitn split_terminator split_whitespace lines keys values iter";

/// Methods taking a closure that sees the receiver's items, and whose value is the closure's.
const MAPPERS: &str = "map and_then filter_map flat_map find_map map_or map_or_else then";

/// Methods taking a closure that sees the receiver's items.
const CLOSURE_SEES_RECV: &str = "map and_then filter_map flat_map find_map map_or map_or_else for_each filter find any all \
    inspect position take_while skip_while try_for_each is_some_and is_ok_and";

/// Calls in an `if` condition that don't validate their argument.
const NOT_CHECKS: &str = "is_empty len is_some is_none is_ok is_err exists try_exists is_file is_dir is_symlink metadata \
    trim as_str as_ref as_deref to_string to_lowercase to_uppercase to_ascii_lowercase clone \
    as_bytes chars bytes iter unwrap unwrap_or unwrap_or_default get is_absolute is_relative \
    has_root";

const SHELLS: &str = "sh bash zsh ksh dash /bin/sh /bin/bash /bin/zsh /usr/bin/sh /usr/bin/bash cmd cmd.exe powershell \
    powershell.exe pwsh";

const SHELL_FLAGS: &str = "-c /c /C -Command -lc -ec -ic";

/// Field names that hold an HTTP client in handler state (`state.client.get(url)`).
const CLIENT_FIELDS: &str = "client http_client http reqwest_client reqwest agent http_agent";

/// Words of a space-separated list.
fn words(list: &'static str) -> impl Iterator<Item = &'static str> {
    list.split_ascii_whitespace()
}

/// Whether `w` is in a space-separated list.
fn listed(list: &str, w: &str) -> bool {
    list.split_ascii_whitespace().any(|x| x == w)
}

/// A literal URL prefix that fixes the host (or keeps the URL relative to the current host), so
/// what follows can't redirect or connect elsewhere.
fn safe_url_prefix(l: &str) -> bool {
    if let Some(i) = l.find("://") {
        return l[i + 3..].contains(['/', '?', '#']);
    }
    if l.starts_with("//") || l.starts_with('\\') || l.starts_with("/\\") {
        return false;
    }
    if l.starts_with('/') {
        return l.len() >= 2;
    }
    !l.is_empty() && !l.contains(':')
}

/// Identifiers captured by a format string (`"{name}"`, `"{name:?}"`).
fn inline_captures(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    let b = s.as_bytes();
    while i < b.len() {
        if b[i] != b'{' {
            i += 1;
            continue;
        }
        if b.get(i + 1) == Some(&b'{') {
            i += 2;
            continue;
        }
        let Some(j) = s[i + 1..].find('}') else { break };
        let inner = &s[i + 1..i + 1 + j];
        let name = inner.split(':').next().unwrap_or("").trim();
        if name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        {
            out.push(name);
        }
        i += j + 2;
    }
    out
}

/// String literal value of an expression (through parentheses and `&`).
fn str_lit(ctx: &Ctx<'_>, n: Node<'_>) -> Option<String> {
    let mut n = strip_parens(n);
    while n.kind() == "reference_expression" {
        n = n.child_by_field_name("value")?;
    }
    string_value(ctx, n)
}

// ---- file facts ------------------------------------------------------------------------------

/// What the walker needs to know about the file.
struct Facts<'t> {
    /// Glob import prefixes (`use axum::extract::*` → `axum::extract`).
    globs: Vec<String>,
    /// Struct items by name.
    structs: FxHashMap<&'t str, Node<'t>>,
    /// Enums without data (their values can't carry an injection).
    unit_enums: FxHashSet<&'t str>,
    /// Functions passed to routing functions (`get(handler)`).
    handlers: FxHashSet<&'t str>,
    /// The file uses a SQL crate (SQL method names are sinks).
    sql: bool,
    /// The file uses an HTTP client crate.
    client: bool,
}

const SQL_CRATES: &str = "sqlx diesel rusqlite postgres mysql sqlite sea_orm duckdb libsql tiberius odbc";
const CLIENT_CRATES: &str = "reqwest ureq awc surf isahc attohttpc minreq";

/// Routing functions taking a handler (`get(h)`, `web::post().to(h)`, `.service(h)`).
const ROUTING: &str = "get post put delete patch head options any trace on to route service handler get_service \
    post_service";

impl<'t> Facts<'t> {
    fn new(ctx: &Ctx<'t>, web: bool) -> Self {
        let has = |k: &str| memmem::find(ctx.src.as_bytes(), k.as_bytes()).is_some();
        let mut f = Facts {
            globs: Vec::new(),
            structs: FxHashMap::default(),
            unit_enums: FxHashSet::default(),
            handlers: FxHashSet::default(),
            sql: words(SQL_CRATES).any(has),
            client: words(CLIENT_CRATES).any(has),
        };
        for &n in &ctx.nodes {
            match n.kind() {
                "use_wildcard" => {
                    let mut parts: Vec<String> = ctx
                        .ancestors(n)
                        .filter(|a| a.kind() == "scoped_use_list")
                        .filter_map(|a| a.child_by_field_name("path"))
                        .map(|p| path_text(ctx, p))
                        .collect();
                    parts.reverse();
                    if let Some(p) = first_named(n) {
                        parts.push(path_text(ctx, p));
                    }
                    let g = parts.join("::");
                    if !g.is_empty() {
                        f.globs.push(g.trim_start_matches("::").to_string());
                    }
                }
                "struct_item" => {
                    if let Some(name) = n.child_by_field_name("name") {
                        f.structs.insert(ctx.text(name), n);
                    }
                }
                "enum_item" => {
                    let unit = n.child_by_field_name("body").is_some_and(|b| {
                        named(b)
                            .iter()
                            .filter(|v| v.kind() == "enum_variant")
                            .all(|v| v.child_by_field_name("body").is_none())
                    });
                    if unit && let Some(name) = n.child_by_field_name("name") {
                        f.unit_enums.insert(ctx.text(name));
                    }
                }
                "call_expression" if web => {
                    let name = match method_call(ctx, n) {
                        Some(m) => m.name,
                        None => n.child_by_field_name("function").map_or("", |f| last_segment(ctx.text(f))),
                    };
                    if listed(ROUTING, name) {
                        for a in call_args(n) {
                            if matches!(a.kind(), "identifier" | "scoped_identifier") {
                                f.handlers.insert(last_segment(ctx.text(a)));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        f
    }

    /// Candidate full paths of a path: resolved through imports, or under a glob import.
    fn paths(&self, ctx: &Ctx<'_>, raw: &str) -> Vec<String> {
        let raw = raw.trim_start_matches("::");
        let mut out = vec![resolve(ctx, raw)];
        if !self.globs.is_empty() && out[0] == raw {
            let first = raw.split("::").next().unwrap_or("");
            if !matches!(first, "std" | "core" | "alloc" | "crate" | "self" | "super")
                && !imports(ctx).contains_key(first)
            {
                out.extend(self.globs.iter().map(|g| format!("{g}::{raw}")));
            }
        }
        out
    }

    /// The struct a type names (through references, `Option`, `Box`...).
    fn struct_of(&self, ctx: &Ctx<'t>, ty: Node<'t>) -> Option<Node<'t>> {
        let ty = peel(ctx, ty);
        let base = match ty.kind() {
            "generic_type" => ty.child_by_field_name("type")?,
            "type_identifier" | "scoped_type_identifier" => ty,
            _ => return None,
        };
        self.structs.get(last_segment(&path_text(ctx, base))).copied()
    }
}

/// `&T`, `Option<T>`, `Box<T>`, `Arc<T>` → `T`.
fn peel<'t>(ctx: &Ctx<'t>, mut ty: Node<'t>) -> Node<'t> {
    loop {
        match ty.kind() {
            "reference_type" | "pointer_type" => match ty.child_by_field_name("type") {
                Some(t) => ty = t,
                None => return ty,
            },
            "generic_type" => {
                let base = ty.child_by_field_name("type").map_or("", |b| last_segment(ctx.text(b)));
                let arg = ty.child_by_field_name("type_arguments").and_then(|a| type_args(a).first().copied());
                match (base, arg) {
                    ("Option" | "Box" | "Arc" | "Rc", Some(a)) => ty = a,
                    _ => return ty,
                }
            }
            _ => return ty,
        }
    }
}

/// Type of a struct field (named, or `0`, `1`... of a tuple struct).
fn field_type<'t>(st: Node<'t>, ctx: &Ctx<'t>, name: &str) -> Option<Node<'t>> {
    let body = st.child_by_field_name("body")?;
    match body.kind() {
        "field_declaration_list" => named(body)
            .into_iter()
            .filter(|f| f.kind() == "field_declaration")
            .find(|f| f.child_by_field_name("name").is_some_and(|n| ctx.text(n) == name))
            .and_then(|f| f.child_by_field_name("type")),
        "ordered_field_declaration_list" => {
            let i: usize = name.parse().ok()?;
            named(body).into_iter().filter(|t| t.kind() != "visibility_modifier").nth(i)
        }
        _ => None,
    }
}

/// What a parameter type makes of the parameter.
#[derive(Debug, Clone, Copy)]
enum Ext<'t> {
    /// An extractor around a value of this type (`Query<Params>`).
    Wrap(Option<Node<'t>>),
    /// A raw query string or form body.
    Raw,
    /// A `String` or `Bytes` body (in a handler).
    Body,
    /// A `HeaderMap` (in a handler).
    Headers,
    Request,
    Client,
}

fn extractor<'t>(p: &str, arg: Option<Node<'t>>) -> Option<Ext<'t>> {
    let (krate, rest) = p.split_once("::")?;
    let last = last_segment(rest);
    Some(match (krate, rest) {
        ("axum" | "axum_extra", _) if matches!(last, "Path" | "Query" | "Json" | "Form") => Ext::Wrap(arg),
        ("axum", "extract::RawQuery" | "extract::RawForm") => Ext::Raw,
        ("actix_web", "web::Path" | "web::Query" | "web::Json" | "web::Form" | "web::Either") => Ext::Wrap(arg),
        ("rocket", "form::Form" | "serde::json::Json" | "request::Form" | "request::LenientForm" | "form::Strict")
        | ("rocket_contrib", "json::Json") => Ext::Wrap(arg),
        ("std", "string::String") | ("bytes", "Bytes") | ("axum", "body::Bytes") | ("actix_web", "web::Bytes") => {
            Ext::Body
        }
        ("axum" | "http" | "hyper" | "actix_web", _) if last == "HeaderMap" => Ext::Headers,
        ("actix_web", "HttpRequest") => Ext::Request,
        ("axum", "extract::Request" | "http::Request" | "body::Request") => Ext::Request,
        ("reqwest", "Client" | "blocking::Client")
        | ("ureq", "Agent")
        | ("awc", "Client")
        | ("surf", "Client")
        | ("isahc", "HttpClient") => Ext::Client,
        _ => return None,
    })
}

// ---- analysis --------------------------------------------------------------------------------

fn analyze(ctx: &Ctx<'_>) -> Vec<Finding> {
    let has = |k: &str| memmem::find(ctx.src.as_bytes(), k.as_bytes()).is_some();
    let web = has("axum") || has("actix_web") || has("rocket");
    let args = has("args()") || has("args_os()");
    if !web && !args {
        return Vec::new();
    }
    let facts = Facts::new(ctx, web);
    let mut w = Walker { ctx, facts: &facts, env: Vec::new(), out: Vec::new(), url_ctx: false };
    for &f in &ctx.nodes {
        // Functions, and closures used as handlers (`get(|Path(id): Path<String>| ...)`).
        let is_fn = f.kind() == "function_item";
        if !is_fn && !(web && f.kind() == "closure_expression") {
            continue;
        }
        let Some(body) = f.child_by_field_name("body") else { continue };
        let binds = if web { w.params(f) } else { Vec::new() };
        let sourced = binds.iter().any(|(_, v, _)| matches!(v, Val::Taint(_) | Val::Req(_)));
        let reads_args = is_fn && args && {
            let t = ctx.text(body).as_bytes();
            memmem::find(t, b"args()").is_some() || memmem::find(t, b"args_os()").is_some()
        };
        if sourced || reads_args {
            w.top(binds, body);
        }
    }
    let mut out = w.out;
    out.sort_by_key(|f| (f.sink.start, f.sink.end, f.kind));
    out.dedup_by(|a, b| a.sink == b.sink && a.kind == b.kind);
    out
}

type Binding<'t> = (Node<'t>, Val<'t>, Option<Node<'t>>);

struct Walker<'c, 't> {
    ctx: &'c Ctx<'t>,
    facts: &'c Facts<'t>,
    env: Vec<FxHashMap<&'t str, Val<'t>>>,
    out: Vec<Finding>,
    /// Evaluating the initializer of a `let` typed `Url` / `Uri`: `parse()` keeps the taint.
    url_ctx: bool,
}

impl<'c, 't> Walker<'c, 't> {
    // ---- environment -------------------------------------------------------------------------

    fn lookup(&self, name: &str) -> Option<Val<'t>> {
        self.env.iter().rev().find_map(|s| s.get(name).copied())
    }

    fn declare(&mut self, name: &'t str, v: Val<'t>) {
        if name != "_"
            && let Some(s) = self.env.last_mut()
        {
            s.insert(name, v);
        }
    }

    fn assign(&mut self, name: &'t str, v: Val<'t>) {
        for s in self.env.iter_mut().rev() {
            if let Some(old) = s.get_mut(name) {
                *old = v;
                return;
            }
        }
        self.declare(name, v);
    }

    // ---- functions ---------------------------------------------------------------------------

    fn top(&mut self, binds: Vec<Binding<'t>>, body: Node<'t>) {
        self.env.clear();
        self.env.push(FxHashMap::default());
        for (p, v, ty) in binds {
            self.bind(p, v, ty);
        }
        self.expr(body);
    }

    /// Route attributes of a function: (has one, names of the Rocket parameters it binds).
    fn route_attrs(&self, f: Node<'t>) -> (bool, Vec<&'t str>) {
        let ctx = self.ctx;
        let mut route = false;
        let mut names = Vec::new();
        for a in crate::suppress::outer_attributes(f) {
            let p = crate::suppress::attribute_path(ctx, a);
            if !matches!(last_segment(p), "get" | "post" | "put" | "delete" | "patch" | "head" | "options" | "route") {
                continue;
            }
            route = true;
            let Some(tt) = a.named_child(0).and_then(|at| at.child_by_field_name("arguments")) else { continue };
            for s in named(tt).into_iter().filter(|s| s.kind() == "string_literal") {
                let t = ctx.text(s);
                let mut rest = t;
                while let Some(i) = rest.find('<') {
                    let Some(j) = rest[i..].find('>') else { break };
                    let name = rest[i + 1..i + j].trim_end_matches("..");
                    if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                        names.push(name);
                    }
                    rest = &rest[i + j..];
                }
            }
        }
        (route, names)
    }

    fn ext(&self, ty: Node<'t>) -> Option<Ext<'t>> {
        let ctx = self.ctx;
        let mut ty = ty;
        while matches!(ty.kind(), "reference_type" | "pointer_type") {
            ty = ty.child_by_field_name("type")?;
        }
        let (base, arg) = match ty.kind() {
            "generic_type" => (
                ty.child_by_field_name("type")?,
                ty.child_by_field_name("type_arguments").and_then(|a| type_args(a).first().copied()),
            ),
            "type_identifier" | "scoped_type_identifier" => (ty, None),
            _ => return None,
        };
        for p in self.facts.paths(ctx, &path_text(ctx, base)) {
            if let Some(e) = extractor(&p, arg) {
                return Some(e);
            }
            // Shared state holding a client: `State<Client>`, `web::Data<Client>`, `Arc<Client>`.
            if matches!(
                p.as_str(),
                "axum::extract::State"
                    | "axum::Extension"
                    | "axum::extract::Extension"
                    | "actix_web::web::Data"
                    | "std::sync::Arc"
                    | "rocket::State"
            ) && let Some(a) = arg
                && let Some(Ext::Client) = self.ext(a)
            {
                return Some(Ext::Client);
            }
        }
        None
    }

    /// Bindings of the parameters of a function: request data, requests, clients.
    fn params(&self, f: Node<'t>) -> Vec<Binding<'t>> {
        let ctx = self.ctx;
        let ps = fn_params(f);
        let exts: Vec<Option<Ext<'t>>> = ps.iter().map(|(_, ty)| ty.and_then(|t| self.ext(t))).collect();
        let (route, rocket) = self.route_attrs(f);
        let handler = route
            || f.child_by_field_name("name").is_some_and(|n| self.facts.handlers.contains(ctx.text(n)))
            || exts.iter().any(|e| matches!(e, Some(Ext::Wrap(_) | Ext::Raw)));
        let mut out = Vec::new();
        for ((pat, ty), ext) in ps.into_iter().zip(exts) {
            let src = ctx.parent(pat).map_or_else(|| span(pat), span);
            let t = |container| Taint { bits: HTTP, container, wrapper: false, ty: None, src };
            let rocket_param = pat.kind() == "identifier" && rocket.contains(&ctx.text(pat));
            match ext {
                Some(Ext::Wrap(_)) if !rocket.is_empty() && !rocket_param => {}
                Some(Ext::Wrap(inner)) => {
                    if pat.kind() == "tuple_struct_pattern" {
                        let tyn = pat.child_by_field_name("type");
                        for p in named(pat).into_iter().filter(|p| Some(*p) != tyn) {
                            out.push((p, Val::Taint(t(false)), inner));
                        }
                    } else {
                        out.push((pat, Val::Taint(Taint { wrapper: true, ..t(false) }), inner));
                    }
                }
                Some(Ext::Raw) => out.push((pat, Val::Taint(t(false)), None)),
                Some(Ext::Body) if handler && (rocket.is_empty() || rocket_param) => {
                    out.push((pat, Val::Taint(t(false)), None));
                }
                Some(Ext::Headers) if handler => out.push((pat, Val::Taint(t(true)), None)),
                Some(Ext::Request) => out.push((pat, Val::Req(src), None)),
                Some(Ext::Client) => out.push((pat, Val::Client, None)),
                _ if rocket_param => {
                    // Rocket's `PathBuf` segments reject `..`: not a path injection.
                    let safe_path = ty.is_some_and(|t| {
                        self.facts.paths(ctx, &path_text(ctx, t)).iter().any(|p| p == "std::path::PathBuf")
                    });
                    let tt = if safe_path { without(Some(t(false)), PATH) } else { Some(t(false)) };
                    out.push((pat, val(tt), ty));
                }
                _ => {}
            }
        }
        out
    }

    // ---- types and patterns ------------------------------------------------------------------

    fn shape(&self, ty: Node<'t>) -> Shape {
        let ctx = self.ctx;
        let all_safe = |ts: &[Node<'t>]| !ts.is_empty() && ts.iter().all(|t| self.shape(*t) == Shape::Safe);
        match ty.kind() {
            "primitive_type" => {
                if ctx.text(ty) == "str" {
                    Shape::Scalar
                } else {
                    Shape::Safe
                }
            }
            "reference_type" | "pointer_type" => {
                ty.child_by_field_name("type").map_or(Shape::Container, |t| self.shape(t))
            }
            "unit_type" | "never_type" => Shape::Safe,
            "tuple_type" => {
                if all_safe(&named(ty)) {
                    Shape::Safe
                } else {
                    Shape::Container
                }
            }
            "array_type" => match ty.child_by_field_name("element") {
                Some(e) if self.shape(e) == Shape::Safe => Shape::Safe,
                _ => Shape::Container,
            },
            "generic_type" => {
                let base = ty.child_by_field_name("type").map_or(String::new(), |b| path_text(ctx, b));
                let args = ty.child_by_field_name("type_arguments").map(type_args).unwrap_or_default();
                match last_segment(&base) {
                    "Option" | "Box" | "Arc" | "Rc" | "Cow" | "Result" => {
                        args.first().map_or(Shape::Container, |a| self.shape(*a))
                    }
                    "Vec" | "VecDeque" | "HashSet" | "BTreeSet" | "IndexSet" | "SmallVec" | "HashMap" | "BTreeMap"
                    | "IndexMap" => {
                        if all_safe(&args) {
                            Shape::Safe
                        } else {
                            Shape::Container
                        }
                    }
                    n if listed(SAFE_TYPES, n) => Shape::Safe,
                    _ => Shape::Container,
                }
            }
            "type_identifier" | "scoped_type_identifier" => {
                let p = path_text(ctx, ty);
                let n = last_segment(&p);
                if listed(SAFE_TYPES, n) || self.facts.unit_enums.contains(n) {
                    Shape::Safe
                } else if listed(SCALAR_TYPES, n) {
                    Shape::Scalar
                } else {
                    Shape::Container
                }
            }
            _ => Shape::Container,
        }
    }

    /// A tainted value of type `ty`.
    fn typed(&self, t: Taint<'t>, ty: Node<'t>) -> Val<'t> {
        match self.shape(ty) {
            Shape::Safe => Val::Clean,
            Shape::Scalar => Val::Taint(Taint { container: false, ty: Some(ty), ..t }),
            Shape::Container => Val::Taint(Taint { container: true, ty: Some(ty), ..t }),
        }
    }

    /// Binds the names of a pattern matched against a value of (declared) type `ty`.
    fn bind(&mut self, pat: Node<'t>, v: Val<'t>, ty: Option<Node<'t>>) {
        let ctx = self.ctx;
        let v = match (v, ty) {
            (Val::Taint(t), Some(ty)) => self.typed(t, ty),
            _ => v,
        };
        let part = |v: Val<'t>| val(scalar(v.taint()));
        match pat.kind() {
            "identifier" | "shorthand_field_identifier" => self.declare(ctx.text(pat), v),
            "mut_pattern" | "ref_pattern" | "reference_pattern" | "match_pattern" => {
                if let Some(inner) = named(pat).into_iter().rfind(|c| c.kind() != "mutable_specifier") {
                    self.bind(inner, v, None);
                }
            }
            "tuple_pattern" => {
                let elems = named(pat);
                let tys =
                    v.taint().and_then(|t| t.ty).map(|t| peel(ctx, t)).filter(|t| t.kind() == "tuple_type").map(named);
                for (i, e) in elems.iter().enumerate() {
                    let ety = tys.as_ref().filter(|ts| ts.len() == elems.len()).map(|ts| ts[i]);
                    self.bind(*e, part(v), ety);
                }
            }
            "tuple_struct_pattern" => {
                let tyn = pat.child_by_field_name("type");
                let inner: Vec<Node<'t>> = named(pat).into_iter().filter(|c| Some(*c) != tyn).collect();
                match tyn.map(|t| last_segment(ctx.text(t))) {
                    Some("Some" | "Ok" | "Box") => {
                        let ity = v.taint().and_then(|t| t.ty).and_then(|t| {
                            let p = peel(ctx, t);
                            (p != t).then_some(p)
                        });
                        for p in inner {
                            self.bind(p, v, ity);
                        }
                    }
                    Some("Err" | "None") => {
                        for id in crate::scope::pattern_bindings(ctx, pat) {
                            self.declare(ctx.text(id), Val::Clean);
                        }
                    }
                    _ => {
                        let v = if v.is_role() { v } else { part(v) };
                        for p in inner {
                            self.bind(p, v, None);
                        }
                    }
                }
            }
            "struct_pattern" => {
                for fp in named(pat).into_iter().filter(|f| f.kind() == "field_pattern") {
                    let Some(name) = fp.child_by_field_name("name") else { continue };
                    let sub = fp.child_by_field_name("pattern").unwrap_or(name);
                    let fv = self.field(v, ctx.text(name));
                    self.bind(sub, fv, None);
                }
            }
            "or_pattern" => {
                for alt in named(pat) {
                    self.bind(alt, v, None);
                }
            }
            "captured_pattern" | "slice_pattern" => {
                for c in named(pat) {
                    let cv = if pat.kind() == "slice_pattern" { part(v) } else { v };
                    self.bind(c, cv, None);
                }
            }
            _ => {
                for id in crate::scope::pattern_bindings(ctx, pat) {
                    self.declare(ctx.text(id), part(v));
                }
            }
        }
    }

    /// `v.name`.
    fn field(&self, v: Val<'t>, name: &str) -> Val<'t> {
        let ctx = self.ctx;
        let Val::Taint(t) = v else { return Val::Clean };
        if t.wrapper {
            let inner = Taint { wrapper: false, ..t };
            return if name == "0" { Val::Taint(inner) } else { self.field(Val::Taint(inner), name) };
        }
        let base = Taint { container: false, wrapper: false, ty: None, ..t };
        if let Some(ty) = t.ty {
            let ty = peel(ctx, ty);
            if ty.kind() == "tuple_type" {
                return match name.parse::<usize>().ok().and_then(|i| named(ty).get(i).copied()) {
                    Some(et) => self.typed(base, et),
                    None => Val::Taint(base),
                };
            }
            if let Some(st) = self.facts.struct_of(ctx, ty) {
                return match field_type(st, ctx, name) {
                    Some(ft) => self.typed(base, ft),
                    None => Val::Taint(base),
                };
            }
        }
        Val::Taint(base)
    }

    // ---- statements --------------------------------------------------------------------------

    fn block(&mut self, b: Node<'t>) -> Val<'t> {
        self.env.push(FxHashMap::default());
        let items = named(b);
        let mut last = Val::Clean;
        let n = items.len();
        for (i, s) in items.into_iter().enumerate() {
            let v = self.stmt(s);
            if i + 1 == n && !matches!(s.kind(), "expression_statement" | "let_declaration" | "empty_statement") {
                last = v;
            }
        }
        self.env.pop();
        last
    }

    fn stmt(&mut self, s: Node<'t>) -> Val<'t> {
        match s.kind() {
            "let_declaration" => {
                self.let_(s);
                Val::Clean
            }
            "expression_statement" => {
                if let Some(e) = first_named(s) {
                    self.expr(e);
                }
                Val::Clean
            }
            k if k.ends_with("_item") || matches!(k, "empty_statement" | "macro_definition" | "use_declaration") => {
                Val::Clean
            }
            _ => self.expr(s),
        }
    }

    fn let_(&mut self, s: Node<'t>) {
        let ctx = self.ctx;
        let ty = s.child_by_field_name("type");
        let saved = self.url_ctx;
        self.url_ctx = ty.is_some_and(|t| matches!(last_segment(&path_text(ctx, peel(ctx, t))), "Url" | "Uri"));
        let v = s.child_by_field_name("value").map_or(Val::Clean, |e| self.expr(e));
        self.url_ctx = saved;
        if let Some(alt) = s.child_by_field_name("alternative") {
            self.expr(alt);
        }
        if let Some(p) = s.child_by_field_name("pattern") {
            let v =
                if ty.and_then(|t| self.ext(t)).is_some_and(|e| matches!(e, Ext::Client)) { Val::Client } else { v };
            self.bind(p, v, ty);
        }
    }

    fn store(&mut self, lhs: Node<'t>, v: Val<'t>) {
        let ctx = self.ctx;
        let mut lhs = strip_parens(lhs);
        if let Some(("*", inner)) = crate::helpers::unary(lhs) {
            lhs = strip_parens(inner);
        }
        if matches!(lhs.kind(), "identifier" | "field_expression") {
            self.assign(ctx.text(lhs), v);
        }
    }

    // ---- expressions -------------------------------------------------------------------------

    /// Evaluates an expression in source order: side effects, sinks, then its value.
    fn expr(&mut self, n: Node<'t>) -> Val<'t> {
        let ctx = self.ctx;
        match n.kind() {
            "identifier" => self.lookup(ctx.text(n)).unwrap_or(Val::Clean),
            "string_literal" | "raw_string_literal" | "integer_literal" | "float_literal" | "char_literal"
            | "boolean_literal" | "self" | "line_comment" | "block_comment" | "scoped_identifier"
            | "unit_expression" => Val::Clean,
            "parenthesized_expression"
            | "try_expression"
            | "await_expression"
            | "async_block"
            | "unsafe_block"
            | "const_block" => named(n).last().map_or(Val::Clean, |c| self.expr(*c)),
            "reference_expression" => n.child_by_field_name("value").map_or(Val::Clean, |c| self.expr(c)),
            "unary_expression" => {
                let v = first_named(n).map_or(Val::Clean, |c| self.expr(c));
                match (n.child(0).map(|o| o.kind()), v) {
                    (Some("*"), Val::Taint(t)) => Val::Taint(Taint { wrapper: false, ..t }),
                    (Some("*"), v) => v,
                    _ => Val::Clean,
                }
            }
            "type_cast_expression" => {
                if let Some(v) = n.child_by_field_name("value") {
                    self.expr(v);
                }
                Val::Clean
            }
            "field_expression" => {
                if let Some(v) = self.lookup(ctx.text(n)) {
                    return v;
                }
                let Some(value) = n.child_by_field_name("value") else { return Val::Clean };
                let v = self.expr(value);
                let name = n.child_by_field_name("field").map_or("", |f| ctx.text(f));
                if matches!(v, Val::Clean) && self.facts.client && listed(CLIENT_FIELDS, name) {
                    return Val::Client;
                }
                self.field(v, name)
            }
            "index_expression" => {
                let kids = named(n);
                let v = kids.first().map_or(Val::Clean, |k| self.expr(*k));
                for k in kids.iter().skip(1) {
                    self.expr(*k);
                }
                val(scalar(v.taint()))
            }
            "binary_expression" => self.binary(n),
            "assignment_expression" => {
                let v = n.child_by_field_name("right").map_or(Val::Clean, |r| self.expr(r));
                if let Some(l) = n.child_by_field_name("left") {
                    self.store(l, v);
                }
                Val::Clean
            }
            "compound_assignment_expr" => {
                let v = n.child_by_field_name("right").map_or(Val::Clean, |r| self.expr(r));
                let op = n.child_by_field_name("operator").map_or("", |o| o.kind());
                if op == "+="
                    && let Some(l) = n.child_by_field_name("left")
                {
                    let cur = self.expr(l);
                    if let Some(t) = union(cur.taint(), v.taint()) {
                        self.store(l, Val::Taint(t));
                    }
                }
                Val::Clean
            }
            "call_expression" => self.call(n),
            "macro_invocation" => self.macro_(n),
            "block" => self.block(n),
            "if_expression" => self.if_(n),
            "match_expression" => self.match_(n),
            "while_expression" => {
                self.env.push(FxHashMap::default());
                if let Some(c) = n.child_by_field_name("condition") {
                    self.condition(c);
                }
                if let Some(b) = n.child_by_field_name("body") {
                    self.expr(b);
                }
                self.env.pop();
                Val::Clean
            }
            "for_expression" => {
                let v = n.child_by_field_name("value").map_or(Val::Clean, |e| self.expr(e));
                self.env.push(FxHashMap::default());
                if let Some(p) = n.child_by_field_name("pattern") {
                    self.bind(p, val(scalar(v.taint())), None);
                }
                if let Some(b) = n.child_by_field_name("body") {
                    self.expr(b);
                }
                self.env.pop();
                Val::Clean
            }
            "closure_expression" => {
                self.closure(n, Val::Clean);
                Val::Clean
            }
            "tuple_expression" | "array_expression" => {
                let mut t = None;
                for c in named(n) {
                    t = union(t, self.expr(c).taint());
                }
                val(t.map(|t| Taint { container: true, ..t }))
            }
            "function_item" | "struct_item" | "enum_item" | "impl_item" | "mod_item" | "trait_item" => Val::Clean,
            _ => {
                for c in named(n) {
                    self.expr(c);
                }
                Val::Clean
            }
        }
    }

    fn binary(&mut self, n: Node<'t>) -> Val<'t> {
        let Some((l, r)) = operands(n) else { return Val::Clean };
        let lv = self.expr(l);
        let rv = self.expr(r);
        if binary_op(n) != Some("+") {
            return Val::Clean;
        }
        let t = union(lv.taint(), rv.taint());
        if self.leftmost(n).is_some_and(|p| safe_url_prefix(&p)) { val(without(t, REDIRECT | SSRF)) } else { val(t) }
    }

    /// The literal a string concatenation starts with (`"/a/".to_string() + &x` → `/a/`).
    fn leftmost(&self, n: Node<'t>) -> Option<String> {
        let ctx = self.ctx;
        let n = strip_parens(n);
        match n.kind() {
            "binary_expression" => self.leftmost(n.child_by_field_name("left")?),
            "string_literal" | "raw_string_literal" => string_value(ctx, n),
            "reference_expression" => self.leftmost(n.child_by_field_name("value")?),
            "call_expression" => {
                if let Some(m) = method_call(ctx, n) {
                    return matches!(m.name, "to_string" | "to_owned" | "into").then(|| str_lit(ctx, m.receiver))?;
                }
                let p = crate::helpers::call_path(ctx, n)?;
                (p == "std::string::String::from").then(|| call_args(n).first().and_then(|a| str_lit(ctx, *a)))?
            }
            "macro_invocation" if macro_name(ctx, n) == Some("format") => {
                let tt = named(n).into_iter().rfind(|c| c.kind() == "token_tree")?;
                let groups = self.groups(tt);
                let fmt = groups.first().filter(|g| g.len() == 1).and_then(|g| string_value(ctx, g[0]))?;
                Some(fmt[..fmt.find('{').unwrap_or(fmt.len())].to_string())
            }
            _ => None,
        }
    }

    fn if_(&mut self, n: Node<'t>) -> Val<'t> {
        let cons = n.child_by_field_name("consequence");
        let alt = n.child_by_field_name("alternative").and_then(|e| e.named_child(0));
        self.env.push(FxHashMap::default());
        let checked = n.child_by_field_name("condition").map(|c| self.condition(c)).unwrap_or_default();
        // `if valid(&x) { here }`, `if !valid(&x) { .. } else { here }`.
        for &(name, pol) in &checked {
            if pol == Some(true) {
                self.declare(name, Val::Clean);
            }
        }
        let a = cons.map_or(Val::Clean, |c| self.expr(c));
        self.env.pop();
        let b = match alt {
            Some(e) => {
                self.env.push(FxHashMap::default());
                for &(name, pol) in &checked {
                    if pol == Some(false) {
                        self.declare(name, Val::Clean);
                    }
                }
                let v = self.expr(e);
                self.env.pop();
                v
            }
            None => Val::Clean,
        };
        // `if !valid(&x) { return ..; }`, `if x.contains("..") { return Err(..); }`: valid
        // afterwards. Not when the branch that leaves uses the value (`if ok(&x) { return use(x) }`).
        if alt.is_none()
            && let Some(c) = cons
            && self.diverges(c)
        {
            for (name, pol) in checked {
                if pol == Some(false) || !self.mentions(c, name) {
                    self.assign(name, Val::Clean);
                }
            }
        }
        join(a, b)
    }

    /// Whether `name` (a variable or field path) is used in `n`, error values and messages
    /// (`Err(..)`, macros) aside.
    fn mentions(&self, n: Node<'t>, name: &str) -> bool {
        let ctx = self.ctx;
        ctx.descendants(n).any(|d| {
            matches!(d.kind(), "identifier" | "field_expression")
                && ctx.text(d) == name
                && !ctx.ancestors(d).take_while(|a| a.id() != n.id()).any(|a| {
                    a.kind() == "macro_invocation"
                        || (a.kind() == "call_expression"
                            && a.child_by_field_name("function").is_some_and(|f| ctx.text(f) == "Err"))
                })
        })
    }

    /// Evaluates a condition (binding `let` patterns in the current scope); returns the tainted
    /// names it checks, with the polarity of the check (see `checked`).
    fn condition(&mut self, c: Node<'t>) -> Vec<(&'t str, Option<bool>)> {
        match c.kind() {
            "let_condition" => {
                let v = c.child_by_field_name("value").map_or(Val::Clean, |e| self.expr(e));
                if let Some(p) = c.child_by_field_name("pattern") {
                    self.bind(p, v, None);
                }
                Vec::new()
            }
            "let_chain" => named(c).into_iter().flat_map(|p| self.condition(p)).collect(),
            _ => {
                let names = self.checked(c);
                self.expr(c);
                names
            }
        }
    }

    /// The name of the scalar tainted variable (or field path) an expression is made of, through
    /// references and transforming method calls: `&x`, `x.as_str()`, `p.name.trim()`.
    fn root(&self, e: Node<'t>) -> Option<&'t str> {
        let ctx = self.ctx;
        let mut e = strip_parens(e);
        loop {
            match e.kind() {
                "reference_expression" => e = strip_parens(e.child_by_field_name("value")?),
                "unary_expression" if ctx.text(e).starts_with('*') => e = strip_parens(first_named(e)?),
                "call_expression" => e = strip_parens(method_call(ctx, e)?.receiver),
                "try_expression" => e = strip_parens(first_named(e)?),
                _ => break,
            }
        }
        if !matches!(e.kind(), "identifier" | "field_expression") {
            return None;
        }
        let name = ctx.text(e);
        let v = match self.lookup(name) {
            Some(v) => v,
            None if e.kind() == "field_expression" => {
                let base = self.root_value(e.child_by_field_name("value")?)?;
                self.field(base, e.child_by_field_name("field").map_or("", |f| ctx.text(f)))
            }
            None => return None,
        };
        matches!(v, Val::Taint(t) if !t.container).then_some(name)
    }

    /// Value of a variable or field path, without side effects.
    fn root_value(&self, e: Node<'t>) -> Option<Val<'t>> {
        let ctx = self.ctx;
        match e.kind() {
            "identifier" => self.lookup(ctx.text(e)),
            "field_expression" => match self.lookup(ctx.text(e)) {
                Some(v) => Some(v),
                None => {
                    let b = self.root_value(e.child_by_field_name("value")?)?;
                    Some(self.field(b, ctx.text(e.child_by_field_name("field")?)))
                }
            },
            _ => None,
        }
    }

    /// Tainted names checked by a condition: passed to (or receiver of) a validating call,
    /// compared with a literal, or tested with `matches!`.
    fn checked(&self, c: Node<'t>) -> Vec<(&'t str, Option<bool>)> {
        let ctx = self.ctx;
        let mut out = Vec::new();
        // Polarity of the check `n`: `Some(true)` when the condition holding means the check
        // passed (`valid(x)`, `a && valid(x)`), `Some(false)` when it means the check failed
        // (`!valid(x)`, `x != "a"`, `a || !valid(x)`), `None` otherwise.
        let polarity = |n: Node<'t>| {
            let (mut neg, mut and, mut or) = (binary_op(n) == Some("!="), false, false);
            for a in ctx.ancestors(n).take_while(|a| a.start_byte() >= c.start_byte() && a.end_byte() <= c.end_byte()) {
                match a.kind() {
                    "unary_expression" if ctx.text(a).starts_with('!') => neg = !neg,
                    "binary_expression" => match binary_op(a) {
                        Some("&&") => and = true,
                        Some("||") => or = true,
                        _ => {}
                    },
                    _ => {}
                }
            }
            match (neg, and, or) {
                (false, _, false) => Some(true),
                (true, false, _) => Some(false),
                _ => None,
            }
        };
        for n in std::iter::once(c).chain(ctx.descendants(c)) {
            let cands: Vec<Node<'t>> = match n.kind() {
                "call_expression" => {
                    if let Some(m) = method_call(ctx, n) {
                        if listed(NOT_CHECKS, m.name) {
                            continue;
                        }
                        let mut v = m.args.clone();
                        v.push(m.receiver);
                        v
                    } else {
                        // Constructors and conversions don't check: `Path::new(&x).exists()`.
                        let f = n.child_by_field_name("function").map_or("", |f| last_segment(ctx.text(f)));
                        if matches!(f, "new" | "from" | "parse" | "Some" | "Ok" | "Err" | "Box") {
                            continue;
                        }
                        call_args(n)
                    }
                }
                "binary_expression" if matches!(binary_op(n), Some("==" | "!=")) => {
                    let Some((l, r)) = operands(n) else { continue };
                    // `"a"`, `Some("a")`.
                    let lit = |x: Node<'t>| {
                        let x = strip_parens(x);
                        crate::helpers::is_literal(x)
                            || (x.kind() == "call_expression"
                                && x.child_by_field_name("function").is_some_and(|f| ctx.text(f) == "Some")
                                && call_args(x).first().is_some_and(|a| crate::helpers::is_literal(strip_parens(*a))))
                    };
                    if lit(r) {
                        vec![l]
                    } else if lit(l) {
                        vec![r]
                    } else {
                        continue;
                    }
                }
                "macro_invocation" if macro_name(ctx, n) == Some("matches") => {
                    let Some(tt) = named(n).into_iter().rfind(|c| c.kind() == "token_tree") else { continue };
                    let g = self.groups(tt);
                    match g.first().and_then(|g| g.iter().find(|t| t.kind() == "identifier")) {
                        Some(id) => vec![*id],
                        None => continue,
                    }
                }
                _ => continue,
            };
            let pol = polarity(n);
            out.extend(cands.into_iter().filter_map(|c| self.root(c)).map(|r| (r, pol)));
        }
        out
    }

    /// Whether a block (or expression) always leaves: `return`, `break`, `continue`, `panic!`...
    fn diverges(&self, n: Node<'t>) -> bool {
        let ctx = self.ctx;
        let last = if n.kind() == "block" { named(n).last().copied() } else { Some(n) };
        let Some(mut s) = last else { return false };
        if s.kind() == "expression_statement" {
            match first_named(s) {
                Some(e) => s = e,
                None => return false,
            }
        }
        match s.kind() {
            "return_expression" | "break_expression" | "continue_expression" => true,
            "macro_invocation" => {
                matches!(macro_name(ctx, s), Some("panic" | "unreachable" | "bail" | "todo" | "unimplemented"))
            }
            "call_expression" => crate::helpers::call_path(ctx, s).is_some_and(|p| p.ends_with("process::exit")),
            "try_expression" => first_named(s)
                .and_then(|c| crate::helpers::call_path(ctx, c))
                .is_some_and(|p| p == "std::result::Result::Err"),
            "block" => self.diverges(s),
            _ => false,
        }
    }

    fn match_(&mut self, n: Node<'t>) -> Val<'t> {
        let ctx = self.ctx;
        let Some(scrut) = n.child_by_field_name("value") else { return Val::Clean };
        let sv = self.expr(scrut);
        let root = self.root(scrut);
        let mut out = Val::Clean;
        let (mut any_literal, mut others_leave) = (false, true);
        let arms = n.child_by_field_name("body").map(named).unwrap_or_default();
        for arm in arms.into_iter().filter(|a| a.kind() == "match_arm") {
            let mp = arm.child_by_field_name("pattern");
            let guard = mp.and_then(|m| m.child_by_field_name("condition"));
            let pat = mp.and_then(|m| named(m).into_iter().find(|c| Some(*c) != guard));
            let value = arm.child_by_field_name("value");
            self.env.push(FxHashMap::default());
            let literal = pat.is_some_and(|p| literal_pattern(ctx, p));
            if literal {
                any_literal = true;
                if let Some(r) = root {
                    self.declare(r, Val::Clean);
                }
            } else {
                if let Some(p) = pat {
                    self.bind(p, sv, None);
                }
                others_leave &= value.is_some_and(|v| self.diverges(v));
            }
            if let Some(g) = guard {
                self.expr(g);
            }
            let v = value.map_or(Val::Clean, |v| self.expr(v));
            self.env.pop();
            out = join(out, v);
        }
        if any_literal
            && others_leave
            && let Some(r) = root
        {
            self.assign(r, Val::Clean);
        }
        out
    }

    /// Evaluates a closure body with its parameters bound to `param`; returns the body's value.
    fn closure(&mut self, c: Node<'t>, param: Val<'t>) -> Val<'t> {
        self.env.push(FxHashMap::default());
        if let Some(ps) = c.child_by_field_name("parameters") {
            for p in named(ps) {
                let (pat, ty) = match p.kind() {
                    "parameter" => (p.child_by_field_name("pattern"), p.child_by_field_name("type")),
                    _ => (Some(p), None),
                };
                if let Some(pat) = pat {
                    self.bind(pat, param, ty);
                }
            }
        }
        let v = c.child_by_field_name("body").map_or(Val::Clean, |b| self.expr(b));
        self.env.pop();
        v
    }

    // ---- calls -------------------------------------------------------------------------------

    fn call(&mut self, n: Node<'t>) -> Val<'t> {
        let ctx = self.ctx;
        if let Some(m) = method_call(ctx, n) {
            return self.method(n, m);
        }
        let args = call_args(n);
        let Some(mut f) = n.child_by_field_name("function") else { return Val::Clean };
        if f.kind() == "generic_function" {
            f = f.child_by_field_name("function").unwrap_or(f);
        }
        if !matches!(f.kind(), "identifier" | "scoped_identifier")
            || (f.kind() == "identifier" && self.lookup(ctx.text(f)).is_some())
        {
            self.expr(f);
            for a in &args {
                self.expr(*a);
            }
            return Val::Clean;
        }
        let vals: Vec<Val<'t>> = args.iter().map(|a| self.expr(*a)).collect();
        let paths = self.facts.paths(ctx, &path_text(ctx, f));
        for p in &paths {
            if let Some(v) = self.path_call(n, p, &args, &vals) {
                return v;
            }
        }
        Val::Clean
    }

    /// A call of a known function; `None` when unknown.
    fn path_call(&mut self, n: Node<'t>, p: &str, args: &[Node<'t>], vals: &[Val<'t>]) -> Option<Val<'t>> {
        let ctx = self.ctx;
        let arg = |i: usize| vals.get(i).copied().unwrap_or(Val::Clean);
        let sink = |w: &mut Self, kind: u8, i: usize| {
            if let Some(a) = args.get(i) {
                w.found(kind, span(strip_parens(*a)), arg(i));
            }
        };
        let (krate, rest) = p.split_once("::").unwrap_or((p, ""));
        let last = last_segment(p);
        match p {
            "std::env::args" | "std::env::args_os" => {
                return Some(Val::Taint(Taint { bits: ARGS, container: true, wrapper: false, ty: None, src: span(n) }));
            }
            "std::option::Option::Some"
            | "std::result::Result::Ok"
            | "std::boxed::Box::new"
            | "std::sync::Arc::new"
            | "std::rc::Rc::new"
            | "std::convert::identity"
            | "std::borrow::Cow::Borrowed"
            | "std::borrow::Cow::Owned" => return Some(arg(0)),
            "std::string::String::from"
            | "std::string::String::from_utf8"
            | "std::string::String::from_utf8_lossy"
            | "std::str::from_utf8"
            | "std::path::PathBuf::from"
            | "std::path::Path::new"
            | "std::ffi::OsStr::new"
            | "std::ffi::OsString::from"
            | "std::borrow::Cow::from"
            | "std::convert::Into::into"
            | "std::string::ToString::to_string"
            | "url::Url::parse"
            | "reqwest::Url::parse" => return Some(val(scalar(arg(0).taint()))),
            _ => {}
        }
        if p.ends_with("Body::from") || p.ends_with("Full::new") || p.ends_with("Full::from") {
            return Some(val(scalar(arg(0).taint())));
        }
        // SQL.
        if krate == "sqlx" {
            match rest {
                "query" | "query_as" | "query_scalar" | "query_with" | "query_as_with" | "query_scalar_with"
                | "raw_sql" => {
                    sink(self, SQL, 0);
                    return Some(Val::Clean);
                }
                "QueryBuilder::new" | "query_builder::QueryBuilder::new" => {
                    sink(self, SQL, 0);
                    return Some(Val::SqlBuilder);
                }
                _ => {}
            }
        }
        if krate == "diesel" && (last == "sql_query" || p.ends_with("dsl::sql")) {
            sink(self, SQL, 0);
            return Some(Val::Clean);
        }
        if krate == "sea_orm" && matches!(rest, "Statement::from_string" | "Statement::from_sql_and_values") {
            sink(self, SQL, 1);
            return Some(Val::Clean);
        }
        // OS commands.
        if matches!(krate, "std" | "tokio" | "async_process" | "async_std" | "smol")
            && p.ends_with("process::Command::new")
        {
            let prog = args.first().copied();
            if prog.and_then(|a| str_lit(ctx, a)).is_some_and(|s| listed(SHELLS, s.as_str())) {
                return Some(Val::Cmd(Cmd::Shell));
            }
            sink(self, CMD, 0);
            return Some(Val::Cmd(Cmd::Prog));
        }
        // Files.
        let fs = ["std::fs::", "tokio::fs::", "async_std::fs::", "fs_err::", "fs_err::tokio::"]
            .iter()
            .find_map(|pre| p.strip_prefix(pre));
        if let Some(f) = fs {
            match f {
                "read" | "read_to_string" | "write" | "remove_file" | "remove_dir" | "remove_dir_all" | "read_dir"
                | "create_dir" | "create_dir_all" | "File::open" | "File::create" | "File::create_new" => {
                    sink(self, PATH, 0);
                    return Some(Val::Clean);
                }
                "copy" | "rename" | "hard_link" => {
                    sink(self, PATH, 0);
                    sink(self, PATH, 1);
                    return Some(Val::Clean);
                }
                "OpenOptions::new" | "File::options" => return Some(Val::Opener),
                _ => {}
            }
        }
        if matches!(
            p,
            "actix_files::NamedFile::open"
                | "actix_files::NamedFile::open_async"
                | "rocket::fs::NamedFile::open"
                | "rocket::response::NamedFile::open"
                | "tower_http::services::ServeFile::new"
        ) {
            sink(self, PATH, 0);
            return Some(Val::Clean);
        }
        // Redirects.
        if matches!(
            p,
            "axum::response::Redirect::to"
                | "axum::response::Redirect::temporary"
                | "axum::response::Redirect::permanent"
                | "axum::response::Redirect::see_other"
        ) || (p.starts_with("rocket::response::Redirect::")
            && matches!(last, "to" | "found" | "moved" | "temporary" | "permanent" | "see_other"))
            || p == "actix_web::web::Redirect::to"
        {
            sink(self, REDIRECT, 0);
            return Some(Val::Clean);
        }
        // Server-side requests.
        match (krate, rest) {
            ("reqwest", "get" | "blocking::get") => {
                sink(self, SSRF, 0);
                return Some(Val::Clean);
            }
            (
                "ureq" | "surf" | "isahc" | "attohttpc" | "minreq",
                "get" | "post" | "put" | "delete" | "head" | "patch" | "options" | "get_async" | "post_async",
            ) => {
                sink(self, SSRF, 0);
                return Some(Val::Clean);
            }
            ("ureq", "request") => {
                sink(self, SSRF, 1);
                return Some(Val::Clean);
            }
            ("reqwest", r)
                if r.starts_with("Client::")
                    || r.starts_with("blocking::Client::")
                    || r.starts_with("ClientBuilder::") =>
            {
                return Some(Val::Client);
            }
            (
                "ureq",
                "agent" | "Agent::new" | "Agent::new_with_defaults" | "Agent::new_with_config" | "AgentBuilder::new",
            )
            | ("awc", "Client::new" | "Client::default" | "Client::builder")
            | ("surf", "client" | "Client::new")
            | ("isahc", "HttpClient::new" | "HttpClient::builder") => return Some(Val::Client),
            _ => {}
        }
        // Responses.
        if matches!(
            p,
            "axum::response::Html"
                | "axum::response::Html::from"
                | "rocket::response::content::RawHtml"
                | "rocket::response::content::Html"
                | "warp::reply::html"
        ) {
            sink(self, XSS, 0);
            return Some(Val::Clean);
        }
        if p.starts_with("actix_web::HttpResponse::")
            || p == "actix_web::HttpResponseBuilder::new"
            || (matches!(krate, "http" | "axum" | "hyper") && p.ends_with("Response::builder"))
        {
            return Some(Val::Resp(false));
        }
        None
    }

    fn method(&mut self, n: Node<'t>, m: MethodCall<'t>) -> Val<'t> {
        let ctx = self.ctx;
        let recv = self.expr(m.receiver);
        // `Command::new("sh").args(["-c", script])`: arguments one by one.
        if let Val::Cmd(st) = recv
            && m.name == "args"
            && let Some(a) = m.args.first()
        {
            let st = self.cmd_args(st, *a);
            self.update_builder(m.receiver, Val::Cmd(st));
            return Val::Cmd(st);
        }
        let mut vals = Vec::with_capacity(m.args.len());
        let mut closure_out: Option<Taint<'t>> = None;
        for a in &m.args {
            if a.kind() == "closure_expression" {
                let p = if listed(CLOSURE_SEES_RECV, m.name) { val(scalar(recv.taint())) } else { Val::Clean };
                closure_out = union(closure_out, self.closure(*a, p).taint());
                vals.push(Val::Clean);
            } else {
                vals.push(self.expr(*a));
            }
        }
        let arg = |i: usize| vals.get(i).copied().unwrap_or(Val::Clean);
        self.location_header(&m, &vals);
        match recv {
            Val::Req(src) => return self.request(n, m.name, src),
            Val::Client => {
                let i = match m.name {
                    "get" | "post" | "put" | "delete" | "patch" | "head" => 0,
                    "request" => 1,
                    n if listed(IDENTITY, n) => return recv,
                    _ => return Val::Clean,
                };
                if let Some(a) = m.args.get(i) {
                    self.found(SSRF, span(strip_parens(*a)), arg(i));
                }
                return Val::Clean;
            }
            Val::Cmd(st) => {
                let st = match m.name {
                    "arg" => match m.args.first() {
                        Some(a) => self.cmd_step(st, *a, arg(0)),
                        None => st,
                    },
                    "output" | "spawn" | "status" | "exec" | "wait" | "wait_with_output" => return Val::Clean,
                    _ => st,
                };
                self.update_builder(m.receiver, Val::Cmd(st));
                return Val::Cmd(st);
            }
            Val::Resp(html) => {
                let html = html
                    || match m.name {
                        "content_type" => m.args.first().is_some_and(|a| is_html(ctx, *a)),
                        "insert_header" | "append_header" => m.args.first().is_some_and(|a| {
                            let a = strip_parens(*a);
                            if a.kind() == "tuple_expression" {
                                let es = named(a);
                                es.len() == 2 && is_header(ctx, es[0], "content-type") && is_html(ctx, es[1])
                            } else {
                                is_html(ctx, a)
                            }
                        }),
                        "header" => {
                            m.args.len() == 2 && is_header(ctx, m.args[0], "content-type") && is_html(ctx, m.args[1])
                        }
                        _ => false,
                    };
                return match m.name {
                    "body" | "streaming" => {
                        if html && let Some(a) = m.args.first() {
                            self.found(XSS, span(strip_parens(*a)), arg(0));
                        }
                        Val::Clean
                    }
                    "finish" | "json" | "ok" => Val::Clean,
                    _ => {
                        self.update_builder(m.receiver, Val::Resp(html));
                        Val::Resp(html)
                    }
                };
            }
            Val::Opener => {
                if m.name == "open"
                    && let Some(a) = m.args.first()
                {
                    self.found(PATH, span(strip_parens(*a)), arg(0));
                    return Val::Clean;
                }
                return recv;
            }
            Val::SqlBuilder => {
                if m.name == "push"
                    && let Some(a) = m.args.first()
                {
                    self.found(SQL, span(strip_parens(*a)), arg(0));
                }
                return if m.name == "build" { Val::Clean } else { recv };
            }
            _ => {}
        }
        // SQL methods on any receiver, in files using a SQL crate.
        if self.facts.sql
            && listed(SQL_METHODS, m.name)
            && let Some(a) = m.args.first()
        {
            self.found(SQL, span(strip_parens(*a)), arg(0));
        }
        // Appending to a string or path.
        if matches!(m.name, "push_str" | "push" | "insert_str" | "extend" | "extend_from_slice" | "write_str") {
            let t = vals.iter().fold(None, |acc, v| union(acc, v.taint()));
            if t.is_some()
                && let Some(name) = self.assignable(m.receiver)
            {
                let cur = recv.taint();
                let t = union(cur, t).map(|t| Taint { container: cur.is_some_and(|c| c.container), ..t });
                self.assign(name, val(t));
            }
            return Val::Clean;
        }
        let turbofish_url = m.turbofish.is_some_and(|t| {
            type_args(t).first().is_some_and(|a| matches!(last_segment(&path_text(ctx, *a)), "Url" | "Uri"))
        });
        let args: Vec<Option<Taint<'t>>> = vals.iter().map(|v| v.taint()).collect();
        let fn_arg = m.args.first().filter(|a| matches!(a.kind(), "scoped_identifier" | "identifier"));
        let v = self.transfer(m.name, recv, &args, turbofish_url || self.url_ctx, closure_out);
        // `opt.map(String::as_str)`, `iter.map(ToString::to_string)`.
        if matches!(v, Val::Clean)
            && listed(MAPPERS, m.name)
            && fn_arg.is_some_and(|f| {
                let l = last_segment(ctx.text(*f));
                listed(IDENTITY, l) || listed(TO_SCALAR, l) || l == "from"
            })
        {
            return recv;
        }
        v
    }

    /// Value of `recv.name(args)` from the values of the receiver and arguments.
    fn transfer(
        &self,
        name: &str,
        recv: Val<'t>,
        args: &[Option<Taint<'t>>],
        url: bool,
        closure_out: Option<Taint<'t>>,
    ) -> Val<'t> {
        let a = |i: usize| args.get(i).copied().flatten();
        if recv.is_role() {
            return if listed(IDENTITY, name) { recv } else { Val::Clean };
        }
        let t = recv.taint();
        let keep = |x: Option<Taint<'t>>| {
            x.map(|x| Taint { container: t.is_some_and(|t| t.container), wrapper: false, ty: None, ..x })
        };
        let v = match name {
            n if listed(MAPPERS, n) => {
                let out = if n.starts_with("map_or") { union(a(0), closure_out) } else { closure_out };
                keep(out)
            }
            "unwrap_or_else" | "or_else" => union(t, closure_out),
            "unwrap_or" | "or" | "map_err" => match (t, a(0)) {
                (Some(t), x) => Some(Taint { bits: t.bits | x.map_or(0, |x| x.bits), ..t }),
                (None, x) => scalar(x),
            },
            "into_inner" => t.map(|t| Taint { wrapper: false, ..t }),
            n if listed(IDENTITY, n) => t,
            "replace" | "replacen" => union(scalar(t), a(1)),
            "join" => union(scalar(t), a(0)),
            n if listed(TO_SCALAR, n) => scalar(t),
            n if listed(TO_PARTS, n) => t.map(|t| Taint { container: true, wrapper: false, ty: None, ..t }),
            "file_name" | "file_stem" | "extension" => without(scalar(t), PATH),
            "path" => without(scalar(t), REDIRECT),
            "parse" if url => scalar(t),
            _ => None,
        };
        val(v)
    }

    /// Request data read through an `HttpRequest`.
    fn request(&self, n: Node<'t>, name: &str, src: Span) -> Val<'t> {
        let s = |container| Some(Taint { bits: HTTP, container, wrapper: false, ty: None, src: span(n) });
        val(match name {
            "match_info" | "headers" | "cookies" => s(true),
            "query_string" | "uri" | "cookie" | "full_url" => s(false),
            "path" => without(s(false), REDIRECT),
            "clone" | "as_ref" | "borrow" => return Val::Req(src),
            _ => None,
        })
    }

    /// `Location` headers set from tainted data.
    fn location_header(&mut self, m: &MethodCall<'t>, vals: &[Val<'t>]) {
        let ctx = self.ctx;
        match m.name {
            "insert_header" | "append_header" if m.args.len() == 1 => {
                let a = strip_parens(m.args[0]);
                if a.kind() == "tuple_expression" {
                    let es = named(a);
                    if es.len() == 2 && is_header(ctx, es[0], "location") {
                        let v = self.expr(es[1]);
                        self.found(REDIRECT, span(strip_parens(es[1])), v);
                    }
                }
            }
            "header" | "insert_header" | "append_header"
                if m.args.len() == 2 && is_header(ctx, m.args[0], "location") =>
            {
                self.found(REDIRECT, span(strip_parens(m.args[1])), vals[1]);
            }
            _ => {}
        }
    }

    /// `cmd.args(...)` one argument at a time (arrays, `vec![]`).
    fn cmd_args(&mut self, mut st: Cmd, a: Node<'t>) -> Cmd {
        let ctx = self.ctx;
        let mut a = strip_parens(a);
        while a.kind() == "reference_expression" {
            match a.child_by_field_name("value") {
                Some(v) => a = strip_parens(v),
                None => break,
            }
        }
        match a.kind() {
            "array_expression" => {
                for e in named(a) {
                    let v = self.expr(e);
                    st = self.cmd_step(st, e, v);
                }
            }
            "macro_invocation" if macro_name(ctx, a) == Some("vec") => {
                let Some(tt) = named(a).into_iter().rfind(|c| c.kind() == "token_tree") else { return st };
                for g in self.groups(tt) {
                    let lit = (g.len() == 1).then(|| string_value(ctx, g[0])).flatten();
                    st = match (st, lit) {
                        (Cmd::Shell, Some(f)) if listed(SHELL_FLAGS, f.as_str()) => Cmd::Flag,
                        (Cmd::Shell, Some(f)) if f.starts_with('-') => Cmd::Shell,
                        (Cmd::Flag, _) => {
                            let t = val(self.tokens(&g));
                            let s = Span::new(g[0].start_byte() as u32, g[g.len() - 1].end_byte() as u32);
                            self.found(SHELL, s, t);
                            Cmd::Prog
                        }
                        _ => Cmd::Prog,
                    };
                }
            }
            _ => {
                self.expr(a);
            }
        }
        st
    }

    fn cmd_step(&mut self, st: Cmd, a: Node<'t>, v: Val<'t>) -> Cmd {
        let lit = str_lit(self.ctx, a);
        match st {
            Cmd::Shell => match lit {
                Some(f) if listed(SHELL_FLAGS, f.as_str()) => Cmd::Flag,
                Some(f) if f.starts_with('-') => Cmd::Shell,
                _ => Cmd::Prog,
            },
            Cmd::Flag => {
                self.found(SHELL, span(strip_parens(a)), v);
                Cmd::Prog
            }
            Cmd::Prog => Cmd::Prog,
        }
    }

    /// After a builder method on `x` or `x.m(..)`, `x` holds the new builder state.
    fn update_builder(&mut self, recv: Node<'t>, v: Val<'t>) {
        let ctx = self.ctx;
        let mut r = strip_parens(recv);
        loop {
            match r.kind() {
                "reference_expression" => match r.child_by_field_name("value") {
                    Some(x) => r = strip_parens(x),
                    None => return,
                },
                "call_expression" => match method_call(ctx, r) {
                    Some(m) => r = strip_parens(m.receiver),
                    None => return,
                },
                "identifier" => {
                    let name = ctx.text(r);
                    if self.lookup(name).is_some_and(|old| old.is_role()) {
                        self.assign(name, v);
                    }
                    return;
                }
                _ => return,
            }
        }
    }

    /// The variable a mutating method changes (`s.push_str(..)`, `(&mut s).push(..)`).
    fn assignable(&self, recv: Node<'t>) -> Option<&'t str> {
        let mut r = strip_parens(recv);
        while matches!(r.kind(), "reference_expression") {
            r = strip_parens(r.child_by_field_name("value")?);
        }
        matches!(r.kind(), "identifier" | "field_expression").then(|| self.ctx.text(r))
    }

    fn found(&mut self, kind: u8, at: Span, v: Val<'t>) {
        if let Val::Taint(t) = v
            && t.bits & kind != 0
            && !t.container
        {
            self.out.push(Finding { kind, sink: at, src: t.src });
        }
    }

    // ---- macros ------------------------------------------------------------------------------

    fn macro_(&mut self, n: Node<'t>) -> Val<'t> {
        let ctx = self.ctx;
        let Some(name) = macro_name(ctx, n) else { return Val::Clean };
        let Some(tt) = named(n).into_iter().rfind(|c| c.kind() == "token_tree") else { return Val::Clean };
        match name {
            "format" | "format_args" => val(self.format(&self.groups(tt), 0)),
            "write" | "writeln" => {
                let groups = self.groups(tt);
                if let Some(t) = self.format(&groups, 1)
                    && let Some(target) = groups.first()
                    && let Some(id) = target.iter().find(|t| t.kind() == "identifier")
                {
                    let name = ctx.text(*id);
                    let cur = self.lookup(name).and_then(|v| v.taint());
                    self.assign(name, val(union(cur, Some(t))));
                }
                Val::Clean
            }
            "vec" => {
                let t = self.groups(tt).iter().fold(None, |acc, g| union(acc, self.tokens(g)));
                val(t.map(|t| Taint { container: true, ..t }))
            }
            _ => Val::Clean,
        }
    }

    /// Comma-separated token groups of a macro's token tree (delimiters excluded).
    fn groups(&self, tt: Node<'t>) -> Vec<Vec<Node<'t>>> {
        let mut out = vec![Vec::new()];
        let mut c = tt.walk();
        let kids: Vec<Node<'t>> = tt.children(&mut c).collect();
        let inner = kids.get(1..kids.len().saturating_sub(1)).unwrap_or_default();
        for k in inner {
            match k.kind() {
                "," | ";" => out.push(Vec::new()),
                "line_comment" | "block_comment" => {}
                _ => out.last_mut().unwrap().push(*k),
            }
        }
        out.retain(|g| !g.is_empty());
        out
    }

    /// Taint of a `format!`-like call: the format string's captures and the arguments after it.
    fn format(&self, groups: &[Vec<Node<'t>>], fi: usize) -> Option<Taint<'t>> {
        let ctx = self.ctx;
        let fmt = groups.get(fi)?;
        let s = (fmt.len() == 1).then(|| string_value(ctx, fmt[0])).flatten()?;
        let mut t = None;
        for name in inline_captures(&s) {
            t = union(t, self.lookup(name).and_then(|v| v.taint()));
        }
        for g in &groups[fi + 1..] {
            t = union(t, self.tokens(g));
        }
        if safe_url_prefix(&s[..s.find('{').unwrap_or(s.len())]) { without(t, REDIRECT | SSRF) } else { t }
    }

    /// Taint of a macro argument from its tokens: `x`, `&x`, `name = x`, `x.f`, `x.m(..)`,
    /// `x[i]`, `x?`. Anything else is clean.
    fn tokens(&self, toks: &[Node<'t>]) -> Option<Taint<'t>> {
        let ctx = self.ctx;
        let mut i = 0;
        if toks.len() > 2 && toks[0].kind() == "identifier" && toks[1].kind() == "=" {
            i = 2;
        }
        while toks.get(i).is_some_and(|t| matches!(t.kind(), "&" | "*" | "mutable_specifier" | "mut")) {
            i += 1;
        }
        let first = toks.get(i)?;
        if first.kind() != "identifier" {
            return None;
        }
        let mut v = self.lookup(ctx.text(*first)).unwrap_or(Val::Clean);
        // A field path cleaned by a check (`p.name`).
        if toks.get(i + 1).is_some_and(|t| t.kind() == ".")
            && let Some(f) = toks.get(i + 2)
            && f.kind() == "identifier"
            && toks.get(i + 3).is_none_or(|t| t.kind() != "token_tree")
            && let Some(fv) = self.lookup(&format!("{}.{}", ctx.text(*first), ctx.text(*f)))
        {
            v = fv;
            i += 2;
        }
        i += 1;
        while i < toks.len() {
            match toks[i].kind() {
                "." => {
                    let name_tok = toks.get(i + 1)?;
                    if !matches!(name_tok.kind(), "identifier" | "integer_literal") {
                        return None;
                    }
                    let name = ctx.text(*name_tok);
                    if let Some(tt) = toks.get(i + 2)
                        && tt.kind() == "token_tree"
                        && ctx.text(*tt).starts_with('(')
                    {
                        let args: Vec<Option<Taint<'t>>> = self.groups(*tt).iter().map(|g| self.tokens(g)).collect();
                        v = self.transfer(name, v, &args, false, None);
                        i += 3;
                    } else {
                        v = self.field(v, name);
                        i += 2;
                    }
                }
                "?" => i += 1,
                "token_tree" if ctx.text(toks[i]).starts_with('[') => {
                    v = val(scalar(v.taint()));
                    i += 1;
                }
                _ => return None,
            }
        }
        v.taint()
    }
}

/// A match arm pattern made of literals only (`"a" | "b"`, `Some("a")`).
fn literal_pattern(ctx: &Ctx<'_>, p: Node<'_>) -> bool {
    match p.kind() {
        "string_literal" | "raw_string_literal" | "char_literal" | "integer_literal" | "boolean_literal" => true,
        "or_pattern" => named(p).iter().all(|a| literal_pattern(ctx, *a)),
        "tuple_struct_pattern" => {
            let ty = p.child_by_field_name("type");
            ty.is_some_and(|t| ctx.text(t) == "Some")
                && named(p).iter().filter(|c| Some(**c) != ty).all(|a| literal_pattern(ctx, *a))
        }
        _ => false,
    }
}

/// A header name: the literal (any case) or a constant named like it (`header::LOCATION`).
fn is_header(ctx: &Ctx<'_>, n: Node<'_>, name: &str) -> bool {
    if let Some(s) = str_lit(ctx, n) {
        return s.eq_ignore_ascii_case(name);
    }
    let n = strip_parens(n);
    matches!(n.kind(), "identifier" | "scoped_identifier")
        && last_segment(ctx.text(n)).eq_ignore_ascii_case(&name.replace('-', "_"))
}

/// An HTML content type: `"text/html; charset=utf-8"`, `ContentType::html()`, `mime::TEXT_HTML`.
fn is_html(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    if let Some(s) = str_lit(ctx, n) {
        return s.to_ascii_lowercase().contains("html");
    }
    let t = ctx.text(n);
    t.ends_with("html()") || t.contains("TEXT_HTML")
}

/// SQL execution methods whose first argument is the query.
const SQL_METHODS: &str = "execute query query_one query_opt query_raw simple_query batch_execute prepare prepare_cached \
    query_row query_map query_and_then query_row_and_then execute_batch execute_many fetch fetch_all \
    fetch_one fetch_optional fetch_many query_drop query_first query_iter exec_drop exec_first \
    exec_iter exec_map";

#[cfg(test)]
mod tests {
    use super::{inline_captures, safe_url_prefix};

    #[test]
    fn prefixes() {
        assert!(safe_url_prefix("/login?next="));
        assert!(safe_url_prefix("https://api.example.com/v1/"));
        assert!(safe_url_prefix("page?id="));
        assert!(!safe_url_prefix("/"));
        assert!(!safe_url_prefix(""));
        assert!(!safe_url_prefix("https://"));
        assert!(!safe_url_prefix("http://example.com"));
        assert!(!safe_url_prefix("//"));
        assert!(!safe_url_prefix("javascript:"));
    }

    #[test]
    fn captures() {
        assert_eq!(inline_captures("a {x} {{y}} {z:?} {0} {} {w:>8}"), vec!["x", "z", "w"]);
    }
}
