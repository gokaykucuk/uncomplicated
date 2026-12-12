//! Server-side requests should not be vulnerable to forging attacks (taint analysis).
//!
//! `reqwest::get`, `Client::get` / `post` / `request`... (reqwest, ureq agents, awc, surf,
//! isahc), `ureq::get`, `attohttpc::get`, `minreq::get` with a URL from request data, unless a
//! literal prefix fixes the host.
use crate::prelude::*;
use crate::taint;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const MSG: &str = "Change this code to not construct the URL from user-controlled data.";

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        taint::report(ctx, taint::SSRF, MSG);
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn rule() {
        check(
            "UR1064",
            r#"
use std::collections::HashMap;
use axum::{extract::{Query, State}, routing::post, Router};
use url::Url;

struct AppState {
    client: reqwest::Client,
}

async fn proxy(Query(p): Query<HashMap<String, String>>, State(client): State<reqwest::Client>) {
    let url = p.get("url").unwrap();
    let _ = reqwest::get(url).await; // Noncompliant {{Change this code to not construct the URL from user-controlled data.}}
    let _ = client.get(url).send().await; // Noncompliant
    let _ = client.get(format!("https://api.example.com/users/{}", url)).send().await;
    let _ = ureq::get(&format!("http://{}", url)).call(); // Noncompliant
    let u: Url = url.parse().unwrap();
    let _ = client.post(u).send().await; // Noncompliant
    let cache: HashMap<String, String> = HashMap::new();
    let _ = cache.get(url);
}

async fn fetch(State(state): State<Arc<AppState>>, body: String) {
    let _ = state.client.get(&body).send().await; // Noncompliant
    let c = reqwest::Client::new();
    let _ = c.request(reqwest::Method::GET, body.trim()).send().await; // Noncompliant
}

async fn checked_host(Query(p): Query<HashMap<String, String>>) -> Result<String, StatusCode> {
    let raw = p.get("url").ok_or(StatusCode::BAD_REQUEST)?;
    let url = Url::parse(raw).map_err(|_| StatusCode::BAD_REQUEST)?;
    let _ = reqwest::get(url.as_str()).await; // Noncompliant
    if url.host_str() != Some("api.example.com") {
        return Err(StatusCode::FORBIDDEN);
    }
    let _ = reqwest::get(url.as_str()).await;
    Ok(String::new())
}

async fn not_routed(State(state): State<Arc<AppState>>, body: String) {
    let _ = state.client.get(&body).send().await;
}

fn app() -> Router {
    Router::new().route("/fetch", post(fetch))
}
"#,
        );
    }
}
