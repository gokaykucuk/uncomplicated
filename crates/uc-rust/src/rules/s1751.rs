//! Loops with at most one iteration should be refactored (Clippy `never_loop`).
//!
//! The body of every `loop`, `while` and `for` is evaluated like Clippy does: a loop whose body
//! never completes normally and never `continue`s the loop (every path ends in `break`,
//! `return`, a `continue` of another loop or a panic) never loops. Diverging calls are the
//! panic macros, `std::process::exit`/`abort` and functions of the file declared `-> !`;
//! macros we can't see into (unknown macros, `todo!()`, any macro with `continue` inside) are
//! assumed to `continue`, which silences the loop.
use crate::helpers_loops::{Flow, FlowEval, reset_index};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["loop_expression", "while_expression", "for_expression"]
    }

    fn run_once(&self, _: &Ctx<'_>) {
        reset_index();
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if FlowEval::new(ctx, Some(node)).main_loop(node) == Flow::Diverging {
            ctx.report(node, message("S1751"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::analyze::ProjectInfo;
    use crate::test_util::*;

    #[test]
    fn never_loops() {
        check(
            "S1751",
            r#"
fn diverge() -> ! { panic!() }

fn simple() {
    loop { // Noncompliant {{Refactor this loop to perform more than one iteration or remove it.}}
        break;
    }
    for x in v { // Noncompliant
        return Some(x);
    }
    while cond() { // Noncompliant
        break;
    }
    while let Some(x) = v.pop() { // Noncompliant
        if x > 0 { break; } else { return; }
    }
}

fn nested() {
    'outer: loop {
        loop { // Noncompliant
            continue 'outer;
        }
    }
    loop { // Noncompliant
        for i in 0..10 {
            if i > 2 { break; }
        }
        break;
    }
    'a: loop { // Noncompliant
        'b: loop { // Noncompliant
            break 'a;
        }
    }
    loop { // Noncompliant
        let x = loop { break 5; }; // Noncompliant
        break;
    }
    'o: for i in 0..3 {
        for j in 0..3 { // Noncompliant
            continue 'o;
        }
        return;
    }
    'a: loop {
        while cond() { // Noncompliant
            continue 'a;
        }
        break;
    }
    loop { // Noncompliant
        loop {}
    }
    let res = 'outer: loop { // Noncompliant
        if let Some(m) = poll() {
            break 'outer Some(m);
        }
        loop {
            let t = if let Some(t) = poll() { t } else { continue; };
            if t > 0 { break 'outer Some(t); }
        }
    };
    loop {
        loop {
            if cond() { m!(); }
        }
    }
}

fn diverging_calls() {
    loop { // Noncompliant
        panic!("x");
    }
    loop { // Noncompliant
        std::process::exit(1);
    }
    loop { // Noncompliant
        diverge();
    }
    loop { // Noncompliant
        unreachable!()
    }
    loop { // Noncompliant
        if cond() { panic!() } else { break }
    }
}

fn branches(x: i32, o: Option<i32>) {
    loop { // Noncompliant
        match cond() {
            true => break,
            false => return,
        }
    }
    loop { // Noncompliant
        let Some(y) = o else { break };
        return;
    }
    loop { // Noncompliant
        'b: {
            if cond() { break 'b; }
            return;
        }
        break;
    }
    loop { // Noncompliant
        let f = || { return 1; };
        break;
    }
    loop { // Noncompliant
        let _ = match x { 1 => break, _ => return };
    }
    loop { // Noncompliant
        cond() || { break };
        break;
    }
    for i in 0..10 { // Noncompliant
        println!("{i}");
        break;
    }
}
"#,
        );
    }

    #[test]
    fn loops_that_loop() {
        check(
            "S1751",
            r#"
macro_rules! skip { () => { continue }; }

fn f(o: Option<i32>, x: i32) {
    loop {
        if cond() { continue; }
        break;
    }
    'outer: loop {
        for i in 0..10 {
            if i > 2 { continue 'outer; }
        }
        break;
    }
    loop {
        todo!();
    }
    loop {
        if cond() { skip!(); }
        break;
    }
    loop {
        if cond() { unknown_macro!(); }
        break;
    }
    loop {
        let Some(y) = o else { continue };
        break;
    }
    loop {
        'b: {
            if cond() { break 'b; }
            return;
        }
    }
    loop {
        match cond() {
            true => break,
            false => {}
        }
    }
    loop {
        if cond() && { break } {}
    }
    loop {
        if cond() { break }
    }
    while cond() {
        if done() { return; }
    }
    for i in 0..10 {
        if i == x { return; }
    }
    loop {
        let x = next()?;
        if x { break; }
    }
    loop {
        Err(())?;
    }
    loop {
        #[cfg(test)]
        {
            continue;
        }
        break;
    }
    loop {
        match x {
            #[cfg(test)]
            1 => {}
            _ => break,
        }
    }
}
"#,
        );
    }

    #[test]
    fn edition_2024_fallback() {
        let code = r#"
fn f(v: &[i32]) -> Result<(), ()> {
    for x in v { // Noncompliant
        Err(())?;
    }
    Ok(())
}
"#;
        check_project("S1751", &ProjectInfo { edition: Some(2024), ..Default::default() }, code);
        check_project(
            "S1751",
            &ProjectInfo { edition: Some(2021), ..Default::default() },
            &code.replace("// Noncompliant", ""),
        );
    }
}
