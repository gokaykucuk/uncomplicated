//! Weak hash functions MD5 and SHA-1 should not be used.
//!
//! Calls into the MD5 and SHA-1 implementations of the common crates: `md5` (`compute`,
//! `Context`, RustCrypto's `Md5`), `sha1` / `sha1_smol` / `sha-1` (`Sha1`), rust-crypto, and the
//! OpenSSL / BoringSSL bindings (`MessageDigest::md5()`, `MessageDigest::sha1()`, `sha::sha1`),
//! plus ring's `SHA1_FOR_LEGACY_USE_ONLY`. HMAC constructions (`Hmac<Sha1>`) are not reported,
//! nor is SHA-1 in a WebSocket handshake, which the protocol mandates.
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Resolved call paths: (prefix, algorithm). A prefix ending in `::` matches any associated
/// function of the type (`Sha1::new`, `Sha1::digest`, `Sha1::default`...).
const CALLS: &[(&str, &str)] = &[
    ("md5::compute", "MD5"),
    ("md5::Context::new", "MD5"),
    ("md5::Md5::", "MD5"),
    ("crypto::md5::Md5::new", "MD5"),
    ("openssl::hash::MessageDigest::md5", "MD5"),
    ("boring::hash::MessageDigest::md5", "MD5"),
    ("sha1::Sha1::", "SHA-1"),
    ("sha1_smol::Sha1::", "SHA-1"),
    ("sha_1::Sha1::", "SHA-1"),
    ("crypto::sha1::Sha1::new", "SHA-1"),
    ("openssl::hash::MessageDigest::sha1", "SHA-1"),
    ("boring::hash::MessageDigest::sha1", "SHA-1"),
    ("openssl::sha::sha1", "SHA-1"),
    ("openssl::sha::Sha1::new", "SHA-1"),
    ("boring::sha::sha1", "SHA-1"),
    ("boring::sha::Sha1::new", "SHA-1"),
];

fn algorithm(path: &str) -> Option<&'static str> {
    CALLS.iter().find(|(p, _)| if p.ends_with("::") { path.starts_with(p) } else { path == *p }).map(|(_, a)| *a)
}

use crate::taint::{local_types, shadowed};

fn message(algo: &str) -> String {
    format!("Use a stronger hash function such as SHA-256 instead of {algo}.")
}

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        let src = ctx.src.as_bytes();
        let has = |k: &[u8]| memchr::memmem::find(src, k).is_some();
        if !(has(b"md5") || has(b"Md5") || has(b"sha1") || has(b"Sha1") || has(b"SHA1")) {
            return;
        }
        // The WebSocket opening handshake (RFC 6455) is defined with SHA-1.
        if has(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11") {
            return;
        }
        let local = local_types(ctx);
        for &n in &ctx.nodes {
            match n.kind() {
                "call_expression" => {
                    if let Some(p) = call_path(ctx, n)
                        && let Some(algo) = algorithm(&p)
                        && !shadowed(ctx, n, &local)
                    {
                        ctx.report(n, message(algo));
                    }
                }
                "identifier" | "scoped_identifier" if ctx.text(n).ends_with("SHA1_FOR_LEGACY_USE_ONLY") => {
                    if ctx.parent(n).is_some_and(|p| matches!(p.kind(), "scoped_identifier" | "use_as_clause"))
                        || ctx.ancestors(n).any(|a| a.kind() == "use_declaration")
                    {
                        continue;
                    }
                    let p = resolve(ctx, &path_text(ctx, n));
                    if p == "ring::digest::SHA1_FOR_LEGACY_USE_ONLY" {
                        ctx.report(n, message("SHA-1"));
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn rule() {
        check(
            "UR1001",
            r#"
use md5::{Digest, Md5};
use ring::digest;
use sha1::Sha1;
use sha2::Sha256;
use hmac::{Hmac, Mac};
use openssl::hash::{hash, MessageDigest};

fn f(data: &[u8], key: &[u8]) {
    let _ = md5::compute(data); // Noncompliant {{Use a stronger hash function such as SHA-256 instead of MD5.}}
    let mut h = Md5::new(); // Noncompliant
    let _ = Sha1::digest(data); // Noncompliant {{Use a stronger hash function such as SHA-256 instead of SHA-1.}}
    let _ = sha1::Sha1::default(); // Noncompliant
    let _ = sha1_smol::Sha1::from(data); // Noncompliant
    let _ = Sha256::digest(data);
    let _ = digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, data); // Noncompliant
    let _ = digest::digest(&digest::SHA256, data);
    let _ = hash(MessageDigest::md5(), data); // Noncompliant
    let _ = hash(MessageDigest::sha1(), data); // Noncompliant
    let _ = hash(MessageDigest::sha256(), data);
    let _ = openssl::sha::sha1(data); // Noncompliant
    let _ = Hmac::<Sha1>::new_from_slice(key); // HMAC-SHA1 is not a collision use
    let _ = md5::Md5::output_size(); // Noncompliant
}

mod local {
    struct Sha1;
    impl Sha1 {
        fn new() -> Self { Sha1 }
    }
    fn g() {
        let _ = Sha1::new();
    }
}
"#,
        );
    }

    #[test]
    fn websocket_handshake() {
        check(
            "UR1001",
            r#"
use sha1::{Digest, Sha1};

const WS_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub fn derive_accept_key(request_key: &[u8]) -> String {
    let mut sha1 = Sha1::default();
    sha1.update(request_key);
    sha1.update(WS_GUID);
    data_encoding::BASE64.encode(&sha1.finalize())
}
"#,
        );
    }
}
