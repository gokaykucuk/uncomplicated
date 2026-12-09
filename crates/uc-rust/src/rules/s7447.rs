//! File open options should be consistent (`clippy::nonsensical_open_options`).
//!
//! A builder chain from `OpenOptions::new()` or `File::options()` (std or tokio) ending in
//! `.open(path)`: an option set more than once (reported on each repetition), `read(true)` with
//! `truncate(true)` and without `write(true)`, or `append(true)` with `truncate(true)` (reported
//! on the chain). Chains through a variable or an unknown method are not checked.
use crate::helpers_api::method_name;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const STARTS: &[&str] =
    &["std::fs::OpenOptions::new", "std::fs::File::options", "tokio::fs::OpenOptions::new", "tokio::fs::File::options"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arg {
    Set(bool),
    Unknown,
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if method_name(ctx, node) != Some("open") {
            return;
        }
        let Some(open) = method_call(ctx, node) else { return };
        if open.args.len() != 1 {
            return;
        }
        // (option, argument, span of `name(args)`), from `open` backwards.
        let mut settings: Vec<(&str, Arg, Span)> = Vec::new();
        let mut recv = strip_parens(open.receiver);
        loop {
            if let Some(m) = method_call(ctx, recv) {
                let [arg, ..] = m.args[..] else { return };
                let arg = strip_parens(arg);
                let value = match arg.kind() {
                    "boolean_literal" => Some(Arg::Set(ctx.text(arg) == "true")),
                    _ if is_literal(arg) => None,
                    _ => Some(Arg::Unknown),
                };
                match m.name {
                    "create" | "create_new" | "append" | "truncate" | "read" | "write" => {
                        if let Some(v) = value {
                            settings.push((
                                m.name,
                                v,
                                Span::new(m.name_node.start_byte() as u32, m.call.end_byte() as u32),
                            ));
                        }
                    }
                    // `OpenOptionsExt` methods.
                    "mode" | "custom_flags" => {}
                    _ => return,
                }
                recv = strip_parens(m.receiver);
            } else {
                if !call_path(ctx, recv).is_some_and(|p| STARTS.contains(&p.as_str())) {
                    return;
                }
                break;
            }
        }
        // Like Clippy: a repeated option is reported on the later call; the first one counts.
        let mut options: Vec<(&str, Arg, Span)> = Vec::new();
        for &(name, arg, sp) in &settings {
            if let Some(prev) = options.iter_mut().find(|o| o.0 == name) {
                ctx.report_span(prev.2, message("S7447"));
                *prev = (name, arg, sp);
            } else {
                options.push((name, arg, sp));
            }
        }
        let get = |name: &str| options.iter().find(|o| o.0 == name).map(|o| o.1);
        let read_truncate = get("read") == Some(Arg::Set(true))
            && get("truncate") == Some(Arg::Set(true))
            && matches!(get("write"), None | Some(Arg::Set(false)));
        let append_truncate = get("append") == Some(Arg::Set(true)) && get("truncate") == Some(Arg::Set(true));
        if read_truncate {
            ctx.report(node, message("S7447"));
        }
        if append_truncate {
            ctx.report(node, message("S7447"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn open_options() {
        check(
            "S7447",
            r#"
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;

fn f(b: bool) {
    OpenOptions::new().read(true).truncate(true).open("foo"); // Noncompliant {{Ensure that these file open options are consistent and do not conflict with each other.}}
    OpenOptions::new().read(true).write(false).truncate(true).open("foo"); // Noncompliant
    OpenOptions::new().append(true).truncate(true).open("foo"); // Noncompliant
    OpenOptions::new().read(true).read(false).open("foo"); // Noncompliant
    OpenOptions::new().read(true).read(false).read(true).open("foo"); // Noncompliant 2
    OpenOptions::new()
        .create(true)
        .create(true) // Noncompliant
        .truncate(true)
        .open("foo");
    File::options().read(true).truncate(true).open("foo"); // Noncompliant
    std::fs::OpenOptions::new().append(true).truncate(true).open("foo"); // Noncompliant
    OpenOptions::new().read(true).truncate(true).mode(0o644).open("foo"); // Noncompliant
    OpenOptions::new().read(b).read(b).open("foo"); // Noncompliant
    OpenOptions::new().read((true)).truncate(true).open("foo"); // Noncompliant
    OpenOptions::new().append(true).append(true).truncate(true).open("foo"); // Noncompliant 2
    tokio::fs::OpenOptions::new().append(true).truncate(true).open("foo"); // Noncompliant
    OpenOptions::new()  // Noncompliant
        .read(true)
        .truncate(true)
        .open("foo");
}

fn ok(b: bool) {
    OpenOptions::new().read(true).write(true).truncate(true).open("foo");
    OpenOptions::new().read(true).append(true).open("foo");
    OpenOptions::new().read(b).truncate(true).open("foo");
    OpenOptions::new().append(true).truncate(false).open("foo");
    OpenOptions::new().create(true).truncate(true).write(true).open("foo");
    let mut o = OpenOptions::new();
    o.read(true).truncate(true).open("foo"); // through a variable
    OpenOptions::new().read(true).truncate(true).custom_ext(1).open("foo"); // extension trait
    OpenOptions::new().read(true).truncate(true); // never opened
    other::OpenOptions::new().read(true).truncate(true).open("foo");
}
"#,
        );
    }
}
