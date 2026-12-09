//! Lock guards should not be dropped right away (`clippy::let_underscore_lock`).
//!
//! `let _ = m.lock();` (or `try_lock`, `read`, `write`, their `try_*`, `*_for`, `*_until` and
//! `read_recursive` forms) on a `parking_lot`/`lock_api` `Mutex`, `FairMutex` or `RwLock`, also
//! inside a tuple or `Some(..)`. The receiver must evidently be such a lock (binding, `self`
//! field or static type, constructor). `std` locks are rustc's deny-by-default
//! `let_underscore_lock`, not Clippy's.
use crate::helpers_api::evident_type;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const MUTEXES: &[&str] = &["parking_lot::Mutex", "parking_lot::FairMutex", "lock_api::Mutex"];
const RWLOCKS: &[&str] = &["parking_lot::RwLock", "lock_api::RwLock"];

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["let_declaration"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if !node.child_by_field_name("pattern").is_some_and(|p| p.kind() == "_")
            || node.child_by_field_name("alternative").is_some()
        {
            return;
        }
        let Some(value) = node.child_by_field_name("value") else { return };
        if holds_guard(ctx, value, 0) {
            ctx.report(node, message("S7450"));
        }
    }
}

/// Whether the value is (or contains, in a tuple, array or `Some`) a guard of a sync lock.
fn holds_guard(ctx: &Ctx<'_>, e: Nd<'_>, depth: u32) -> bool {
    let e = strip_parens(e);
    if depth > 3 {
        return false;
    }
    match e.kind() {
        "tuple_expression" | "array_expression" => named(e).into_iter().any(|c| holds_guard(ctx, c, depth + 1)),
        "call_expression" => {
            if let Some(m) = method_call(ctx, e) {
                let mutex = match m.name {
                    "lock" | "try_lock" | "try_lock_for" | "try_lock_until" => true,
                    "read"
                    | "write"
                    | "try_read"
                    | "try_write"
                    | "try_read_for"
                    | "try_read_until"
                    | "try_write_for"
                    | "try_write_until"
                    | "read_recursive"
                    | "try_read_recursive"
                    | "try_read_recursive_for"
                    | "try_read_recursive_until" => false,
                    _ => return false,
                };
                if m.args.len() != usize::from(m.name.ends_with("_for") || m.name.ends_with("_until")) {
                    return false;
                }
                evident_type(ctx, m.receiver).is_some_and(|t| t.is(if mutex { MUTEXES } else { RWLOCKS }))
            } else {
                call_path(ctx, e).is_some_and(|p| p == "std::option::Option::Some")
                    && call_args(e).first().is_some_and(|a| holds_guard(ctx, *a, depth + 1))
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn let_underscore_lock() {
        check(
            "S7450",
            r#"
use std::sync::Arc;
use parking_lot::{Mutex, RwLock};

static GLOBAL: Mutex<u8> = parking_lot::const_mutex(0);
static LAZY: std::sync::LazyLock<RwLock<Vec<u8>>> = std::sync::LazyLock::new(|| RwLock::new(Vec::new()));

struct S { m: Mutex<u8>, r: Arc<RwLock<u8>> }

impl S {
    fn f(&self) {
        let _ = self.m.lock(); // Noncompliant {{Refactor this code to not drop the lock guard immediately after acquiring it.}}
        let _ = self.r.write(); // Noncompliant
        let _lock = self.m.lock();
    }
}

fn f(m: &Mutex<i32>, r: &RwLock<i32>, fm: &parking_lot::FairMutex<i32>, rm: &parking_lot::ReentrantMutex<i32>) {
    let _ = m.lock(); // Noncompliant
    let _ = m.try_lock(); // Noncompliant
    let _ = r.read(); // Noncompliant
    let _ = r.write(); // Noncompliant
    let _ = fm.lock(); // Noncompliant
    let _: parking_lot::MutexGuard<i32> = m.lock(); // Noncompliant
    let _ = parking_lot::Mutex::new(1).lock(); // Noncompliant
    let _ = (m.lock(), 1); // Noncompliant
    let _ = Some(m.lock()); // Noncompliant
    let _ = m.try_lock_for(std::time::Duration::from_secs(1)); // Noncompliant
    let _ = GLOBAL.lock(); // Noncompliant
    let _ = LAZY.read(); // Noncompliant
    let a = Arc::new(Mutex::new(0));
    let _ = a.lock(); // Noncompliant

    let _x = m.lock();
    let _ = r.upgradable_read(); // not a guard Clippy knows
    let _ = rm.lock();
    _ = m.lock();
    let _ = m.data_ptr();
    drop(m.lock());
}

fn std_locks(m: &std::sync::Mutex<i32>, o: &Other) {
    let _ = m.lock(); // rustc's lint
    let _ = o.lock();
    let _ = std::io::stdout().lock();
}
"#,
        );
    }
}
