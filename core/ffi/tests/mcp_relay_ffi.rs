//! The relay C ABI (`whimbrel_mcp_relay_*`) against the fake Worker, ACME CA and DoH resolver of
//! core/mcp-relay-client (never the live Worker or a real CA). macOS and Windows only, like the module.
#![cfg(any(target_os = "macos", target_os = "windows"))]

#[path = "../../mcp-relay-client/tests/support/fake_acme.rs"]
mod fake_acme;

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use fake_acme::{Knobs, World, DEVICE_KEY, DEVICE_SECRET, ID_TOKEN, LABEL, LEAF_NOT_AFTER_UNIX, TICKET, TICKET_EXP};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use serde_json::{json, Value};
use whimbrel_core::*;

/// Starts the fakes on a runtime of their own; the C calls run on the test thread, as the app makes them
/// from a plain background thread.
fn world(knobs: Knobs) -> (tokio::runtime::Runtime, World) {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let w = rt.block_on(World::start(knobs));
    (rt, w)
}

fn request(w: &World, token: &str, extra: Value) -> CString {
    let mut v = json!({ "base_url": w.url(), "id_token": token, "device_public_key": DEVICE_KEY, "device_secret_key": DEVICE_SECRET });
    for (k, val) in extra.as_object().cloned().unwrap_or_default() {
        v[k] = val;
    }
    CString::new(v.to_string()).unwrap()
}

fn take_text(p: *mut c_char) -> String {
    assert!(!p.is_null());
    let text = unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
    whimbrel_core_free_secret_string(p);
    text
}

fn take(p: *mut c_char) -> Value {
    serde_json::from_str(&take_text(p)).unwrap()
}

fn issue_request(w: &World) -> CString {
    request(w, ID_TOKEN, json!({ "label": LABEL, "directory_url": w.directory_url(), "doh_resolver_url": w.doh_url() }))
}

#[test]
fn the_header_declares_every_relay_function() {
    let header = include_str!("../include/whimbrel_core.h");
    for name in [
        "whimbrel_mcp_relay_status",
        "whimbrel_mcp_relay_label",
        "whimbrel_mcp_relay_ticket",
        "whimbrel_mcp_relay_issue_cert",
        "whimbrel_mcp_relay_release",
    ] {
        assert!(header.contains(name), "{name} is not in whimbrel_core.h");
    }
}

#[test]
fn label_round_trip() {
    let (_rt, w) = world(Knobs::default());
    let out = take(whimbrel_mcp_relay_label(request(&w, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(out, json!({ "label": LABEL }));
    assert_eq!(w.events(), ["label"]);
    // The call opened the Worker's challenge with device_secret_key and sent the proof (the fake refuses without).
    assert_eq!((w.challenges(), w.refused_proofs()), (1, 0));
}

#[test]
fn status_says_enabled_or_not_and_makes_no_label() {
    let (_rt, w) = world(Knobs::default());
    assert_eq!(take(whimbrel_mcp_relay_status(request(&w, ID_TOKEN, json!({})).as_ptr())), json!({ "enabled": true }));
    assert_eq!(w.challenges(), 1);
    let (_rt2, off) = world(Knobs { not_enabled: true, ..Knobs::default() });
    assert_eq!(take(whimbrel_mcp_relay_status(request(&off, ID_TOKEN, json!({})).as_ptr())), json!({ "enabled": false }));
    // Neither asked for a label.
    assert!(w.events().is_empty() && off.events().is_empty());
}

#[test]
fn status_is_unknown_when_the_worker_cannot_say() {
    for (knobs, code) in [
        (Knobs { worker_down: true, ..Knobs::default() }, "network"),
        (Knobs { not_approved: true, ..Knobs::default() }, "not_signed_in"),
        (Knobs { no_relay_routes: true, ..Knobs::default() }, "not_found"),
    ] {
        let (_rt, w) = world(knobs);
        assert_eq!(take(whimbrel_mcp_relay_status(request(&w, ID_TOKEN, json!({})).as_ptr())), json!({ "error": code }));
    }
    let (_rt, w) = world(Knobs::default());
    assert_eq!(take(whimbrel_mcp_relay_status(request(&w, "wrong-token", json!({})).as_ptr())), json!({ "error": "not_signed_in" }));
}

#[test]
fn a_route_refused_by_the_allow_list_is_relay_not_enabled() {
    let (_rt, w) = world(Knobs { not_enabled: true, ..Knobs::default() });
    for out in [
        take(whimbrel_mcp_relay_label(request(&w, ID_TOKEN, json!({})).as_ptr())),
        take(whimbrel_mcp_relay_ticket(request(&w, ID_TOKEN, json!({})).as_ptr())),
        take(whimbrel_mcp_relay_release(request(&w, ID_TOKEN, json!({})).as_ptr())),
    ] {
        assert_eq!(out, json!({ "error": "relay_not_enabled" }));
    }
}

#[test]
fn ticket_returns_the_ticket_and_its_expiry() {
    let (_rt, w) = world(Knobs::default());
    let out = take(whimbrel_mcp_relay_ticket(request(&w, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(out, json!({ "ticket": TICKET, "exp_unix": TICKET_EXP }));
}

#[test]
fn ticket_402_maps_to_plus_required() {
    let (_rt, w) = world(Knobs { not_plus: true, ..Knobs::default() });
    let out = take(whimbrel_mcp_relay_ticket(request(&w, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(out, json!({ "error": "plus_required" }));
}

#[test]
fn release_calls_the_worker() {
    let (_rt, w) = world(Knobs::default());
    let out = take(whimbrel_mcp_relay_release(request(&w, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(out, json!({ "ok": true }));
    assert_eq!(w.events(), ["release"]);
}

#[test]
fn issue_cert_sets_and_clears_the_txt() {
    let (_rt, w) = world(Knobs::default());
    let out = take(whimbrel_mcp_relay_issue_cert(issue_request(&w).as_ptr()));
    assert!(out.get("error").is_none(), "{}", out["error"]);
    let ev = w.events();
    let set = ev.iter().position(|e| e.starts_with("set:")).expect("the TXT was set through /acme");
    let ready = ev.iter().position(|e| e == "ready").expect("the CA found the right TXT");
    assert!(set < ready, "{ev:?}");
    assert_eq!(ev.last().unwrap(), "clear", "cleared last: {ev:?}");
    assert_eq!(w.txt(), None);

    // A failed issuance clears it too.
    let (_rt2, w) = world(Knobs { reject_challenge: true, ..Knobs::default() });
    let out = take(whimbrel_mcp_relay_issue_cert(issue_request(&w).as_ptr()));
    assert_eq!(out, json!({ "error": "acme_failed" }));
    assert_eq!(w.events().last().unwrap(), "clear");
    assert_eq!(w.txt(), None);
}

#[test]
fn issue_cert_returns_a_chain_for_the_label() {
    let (_rt, w) = world(Knobs::default());
    let out = take(whimbrel_mcp_relay_issue_cert(issue_request(&w).as_ptr()));
    let chain = out["cert_chain_pem"].as_str().expect("a chain");
    let key = out["key_pem"].as_str().expect("a key");
    assert_eq!(out["not_after_unix"], LEAF_NOT_AFTER_UNIX);
    assert!(chain.ends_with(&w.ca_pem), "leaf first, then the issuer");
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(chain.as_bytes()).collect::<Result<_, _>>().unwrap();
    let leaf = webpki::EndEntityCert::try_from(&certs[0]).unwrap();
    let host = format!("{LABEL}.mcp.whimbrelapp.com");
    leaf.verify_is_valid_for_subject_name(&ServerName::try_from(host.as_str()).unwrap()).unwrap();
    let other = ServerName::try_from("zzzzzzzzzzzz.mcp.whimbrelapp.com").unwrap();
    assert!(leaf.verify_is_valid_for_subject_name(&other).is_err(), "exactly one name");
    // The key goes with the leaf: rustls accepts the pair.
    let key_der = PrivateKeyDer::from_pem_slice(key.as_bytes()).unwrap();
    rustls::sign::CertifiedKey::from_der(certs, key_der, &rustls::crypto::ring::default_provider()).unwrap();
}

#[test]
fn errors_never_include_the_token() {
    // The fake Worker puts the token in its 401 text; a wrong token, a 402 and a 503 must all come back
    // as bare codes.
    let (_rt, w) = world(Knobs::default());
    let wrong = format!("{ID_TOKEN}-but-wrong");
    for (text, code) in [
        (take_text(whimbrel_mcp_relay_label(request(&w, &wrong, json!({})).as_ptr())), "not_signed_in"),
        (take_text(whimbrel_mcp_relay_ticket(request(&w, &wrong, json!({})).as_ptr())), "not_signed_in"),
        (take_text(whimbrel_mcp_relay_release(request(&w, &wrong, json!({})).as_ptr())), "not_signed_in"),
        (
            take_text(whimbrel_mcp_relay_issue_cert(
                request(&w, &wrong, json!({ "label": LABEL, "directory_url": w.directory_url(), "doh_resolver_url": w.doh_url() })).as_ptr(),
            )),
            "not_signed_in",
        ),
    ] {
        assert!(!text.contains(ID_TOKEN), "{text}");
        assert!(!text.contains("invalid Google"), "{text}");
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), json!({ "error": code }));
    }
    let (_rt2, down) = world(Knobs { worker_down: true, ..Knobs::default() });
    let text = take_text(whimbrel_mcp_relay_label(request(&down, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), json!({ "error": "network" }));
    assert!(!text.contains(ID_TOKEN) && !text.contains("relay_unavailable"), "{text}");
}

#[test]
fn a_bad_request_is_a_plain_code() {
    let (_rt, w) = world(Knobs::default());
    // Not JSON, a null pointer, no token, a missing field, an uppercase label.
    let not_json = CString::new("{nope").unwrap();
    assert_eq!(take(whimbrel_mcp_relay_label(not_json.as_ptr())), json!({ "error": "bad_request" }));
    assert_eq!(take(whimbrel_mcp_relay_label(std::ptr::null())), json!({ "error": "bad_request" }));
    assert_eq!(take(whimbrel_mcp_relay_ticket(request(&w, "", json!({})).as_ptr())), json!({ "error": "not_signed_in" }));
    let no_base = CString::new(json!({ "id_token": ID_TOKEN, "device_public_key": DEVICE_KEY, "device_secret_key": DEVICE_SECRET }).to_string()).unwrap();
    assert_eq!(take(whimbrel_mcp_relay_release(no_base.as_ptr())), json!({ "error": "bad_request" }));
    // No device secret, or one that is not this device's: bad_request, and the Worker is never called.
    let no_secret = CString::new(json!({ "base_url": w.url(), "id_token": ID_TOKEN, "device_public_key": DEVICE_KEY }).to_string()).unwrap();
    assert_eq!(take(whimbrel_mcp_relay_label(no_secret.as_ptr())), json!({ "error": "bad_request" }));
    let other_secret = request(&w, ID_TOKEN, json!({ "device_secret_key": "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk=" }));
    assert_eq!(take(whimbrel_mcp_relay_ticket(other_secret.as_ptr())), json!({ "error": "bad_request" }));
    assert_eq!(w.challenges(), 0);
    let upper = request(&w, ID_TOKEN, json!({ "label": LABEL.to_ascii_uppercase(), "directory_url": w.directory_url() }));
    assert_eq!(take(whimbrel_mcp_relay_issue_cert(upper.as_ptr())), json!({ "error": "bad_request" }));
    let no_dir = request(&w, ID_TOKEN, json!({ "label": LABEL }));
    assert_eq!(take(whimbrel_mcp_relay_issue_cert(no_dir.as_ptr())), json!({ "error": "bad_request" }));
    assert!(w.events().is_empty(), "{:?}", w.events());
}
