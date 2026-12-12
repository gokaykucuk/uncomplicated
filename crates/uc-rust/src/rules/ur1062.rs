//! I/O function calls should not be vulnerable to path injection attacks (taint analysis).
//!
//! `std::fs` / `tokio::fs` / `async_std::fs` functions (`read`, `read_to_string`, `write`,
//! `File::open`, `File::create`, `remove_file`, `OpenOptions::open`...), actix-files and Rocket
//! `NamedFile::open` and tower-http `ServeFile::new` with a path built from request data.
//! `file_name()` sanitizes, and so does a `starts_with` check of the (canonicalized) path; Rocket's
//! `PathBuf` segments reject `..`.
use crate::prelude::*;
use crate::taint;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const MSG: &str = "Change this code to not construct the path from user-controlled data.";

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        taint::report(ctx, taint::PATH, MSG);
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn actix() {
        check(
            "UR1062",
            r#"
use std::path::Path;
use actix_web::{get, web, HttpResponse};

#[get("/files/{name}")]
async fn file(name: web::Path<String>) -> HttpResponse {
    let data = std::fs::read(format!("uploads/{}", name)).unwrap(); // Noncompliant {{Change this code to not construct the path from user-controlled data.}}
    let p = Path::new("uploads").join(name.as_str());
    let s = std::fs::read_to_string(&p); // Noncompliant
    let base = Path::new("uploads");
    let safe = base.join(Path::new(name.as_str()).file_name().unwrap());
    let _ = std::fs::read(&safe);
    let full = base.join(name.as_str()).canonicalize().unwrap();
    if !full.starts_with(base) {
        return HttpResponse::Forbidden().finish();
    }
    let _ = std::fs::remove_file(&full);
    let _ = std::fs::OpenOptions::new().write(true).open(base.join(name.as_str())); // Noncompliant
    let _ = actix_files::NamedFile::open(format!("static/{}", name)); // Noncompliant
    let _ = std::fs::read("uploads/index.html");
    HttpResponse::Ok().finish()
}

fn main() {
    let _ = std::fs::read(std::env::args().nth(1).unwrap());
}
"#,
        );
    }

    #[test]
    fn rocket() {
        check(
            "UR1062",
            r#"
use std::path::{Path, PathBuf};
use rocket::fs::NamedFile;

#[get("/static/<file..>")]
async fn files(file: PathBuf) -> Option<NamedFile> {
    NamedFile::open(Path::new("static/").join(file)).await.ok()
}

#[get("/raw?<name>&<n>")]
fn raw(name: &str, n: usize) -> String {
    let _ = std::fs::read_to_string(format!("data/{n}"));
    std::fs::read_to_string(format!("data/{name}")).unwrap() // Noncompliant
}

#[post("/upload/<name>", data = "<body>")]
async fn upload(name: String, body: String, other: String) -> std::io::Result<()> {
    tokio::fs::write(&other, &body).await?;
    tokio::fs::write(format!("up/{}", name), body).await // Noncompliant
}
"#,
        );
    }
}
