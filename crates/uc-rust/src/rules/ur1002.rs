//! Broken ciphers DES, 3DES and RC4 should not be used.
//!
//! RustCrypto's `des` (`Des`, `TdesEde2`, `TdesEde3`, `TdesEee2`, `TdesEee3`) and `rc4` (`Rc4`)
//! ciphers, constructed directly or named as the cipher of a mode (`cbc::Encryptor<des::Des>`),
//! rust-crypto's `Rc4`, and the OpenSSL / BoringSSL `Cipher::des_*()` and `Cipher::rc4()`.
use crate::prelude::*;
use crate::taint::{local_types, shadowed, shadowed_path};

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Algorithm of a cipher type path (`des::TdesEde3` → 3DES).
fn cipher_type(path: &str) -> Option<&'static str> {
    match path {
        "des::Des" => Some("DES"),
        "des::TdesEde2" | "des::TdesEde3" | "des::TdesEee2" | "des::TdesEee3" => Some("3DES"),
        "rc4::Rc4" | "crypto::rc4::Rc4" => Some("RC4"),
        _ => None,
    }
}

/// Algorithm of a call: an associated function of a cipher type, or an OpenSSL cipher.
fn cipher_call(path: &str) -> Option<&'static str> {
    if let Some(m) =
        path.strip_prefix("openssl::symm::Cipher::").or_else(|| path.strip_prefix("boring::symm::Cipher::"))
    {
        return if m.starts_with("des_ede") {
            Some("3DES")
        } else if m.starts_with("des_") {
            Some("DES")
        } else if m == "rc4" || m.starts_with("rc4_") {
            Some("RC4")
        } else {
            None
        };
    }
    let (ty, _) = path.rsplit_once("::")?;
    cipher_type(ty)
}

fn message(algo: &str) -> String {
    format!("Use AES (for example with GCM) instead of the broken {algo} cipher.")
}

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        let src = ctx.src.as_bytes();
        let has = |k: &[u8]| memchr::memmem::find(src, k).is_some();
        if !(has(b"des::") || has(b"Cipher::des") || has(b"Cipher::rc4") || has(b"rc4::")) {
            return;
        }
        let local = local_types(ctx);
        for &n in &ctx.nodes {
            match n.kind() {
                "call_expression" => {
                    if let Some(p) = call_path(ctx, n)
                        && let Some(algo) = cipher_call(&p)
                        && !shadowed(ctx, n, &local)
                    {
                        ctx.report(n, message(algo));
                    }
                }
                // `cbc::Encryptor<des::Des>`, `Ecb<TdesEde3, Pkcs7>`.
                "type_arguments" => {
                    for t in named(n) {
                        if !matches!(t.kind(), "type_identifier" | "scoped_type_identifier") {
                            continue;
                        }
                        let raw = path_text(ctx, t);
                        if shadowed_path(&local, &raw, t) {
                            continue;
                        }
                        if let Some(algo) = cipher_type(&resolve(ctx, &raw)) {
                            ctx.report(t, message(algo));
                        }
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
            "UR1002",
            r#"
use aes::Aes256;
use des::{Des, TdesEde3};
use des::cipher::KeyInit;
use openssl::symm::{encrypt, Cipher};
use rc4::{Rc4, KeyInit as _};

type TdesCbc = cbc::Encryptor<TdesEde3>; // Noncompliant {{Use AES (for example with GCM) instead of the broken 3DES cipher.}}
type AesCbc = cbc::Encryptor<Aes256>;

fn f(key: &[u8], iv: &[u8], data: &[u8]) {
    let _ = Des::new_from_slice(key); // Noncompliant {{Use AES (for example with GCM) instead of the broken DES cipher.}}
    let _ = des::TdesEde2::new(key.into()); // Noncompliant {{Use AES (for example with GCM) instead of the broken 3DES cipher.}}
    let _ = Rc4::new(key.into()); // Noncompliant {{Use AES (for example with GCM) instead of the broken RC4 cipher.}}
    let _ = encrypt(Cipher::des_ede3_cbc(), key, Some(iv), data); // Noncompliant {{Use AES (for example with GCM) instead of the broken 3DES cipher.}}
    let _ = encrypt(Cipher::des_cbc(), key, Some(iv), data); // Noncompliant {{Use AES (for example with GCM) instead of the broken DES cipher.}}
    let _ = encrypt(Cipher::rc4(), key, None, data); // Noncompliant {{Use AES (for example with GCM) instead of the broken RC4 cipher.}}
    let _ = encrypt(Cipher::aes_256_gcm(), key, Some(iv), data);
    let _ = cbc::Decryptor::<des::Des>::new_from_slices(key, iv); // Noncompliant
    let _ = Aes256::new_from_slice(key);
    let _ = TdesCbc::new_from_slices(key, iv);
}

mod other {
    struct Des;
    impl Des {
        fn new() -> Self { Des }
    }
    fn g() -> Des {
        Des::new()
    }
}
"#,
        );
    }
}
