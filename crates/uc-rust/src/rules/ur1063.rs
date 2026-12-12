//! HTTP request redirections should not be open to forging attacks (taint analysis).
//!
//! axum and Rocket `Redirect::to` / `temporary` / `permanent`..., actix-web `web::Redirect::to`,
//! and `Location` headers (`append_header((header::LOCATION, ..))`, `.header("Location", ..)`)
//! set from request data, unless a literal prefix fixes the host or keeps the URL on this site.
use crate::prelude::*;
use crate::taint;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const MSG: &str = "Change this code to not perform redirects based on user-controlled data.";

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        taint::report(ctx, taint::REDIRECT, MSG);
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn rule() {
        check(
            "UR1063",
            r#"
use axum::{extract::Query, response::Redirect};
use actix_web::{http::header, web, HttpRequest, HttpResponse};

#[derive(Deserialize)]
struct Next {
    next: String,
}

async fn login(Query(q): Query<Next>) -> Redirect {
    Redirect::to(&q.next) // Noncompliant {{Change this code to not perform redirects based on user-controlled data.}}
}

async fn login2(Query(q): Query<Next>) -> Redirect {
    let _ = Redirect::temporary(&format!("/users/{}", q.next));
    let _ = Redirect::to(&format!("https://example.com/{}", q.next));
    Redirect::to(&format!("/{}", q.next)) // Noncompliant
}

async fn login3(Query(q): Query<Next>) -> Redirect {
    if q.next.starts_with('/') && !q.next.starts_with("//") {
        return Redirect::to(&q.next);
    }
    Redirect::to(&q.next) // Noncompliant
}

async fn login4(Query(q): Query<Next>) -> Result<Redirect, String> {
    if !q.next.starts_with('/') || q.next.starts_with("//") {
        return Err(format!("bad target {}", q.next));
    }
    Ok(Redirect::to(&q.next))
}

async fn login5(Query(q): Query<Next>) -> Redirect {
    if !is_local(&q.next) {
        Redirect::to(&q.next) // Noncompliant
    } else {
        Redirect::to(&q.next)
    }
}

async fn go(q: web::Query<Next>) -> HttpResponse {
    HttpResponse::Found().append_header((header::LOCATION, q.next.as_str())).finish() // Noncompliant
}

async fn go2(q: web::Query<Next>, req: HttpRequest) -> HttpResponse {
    let _ = HttpResponse::Found().insert_header(("Location", "/home")).finish();
    let _ = HttpResponse::Found().insert_header(("Location", req.path())).finish();
    HttpResponse::Found().insert_header(("location", req.query_string())).finish() // Noncompliant
}
"#,
        );
    }
}
