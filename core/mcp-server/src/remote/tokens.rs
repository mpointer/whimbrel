//! Random secrets, PKCE and token issue. Codes, access tokens and refresh tokens are 32 random
//! bytes from the OS CSPRNG, base64url without padding; the store keeps only their SHA-256.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use memory::mcp_oauth::{hash_oauth_secret, NewOauthToken};
use memory::Store;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};

use super::{ACCESS_TOKEN_SECONDS, REFRESH_TOKEN_LIFETIME};

/// 32 random bytes, base64url without padding (43 characters).
pub(crate) fn random_secret() -> String {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

/// A random, non-zero id no other browser can guess.
pub(crate) fn random_id() -> u64 {
    loop {
        let id = OsRng.next_u64();
        if id != 0 {
            return id;
        }
    }
}

/// A 6-digit code the user matches between the browser page and the app.
pub(crate) fn match_code() -> String {
    use rand::Rng;
    format!("{:06}", OsRng.gen_range(0..1_000_000u32))
}

/// RFC 7636 section 4.1: 43 to 128 characters from the unreserved set. A challenge in S256 form
/// has the same shape (43 characters).
pub(crate) fn is_pkce_shaped(s: &str) -> bool {
    (43..=128).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// The S256 challenge for a verifier.
pub(crate) fn s256_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// What `/token` returns on success.
pub(crate) struct IssuedTokens {
    pub access_token: String,
    pub refresh_token: String,
}

/// Issues an access and a refresh token for `client_id` in `family`.
pub(crate) fn issue(store: &Store, client_id: i64, family: &str, now_ms: i64) -> Result<IssuedTokens, String> {
    let access_token = random_secret();
    let refresh_token = random_secret();
    store.put_oauth_token(&NewOauthToken {
        token_hash: hash_oauth_secret(&access_token),
        client_id,
        kind: "access".into(),
        family: family.into(),
        expires_at_unix_ms: now_ms + ACCESS_TOKEN_SECONDS * 1000,
    })
    .map_err(|e| e.to_string())?;
    store.put_oauth_token(&NewOauthToken {
        token_hash: hash_oauth_secret(&refresh_token),
        client_id,
        kind: "refresh".into(),
        family: family.into(),
        expires_at_unix_ms: now_ms + REFRESH_TOKEN_LIFETIME.as_millis() as i64,
    })
    .map_err(|e| e.to_string())?;
    Ok(IssuedTokens { access_token, refresh_token })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_7636_appendix_b_example() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(s256_challenge(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn secrets_are_32_bytes_base64url_and_differ() {
        let a = random_secret();
        assert_eq!(a.len(), 43);
        assert_eq!(URL_SAFE_NO_PAD.decode(&a).unwrap().len(), 32);
        assert_ne!(a, random_secret());
        assert!(is_pkce_shaped(&a));
        assert!(!is_pkce_shaped("short"));
        assert!(!is_pkce_shaped(&format!("{a}+")));
        let c = match_code();
        assert_eq!(c.len(), 6);
        assert!(c.bytes().all(|b| b.is_ascii_digit()));
        assert_ne!(random_id(), 0);
    }
}
