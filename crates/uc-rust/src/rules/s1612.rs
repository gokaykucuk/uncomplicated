//! Closures should be replaced with function pointers (Clippy
//! `redundant_closure_for_method_calls`).
//!
//! `|x| x.method()` passed to a std method can be `Type::method`, but only when `x` needs no
//! auto-reference or auto-dereference to be the method's receiver, which depends on types. The
//! rule reports the cases the syntax decides:
//! - `|x| x.into()`, `x.try_into()`, `x.into_iter()` (by-value trait methods, any `x`) passed
//!   to `map`-like methods of a known iterator, `Option` or `Result`;
//! - `|x| x.to_string()`, `x.to_owned()`, `x.clone()` when `x` is known to be a reference:
//!   items of `.iter()` on a std collection, of `.keys()`/`.values()` on a map, of `str`
//!   splitting methods, values of `.as_ref()`/`.as_deref()`, or the `&T` argument of
//!   `max_by_key`/`sort_by_key`-like methods;
//! - `str` methods (`|s| s.trim()`, `|s| s.parse::<u32>()`) on `&str` items (`s.split(',')`,
//!   `s.split_whitespace()`, `s.lines()` on a known string), and inherent `String` and `Vec`
//!   methods (`|s| s.as_str()`, `|v| v.len()`) on `&String` and `&Vec<T>` items.
use crate::helpers_std::{Items, Std, expr_std, is_iterator, is_option_or_result, iter_items, option_items};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// How the closure receives its argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arg {
    /// The item itself (`map`, `and_then`...).
    Value(Option<Items>),
    /// A reference to the item (`max_by_key`, `sort_by_key`...).
    Ref,
}

/// Iterator methods passing items by value to their closure argument.
const ITER_BY_VALUE: &[&str] =
    &["map", "filter_map", "flat_map", "for_each", "map_while", "any", "all", "find_map", "position"];

/// Iterator methods passing `&Item` to their closure argument.
const ITER_BY_REF: &[&str] = &["max_by_key", "min_by_key"];

/// Slice methods passing `&T` to their closure argument.
const SLICE_BY_REF: &[&str] = &["sort_by_key", "sort_unstable_by_key", "sort_by_cached_key"];

/// `Option`/`Result` methods passing the value to their closure argument (closure argument
/// index).
const OPTION_BY_VALUE: &[(&str, usize)] = &[
    ("map", 0),
    ("and_then", 0),
    ("is_some_and", 0),
    ("is_ok_and", 0),
    ("is_none_or", 0),
    ("map_or", 1),
    ("map_or_else", 1),
];

/// `str` methods taking `&self` and no argument.
const STR_METHODS: &[&str] = &[
    "len",
    "is_empty",
    "trim",
    "trim_start",
    "trim_end",
    "trim_left",
    "trim_right",
    "to_uppercase",
    "to_lowercase",
    "to_ascii_uppercase",
    "to_ascii_lowercase",
    "chars",
    "bytes",
    "char_indices",
    "lines",
    "split_whitespace",
    "split_ascii_whitespace",
    "as_bytes",
    "as_ptr",
    "parse",
    "is_ascii",
    "escape_debug",
    "escape_default",
    "escape_unicode",
    "encode_utf16",
    "to_string",
    "to_owned",
];

/// How the closure at argument `index` of `outer` receives its argument, when known.
fn closure_arg(ctx: &Ctx<'_>, outer: &MethodCall<'_>, index: usize) -> Option<Arg> {
    let n = outer.args.len();
    if index == 0 && n == 1 {
        if ITER_BY_VALUE.contains(&outer.name) && is_iterator(ctx, outer.receiver) {
            return Some(Arg::Value(iter_items(ctx, outer.receiver)));
        }
        if ITER_BY_REF.contains(&outer.name) && is_iterator(ctx, outer.receiver) {
            return Some(Arg::Ref);
        }
        if SLICE_BY_REF.contains(&outer.name) && expr_std(ctx, outer.receiver).is_some_and(|t| t.std.is_sequence()) {
            return Some(Arg::Ref);
        }
        if outer.name == "map_err" {
            return Some(Arg::Value(None));
        }
    }
    let &(_, at) = OPTION_BY_VALUE.iter().find(|(name, _)| *name == outer.name)?;
    if at != index || n != at + 1 || !is_option_or_result(ctx, outer.receiver) {
        return None;
    }
    Some(Arg::Value(option_items(ctx, outer.receiver)))
}

/// Inherent `&self` methods of `String` (not reached through `Deref<Target = str>`).
const STRING_METHODS: &[&str] = &["as_str", "len", "is_empty", "capacity", "as_bytes"];

/// Inherent `&self` methods of `Vec` (not reached through `Deref<Target = [T]>`).
const VEC_METHODS: &[&str] = &["len", "is_empty", "capacity", "as_slice", "as_ptr"];

/// Whether `x.<method>()` needs no adjustment of `x` given how `x` is passed.
fn unadjusted(arg: Arg, method: &str) -> bool {
    let is_ref = matches!(arg, Arg::Ref | Arg::Value(Some(_)));
    match method {
        // By-value methods of blanket trait impls: `Self` is `x`'s type. With `&Item`
        // arguments Clippy bails out on the higher-ranked lifetime.
        "into" | "try_into" | "into_iter" => matches!(arg, Arg::Value(_)),
        // `&self` methods of blanket impls on the referenced type.
        "to_string" | "to_owned" => is_ref,
        // `str` isn't `Clone`: `x.clone()` on a `&str` clones the reference (auto-ref).
        "clone" => matches!(arg, Arg::Ref | Arg::Value(Some(Items::Ref | Items::RefTo(_)))),
        _ => match arg {
            Arg::Value(Some(Items::Str)) => STR_METHODS.contains(&method),
            Arg::Value(Some(Items::RefTo(Std::String))) => STRING_METHODS.contains(&method),
            Arg::Value(Some(Items::RefTo(Std::Vec))) => VEC_METHODS.contains(&method),
            _ => false,
        },
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["closure_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if node.child_by_field_name("return_type").is_some() {
            return;
        }
        let Some(params) = node.child_by_field_name("parameters") else { return };
        let params = named(params);
        let [param] = params.as_slice() else { return };
        if param.kind() != "identifier" {
            return;
        }
        let Some(body) = node.child_by_field_name("body") else { return };
        let Some(m) = method_call(ctx, strip_parens(body)) else { return };
        let recv = strip_parens(m.receiver);
        if !m.args.is_empty() || recv.kind() != "identifier" || ctx.text(recv) != ctx.text(*param) {
            return;
        }
        if !matches!(m.name, "into" | "try_into" | "into_iter" | "to_string" | "to_owned" | "clone")
            && ![STR_METHODS, STRING_METHODS, VEC_METHODS].iter().any(|l| l.contains(&m.name))
        {
            return;
        }
        let Some(args) = ctx.parent(node).filter(|p| p.kind() == "arguments") else { return };
        let Some(outer) = ctx.parent(args).and_then(|c| method_call(ctx, c)) else { return };
        let Some(index) = outer.args.iter().position(|a| *a == node) else { return };
        let Some(arg) = closure_arg(ctx, &outer, index) else { return };
        if unadjusted(arg, m.name) {
            ctx.report(node, message("S1612"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn redundant_closures() {
        check(
            "S1612",
            r#"
use std::collections::HashMap;

fn f(v: Vec<String>, vs: Vec<&str>, o: Option<String>, s: &str, nums: Vec<u32>, m: HashMap<String, u32>, mut w: Vec<String>) {
    let a: Vec<String> = v.iter().map(|x| x.to_string()).collect(); // Noncompliant {{Replace this closure with a method reference.}}
    let d: Vec<String> = vs.iter().map(|x| x.to_string()).collect(); // Noncompliant
    let h: Vec<u32> = nums.into_iter().map(|x| x.into()).collect(); // Noncompliant
    let n: Vec<&str> = vs.iter().map(|x| x.to_owned()).collect(); // Noncompliant
    let p: Vec<String> = v.iter().map(|x| x.clone()).collect(); // Noncompliant
    let e: Vec<String> = s.split(',').map(|x| x.to_string()).collect(); // Noncompliant
    let f: Vec<&str> = s.split(',').map(|x| x.trim()).collect(); // Noncompliant
    let g: Vec<Result<u32, _>> = s.split_whitespace().map(|x| x.parse::<u32>()).collect(); // Noncompliant
    let i: Vec<usize> = s.lines().map(|x| x.len()).collect(); // Noncompliant
    let j = o.as_deref().map(|x| x.to_string()); // Noncompliant
    let k = o.as_ref().map(|x| x.to_string()); // Noncompliant
    let l = v.iter().max_by_key(|x| x.to_string()); // Noncompliant
    w.sort_by_key(|x| x.clone()); // Noncompliant
    let q = m.keys().map(|x| x.to_string()).count(); // Noncompliant
    let r = m.values().map(|x| x.to_string()).count(); // Noncompliant
    let t: Vec<Vec<u8>> = s.split(',').map(|x| x.into()).collect(); // Noncompliant
    let u: Result<u8, String> = "1".parse::<u8>().map_err(|e| e.into()); // Noncompliant
    let y: Vec<String> = s
        .split(',')
        .filter(|x| !x.is_empty())
        .map(|x| x.to_lowercase()) // Noncompliant
        .collect();
    let b: Vec<usize> = v.iter().map(|x| x.len()).collect(); // Noncompliant
    let c: Vec<&str> = v.iter().map(|x| x.as_str()).collect(); // Noncompliant
    let t = o.as_ref().map(|x| x.len()); // Noncompliant
    let z = o.as_deref().map(|x| x.trim()); // Noncompliant
    let z5 = v.first().map(|x| x.to_string()); // Noncompliant
    let z6 = v.get(0).map(|x| x.clone()); // Noncompliant
    let z7 = m.get("a").map(|x| x.to_string()); // Noncompliant
}

fn ok(v: Vec<String>, vs: Vec<&str>, o: Option<String>, s: &str, nums: Vec<u32>, m: HashMap<String, u32>, x: Thing) {
    let e: Vec<usize> = vs.iter().map(|x| x.len()).collect(); // x: &&str, needs a deref
    let g = o.clone().map(|x| x.len()); // x: String, needs a borrow
    let i: Vec<String> = v.clone().into_iter().map(|x| x.to_string()).collect();
    let j: Vec<String> = s.chars().map(|c| c.to_string()).collect(); // c: char
    let k = v.iter().max_by_key(|x| x.len()); // x: &&String
    let ad: Vec<&str> = s.split(',').map(|x| x.clone()).collect(); // `str` isn't `Clone`
    let z = s.split(',').filter(|x| x.is_empty()).count();
    let t = m.iter().map(|x| x.clone()).count(); // tuples
    let aa: Vec<u32> = nums.iter().map(|x| { x.count_ones() }).collect();
    let ad: Vec<String> = v.iter().map(|x: &String| x.to_string()).collect();
    let ae: Vec<String> = v.iter().map(|x| -> String { x.to_string() }).collect();
    let af: Vec<bool> = v.iter().map(|x| x.starts_with("a")).collect();
    let ag = x.map(|x| x.into()); // unknown receiver
    let ah = x.iter().map(|x| x.to_string()); // unknown collection
    let ai: Vec<String> = s.split(',').map(|x| x.trim().to_string()).collect();
    let am: Vec<String> = v.iter().map(|x| x.to_lowercase()).collect(); // `str` method through `Deref`
    let an = o.as_ref().map(|x| x.trim());
    let aj = o.map(|x| x.to_string()); // x: String
    let ak = v.iter().map(|x| y.to_string());
    let al = |x: u8| x.count_ones();
}
"#,
        );
    }
}
