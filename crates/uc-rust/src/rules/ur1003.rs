//! TLS certificate verification should not be disabled.
//!
//! - reqwest / native-tls / hyper-tls / tokio-native-tls builders:
//!   `danger_accept_invalid_certs(true)`, `danger_accept_invalid_hostnames(true)`;
//! - ureq: `disable_verification(true)`; isahc: `SslOption::DANGER_ACCEPT_INVALID_CERTS|HOSTS`;
//! - OpenSSL / BoringSSL clients: `set_verify(SslVerifyMode::NONE)`, a verify callback that
//!   returns `true`, `set_verify_hostname(false)`, `verify_hostname(false)` (server-side
//!   `SslVerifyMode::NONE` only means "no client certificate" and is not reported);
//! - rustls: a `ServerCertVerifier` whose `verify_server_cert` returns
//!   `ServerCertVerified::assertion()` unconditionally.
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

fn remove(what: &str) -> String {
    format!("Enable TLS certificate verification: remove \"{what}\".")
}

const ACCEPT_ALL: &str = "Enable TLS certificate verification: this verifier accepts every certificate.";

fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// `SslVerifyMode::NONE` / `SslVerifyMode::empty()`.
fn verify_none(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    let t = compact(ctx.text(strip_parens(n)));
    t.ends_with("SslVerifyMode::NONE") || t.ends_with("SslVerifyMode::empty()")
}

/// A closure whose body is the literal `true` (with nothing conditional before it).
fn accepts_all(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    let n = strip_parens(n);
    if n.kind() != "closure_expression" {
        return false;
    }
    let Some(body) = n.child_by_field_name("body") else { return false };
    let tail = if body.kind() == "block" { block_tail(body) } else { Some(body) };
    tail.is_some_and(|t| ctx.text(t) == "true")
        && !ctx
            .descendants(body)
            .any(|d| matches!(d.kind(), "if_expression" | "match_expression" | "return_expression"))
}

/// Whether the OpenSSL code around `n` configures a client (a server not asking for client
/// certificates is fine).
fn client_side(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    let scope = ctx.enclosing_fn_item(n).map_or(ctx.src, |f| ctx.text(f));
    let has = |k: &str| scope.contains(k);
    (has("SslConnector") || has("tls_client") || has("connect"))
        && !(has("SslAcceptor") || has("tls_server") || has("accept"))
}

/// Span of `name(args)` in `receiver.name(args)` (not the whole builder chain).
fn method_span(m: &MethodCall<'_>) -> Span {
    Span::new(m.name_node.start_byte() as u32, m.call.end_byte() as u32)
}

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        let src = ctx.src.as_bytes();
        let has = |k: &[u8]| memchr::memmem::find(src, k).is_some();
        let danger = has(b"danger_accept_invalid") || has(b"DANGER_ACCEPT_INVALID");
        let ureq = has(b"disable_verification") && has(b"ureq");
        let openssl = (has(b"openssl") || has(b"boring")) && (has(b"set_verify") || has(b"verify_hostname"));
        let rustls = has(b"verify_server_cert");
        if !(danger || ureq || openssl || rustls) {
            return;
        }
        for &n in &ctx.nodes {
            match n.kind() {
                "call_expression" => {
                    let Some(m) = method_call(ctx, n) else { continue };
                    let lit = |v: &str| m.args.len() == 1 && ctx.text(strip_parens(m.args[0])) == v;
                    let what = match m.name {
                        "danger_accept_invalid_certs" | "danger_accept_invalid_hostnames" if danger && lit("true") => {
                            format!("{}(true)", m.name)
                        }
                        "disable_verification" if ureq && lit("true") => "disable_verification(true)".to_string(),
                        "set_verify_hostname" | "verify_hostname" if openssl && lit("false") => {
                            format!("{}(false)", m.name)
                        }
                        "set_verify" | "set_verify_callback" if openssl && client_side(ctx, n) => {
                            if m.args.first().is_some_and(|a| verify_none(ctx, *a)) {
                                format!("{}(SslVerifyMode::NONE)", m.name)
                            } else if m.name == "set_verify_callback"
                                && m.args.get(1).is_some_and(|a| accepts_all(ctx, *a))
                            {
                                "set_verify_callback(.., |_, _| true)".to_string()
                            } else {
                                continue;
                            }
                        }
                        _ => continue,
                    };
                    ctx.report_span(method_span(&m), remove(&what));
                }
                "scoped_identifier" if danger => {
                    let t = compact(ctx.text(n));
                    if (t.ends_with("SslOption::DANGER_ACCEPT_INVALID_CERTS")
                        || t.ends_with("SslOption::DANGER_ACCEPT_INVALID_HOSTS"))
                        && !ctx.parent(n).is_some_and(|p| p.kind() == "scoped_identifier")
                        && !ctx.ancestors(n).any(|a| a.kind() == "use_declaration")
                    {
                        let what = t.rsplit("::").next().unwrap_or("");
                        ctx.report(n, remove(&format!("SslOption::{what}")));
                    }
                }
                "function_item" if rustls => {
                    if let Some(name) = n.child_by_field_name("name")
                        && ctx.text(name) == "verify_server_cert"
                        && let Some((_, Some(tr))) = enclosing_impl(ctx, n)
                        && type_name(ctx, tr) == "ServerCertVerifier"
                        && let Some(body) = n.child_by_field_name("body")
                        && let Some(a) = unconditional_assertion(ctx, body)
                    {
                        ctx.report(a, ACCEPT_ALL);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The `ServerCertVerified::assertion()` call of a body that returns it whatever the input:
/// `Ok(ServerCertVerified::assertion())` as its value, no branching, no other calls (logging
/// macros aside).
fn unconditional_assertion<'t>(ctx: &Ctx<'t>, body: Nd<'t>) -> Option<Nd<'t>> {
    let tail = block_tail(body)?;
    let tail = match tail.kind() {
        "return_expression" => first_named(tail)?,
        _ => tail,
    };
    if call_path(ctx, tail).as_deref() != Some("std::result::Result::Ok") {
        return None;
    }
    let inner = *call_args(tail).first()?;
    let p = call_path(ctx, inner)?;
    if !p.ends_with("ServerCertVerified::assertion") {
        return None;
    }
    let branching = ctx.descendants(body).any(|d| {
        matches!(
            d.kind(),
            "if_expression"
                | "match_expression"
                | "try_expression"
                | "for_expression"
                | "while_expression"
                | "loop_expression"
        ) || (d.kind() == "call_expression" && d != tail && d != inner)
    });
    (!branching).then_some(inner)
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn builders() {
        check(
            "UR1003",
            r#"
fn f(insecure: bool) -> reqwest::Result<()> {
    let _ = reqwest::Client::builder()
        .danger_accept_invalid_certs(true) // Noncompliant {{Enable TLS certificate verification: remove "danger_accept_invalid_certs(true)".}}
        .build()?;
    let _ = reqwest::Client::builder().danger_accept_invalid_hostnames(true).build()?; // Noncompliant
    let _ = reqwest::Client::builder().danger_accept_invalid_certs(insecure).build()?;
    let _ = reqwest::Client::builder().danger_accept_invalid_certs(false).build()?;
    let _ = native_tls::TlsConnector::builder().danger_accept_invalid_certs(true).build(); // Noncompliant
    let _ = isahc::HttpClient::builder().ssl_options(SslOption::DANGER_ACCEPT_INVALID_CERTS); // Noncompliant {{Enable TLS certificate verification: remove "SslOption::DANGER_ACCEPT_INVALID_CERTS".}}
    Ok(())
}

fn g() {
    let tls = ureq::tls::TlsConfig::builder().disable_verification(true).build(); // Noncompliant
}
"#,
        );
    }

    #[test]
    fn openssl() {
        check(
            "UR1003",
            r#"
use openssl::ssl::{SslAcceptor, SslConnector, SslMethod, SslVerifyMode};

fn client(host: &str) -> Result<(), Error> {
    let mut b = SslConnector::builder(SslMethod::tls())?;
    b.set_verify(SslVerifyMode::NONE); // Noncompliant {{Enable TLS certificate verification: remove "set_verify(SslVerifyMode::NONE)".}}
    b.set_verify_callback(SslVerifyMode::PEER, |_, _| true); // Noncompliant
    b.set_verify_callback(SslVerifyMode::PEER, |ok, ctx| { if !ok { log(ctx) } ok });
    b.set_verify(SslVerifyMode::PEER);
    let c = b.build().configure()?.verify_hostname(false); // Noncompliant
    Ok(())
}

fn server() -> Result<(), Error> {
    let mut b = SslAcceptor::mozilla_intermediate(SslMethod::tls())?;
    b.set_verify(SslVerifyMode::NONE);
    Ok(())
}
"#,
        );
    }

    #[test]
    fn rustls() {
        check(
            "UR1003",
            r#"
use rustls::client::danger::{ServerCertVerified, ServerCertVerifier};

#[derive(Debug)]
struct NoVerifier;

impl ServerCertVerifier for NoVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion()) // Noncompliant {{Enable TLS certificate verification: this verifier accepts every certificate.}}
    }
}

struct Pinned(Vec<u8>);

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() == self.0.as_slice() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("pin mismatch".into()))
        }
    }
}
"#,
        );
    }
}
