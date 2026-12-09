//! Helpers for rules about loops, unit values and futures: a per-file index of function
//! signatures and `macro_rules!` definitions, Clippy's `never_loop` control-flow evaluation
//! (also used to tell whether a block can complete), unit-valued expressions, and how an
//! occurrence of a variable is used (read, mutated, moved).

use std::cell::RefCell;
use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::Ctx;
use crate::helpers::{binary_op, call_path, first_named, is_std, macro_name, method_call, named, strip_parens};
use crate::scope;

// ---- file index ------------------------------------------------------------------------------

/// What a function returns, as far as its signature says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ret {
    /// No return type, or `-> ()`.
    Unit,
    /// `-> !`.
    Never,
    /// `-> impl Future<...>`.
    ImplFuture,
    Other,
}

#[derive(Debug, Clone, Copy)]
pub struct FnSig {
    pub is_async: bool,
    pub ret: Ret,
    /// Start byte of the `impl` or `trait` block declaring it; `None` for free functions.
    pub owner: Option<usize>,
    /// It takes `&self` (or `&'a self`): calling it can't mutate `self`.
    pub shared_self: bool,
    /// Declared to return an owned `Option<..>` or `..Result<..>`.
    pub ret_head: RetHead,
}

/// Head of a declared return type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetHead {
    Option,
    Result,
    Other,
}

impl FnSig {
    /// Calling it yields `()`.
    pub fn returns_unit(&self) -> bool {
        !self.is_async && self.ret == Ret::Unit
    }

    /// Calling it yields a future.
    pub fn returns_future(&self) -> bool {
        self.is_async || self.ret == Ret::ImplFuture
    }
}

#[derive(Debug, Clone, Default)]
pub struct MacroInfo {
    pub has_continue: bool,
    pub has_break: bool,
    pub has_return: bool,
    /// Byte ranges of its `macro_rules!` definitions.
    pub ranges: Vec<(usize, usize)>,
}

/// Functions and `macro_rules!` macros declared in a file, by name.
#[derive(Debug, Default)]
pub struct FileIndex {
    pub fns: FxHashMap<String, Vec<FnSig>>,
    pub macros: FxHashMap<String, MacroInfo>,
    /// `const` and `static` items: name → declared types (whitespace removed).
    pub consts: FxHashMap<String, Vec<String>>,
    /// Names of locals that may hold `()` (`let x = ();`, `let x = unit_fn();`, `x: ()`): a
    /// cheap filter before resolving an identifier.
    pub unit_names: FxHashSet<String>,
}

/// Identifies a file being analyzed: (source address, source length, node count).
type FileKey = (usize, usize, usize);

thread_local! {
    static INDEX: RefCell<Option<(FileKey, Rc<FileIndex>)>> = const { RefCell::new(None) };
}

/// The index of the file being analyzed (built once per file and thread).
pub fn file_index(ctx: &Ctx<'_>) -> Rc<FileIndex> {
    let key = (ctx.src.as_ptr() as usize, ctx.src.len(), ctx.nodes.len());
    INDEX.with_borrow_mut(|slot| {
        if let Some((k, idx)) = slot.as_ref()
            && *k == key
        {
            return idx.clone();
        }
        let idx = Rc::new(build_index(ctx));
        *slot = Some((key, idx.clone()));
        idx
    })
}

/// Drops the cached index (rules call it from `run_once`, so a new file never sees a stale one).
pub fn reset_index() {
    INDEX.with_borrow_mut(|slot| *slot = None);
}

fn build_index(ctx: &Ctx<'_>) -> FileIndex {
    let mut idx = FileIndex::default();
    let mut lets = Vec::new();
    for &n in &ctx.nodes {
        match n.kind() {
            "let_declaration" | "parameter" => lets.push(n),
            "function_item" | "function_signature_item" => {
                let Some(name) = n.child_by_field_name("name") else { continue };
                let is_async = {
                    let mut c = n.walk();
                    n.children(&mut c).any(|ch| {
                        ch.kind() == "function_modifiers" && ctx.text(ch).split_whitespace().any(|w| w == "async")
                    })
                };
                let ret = match n.child_by_field_name("return_type") {
                    None => Ret::Unit,
                    Some(t) => match t.kind() {
                        "unit_type" => Ret::Unit,
                        "never_type" => Ret::Never,
                        "abstract_type" if is_future_bound(ctx, t) => Ret::ImplFuture,
                        _ => Ret::Other,
                    },
                };
                let owner = ctx
                    .parent(n)
                    .filter(|p| p.kind() == "declaration_list")
                    .and_then(|p| ctx.parent(p))
                    .filter(|p| matches!(p.kind(), "impl_item" | "trait_item"))
                    .map(|p| p.start_byte());
                let shared_self = crate::helpers::self_param(n).is_some_and(|p| {
                    p.kind() == "self_parameter" && ctx.text(p).starts_with('&') && !ctx.text(p).contains("mut")
                });
                let ret_head = match n.child_by_field_name("return_type") {
                    Some(t) if matches!(t.kind(), "generic_type" | "type_identifier" | "scoped_type_identifier") => {
                        match crate::helpers::type_name(ctx, t) {
                            "Option" => RetHead::Option,
                            r if r.ends_with("Result") => RetHead::Result,
                            _ => RetHead::Other,
                        }
                    }
                    _ => RetHead::Other,
                };
                idx.fns.entry(ctx.text(name).to_string()).or_default().push(FnSig {
                    is_async,
                    ret,
                    owner,
                    shared_self,
                    ret_head,
                });
            }
            "const_item" | "static_item" => {
                if let (Some(name), Some(ty)) = (n.child_by_field_name("name"), n.child_by_field_name("type")) {
                    let t: String = ctx.text(ty).chars().filter(|c| !c.is_whitespace()).collect();
                    idx.consts.entry(ctx.text(name).to_string()).or_default().push(t);
                }
            }
            "macro_definition" => {
                let Some(name) = n.child_by_field_name("name") else { continue };
                let mut info = MacroInfo::default();
                for &t in ctx.tokens_in(n) {
                    match ctx.nodes[t as usize].kind() {
                        "continue" => info.has_continue = true,
                        "break" => info.has_break = true,
                        "return" => info.has_return = true,
                        _ => {}
                    }
                }
                let e = idx.macros.entry(ctx.text(name).to_string()).or_default();
                e.has_continue |= info.has_continue;
                e.has_break |= info.has_break;
                e.has_return |= info.has_return;
                e.ranges.push((n.start_byte(), n.end_byte()));
            }
            _ => {}
        }
    }
    for n in lets {
        let Some(mut pat) = n.child_by_field_name("pattern") else { continue };
        if pat.kind() == "mut_pattern" {
            pat = first_named(pat).unwrap_or(pat);
        }
        if pat.kind() != "identifier" {
            continue;
        }
        let unit_ty = n.child_by_field_name("type").is_some_and(|t| t.kind() == "unit_type");
        let unit_init = n.child_by_field_name("value").map(strip_parens).is_some_and(|v| match v.kind() {
            "unit_expression"
            | "block"
            | "unsafe_block"
            | "if_expression"
            | "while_expression"
            | "for_expression"
            | "assignment_expression"
            | "compound_assignment_expr" => true,
            "call_expression" => {
                let f = v.child_by_field_name("function");
                let name = match f.map(|f| (f.kind(), f)) {
                    Some(("identifier", f)) => Some(ctx.text(f)),
                    Some(("field_expression" | "scoped_identifier", f)) => {
                        f.child_by_field_name("field").or_else(|| f.child_by_field_name("name")).map(|x| ctx.text(x))
                    }
                    _ => None,
                };
                name.is_some_and(|name| idx.fns.get(name).is_some_and(|s| s.iter().any(FnSig::returns_unit)))
            }
            _ => false,
        });
        if unit_ty || unit_init {
            idx.unit_names.insert(ctx.text(pat).to_string());
        }
    }
    idx
}

/// `impl Future<Output = T>` (any path ending in `Future`).
fn is_future_bound(ctx: &Ctx<'_>, t: Node<'_>) -> bool {
    let Some(tr) = t.child_by_field_name("trait") else { return false };
    let base = if tr.kind() == "generic_type" { tr.child_by_field_name("type").unwrap_or(tr) } else { tr };
    crate::helpers::last_segment(ctx.text(base).trim()) == "Future"
}

/// Signatures a call may resolve to, when the file tells: `foo(..)` (a free function of this
/// file, not shadowed by a local or an import) and `self.foo(..)` / `Self::foo(..)` (a method
/// of the enclosing `impl`). Every same-named function of the right kind is returned, so callers
/// can require that they all agree.
pub fn callee_sigs(ctx: &Ctx<'_>, call: Node<'_>) -> Option<Vec<FnSig>> {
    if call.kind() != "call_expression" {
        return None;
    }
    if let Some(m) = method_call(ctx, call) {
        return (strip_parens(m.receiver).kind() == "self").then(|| callee_sigs_by_name(ctx, call, m.name, true))?;
    }
    let mut f = call.child_by_field_name("function")?;
    if f.kind() == "generic_function" {
        f = f.child_by_field_name("function")?;
    }
    match f.kind() {
        "identifier" => callee_sigs_by_name(ctx, call, ctx.text(f), false),
        "scoped_identifier" => {
            let path = f.child_by_field_name("path")?;
            let name = f.child_by_field_name("name")?;
            (ctx.text(path) == "Self").then(|| callee_sigs_by_name(ctx, call, ctx.text(name), true))?
        }
        _ => None,
    }
}

/// Signatures of the free function `name` visible at `at` (`method`: of the method `name` of
/// the enclosing `impl`), as for `callee_sigs`.
pub fn callee_sigs_by_name(ctx: &Ctx<'_>, at: Node<'_>, name: &str, method: bool) -> Option<Vec<FnSig>> {
    let idx = file_index(ctx);
    let all = idx.fns.get(name)?;
    if method {
        let f = ctx.enclosing_fn_item(at)?;
        let (imp, _) = crate::helpers::enclosing_impl(ctx, f)?;
        let sigs: Vec<FnSig> = all.iter().filter(|s| s.owner.is_some()).copied().collect();
        return sigs.iter().any(|s| s.owner == Some(imp.start_byte())).then_some(sigs);
    }
    if scope::lookup(ctx, name, at).is_some() || crate::helpers::imports(ctx).contains_key(name) {
        return None;
    }
    let sigs: Vec<FnSig> = all.iter().filter(|s| s.owner.is_none()).copied().collect();
    (!sigs.is_empty()).then_some(sigs)
}

/// Name of a method call (`x.name(..)`, `x.name::<T>(..)`), without building a `MethodCall`.
pub fn method_name<'t>(ctx: &Ctx<'t>, call: Node<'t>) -> Option<&'t str> {
    let mut f = call.child_by_field_name("function")?;
    if f.kind() == "generic_function" {
        f = f.child_by_field_name("function")?;
    }
    (f.kind() == "field_expression").then(|| f.child_by_field_name("field").map(|n| ctx.text(n)))?
}

/// Whether `self.name(..)` at `at` calls a method of this file taking `&self`.
pub fn self_method_is_shared(ctx: &Ctx<'_>, at: Node<'_>, name: &str) -> bool {
    callee_sigs_by_name(ctx, at, name, true).is_some_and(|s| s.iter().all(|s| s.shared_self))
}

/// The call evidently yields `()` (every candidate callee returns unit).
pub fn call_returns_unit(ctx: &Ctx<'_>, call: Node<'_>) -> bool {
    callee_sigs(ctx, call).is_some_and(|s| s.iter().all(FnSig::returns_unit))
}

// ---- macros ----------------------------------------------------------------------------------

/// Macros that neither diverge nor jump (formatting, assertions, logging, constructors).
pub const PLAIN_MACROS: &[&str] = &[
    "print",
    "println",
    "eprint",
    "eprintln",
    "format",
    "format_args",
    "write",
    "writeln",
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "assert_matches",
    "debug_assert_matches",
    "vec",
    "dbg",
    "matches",
    "concat",
    "stringify",
    "include",
    "include_str",
    "include_bytes",
    "env",
    "option_env",
    "cfg",
    "line",
    "column",
    "file",
    "module_path",
    "trace",
    "debug",
    "info",
    "warn",
    "error",
    "log",
    "event",
    "trace_span",
    "debug_span",
    "info_span",
    "warn_span",
    "error_span",
    "span",
    "addr_of",
    "addr_of_mut",
    "pin",
    "ready",
    "try",
    "trx",
    "json",
    "anyhow",
    "eyre",
    "format_err",
    "const_format",
    "concat_idents",
    "compile_error",
];

/// Macros that always diverge.
pub const DIVERGING_MACROS: &[&str] = &["panic", "unreachable", "unimplemented", "bail"];

/// Whether a macro's token tree contains a token of this kind (`continue`, `break`...).
pub fn macro_has_token(ctx: &Ctx<'_>, mac: Node<'_>, kind: &str) -> bool {
    ctx.tokens_in(mac).iter().any(|&t| ctx.nodes[t as usize].kind() == kind)
}

/// Whether the `macro_rules!` definition of an invoked macro of this file mentions `name` (a
/// macro defined inside a function can read and write that function's locals).
pub fn local_macro_mentions(ctx: &Ctx<'_>, mac: Node<'_>, name: &str) -> bool {
    let Some(m) = macro_name(ctx, mac) else { return false };
    let idx = file_index(ctx);
    let Some(info) = idx.macros.get(m) else { return false };
    let want = if name == "self" { "self" } else { "identifier" };
    info.ranges.iter().any(|&(s, e)| {
        let a = ctx.leaves.partition_point(|&i| ctx.nodes[i as usize].start_byte() < s);
        ctx.leaves[a..]
            .iter()
            .map(|&i| ctx.nodes[i as usize])
            .take_while(|t| t.start_byte() < e)
            .any(|t| t.kind() == want && ctx.text(t) == name)
    })
}

/// Whether a macro name is a well-known macro that neither diverges nor jumps, or a
/// `macro_rules!` of this file without `continue`, `break` or `return`.
pub fn is_plain_macro_name(ctx: &Ctx<'_>, name: &str) -> bool {
    if let Some(info) = file_index(ctx).macros.get(name) {
        return !info.has_continue && !info.has_break && !info.has_return;
    }
    PLAIN_MACROS.contains(&name)
}

/// Whether a macro invocation may `break` out of an enclosing loop.
fn macro_may_break(ctx: &Ctx<'_>, mac: Node<'_>) -> bool {
    if macro_has_token(ctx, mac, "break") {
        return true;
    }
    let Some(name) = macro_name(ctx, mac) else { return true };
    if let Some(info) = file_index(ctx).macros.get(name) {
        return info.has_break;
    }
    !(PLAIN_MACROS.contains(&name) || DIVERGING_MACROS.contains(&name) || name == "todo")
}

// ---- control flow (Clippy's never_loop) ------------------------------------------------------

/// How control leaves an expression, as Clippy's `never_loop` sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// May complete normally.
    Normal,
    /// Never completes normally (`break`, `return`, `continue` of another loop, panics...).
    Diverging,
    /// May `continue` the loop under analysis, or does something we can't see (unknown macros).
    MayContinue,
}

fn seq(first: Flow, second: impl FnOnce() -> Flow) -> Flow {
    match first {
        Flow::Normal => second(),
        _ => first,
    }
}

fn branches(a: Flow, b: Flow) -> Flow {
    match (a, b) {
        (Flow::MayContinue, _) | (_, Flow::MayContinue) => Flow::MayContinue,
        (Flow::Normal, _) | (_, Flow::Normal) => Flow::Normal,
        _ => Flow::Diverging,
    }
}

fn absorb_break(f: Flow) -> Flow {
    if f == Flow::Diverging { Flow::Normal } else { f }
}

/// Clippy's `never_loop` evaluation of the body of one loop (the "main" loop).
pub struct FlowEval<'c, 't> {
    ctx: &'c Ctx<'t>,
    main_label: Option<&'t str>,
    /// Labeled blocks being evaluated: (label, a `break` to it was reached).
    labels: Vec<(&'t str, bool)>,
    /// Depth of loops nested in the main loop (an unlabeled `continue` there isn't ours).
    nested: u32,
}

/// Label name of a loop or block (`'a` → `a`).
pub fn label_of<'t>(ctx: &Ctx<'t>, n: Node<'t>) -> Option<&'t str> {
    let mut c = n.walk();
    let l = n.named_children(&mut c).find(|c| c.kind() == "label")?;
    first_named(l).map(|i| ctx.text(i))
}

impl<'c, 't> FlowEval<'c, 't> {
    /// An evaluator for the body of `main_loop` (`None`: no enclosing loop, e.g. to tell whether
    /// a block can complete).
    pub fn new(ctx: &'c Ctx<'t>, main_loop: Option<Node<'t>>) -> Self {
        Self { ctx, main_label: main_loop.and_then(|l| label_of(ctx, l)), labels: Vec::new(), nested: 0 }
    }

    /// Flow of the body of the main loop: `loop` and `for` bodies, and `while` loops as
    /// `loop { if cond { body } else { break } }`.
    pub fn main_loop(&mut self, lp: Node<'t>) -> Flow {
        let Some(body) = lp.child_by_field_name("body") else { return Flow::MayContinue };
        match lp.kind() {
            "while_expression" => {
                let cond = lp.child_by_field_name("condition").map_or(Flow::Normal, |c| self.eval(c));
                seq(cond, || branches(self.eval(body), Flow::Diverging))
            }
            _ => self.eval(body),
        }
    }

    fn seq_all(&mut self, items: impl IntoIterator<Item = Node<'t>>) -> Flow {
        for i in items {
            let f = self.eval(i);
            if f != Flow::Normal {
                return f;
            }
        }
        Flow::Normal
    }

    fn in_nested_loop<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.nested += 1;
        let r = f(self);
        self.nested -= 1;
        r
    }

    pub fn eval(&mut self, n: Node<'t>) -> Flow {
        let ctx = self.ctx;
        match n.kind() {
            "block" => self.eval_block(n),
            "unsafe_block" | "try_block" | "else_clause" | "parenthesized_expression" | "let_chain" => {
                first_named(n).map_or(Flow::Normal, |c| self.eval(c))
            }
            "closure_expression" | "async_block" | "const_block" | "gen_block" | "macro_definition"
            | "use_declaration" | "empty_statement" | "label" | "token_tree" => Flow::Normal,
            k if k.ends_with("_item") => Flow::Normal,
            "loop_expression" => {
                let body = n.child_by_field_name("body");
                let f = self.in_nested_loop(|s| body.map_or(Flow::Normal, |b| s.eval(b)));
                seq(absorb_break(f), || if loop_never_exits(ctx, n) { Flow::Diverging } else { Flow::Normal })
            }
            "while_expression" => {
                let cond = n.child_by_field_name("condition");
                let body = n.child_by_field_name("body");
                let f = self.in_nested_loop(|s| {
                    let c = cond.map_or(Flow::Normal, |c| s.eval(c));
                    seq(c, || branches(body.map_or(Flow::Normal, |b| s.eval(b)), Flow::Diverging))
                });
                absorb_break(f)
            }
            "for_expression" => {
                let value = n.child_by_field_name("value").map_or(Flow::Normal, |v| self.eval(v));
                let body = n.child_by_field_name("body");
                seq(value, || absorb_break(self.in_nested_loop(|s| body.map_or(Flow::Normal, |b| s.eval(b)))))
            }
            "if_expression" => {
                let cond = n.child_by_field_name("condition").map_or(Flow::Normal, |c| self.eval(c));
                seq(cond, || {
                    let then = n.child_by_field_name("consequence").map_or(Flow::Normal, |c| self.eval(c));
                    let els = n.child_by_field_name("alternative").map_or(Flow::Normal, |a| self.eval(a));
                    branches(then, els)
                })
            }
            "match_expression" => {
                let value = n.child_by_field_name("value").map_or(Flow::Normal, |v| self.eval(v));
                seq(value, || {
                    let Some(body) = n.child_by_field_name("body") else { return Flow::Normal };
                    if named(body).iter().any(|arm| has_cfg_attribute(ctx, *arm)) {
                        return Flow::MayContinue;
                    }
                    let arms = named(body);
                    let mut acc = Flow::Diverging;
                    for arm in arms {
                        if arm.kind() == "match_arm"
                            && let Some(v) = arm.child_by_field_name("value")
                        {
                            acc = branches(acc, self.eval(v));
                        }
                    }
                    acc
                })
            }
            "break_expression" => {
                let label = label_of(ctx, n);
                let value = named(n).into_iter().find(|c| c.kind() != "label");
                seq(value.map_or(Flow::Normal, |v| self.eval(v)), || {
                    if let Some(l) = label
                        && let Some(e) = self.labels.iter_mut().rev().find(|e| e.0 == l)
                    {
                        e.1 = true;
                    }
                    Flow::Diverging
                })
            }
            "continue_expression" => match label_of(ctx, n) {
                Some(l) if Some(l) == self.main_label => Flow::MayContinue,
                Some(_) => Flow::Diverging,
                None if self.nested == 0 => Flow::MayContinue,
                None => Flow::Diverging,
            },
            "return_expression" => {
                let v = first_named(n).map_or(Flow::Normal, |v| self.eval(v));
                seq(v, || Flow::Diverging)
            }
            "binary_expression" => {
                let (Some(l), r) = (n.child_by_field_name("left"), n.child_by_field_name("right")) else {
                    return Flow::Normal;
                };
                if matches!(binary_op(n), Some("&&" | "||")) {
                    self.eval(l)
                } else {
                    seq(self.eval(l), || r.map_or(Flow::Normal, |r| self.eval(r)))
                }
            }
            "let_condition" => n.child_by_field_name("value").map_or(Flow::Normal, |v| self.eval(v)),
            "let_declaration" => {
                let v = n.child_by_field_name("value").map_or(Flow::Normal, |v| self.eval(v));
                match n.child_by_field_name("alternative") {
                    Some(els) => seq(v, || match self.eval(els) {
                        Flow::MayContinue => Flow::MayContinue,
                        _ => Flow::Normal,
                    }),
                    None => v,
                }
            }
            "expression_statement" => {
                let Some(e) = first_named(n) else { return Flow::Normal };
                let f = self.eval(e);
                // `Err(e)?;` and `None?;` have type `!` under the 2024 never-type fallback.
                if f == Flow::Normal && ctx.file.edition.is_some_and(|e| e >= 2024) && is_bare_residual_try(ctx, e) {
                    return Flow::Diverging;
                }
                f
            }
            "call_expression" => {
                let mut parts = Vec::new();
                if let Some(m) = method_call(ctx, n) {
                    parts.push(m.receiver);
                    parts.extend(m.args);
                } else {
                    parts.extend(n.child_by_field_name("function"));
                    parts.extend(crate::helpers::call_args(n));
                }
                seq(self.seq_all(parts), || if self.is_diverging_call(n) { Flow::Diverging } else { Flow::Normal })
            }
            "macro_invocation" => macro_flow(ctx, n),
            _ => {
                let mut c = n.walk();
                let kids: Vec<Node<'t>> = n.named_children(&mut c).collect();
                self.seq_all(kids)
            }
        }
    }

    fn eval_block(&mut self, b: Node<'t>) -> Flow {
        let label = label_of(self.ctx, b);
        if let Some(l) = label {
            self.labels.push((l, false));
        }
        let f = if has_cfg_attribute(self.ctx, b) {
            // Statements that may not exist in the configuration Clippy sees.
            Flow::MayContinue
        } else {
            let items: Vec<Node<'t>> = named(b).into_iter().filter(|c| c.kind() != "label").collect();
            self.seq_all(items)
        };
        if label.is_some() {
            let (_, reached) = self.labels.pop().unwrap_or(("", false));
            if f == Flow::Diverging && reached {
                return Flow::Normal;
            }
        }
        f
    }

    /// Calls of functions returning `!`: `std::process::exit`, `abort`, `unreachable_unchecked`,
    /// `panic_any`, `resume_unwind`, and functions of this file declared `-> !`.
    fn is_diverging_call(&self, call: Node<'t>) -> bool {
        // Cheap filter on the called name before resolving paths.
        let Some(mut f) = call.child_by_field_name("function") else { return false };
        if f.kind() == "generic_function" {
            let Some(g) = f.child_by_field_name("function") else { return false };
            f = g;
        }
        let name = match f.kind() {
            "identifier" => self.ctx.text(f),
            "scoped_identifier" => f.child_by_field_name("name").map_or("", |n| self.ctx.text(n)),
            "field_expression" => f.child_by_field_name("field").map_or("", |n| self.ctx.text(n)),
            _ => return false,
        };
        let std_name = matches!(name, "exit" | "abort" | "unreachable_unchecked" | "panic_any" | "resume_unwind");
        if !std_name && !file_index(self.ctx).fns.get(name).is_some_and(|s| s.iter().any(|s| s.ret == Ret::Never)) {
            return false;
        }
        if std_name
            && let Some(p) = call_path(self.ctx, call)
            && [
                "process::exit",
                "process::abort",
                "hint::unreachable_unchecked",
                "panic::panic_any",
                "panic::resume_unwind",
            ]
            .iter()
            .any(|r| is_std(&p, r))
        {
            return true;
        }
        callee_sigs(self.ctx, call).is_some_and(|s| s.iter().all(|s| s.ret == Ret::Never))
    }
}

/// Whether a block or match arm has a direct `#[cfg(..)]`-like attribute (`cfg`, `cfg_attr`
/// excluded).
fn has_cfg_attribute(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    let mut c = n.walk();
    n.children(&mut c).any(|ch| ch.kind() == "attribute_item" && crate::suppress::attribute_path(ctx, ch) == "cfg")
}

/// `Err(..)?` or `None?`.
fn is_bare_residual_try(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    if e.kind() != "try_expression" {
        return false;
    }
    let Some(inner) = first_named(e).map(strip_parens) else { return false };
    match inner.kind() {
        "identifier" => ctx.text(inner) == "None",
        "call_expression" => inner.child_by_field_name("function").is_some_and(|f| ctx.text(f) == "Err"),
        _ => false,
    }
}

/// Flow of a macro invocation: panics diverge, `todo!()` silences the lint like in Clippy,
/// well-known and local macros without `continue` complete normally, anything else is unknown.
pub fn macro_flow(ctx: &Ctx<'_>, mac: Node<'_>) -> Flow {
    if macro_has_token(ctx, mac, "continue") {
        return Flow::MayContinue;
    }
    let Some(name) = macro_name(ctx, mac) else { return Flow::MayContinue };
    let idx = file_index(ctx);
    if let Some(info) = idx.macros.get(name) {
        return if info.has_continue { Flow::MayContinue } else { Flow::Normal };
    }
    if name == "todo" {
        return Flow::MayContinue;
    }
    if DIVERGING_MACROS.contains(&name) {
        return Flow::Diverging;
    }
    if PLAIN_MACROS.contains(&name) { Flow::Normal } else { Flow::MayContinue }
}

/// A `loop` without a `break` that targets it has type `!`. Macros that may hide a `break`
/// count as one.
pub fn loop_never_exits(ctx: &Ctx<'_>, lp: Node<'_>) -> bool {
    let label = label_of(ctx, lp);
    let Some(body) = lp.child_by_field_name("body") else { return false };
    for d in ctx.descendants(body) {
        match d.kind() {
            "break_expression" => match label_of(ctx, d) {
                Some(l) => {
                    if Some(l) == label {
                        return false;
                    }
                }
                None => {
                    let target = ctx.ancestors(d).find(|a| {
                        matches!(
                            a.kind(),
                            "loop_expression"
                                | "while_expression"
                                | "for_expression"
                                | "closure_expression"
                                | "async_block"
                                | "function_item"
                                | "const_block"
                        )
                    });
                    if target.is_some_and(|t| t.id() == lp.id()) {
                        return false;
                    }
                }
            },
            "macro_invocation" if macro_may_break(ctx, d) => return false,
            _ => {}
        }
    }
    true
}

/// Whether a block (or expression) evidently completes normally: no jumps, panics or unknown
/// macros on the way.
pub fn completes_normally(ctx: &Ctx<'_>, n: Node<'_>) -> bool {
    FlowEval::new(ctx, None).eval(n) == Flow::Normal
}

// ---- unit values -----------------------------------------------------------------------------

/// The value of a block: its tail expression, including a block-like one (`if`, `match`,
/// `async {}`...) that tree-sitter wraps in an `expression_statement` without `;`
/// (`helpers::block_tail` misses those).
pub fn block_value(block: Node<'_>) -> Option<Node<'_>> {
    if let Some(t) = crate::helpers::block_tail(block) {
        return Some(t);
    }
    let last = *crate::helpers::block_items(block).last()?;
    if last.kind() != "expression_statement" {
        return None;
    }
    let semi = last.child(last.child_count().checked_sub(1)?)?;
    if semi.kind() == ";" { None } else { first_named(last) }
}

/// Whether an expression evidently has type `()`: `()`, a block without tail that completes,
/// `if` without `else`, `while`/`for` loops, assignments, calls of unit functions of this file,
/// and locals bound to one of these.
pub fn is_unit_value(ctx: &Ctx<'_>, e: Node<'_>) -> bool {
    unit_value(ctx, e, 0)
}

fn unit_value(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> bool {
    if depth > 4 {
        return false;
    }
    let e = strip_parens(e);
    match e.kind() {
        "unit_expression" => true,
        "block" | "unsafe_block" => {
            let b = if e.kind() == "unsafe_block" { first_named(e) } else { Some(e) };
            let Some(b) = b else { return false };
            if label_of(ctx, b).is_some() {
                return false;
            }
            match block_value(b) {
                Some(t) => unit_value(ctx, t, depth + 1),
                None => completes_normally(ctx, b),
            }
        }
        "if_expression" => e.child_by_field_name("alternative").is_none(),
        "while_expression" | "for_expression" | "assignment_expression" | "compound_assignment_expr" => true,
        "call_expression" => call_returns_unit(ctx, e),
        "identifier" => {
            if !file_index(ctx).unit_names.contains(ctx.text(e)) {
                return false;
            }
            let Some(b) = scope::binding_of(ctx, e) else { return false };
            if b.kind != scope::BindingKind::Let {
                return b.ty.is_some_and(|t| t.kind() == "unit_type");
            }
            match (b.ty, b.init) {
                (Some(t), _) => t.kind() == "unit_type",
                (None, Some(i)) => unit_value(ctx, i, depth + 1),
                _ => false,
            }
        }
        _ => false,
    }
}

// ---- how a variable is used ------------------------------------------------------------------

/// How an occurrence of a variable is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access<'t> {
    /// Read only (operands, `&x`, conditions, `x.field` reads...).
    Read,
    /// Assigned, `&mut` borrowed, or used in a way we can't classify.
    Mutate,
    /// Receiver of a method call (the method may take `&mut self`).
    Method(&'t str),
    /// Moved or copied by value (an argument, an initializer...): a `&mut` reference would be
    /// reborrowed there.
    Move,
    /// Scrutinee of a `match`, `if let` or `while let`; `true` when a pattern binds `ref mut`.
    Scrutinee(bool),
    /// Inside a macro's token tree.
    Macro,
}

/// How the variable occurrence `occ` (an identifier or `self`) is used, and the field path from
/// it to the place that is used (`x.a.b = 1` → `["a", "b"]`).
pub fn access_of<'t>(ctx: &Ctx<'t>, occ: Node<'t>) -> (Access<'t>, Vec<&'t str>) {
    let mut path = Vec::new();
    let mut cur = occ;
    loop {
        let Some(p) = ctx.parent(cur) else { return (Access::Mutate, path) };
        let is_field = |f: &str| p.child_by_field_name(f).is_some_and(|c| c.id() == cur.id());
        let access = match p.kind() {
            "parenthesized_expression" => None,
            "token_tree" => Some(Access::Macro),
            "field_expression" if is_field("value") => {
                let name = p.child_by_field_name("field").map_or("", |f| ctx.text(f));
                // `x.method()` and `x.method::<T>()`.
                let mut callee = p;
                if let Some(g) = ctx.parent(p)
                    && g.kind() == "generic_function"
                {
                    callee = g;
                }
                if let Some(call) = ctx.parent(callee)
                    && call.kind() == "call_expression"
                    && call.child_by_field_name("function").is_some_and(|f| f.id() == callee.id())
                {
                    return (Access::Method(name), path);
                }
                path.push(name);
                None
            }
            "index_expression" => {
                if first_named(p).is_some_and(|b| b.id() == cur.id()) {
                    None
                } else {
                    Some(Access::Read)
                }
            }
            "unary_expression" => match p.child(0).map(|o| o.kind()) {
                Some("*") => None,
                _ => Some(Access::Read),
            },
            "reference_expression" => {
                let mut c = p.walk();
                let is_mut = p.children(&mut c).any(|ch| ch.kind() == "mutable_specifier");
                Some(if is_mut { Access::Mutate } else { Access::Read })
            }
            "assignment_expression" => Some(if is_field("left") { Access::Mutate } else { Access::Move }),
            "compound_assignment_expr" => Some(if is_field("left") { Access::Mutate } else { Access::Read }),
            "binary_expression"
            | "type_cast_expression"
            | "range_expression"
            | "expression_statement"
            | "return_expression"
            | "break_expression"
            | "if_expression"
            | "while_expression" => Some(Access::Read),
            "call_expression" => Some(if is_field("function") { Access::Mutate } else { Access::Move }),
            "field_initializer" | "shorthand_field_initializer" | "tuple_expression" | "array_expression" => {
                // Destructuring assignment: `(a, b) = (b, a)`, `S { x, .. } = s`.
                Some(if is_destructuring_target(ctx, p) { Access::Mutate } else { Access::Move })
            }
            "arguments"
            | "base_field_initializer"
            | "for_expression"
            | "closure_expression"
            | "try_expression"
            | "await_expression"
            | "match_arm" => Some(Access::Move),
            "let_declaration" => {
                Some(if p.child_by_field_name("type").is_some() { Access::Move } else { Access::Read })
            }
            "match_expression" => {
                let arms = p.child_by_field_name("body").map(named).unwrap_or_default();
                let ref_mut =
                    arms.iter().any(|a| a.child_by_field_name("pattern").is_some_and(|pt| has_ref_mut(ctx, pt)));
                Some(Access::Scrutinee(ref_mut))
            }
            "let_condition" => {
                Some(Access::Scrutinee(p.child_by_field_name("pattern").is_some_and(|pt| has_ref_mut(ctx, pt))))
            }
            "block" => {
                // The block's value: moved out.
                Some(Access::Move)
            }
            _ => Some(Access::Mutate),
        };
        match access {
            Some(a) => return (a, path),
            None => cur = p,
        }
    }
}

/// Whether a tuple, array or struct expression is (inside) the left side of an assignment.
fn is_destructuring_target<'t>(ctx: &Ctx<'t>, mut n: Node<'t>) -> bool {
    while let Some(p) = ctx.parent(n) {
        match p.kind() {
            "tuple_expression"
            | "array_expression"
            | "field_initializer"
            | "shorthand_field_initializer"
            | "field_initializer_list"
            | "struct_expression"
            | "parenthesized_expression" => n = p,
            "assignment_expression" => return p.child_by_field_name("left").is_some_and(|l| l.id() == n.id()),
            _ => return false,
        }
    }
    false
}

fn has_ref_mut(ctx: &Ctx<'_>, pattern: Node<'_>) -> bool {
    std::iter::once(pattern).chain(ctx.descendants(pattern)).any(|d| {
        d.kind() == "ref_pattern" && {
            let mut c = d.walk();
            d.children(&mut c).any(|ch| matches!(ch.kind(), "mutable_specifier" | "mut_pattern"))
        }
    })
}

/// Read-only use of an identifier inside a formatting, assertion or logging macro: not followed
/// by `.`, `=` or `(`, not preceded by `mut`.
pub fn macro_read_only(ctx: &Ctx<'_>, occ: Node<'_>) -> bool {
    let Some(mac) = ctx.ancestors(occ).find(|a| a.kind() == "macro_invocation") else { return false };
    let Some(name) = macro_name(ctx, mac) else { return false };
    let formatting = matches!(
        name,
        "print"
            | "println"
            | "eprint"
            | "eprintln"
            | "format"
            | "format_args"
            | "panic"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "trace"
            | "debug"
            | "info"
            | "warn"
            | "error"
            | "unreachable"
            | "todo"
            | "unimplemented"
            | "dbg"
    );
    if !formatting {
        return false;
    }
    let next = occ.next_sibling().map(|n| n.kind());
    let prev = occ.prev_sibling().map(|n| n.kind());
    !matches!(
        next,
        Some("." | "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "|=" | "&=" | "^=" | "<<=" | ">>=" | "token_tree")
    ) && !matches!(prev, Some("mut"))
}

/// Occurrences of `name` (an identifier, or `self`) inside `scope`, macros included, binding
/// sites (patterns) excluded.
pub fn occurrences<'t>(ctx: &Ctx<'t>, scope_node: Node<'t>, name: &str) -> Vec<Node<'t>> {
    let self_ = name == "self";
    std::iter::once(scope_node)
        .chain(ctx.descendants(scope_node))
        .filter(|d| if self_ { d.kind() == "self" } else { d.kind() == "identifier" && ctx.text(*d) == name })
        .filter(|d| is_value_use(ctx, *d))
        .collect()
}

/// Whether an identifier (or `self`) is used as a value: not a binding site, a path segment,
/// a macro name, a label, or part of an attribute.
pub fn is_value_use(ctx: &Ctx<'_>, id: Node<'_>) -> bool {
    let Some(p) = ctx.parent(id) else { return false };
    match p.kind() {
        "scoped_identifier"
        | "scoped_type_identifier"
        | "label"
        | "lifetime"
        | "attribute"
        | "use_list"
        | "scoped_use_list"
        | "use_as_clause"
        | "use_declaration" => return false,
        "macro_invocation" if p.child_by_field_name("macro").is_some_and(|m| m.id() == id.id()) => return false,
        "token_tree" if ctx.ancestors(id).any(|a| matches!(a.kind(), "attribute_item" | "inner_attribute_item")) => {
            return false;
        }
        _ => {}
    }
    !is_binding_site(ctx, id)
}

/// Whether an identifier is bound by a pattern (`let x`, `Some(x) =>`, `|x|`, `for x in`).
pub fn is_binding_site(ctx: &Ctx<'_>, id: Node<'_>) -> bool {
    let mut cur = id;
    while let Some(p) = ctx.parent(cur) {
        if p.child_by_field_name("pattern").is_some_and(|c| c.id() == cur.id()) {
            return true;
        }
        match p.kind() {
            "closure_parameters" => return true,
            "match_pattern" if p.child_by_field_name("condition").is_some_and(|c| c.id() == cur.id()) => return false,
            k if k.ends_with("_pattern") => cur = p,
            _ => return false,
        }
    }
    false
}

/// Whether the identifier `occ` may refer to the binding declared by `decl` (unresolved
/// occurrences may).
pub fn may_refer_to(ctx: &Ctx<'_>, occ: Node<'_>, decl: Option<Node<'_>>) -> bool {
    let Some(decl) = decl else { return true };
    if occ.kind() != "identifier" {
        return true;
    }
    match scope::binding_of(ctx, occ) {
        Some(b) => b.decl.id() == decl.id(),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::with_ctx;

    #[test]
    fn unit_values() {
        with_ctx(
            "fn u() {} fn v() -> i32 { 1 } fn f() { let a = (); let b = u(); let c = v(); a; b; c; { u(); }; { return; }; if x { 1 }; }",
            |ctx| {
                let f = ctx.nodes.iter().rev().find(|n| n.kind() == "function_item").unwrap();
                let body = f.child_by_field_name("body").unwrap();
                let got: Vec<bool> = named(body)
                    .into_iter()
                    .filter(|s| s.kind() == "expression_statement")
                    .map(|s| is_unit_value(ctx, first_named(s).unwrap()))
                    .collect();
                assert_eq!(got, vec![true, true, false, true, false, true]);
            },
        );
    }

    #[test]
    fn accesses() {
        with_ctx(
            "fn f() { x = 1; x.a.b += 2; &mut x; &x; x.m(); g(x); x < 1; let y = x; match x { Some(ref mut z) => {} } println!(\"{}\", x); x.a[0] = 1; }",
            |ctx| {
                let got: Vec<String> = ctx
                    .nodes
                    .iter()
                    .filter(|n| n.kind() == "identifier" && ctx.text(**n) == "x")
                    .map(|n| {
                        let (a, p) = access_of(ctx, *n);
                        format!("{a:?}{p:?}")
                    })
                    .collect();
                assert_eq!(
                    got,
                    vec![
                        "Mutate[]",
                        "Mutate[\"a\", \"b\"]",
                        "Mutate[]",
                        "Read[]",
                        "Method(\"m\")[]",
                        "Move[]",
                        "Read[]",
                        "Read[]",
                        "Scrutinee(true)[]",
                        "Macro[]",
                        "Mutate[\"a\"]",
                    ]
                );
            },
        );
    }
}
