//! Endpoints should not be vulnerable to reflected cross-site scripting attacks (taint analysis).
//!
//! Request data in an HTML response: axum `Html(..)`, Rocket `RawHtml(..)`, warp
//! `reply::html(..)`, or the body of an actix-web / `http` response builder whose content type
//! is HTML. HTML escaping (any function the analysis doesn't know) sanitizes.
use crate::prelude::*;
use crate::taint;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const MSG: &str = "Change this code to not reflect user-controlled data.";

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        taint::report(ctx, taint::XSS, MSG);
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn rule() {
        check(
            "UR1065",
            r#"
use axum::{extract::{Path, Query}, response::Html, routing::get, Router};
use actix_web::{web, HttpResponse};
use rocket::response::content::RawHtml;

#[derive(Deserialize)]
struct Params {
    name: String,
    page: u32,
}

async fn hello(Path(name): Path<String>) -> Html<String> {
    Html(format!("<h1>Hello, {name}!</h1>")) // Noncompliant {{Change this code to not reflect user-controlled data.}}
}

async fn escaped(Query(q): Query<Params>) -> Html<String> {
    Html(format!("<p>{}</p>", html_escape::encode_text(&q.name)))
}

async fn count(Query(q): Query<Params>) -> Html<String> {
    Html(format!("<p>{}</p>", q.page))
}

async fn body(text: String) -> Html<String> {
    Html(text) // Noncompliant
}

async fn not_routed(text: String) -> Html<String> {
    Html(text)
}

fn app() -> Router {
    Router::new()
        .route("/body", get(body))
        .route("/inline/{name}", get(|Path(name): Path<String>| async move {
            Html(format!("<p>{name}</p>")) // Noncompliant
        }))
}

async fn ax(q: web::Query<Params>) -> HttpResponse {
    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(format!("<p>{}</p>", q.name)) // Noncompliant
}

async fn plain(q: web::Query<Params>) -> HttpResponse {
    HttpResponse::Ok().content_type("text/plain").body(format!("{}", q.name))
}

#[get("/hello/<name>")]
fn rocket_hello(name: &str) -> RawHtml<String> {
    RawHtml(format!("<b>{}</b>", name)) // Noncompliant
}
"#,
        );
    }
}
