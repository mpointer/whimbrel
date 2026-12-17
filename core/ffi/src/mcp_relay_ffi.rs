//! The MCP relay C ABI: the calls the desktop app makes to get a relay label, a relay ticket and a TLS
//! certificate for `<label>.mcp.whimbrelapp.com`, and to give the label back. The app makes them, not
//! `whimbrel-mcp-server`, because only the app can refresh the Google ID token; it then hands the
//! certificate, key and ticket to the server over the admin channel (`PUT /admin/relay`).
//!
//! A thin wrapper over `mcp_relay_client::{WorkerClient, acme}`, which the Windows app calls directly.
//! JSON in, JSON out, blocking (call off the main thread), like `backup_hosted_ffi`: every request carries
//! `base_url`, `id_token`, `device_public_key` and `device_secret_key` (this device's X25519 secret, standard
//! base64, as sync keeps it). The secret opens the Worker's device challenge so each relay call proves this computer
//! holds the device key; it is used in this process only and never sent. A failure is `{"error":"<code>"}` with one of
//! `plus_required`, `not_signed_in`, `network`, `acme_failed`, `dns_timeout`, `bad_request`, `relay_not_enabled`, `not_found` (a Worker with no relay routes),
//! and nothing else: never a token, a key, or the Worker's or the CA's own text. Nothing here logs.
//!
//! The results of [`whimbrel_mcp_relay_issue_cert`] and [`whimbrel_mcp_relay_ticket`] hold secrets: free
//! them with `whimbrel_core_free_secret_string`, which wipes the bytes of the C string it is given.
//!
//! What this file wipes: the certificate key's PEM is held only in `Zeroizing` buffers here. The
//! `issue_cert` result JSON is written straight into one pre-sized `Zeroizing` buffer (no `serde_json::Value`
//! copy, no regrowth). It is then copied once into an exact-size buffer that becomes the C string, and the
//! oversized buffer is wiped on drop. The C string is the only other copy of the key this file leaves behind,
//! and the app wipes it with `whimbrel_core_free_secret_string`.
//! The ticket and label results are built as a `Value`, then their text is wiped once it is the C string.
//! Not covered: the key's own source buffer in `mcp_relay_client` (it hands over a `Zeroizing<String>`), and
//! every copy the caller makes after the call returns (the Swift `String`s and the `PUT /admin/relay` body).
//!
//! macOS and Windows only: phone builds of this crate do not pull in ACME or the relay client.

use std::ffi::c_char;

use mcp_relay_client::acme::{self, Propagation};
use mcp_relay_client::{RelayError, WorkerClient};
use serde::Serialize;
use serde_json::{json, Value};
use zeroize::{Zeroize, Zeroizing};

use crate::cstr_to_string;

/// Result text that is wiped on drop. Its capacity must already hold the whole text: a regrowth would leave
/// the old buffer behind unwiped.
type Secret = Zeroizing<Vec<u8>>;

/// Runs `f`, which writes the result JSON, and turns it into the C string the app gets. A panic is `network`:
/// the app retries. The text is copied once into an exact-size buffer (see [`exact_nul_vec`]) that becomes the
/// C string; the oversized wiped buffer is dropped, and so wiped, at the end of this function.
fn run_raw(f: impl FnOnce() -> Result<Secret, RelayError>) -> *mut c_char {
    let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => error_text(e.code()),
        Err(_) => error_text(RelayError::Network.code()),
    };
    match std::ffi::CString::from_vec_with_nul(exact_nul_vec(&out)) {
        Ok(c) => c.into_raw(),
        Err(e) => {
            // Cannot happen (JSON escapes NUL), but if it does, wipe what the error holds.
            let mut v = e.into_bytes();
            v.zeroize();
            std::ptr::null_mut()
        }
    }
}

/// `src` plus a NUL in a `Vec` whose capacity is exactly its length, so `CString` has nothing to shrink or
/// move (a shrink may move the block and free the old one unwiped).
fn exact_nul_vec(src: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(src.len() + 1);
    v.extend_from_slice(src);
    v.push(0);
    v.shrink_to_fit(); // no-op when the capacity is already exact
    v
}

fn error_text(code: &str) -> Secret {
    Zeroizing::new(json!({ "error": code }).to_string().into_bytes())
}

/// [`run_raw`] for results built as a `Value` (no key in them). The text is wiped after it is the C string.
fn run(f: impl FnOnce() -> Result<Value, RelayError>) -> *mut c_char {
    run_raw(|| {
        let v = f()?;
        let mut text = v.to_string().into_bytes();
        let mut out = Zeroizing::new(Vec::with_capacity(text.len() + 1));
        out.extend_from_slice(&text);
        text.zeroize();
        Ok(out)
    })
}

/// The request, parsed. The text is wiped after parsing: it holds the ID token and the device secret. The parsed
/// `Value` is not wiped; the secret is copied out of it once, into [`WorkerClient`].
fn parse(request_json: *const c_char) -> Result<Value, RelayError> {
    let text = Zeroizing::new(cstr_to_string(request_json).ok_or(RelayError::BadRequest)?);
    serde_json::from_str(&text).map_err(|_| RelayError::BadRequest)
}

fn field<'a>(req: &'a Value, k: &str) -> Result<&'a str, RelayError> {
    req.get(k).and_then(Value::as_str).ok_or(RelayError::BadRequest)
}

/// `base_url`, `id_token`, `device_public_key` and `device_secret_key`. No token at all is `not_signed_in`; a
/// missing secret, or one that is not the public key's, is `bad_request`.
fn worker(req: &Value) -> Result<WorkerClient, RelayError> {
    let token = req.get("id_token").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Err(RelayError::NotSignedIn);
    }
    WorkerClient::new(field(req, "base_url")?, token, field(req, "device_public_key")?, field(req, "device_secret_key")?)
}

/// A runtime for one blocking call.
fn block_on<F: std::future::Future>(f: F) -> Result<F::Output, RelayError> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| RelayError::Network)?;
    Ok(rt.block_on(f))
}

/// Whether this account may use the relay (the Worker's `MCP_RELAY_EMAILS`). `request_json`: `base_url`, `id_token`,
/// `device_public_key`, `device_secret_key`. Result: `{"enabled":true}` or `{"enabled":false}`; any other failure is
/// `{"error":code}` and means the answer is unknown. Makes no label.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_mcp_relay_status(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let client = worker(&req)?;
        let enabled = block_on(client.enabled())??;
        Ok(json!({ "enabled": enabled }))
    })
}

/// This device's relay label, made by the Worker on the first call. `request_json`: `base_url`, `id_token`,
/// `device_public_key`, `device_secret_key`. Result: `{"label":"..."}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_mcp_relay_label(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let client = worker(&req)?;
        let label = block_on(client.label())??;
        Ok(json!({ "label": label }))
    })
}

/// A signed relay ticket for this device's label (Plus and Cloud only). `request_json`: `base_url`,
/// `id_token`, `device_public_key`, `device_secret_key`. Result: `{"ticket":"...","exp_unix":n}` or `{"error":"plus_required"}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_mcp_relay_ticket(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let client = worker(&req)?;
        let t = block_on(client.ticket())??;
        Ok(json!({ "ticket": t.ticket, "exp_unix": t.exp_unix }))
    })
}

/// Issues a certificate for `<label>.mcp.whimbrelapp.com`: a fresh P-256 key and CSR, a fresh ACME account,
/// and a DNS-01 challenge answered through the Worker (`/v1/mcp-relay/acme`, then `/acme/clear` on
/// success, failure or a panic; a failed clear is not reported). Takes up to a few minutes: it waits until public DNS shows the record (Cloudflare's resolver,
/// at most 2 minutes).
///
/// `request_json`: `base_url`, `id_token`, `device_public_key`, `device_secret_key`, `label` (exactly as the label call gave it),
/// `directory_url` (Let's Encrypt staging for development, production for real use), and optionally
/// `doh_resolver_url` (another DNS-over-HTTPS JSON resolver; tests use a local one).
/// Result: `{"cert_chain_pem":"...","key_pem":"...","not_after_unix":n}`. The key is returned this once:
/// store it in the keychain and free the result with `whimbrel_core_free_secret_string`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_mcp_relay_issue_cert(request_json: *const c_char) -> *mut c_char {
    run_raw(|| {
        let req = parse(request_json)?;
        let label = field(&req, "label")?;
        let directory_url = field(&req, "directory_url")?;
        let propagation = match req.get("doh_resolver_url").and_then(Value::as_str) {
            Some(url) => Propagation::doh(url),
            None => Propagation::cloudflare(),
        };
        let client = worker(&req)?;
        let cert = block_on(acme::issue_cert(&client, label, directory_url, &propagation))??;
        Ok(write_cert(&cert.cert_chain_pem, cert.key_pem.as_str(), cert.not_after_unix))
    })
}

#[derive(Serialize)]
struct CertOut<'a> {
    cert_chain_pem: &'a str,
    key_pem: &'a str,
    not_after_unix: u64,
}

/// `{"cert_chain_pem","key_pem","not_after_unix"}` written straight into one pre-sized wiped buffer.
/// serde_json writes a string with no scratch copy; the size is the worst case (every byte escaped as
/// `\u00XX`, 6 bytes) plus the fixed text and the NUL `CString` adds, so the buffer never regrows (it is wiped when dropped; the C string is a separate exact-size copy).
fn write_cert(chain: &str, key: &str, not_after_unix: u64) -> Secret {
    let mut buf: Secret = Zeroizing::new(Vec::with_capacity(6 * (chain.len() + key.len()) + 128));
    let out = CertOut { cert_chain_pem: chain, key_pem: key, not_after_unix };
    // Writing to a Vec cannot fail; a serializer error would leave the partial text in `buf`, still wiped.
    if serde_json::to_writer(&mut *buf, &out).is_err() {
        return error_text(RelayError::Network.code());
    }
    buf
}

/// Gives this device's label back (relay turned off for good). `request_json`: `base_url`, `id_token`,
/// `device_public_key`, `device_secret_key`. Result: `{"ok":true}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_mcp_relay_release(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let client = worker(&req)?;
        block_on(client.release())??;
        Ok(json!({ "ok": true }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exact_size_buffer_becomes_the_c_string_without_a_realloc() {
        let v = exact_nul_vec(br#"{"key_pem":"x"}"#);
        assert_eq!(v.capacity(), v.len());
        let p = v.as_ptr();
        let c = std::ffi::CString::from_vec_with_nul(v).unwrap();
        assert_eq!(c.as_ptr() as *const u8, p);
        let raw = c.into_raw();
        assert_eq!(raw as *const u8, p);
        drop(unsafe { std::ffi::CString::from_raw(raw) });
    }
}
