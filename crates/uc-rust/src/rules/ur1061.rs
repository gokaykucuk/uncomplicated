//! OS commands should not be vulnerable to command injection attacks (taint analysis).
//!
//! The program of `Command::new` (std, tokio, async-process...) built from request data, or the
//! script of a shell (`sh -c`, `cmd /C`, as `.arg` / `.args` after the flag) built from request
//! data or `std::env::args()`. Arguments of other programs are not reported.
use crate::prelude::*;
use crate::taint;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const MSG: &str = "Change this code to not construct the OS command from user-controlled data.";

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        taint::report(ctx, taint::CMD, MSG);
        taint::report(ctx, taint::SHELL, MSG);
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn rule() {
        check(
            "UR1061",
            r#"
use std::collections::HashMap;
use std::process::Command;
use axum::extract::Query;

async fn run(Query(p): Query<HashMap<String, String>>) {
    let cmd = p.get("cmd").unwrap();
    Command::new(cmd).output(); // Noncompliant {{Change this code to not construct the OS command from user-controlled data.}}
    Command::new("sh").arg("-c").arg(format!("ls {}", cmd)).output(); // Noncompliant
    Command::new("ls").arg(cmd).output();
    Command::new("bash").args(["-c", cmd]).output(); // Noncompliant
    Command::new("cmd").args(&["/C", &format!("dir {cmd}")]).output(); // Noncompliant
    let mut c = tokio::process::Command::new("sh");
    c.arg("-c");
    c.arg(cmd); // Noncompliant
    Command::new("git").args(["log", "--oneline"]).output();
    Command::new("sh").arg("-c").arg("ls -l").output();
    let allowed = ["ls", "pwd"];
    if !allowed.contains(&cmd.as_str()) {
        return;
    }
    Command::new(cmd).output();
}

fn main() {
    let script = std::env::args().nth(1).unwrap();
    Command::new("sh").arg("-c").arg(&script).status(); // Noncompliant
    Command::new(&script).status();
}
"#,
        );
    }
}
