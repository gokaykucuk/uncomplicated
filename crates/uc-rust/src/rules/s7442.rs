//! `unwrap()` should only be used when there is a value to unwrap (Clippy `panicking_unwrap`).
//!
//! Like Clippy: in the branches of an `if` (not `if let`) whose condition checks a local (or a
//! field of one) with `is_some()`/`is_none()`/`is_ok()`/`is_err()` (through `&&`, `||` and `!`),
//! an `unwrap()`/`expect()` (or `unwrap_err()`) of the same place, possibly through
//! `as_ref()`/`as_mut()`, that the check proves will panic. Checks of a place the condition or
//! the branch may mutate are ignored; closures and async blocks are separate bodies. A bare
//! local must evidently be an `Option`/`Result` (Clippy ignores references to them).
use crate::helpers_loops::{
    Access, RetHead, access_of, callee_sigs, local_macro_mentions, macro_read_only, may_refer_to, method_name,
    occurrences, self_method_is_shared,
};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["function_item", "closure_expression", "async_block"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let body = match node.kind() {
            "async_block" => first_named(node),
            _ => node.child_by_field_name("body"),
        };
        let Some(body) = body else { return };
        // Cheap filter: no variant check, nothing to do.
        let text = ctx.text(body).as_bytes();
        if !["is_some", "is_none", "is_ok", "is_err"].iter().any(|m| memchr::memmem::find(text, m.as_bytes()).is_some())
        {
            return;
        }
        let mut v = Visitor { ctx, checks: Vec::new() };
        v.walk(body);
    }
}

/// A place checked by an `if` condition, valid in one of its branches.
struct Check<'t> {
    root: &'t str,
    /// Declaration of the root binding (`None` for `self`).
    decl: Option<Nd<'t>>,
    path: Vec<&'t str>,
    /// `unwrap()` is safe in this branch (else `unwrap_err()` is).
    safe_to_unwrap: bool,
}

/// A local or a field chain on one: `x`, `self.a.b`, `s.0`.
struct Place<'t> {
    root: Nd<'t>,
    root_name: &'t str,
    decl: Option<Nd<'t>>,
    path: Vec<&'t str>,
}

fn place<'t>(ctx: &Ctx<'t>, e: Nd<'t>) -> Option<Place<'t>> {
    let mut path = Vec::new();
    let mut cur = strip_parens(e);
    while cur.kind() == "field_expression" {
        path.push(ctx.text(cur.child_by_field_name("field")?));
        cur = strip_parens(cur.child_by_field_name("value")?);
    }
    path.reverse();
    match cur.kind() {
        "self" => Some(Place { root: cur, root_name: "self", decl: None, path }),
        "identifier" => {
            let b = scope::binding_of(ctx, cur)?;
            Some(Place { root: cur, root_name: ctx.text(cur), decl: Some(b.decl), path })
        }
        _ => None,
    }
}

/// Methods of `Option`/`Result` taking `&mut self` (`as_mut` is exempt, like in Clippy).
const MUT_METHODS: &[&str] = &[
    "take",
    "take_if",
    "replace",
    "insert",
    "get_or_insert",
    "get_or_insert_with",
    "get_or_insert_default",
    "as_deref_mut",
    "iter_mut",
    "as_pin_mut",
];

struct Visitor<'c, 't> {
    ctx: &'c Ctx<'t>,
    checks: Vec<Check<'t>>,
}

impl<'t> Visitor<'_, 't> {
    fn walk(&mut self, n: Nd<'t>) {
        match n.kind() {
            "closure_expression" | "async_block" | "const_block" | "macro_definition" | "token_tree" => return,
            k if k.ends_with("_item") => return,
            "if_expression" => {
                let Some(cond) = n.child_by_field_name("condition") else { return };
                if matches!(cond.kind(), "let_condition" | "let_chain") {
                    self.walk_children(n);
                    return;
                }
                self.walk(cond);
                if let Some(then) = n.child_by_field_name("consequence") {
                    self.branch(cond, then, false);
                }
                if let Some(alt) = n.child_by_field_name("alternative").and_then(first_named) {
                    self.branch(cond, alt, true);
                }
                return;
            }
            "call_expression" if !self.checks.is_empty() => self.check_unwrap(n),
            _ => {}
        }
        self.walk_children(n);
    }

    fn walk_children(&mut self, n: Nd<'t>) {
        let mut c = n.walk();
        let kids: Vec<Nd<'t>> = n.named_children(&mut c).collect();
        for k in kids {
            self.walk(k);
        }
    }

    fn branch(&mut self, cond: Nd<'t>, branch: Nd<'t>, invert: bool) {
        let before = self.checks.len();
        let mut found = Vec::new();
        collect(self.ctx, cond, invert, &mut found);
        for c in found {
            if !mutated(self.ctx, &c, cond) && !mutated(self.ctx, &c, branch) {
                self.checks.push(c);
            }
        }
        self.walk(branch);
        self.checks.truncate(before);
    }

    fn check_unwrap(&self, call: Nd<'t>) {
        let ctx = self.ctx;
        let Some(m) = method_call(ctx, call) else { return };
        if !matches!(m.name, "unwrap" | "expect" | "unwrap_err") {
            return;
        }
        let mut recv = m.receiver;
        if let Some(inner) = method_call(ctx, strip_parens(recv))
            && matches!(inner.name, "as_ref" | "as_mut")
            && inner.args.is_empty()
        {
            recv = inner.receiver;
        }
        let Some(p) = place(ctx, recv) else { return };
        let Some(check) = self
            .checks
            .iter()
            .find(|c| c.root == p.root_name && c.path == p.path && c.decl.map(|d| d.id()) == p.decl.map(|d| d.id()))
        else {
            return;
        };
        let call_to_unwrap = m.name != "unwrap_err";
        if call_to_unwrap != check.safe_to_unwrap {
            ctx.report(call, message("S7442"));
        }
    }
}

/// Places a condition checks, with what they prove in the branch (`invert` for `else`).
fn collect<'t>(ctx: &Ctx<'t>, e: Nd<'t>, invert: bool, out: &mut Vec<Check<'t>>) {
    let e = strip_parens(e);
    match e.kind() {
        "binary_expression" => {
            let split = match binary_op(e) {
                Some("&&" | "&") => !invert,
                Some("||" | "|") => invert,
                _ => false,
            };
            if split && let Some((l, r)) = operands(e) {
                collect(ctx, l, invert, out);
                collect(ctx, r, invert, out);
            }
        }
        "unary_expression" => {
            if let Some(("!", x)) = unary(e) {
                collect(ctx, x, !invert, out);
            }
        }
        "call_expression" => {
            let Some(m) = method_call(ctx, e) else { return };
            let (is_option, unwrappable) = match m.name {
                "is_some" => (true, true),
                "is_none" => (true, false),
                "is_ok" => (false, true),
                "is_err" => (false, false),
                _ => return,
            };
            if !m.args.is_empty() || m.turbofish.is_some() {
                return;
            }
            let Some(p) = place(ctx, m.receiver) else { return };
            if p.path.is_empty() && !bare_local_is(ctx, p.root, is_option) {
                return;
            }
            out.push(Check { root: p.root_name, decl: p.decl, path: p.path, safe_to_unwrap: unwrappable != invert });
        }
        _ => {}
    }
}

/// A bare local evidently holds an `Option` (or a `Result`), not a reference to one: a declared
/// `Option<..>`/`..Result<..>` type, or an initializer that builds or returns one.
fn bare_local_is(ctx: &Ctx<'_>, id: Nd<'_>, option: bool) -> bool {
    if id.kind() != "identifier" {
        return false;
    }
    let Some(b) = scope::binding_of(ctx, id) else { return false };
    if let Some(t) = b.ty {
        if !matches!(t.kind(), "generic_type" | "scoped_type_identifier" | "type_identifier") {
            return false;
        }
        let name = type_name(ctx, t);
        return if option { name == "Option" } else { name.ends_with("Result") };
    }
    if b.kind != scope::BindingKind::Let {
        return false;
    }
    let Some(init) = b.init.map(strip_parens) else { return false };
    match init.kind() {
        "identifier" => option && ctx.text(init) == "None",
        "call_expression" => match init.child_by_field_name("function").map(|f| ctx.text(f)) {
            Some("Some") => option,
            Some("Ok" | "Err") => !option,
            // A function of this file declared to return `Option`/`Result`, or a std method
            // known to (a call of another crate may return `&Option`, which Clippy ignores).
            _ => match callee_sigs(ctx, init) {
                Some(sigs) => {
                    !sigs.is_empty()
                        && sigs.iter().all(|s| s.ret_head == if option { RetHead::Option } else { RetHead::Result })
                }
                None => method_name(ctx, init).is_some_and(|m| {
                    if option { STD_OPTION_METHODS.contains(&m) } else { STD_RESULT_METHODS.contains(&m) }
                }),
            },
        },
        _ => false,
    }
}

/// Std methods returning an owned `Option`.
const STD_OPTION_METHODS: &[&str] = &[
    "get",
    "get_mut",
    "first",
    "last",
    "first_mut",
    "last_mut",
    "pop",
    "pop_front",
    "pop_back",
    "next",
    "next_back",
    "find",
    "find_map",
    "position",
    "rposition",
    "nth",
    "checked_add",
    "checked_sub",
    "checked_mul",
    "checked_div",
    "strip_prefix",
    "strip_suffix",
    "split_once",
    "rsplit_once",
    "ok",
    "err",
];

/// Std methods returning an owned `Result`.
const STD_RESULT_METHODS: &[&str] = &["parse", "try_into", "binary_search", "ok_or", "ok_or_else"];

fn is_prefix(a: &[&str], b: &[&str]) -> bool {
    a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

/// Whether `scope` may mutate the checked place (Clippy: a mutation or `&mut` borrow of the
/// local, or of a field prefix of the checked path).
fn mutated(ctx: &Ctx<'_>, c: &Check<'_>, scope: Nd<'_>) -> bool {
    // A macro defined in the function may assign the variable itself.
    if std::iter::once(scope)
        .chain(ctx.descendants(scope))
        .any(|d| d.kind() == "macro_invocation" && local_macro_mentions(ctx, d, c.root))
    {
        return true;
    }
    for occ in occurrences(ctx, scope, c.root) {
        if !may_refer_to(ctx, occ, c.decl) {
            continue;
        }
        let (access, pm) = access_of(ctx, occ);
        let covers = c.path.is_empty() || is_prefix(&pm, &c.path);
        let mutates = match access {
            Access::Read => false,
            Access::Mutate => covers,
            Access::Method(name) => {
                if pm == c.path {
                    MUT_METHODS.contains(&name)
                } else if occ.kind() == "self" && pm.is_empty() {
                    !self_method_is_shared(ctx, occ, name)
                } else {
                    covers
                }
            }
            Access::Move => covers && pm.len() < c.path.len(),
            Access::Scrutinee(ref_mut) => ref_mut && covers,
            Access::Macro => !macro_read_only(ctx, occ),
        };
        if mutates {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn panicking_unwraps() {
        check(
            "S7442",
            r#"
struct S { o: Option<i32>, r: Result<i32, ()>, inner: Inner }
struct Inner { o: Option<i32> }

fn checks(x: Option<i32>, r: Result<i32, ()>, y: bool) {
    if x.is_none() {
        x.unwrap(); // Noncompliant {{Avoid using `unwrap()` in conditions that will always cause a panic. Use explicit `panic!()` if panicking is intended.}}
    }
    if x.is_some() {
    } else {
        x.expect("boom"); // Noncompliant
    }
    if r.is_err() {
        r.unwrap(); // Noncompliant
    }
    if r.is_ok() {
        r.unwrap_err(); // Noncompliant
    }
    if x.is_none() && y {
        x.unwrap(); // Noncompliant
    }
    if !x.is_some() {
        x.unwrap(); // Noncompliant
    }
    if x.is_some() || y {
    } else {
        x.unwrap(); // Noncompliant
    }
    if x.is_none() & y {
        x.unwrap(); // Noncompliant
    }
    if x.is_none() {
        if y {
            x.unwrap(); // Noncompliant
        }
    }
    if x.is_none() {
        x.as_ref().unwrap(); // Noncompliant
    }
    let z = if x.is_none() { x.unwrap() } else { 0 }; // Noncompliant
    if x.is_none() { x.unwrap(); } else if y { x.unwrap(); } // Noncompliant
}

fn fields(s: &S, t: &mut S) {
    if s.o.is_none() {
        s.o.unwrap(); // Noncompliant
    }
    if s.inner.o.is_none() {
        s.inner.o.unwrap(); // Noncompliant
    }
    if t.o.is_none() {
        t.inner.o = None;
        t.o.unwrap(); // Noncompliant
    }
}

impl S {
    fn reset(&mut self) {}
    fn look(&self) {}
    fn m(&mut self) {
        if self.o.is_none() {
            self.look();
            self.o.unwrap(); // Noncompliant
        }
        if self.o.is_none() {
            self.reset();
            self.o.unwrap();
        }
    }
}

fn find() -> Option<i32> {
    None
}

fn locals(v: Vec<u8>) {
    let a = find();
    if a.is_none() {
        a.unwrap(); // Noncompliant
    }
    let b: Option<u8> = None;
    if b.is_none() {
        b.unwrap(); // Noncompliant
    }
    let c = v.first();
    if c.is_none() {
        c.unwrap(); // Noncompliant
    }
}
"#,
        );
    }

    #[test]
    fn safe_or_unknown() {
        check(
            "S7442",
            r#"
fn f(mut x: Option<i32>, r: Result<i32, ()>, y: bool, s: &mut S, p: &Option<i32>, o: Option<i32>) {
    if r.is_ok() { r.expect_err("e"); }
    if x.is_none() || y { x.unwrap(); }
    if x.is_some() { x.unwrap(); }
    if x.is_none() { x = Some(1); x.unwrap(); }
    if s.o.is_none() { s.o = None; s.o.unwrap(); }
    if s.o.is_none() { s.reset(); s.o.unwrap(); }
    if x.is_none() { let f = || x.unwrap(); }
    if x.is_none() { println!("{}", x.unwrap()); }
    if x.is_none() { return; }
    x.unwrap();
    if x.is_none() { o.unwrap(); }
    if x.is_none() { x.take(); x.unwrap(); }
    if let Some(_) = Some(1) && x.is_none() { x.unwrap(); }
    if x.is_none() { async { x.unwrap(); }; }
    if p.is_none() { p.unwrap(); }
    if x.is_none() { let x = Some(2); x.unwrap(); }
    if x.is_none() { reset!(x); x.unwrap(); }
    macro_rules! fill { () => { x = Some(1); }; }
    if x.is_none() { fill!(); x.unwrap(); }
    for v in opts {
        if v.is_none() { v.unwrap(); }
    }
    let w = &x;
    if w.is_none() { w.unwrap(); }
    let g = s.getter();
    if g.is_none() { g.unwrap(); }
    let h = by_ref();
    if h.is_none() { h.unwrap(); }
    let k = elsewhere();
    if k.is_none() { k.unwrap(); }
}

fn by_ref() -> &'static Option<u8> {
    &None
}
"#,
        );
    }
}
