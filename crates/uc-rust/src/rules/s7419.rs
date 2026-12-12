//! I/O buffers should be processed entirely (`clippy::unused_io_amount`).
//!
//! `read`, `write`, `read_vectored` and `write_vectored` of `std::io::Read`/`Write` (or, awaited,
//! of the tokio/futures async extension traits) whose byte count is dropped: as a statement
//! (through `?`, `unwrap`-like calls, `ok()`, `is_ok()`... and `.await`), or matched with
//! `if let Ok(_)` / `match { Ok(_) => .., Err(_) => .. }` at the end of a block. The receiver must
//! evidently be an I/O type (`File`, `TcpStream`, `io::stdout()`...) or bounded by the trait
//! (`W: io::Write`, `impl Read`, `dyn Write`). Like Clippy, `impl Read`/`impl Write` blocks are
//! skipped.
use crate::helpers_api::{evident_type, method_name, semi_statements_and_tail};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const SYNC_READERS: &[&str] = &[
    "std::fs::File",
    "std::net::TcpStream",
    "std::os::unix::net::UnixStream",
    "std::io::Stdin",
    "std::io::StdinLock",
    "std::io::BufReader",
    "std::io::Cursor",
    "std::io::Empty",
    "std::process::ChildStdout",
    "std::process::ChildStderr",
];
const SYNC_WRITERS: &[&str] = &[
    "std::fs::File",
    "std::net::TcpStream",
    "std::os::unix::net::UnixStream",
    "std::io::Stdout",
    "std::io::Stderr",
    "std::io::StdoutLock",
    "std::io::StderrLock",
    "std::io::BufWriter",
    "std::io::LineWriter",
    "std::io::Cursor",
    "std::io::Sink",
    "std::process::ChildStdin",
];
const ASYNC_TYPES: &[&str] = &["tokio::fs::File", "tokio::net::TcpStream", "tokio::net::UnixStream"];
const ASYNC_READ_TRAITS: &[&str] = &[
    "tokio::io::AsyncRead",
    "tokio::io::AsyncBufRead",
    "futures::io::AsyncRead",
    "futures::AsyncRead",
    "futures_io::AsyncRead",
];
const ASYNC_WRITE_TRAITS: &[&str] =
    &["tokio::io::AsyncWrite", "futures::io::AsyncWrite", "futures::AsyncWrite", "futures_io::AsyncWrite"];

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["block"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        for (e, tail) in semi_statements_and_tail(node) {
            match e.kind() {
                "if_expression" => {
                    if let Some(cond) = e.child_by_field_name("condition")
                        && cond.kind() == "let_condition"
                        && cond.child_by_field_name("pattern").is_some_and(|p| is_ok_wild(ctx, p))
                        && cond.child_by_field_name("value").is_some_and(|v| io_call(ctx, v))
                        && !in_io_impl(ctx, node)
                    {
                        ctx.report(cond, message("S7419"));
                    }
                }
                "match_expression" => {
                    let Some(value) = e.child_by_field_name("value") else { continue };
                    let Some(body) = e.child_by_field_name("body") else { continue };
                    let arms: Vec<Nd<'_>> = named(body).into_iter().filter(|a| a.kind() == "match_arm").collect();
                    if let [a, b] = arms[..]
                        && ((ok_arm(ctx, a) && err_arm(ctx, b)) || (ok_arm(ctx, b) && err_arm(ctx, a)))
                        && io_call(ctx, value)
                        && !in_io_impl(ctx, node)
                    {
                        ctx.report(value, message("S7419"));
                    }
                }
                _ if !tail && io_call(ctx, e) && !in_io_impl(ctx, node) => ctx.report(e, message("S7419")),
                _ => {}
            }
        }
    }
}

/// Inside an `impl Read for T` or `impl Write for T`: the author knows better.
fn in_io_impl(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    ctx.enclosing_fn_item(n)
        .and_then(|f| enclosing_impl(ctx, f))
        .and_then(|(_, tr)| tr)
        .is_some_and(|tr| matches!(last_segment(&path_text(ctx, tr)), "Read" | "Write"))
}

/// Whether `e` is an I/O read or write whose amount is dropped: Clippy's `?` (one level),
/// `unwrap`-like calls and `.await` peeling, in that order.
fn io_call(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    let mut e = strip_parens(e);
    match e.kind() {
        "try_expression" => match first_named(e) {
            Some(i) => e = strip_parens(i),
            None => return false,
        },
        // A bare `.await` statement is a `match` in HIR that Clippy unpacks too far.
        "await_expression" | "match_expression" => return false,
        _ => {}
    }
    while matches!(
        method_name(ctx, e),
        Some("unwrap" | "expect" | "unwrap_or" | "unwrap_or_else" | "ok" | "is_ok" | "is_err" | "or_else" | "or")
    ) {
        match method_call(ctx, e) {
            Some(m) => e = strip_parens(m.receiver),
            None => return false,
        }
    }
    let awaited = e.kind() == "await_expression";
    if awaited {
        match first_named(e) {
            Some(i) => e = strip_parens(i),
            None => return false,
        }
    }
    let read = match method_name(ctx, e) {
        Some("read" | "read_vectored") => true,
        Some("write" | "write_vectored") => false,
        _ => return false,
    };
    let Some(m) = method_call(ctx, e) else { return false };
    if m.args.len() != 1 {
        return false;
    }
    let Some(t) = evident_type(ctx, m.receiver) else { return false };
    if awaited {
        t.is(ASYNC_TYPES) || t.bound_by(if read { ASYNC_READ_TRAITS } else { ASYNC_WRITE_TRAITS })
    } else if read {
        t.is(SYNC_READERS) || t.bound_by(&["std::io::Read", "std::io::BufRead"])
    } else {
        t.is(SYNC_WRITERS) || t.bound_by(&["std::io::Write"])
    }
}

/// `Ok(_)` or `Ok(..)`.
fn is_ok_wild(ctx: &Ctx<'_>, p: Nd<'_>) -> bool {
    let p = if p.kind() == "match_pattern" { first_named(p).unwrap_or(p) } else { p };
    match variant_fields(ctx, p, "Ok") {
        Some(fields) => fields.is_empty() || fields == ["_"] || fields == [".."],
        None => false,
    }
}

/// Texts of the fields of a tuple-struct pattern of this `Result` variant.
fn variant_fields<'t>(ctx: &Ctx<'t>, p: Nd<'t>, variant: &str) -> Option<Vec<&'t str>> {
    if p.kind() != "tuple_struct_pattern" {
        return None;
    }
    let ty = p.child_by_field_name("type")?;
    let path = path_text(ctx, ty);
    if !(path == variant
        || path == format!("Result::{variant}")
        || path.ends_with(&format!("result::Result::{variant}")))
    {
        return None;
    }
    let mut c = p.walk();
    let fields = p
        .children(&mut c)
        .filter(|ch| ch.id() != ty.id() && !matches!(ch.kind(), "(" | ")" | ",") && !is_trivia(*ch))
        .map(|ch| ctx.text(ch))
        .collect();
    Some(fields)
}

/// The pattern of a match arm without guard whose body doesn't panic.
fn arm_pattern<'t>(ctx: &Ctx<'t>, arm: Nd<'t>) -> Option<Nd<'t>> {
    let mp = arm.child_by_field_name("pattern")?;
    if mp.child_by_field_name("condition").is_some() {
        return None;
    }
    let body = arm.child_by_field_name("value")?;
    if panics(ctx, body) {
        return None;
    }
    first_named(mp)
}

fn ok_arm(ctx: &Ctx<'_>, arm: Nd<'_>) -> bool {
    arm_pattern(ctx, arm).is_some_and(|p| is_ok_wild(ctx, p))
}

/// `Err(x)`: any single field.
fn err_arm(ctx: &Ctx<'_>, arm: Nd<'_>) -> bool {
    arm_pattern(ctx, arm).and_then(|p| variant_fields(ctx, p, "Err")).is_some_and(|f| f.len() == 1)
}

/// `panic!(..)` or `unreachable!(..)`, possibly as the only expression of blocks.
fn panics(ctx: &Ctx<'_>, mut e: Nd<'_>) -> bool {
    loop {
        e = strip_parens(e);
        if e.kind() == "block" {
            let items = block_items(e);
            match (items.as_slice(), block_tail(e)) {
                ([only], Some(t)) if *only == t => e = t,
                _ => return false,
            }
            continue;
        }
        return matches!(macro_name(ctx, e), Some("panic" | "unreachable"));
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn unused_io_amount() {
        check(
            "S7419",
            r#"
use std::io::{self, Read, Write};
use std::fs::File;

fn a<W: Write>(w: &mut W) -> io::Result<()> {
    w.write(b"foo")?; // Noncompliant {{Process the entire buffer with `write_all(&buffer)` or `read_exact(&buffer)`.}}
    w.write(b"foo").unwrap(); // Noncompliant
    w.write(b"foo").expect("x"); // Noncompliant
    w.write(b"foo").ok(); // Noncompliant
    w.write(b"foo").is_ok(); // Noncompliant
    w.write(b"foo"); // Noncompliant
    w.write(b"x").unwrap_or(0); // Noncompliant
    w.write_vectored(&[])?; // Noncompliant
    let _ = w.write(b"foo");
    let n = w.write(b"foo")?;
    w.write(b"foo").map_err(|e| e)?;
    w.write(b"x")?.to_string();
    w.write_all(b"foo")?;
    w.flush()?;
    if let Ok(_) = w.write(b"x") {} // not at the end of the block: Clippy doesn't look
    match w.write(b"x") { Ok(_) => {}, Err(e) => {} }
    Ok(())
}
fn b(r: &mut impl Read) -> io::Result<()> {
    let mut buf = [0u8; 4];
    r.read(&mut buf)?; // Noncompliant
    r.read_exact(&mut buf)?;
    if let Ok(_) = r.read(&mut buf) {} // Noncompliant
}
fn c() -> io::Result<()> {
    let mut f = File::create("x")?;
    f.write(b"x")?; // Noncompliant
    io::stdout().write(b"x")?; // Noncompliant
    io::stdout().lock().write(b"x")?; // Noncompliant
    Ok(())
}
fn d(w: &mut dyn Write) {
    match w.write(b"x") { Ok(_) => {}, Err(e) => {} } // Noncompliant
}
fn e(w: &mut dyn Write) {
    match w.write(b"x") { Ok(_) => {}, Err(e) => panic!("{e}") }
}
fn g(w: Box<dyn io::Write + Send>) {
    if true {
        w.write(b"x").unwrap(); // Noncompliant
    }
    let c = || { w.write(b"x").unwrap(); }; // Noncompliant
    let d = |w: &mut dyn Write| w.write(b"x").unwrap();
    match w.write(b"x") { Ok(n) => {}, Err(e) => {} }
}
fn h<T>(t: &mut T) where T: Write {
    t.write(b"x").unwrap(); // Noncompliant
}
struct S<W> { w: W, f: File }
impl<W: Write> S<W> {
    fn s(&mut self) {
        self.w.write(b"x").unwrap(); // Noncompliant
        self.f.write(b"x").unwrap(); // Noncompliant
    }
}
impl Write for S<Vec<u8>> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> { self.f.write(b)?; Ok(0) }
    fn flush(&mut self) -> io::Result<()> { io::stdout().write(b"")?; Ok(()) }
}
async fn t(mut s: tokio::net::TcpStream, w: &mut (impl tokio::io::AsyncWrite + Unpin)) -> io::Result<()> {
    s.write(b"x").await?; // Noncompliant
    w.write(b"x").await.unwrap(); // Noncompliant
    w.write(b"x").await;
    Ok(())
}

fn unknown(x: &mut Foo, l: &std::sync::RwLock<u8>, p: *mut u8) {
    x.write(b"x").unwrap(); // unknown type
    x.read(&mut buf).unwrap();
    l.write().unwrap();
    unsafe { p.write(1); }
}
fn not_io<W: std::fmt::Write>(w: &mut W, m: &mut std::mem::MaybeUninit<u8>) {
    m.write(1);
}
"#,
        );
        // `Write` from a glob import of the I/O prelude; `fmt::Write` has no `write`.
        check(
            "S7419",
            r#"
use std::io::prelude::*;
fn f<W: Write>(w: &mut W) {
    w.write(b"x").unwrap(); // Noncompliant
}
"#,
        );
        check("S7419", "fn f<W: Write>(w: &mut W) { w.write(b\"x\").unwrap(); }\n");
    }
}
