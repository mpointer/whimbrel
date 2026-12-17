//! The relay's Worker calls and the ACME issuance, against a fake Worker, a fake ACME CA and a fake DoH
//! resolver (tests/support/fake_acme.rs), and against Pebble when a `pebble` binary is on PATH.

#[path = "support/fake_acme.rs"]
mod fake_acme;

use std::time::Duration;

use fake_acme::{Knobs, World, DEVICE_KEY, DEVICE_SECRET, ID_TOKEN, LABEL, LEAF_NOT_AFTER_UNIX, TICKET, TICKET_EXP};
use mcp_relay_client::acme::{issue_cert, AcmeTxt, Propagation};
use mcp_relay_client::{RelayError, WorkerClient};

fn client(w: &World) -> WorkerClient {
    WorkerClient::new(&w.url(), ID_TOKEN, DEVICE_KEY, DEVICE_SECRET).unwrap()
}

const NO_WAIT: Propagation = Propagation::Fixed(Duration::ZERO);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_calls_carry_the_credentials_and_read_the_answers() {
    let w = World::start(Knobs::default()).await;
    let c = client(&w);
    assert_eq!(c.label().await.unwrap(), LABEL);
    let t = c.ticket().await.unwrap();
    assert_eq!((t.ticket.as_str(), t.exp_unix), (TICKET, TICKET_EXP));
    c.release().await.unwrap();
    assert_eq!(w.events(), ["label", "ticket", "release"]);
    // One challenge, opened with the device secret, and its proof reused for all three calls.
    assert_eq!((w.challenges(), w.refused_proofs()), (1, 0));
    // A wrong token: 401 from the Worker is not_signed_in, never the Worker's text.
    let bad = WorkerClient::new(&w.url(), "another-token", DEVICE_KEY, DEVICE_SECRET).unwrap();
    assert_eq!(bad.label().await.err(), Some(RelayError::NotSignedIn));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_reused_proof_is_fetched_again_once() {
    let w = World::start(Knobs::default()).await;
    let c = client(&w);
    assert_eq!(c.label().await.unwrap(), LABEL);
    assert_eq!(w.challenges(), 1);
    // The Worker no longer takes the reused proof: one fresh challenge, one more try, and it works.
    w.state.lock().unwrap().knobs.refuse_proofs = 1;
    assert_eq!(c.ticket().await.unwrap().ticket, TICKET);
    assert_eq!((w.challenges(), w.refused_proofs()), (2, 1));
    // Refused again after the fresh one: not_signed_in, and no third challenge.
    w.state.lock().unwrap().knobs.refuse_proofs = 2;
    assert_eq!(c.release().await.err(), Some(RelayError::NotSignedIn));
    assert_eq!((w.challenges(), w.refused_proofs()), (3, 3));
    // A fresh proof that is refused is not retried.
    let w = World::start(Knobs { refuse_proofs: 1, ..Knobs::default() }).await;
    assert_eq!(client(&w).label().await.err(), Some(RelayError::NotSignedIn));
    assert_eq!((w.challenges(), w.refused_proofs()), (1, 1));
    assert_eq!(w.events(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_whose_secret_is_not_the_devices_cannot_open_the_challenge() {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    // Knows the Mac's public key but not its secret: refused before any call (the pair does not match).
    assert_eq!(WorkerClient::new("http://127.0.0.1:9", ID_TOKEN, DEVICE_KEY, &STANDARD.encode([9u8; 32])).err(), Some(RelayError::BadRequest));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_402_is_plus_required_and_503_is_network() {
    let w = World::start(Knobs { not_plus: true, ..Knobs::default() }).await;
    assert_eq!(client(&w).ticket().await.err(), Some(RelayError::PlusRequired));
    let w = World::start(Knobs { worker_down: true, ..Knobs::default() }).await;
    assert_eq!(client(&w).label().await.err(), Some(RelayError::Network));
    // Nothing listening at all.
    let gone = WorkerClient::new("http://127.0.0.1:9", ID_TOKEN, DEVICE_KEY, DEVICE_SECRET).unwrap();
    assert_eq!(gone.release().await.err(), Some(RelayError::Network));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issue_cert_sets_the_record_waits_and_clears_it() {
    let w = World::start(Knobs::default()).await;
    let c = client(&w);
    let doh = Propagation::Doh { resolver_url: w.doh_url(), every: Duration::from_millis(10), cap: Duration::from_secs(5) };
    let cert = issue_cert(&c, LABEL, &w.directory_url(), &doh).await.unwrap();
    let ev = w.events();
    let name = format!("{LABEL}.mcp.whimbrelapp.com");
    let set = ev.iter().position(|e| e.starts_with("set:")).expect("the record was set");
    let doh_at = ev.iter().position(|e| *e == format!("doh:_acme-challenge.{name}")).expect("DoH was asked");
    let ready = ev.iter().position(|e| e == "ready").expect("the CA saw the right record");
    let clear = ev.iter().position(|e| e == "clear").expect("the record was cleared");
    assert!(ev.contains(&format!("order:{name}")), "{ev:?}");
    assert!(set < doh_at && doh_at < ready && ready < clear, "{ev:?}");
    assert_eq!(ev.last().unwrap(), "clear", "{ev:?}");
    assert_eq!(w.txt(), None);
    // The set and the clear both carried the proof from one challenge.
    assert_eq!((w.challenges(), w.refused_proofs()), (1, 0));
    assert_eq!(cert.not_after_unix, LEAF_NOT_AFTER_UNIX);
    assert!(cert.key_pem.starts_with("-----BEGIN PRIVATE KEY-----"));
    assert_eq!(cert.cert_chain_pem.matches("BEGIN CERTIFICATE").count(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issue_cert_clears_the_record_when_the_ca_refuses() {
    let w = World::start(Knobs { reject_challenge: true, ..Knobs::default() }).await;
    let got = issue_cert(&client(&w), LABEL, &w.directory_url(), &NO_WAIT).await;
    assert_eq!(got.err(), Some(RelayError::AcmeFailed));
    let ev = w.events();
    assert!(ev.iter().any(|e| e.starts_with("set:")), "{ev:?}");
    assert_eq!(ev.last().unwrap(), "clear", "{ev:?}");
    assert_eq!(w.txt(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issue_cert_times_out_when_the_record_never_shows() {
    let w = World::start(Knobs { doh_silent: true, ..Knobs::default() }).await;
    let doh = Propagation::Doh { resolver_url: w.doh_url(), every: Duration::from_millis(20), cap: Duration::from_millis(200) };
    let got = issue_cert(&client(&w), LABEL, &w.directory_url(), &doh).await;
    assert_eq!(got.err(), Some(RelayError::DnsTimeout));
    let ev = w.events();
    assert!(ev.iter().filter(|e| e.starts_with("doh:")).count() >= 2, "it polled: {ev:?}");
    assert!(!ev.iter().any(|e| e.starts_with("ready")), "the CA was never asked: {ev:?}");
    assert_eq!(ev.last().unwrap(), "clear", "{ev:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issue_cert_passes_plus_required_through_and_still_clears() {
    let w = World::start(Knobs { not_plus: true, ..Knobs::default() }).await;
    let got = issue_cert(&client(&w), LABEL, &w.directory_url(), &NO_WAIT).await;
    assert_eq!(got.err(), Some(RelayError::PlusRequired));
    assert_eq!(w.events().last().unwrap(), "clear");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issue_cert_refuses_a_bad_label_or_url_before_any_call() {
    let w = World::start(Knobs::default()).await;
    let c = client(&w);
    for (label, dir) in [
        (LABEL.to_ascii_uppercase(), w.directory_url()),
        ("abc".to_string(), w.directory_url()),
        (LABEL.to_string(), "http://acme.example/directory".to_string()),
    ] {
        assert_eq!(issue_cert(&c, &label, &dir, &NO_WAIT).await.err(), Some(RelayError::BadRequest), "{label} {dir}");
    }
    assert!(w.events().is_empty(), "{:?}", w.events());
}

/// The Worker, but `set_txt` misbehaves after the record is set: it panics, or it never returns.
struct Misbehaving {
    worker: WorkerClient,
    panic: bool,
}

impl AcmeTxt for Misbehaving {
    async fn set_txt(&self, value: &str) -> Result<(), RelayError> {
        self.worker.set_acme_txt(value).await?;
        if self.panic {
            panic!("set_txt blew up after the record was set");
        }
        std::future::pending::<()>().await;
        Ok(())
    }

    async fn clear_txt(&self) -> Result<(), RelayError> {
        self.worker.clear_acme_txt().await
    }

    fn clear_txt_detached(&self) -> Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>> {
        self.worker.clear_txt_detached()
    }
}

async fn wait_for_clear(w: &World) -> Vec<String> {
    for _ in 0..200 {
        if w.events().last().map(String::as_str) == Some("clear") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    w.events()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issue_cert_clears_the_record_when_it_panics() {
    let w = World::start(Knobs::default()).await;
    let txt = Misbehaving { worker: client(&w), panic: true };
    let dir = w.directory_url();
    let got = tokio::spawn(async move { issue_cert(&txt, LABEL, &dir, &NO_WAIT).await.map(drop) }).await;
    assert!(got.unwrap_err().is_panic(), "the panic is passed on");
    let ev = wait_for_clear(&w).await;
    assert!(ev.iter().any(|e| e.starts_with("set:")), "{ev:?}");
    assert_eq!(ev.last().unwrap(), "clear", "{ev:?}");
    assert_eq!(w.txt(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issue_cert_clears_the_record_when_the_future_is_dropped() {
    let w = World::start(Knobs::default()).await;
    let txt = Misbehaving { worker: client(&w), panic: false };
    let dropped = tokio::time::timeout(Duration::from_millis(500), issue_cert(&txt, LABEL, &w.directory_url(), &NO_WAIT)).await;
    assert!(dropped.is_err(), "the order was still running when it was dropped");
    let ev = wait_for_clear(&w).await;
    assert!(ev.iter().any(|e| e.starts_with("set:")), "{ev:?}");
    assert_eq!(ev.last().unwrap(), "clear", "{ev:?}");
    assert_eq!(w.txt(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_clear_keeps_the_original_result() {
    // The CA refuses: the error is still acme_failed, not the clear's 500.
    let w = World::start(Knobs { clear_fails: true, reject_challenge: true, ..Knobs::default() }).await;
    assert_eq!(issue_cert(&client(&w), LABEL, &w.directory_url(), &NO_WAIT).await.err(), Some(RelayError::AcmeFailed));
    assert_eq!(w.events().last().unwrap(), "clear:failed");
    // A good issuance still returns the certificate.
    let w = World::start(Knobs { clear_fails: true, ..Knobs::default() }).await;
    let cert = issue_cert(&client(&w), LABEL, &w.directory_url(), &NO_WAIT).await.unwrap();
    assert_eq!(cert.not_after_unix, LEAF_NOT_AFTER_UNIX);
    assert_eq!(w.events().last().unwrap(), "clear:failed");
}

/// A TXT store in memory, for Pebble (which is told to skip validation).
struct MemoryTxt;

impl AcmeTxt for MemoryTxt {
    async fn set_txt(&self, _value: &str) -> Result<(), RelayError> {
        Ok(())
    }

    async fn clear_txt(&self) -> Result<(), RelayError> {
        Ok(())
    }
}

/// Against a real ACME server: Pebble, with `PEBBLE_VA_ALWAYS_VALID=1`. Ignored by default; run it with
/// `cargo test -p mcp-relay-client --test acme -- --ignored` where a `pebble` binary is on PATH. Pebble
/// serves its directory over TLS with a certificate made here from a throwaway CA, which the issuance is
/// told to trust.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs pebble on PATH"]
async fn pebble_issues_a_certificate_for_the_label() {
    let pebble = std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join("pebble")).find(|f| f.is_file()))
        .expect("this test needs a `pebble` binary on PATH");
    let dir = tempfile::tempdir().unwrap();
    let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let tls_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let tls_params = rcgen::CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()]).unwrap();
    let tls = tls_params.signed_by(&tls_key, &rcgen::Issuer::from_params(&ca_params, &ca_key)).unwrap();
    std::fs::write(dir.path().join("cert.pem"), tls.pem()).unwrap();
    std::fs::write(dir.path().join("key.pem"), tls_key.serialize_pem()).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mgmt = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let config = serde_json::json!({ "pebble": {
        "listenAddress": format!("127.0.0.1:{port}"),
        "managementListenAddress": format!("127.0.0.1:{mgmt}"),
        "certificate": dir.path().join("cert.pem"),
        "privateKey": dir.path().join("key.pem"),
        "httpPort": 5002, "tlsPort": 5001, "ocspResponderURL": "", "externalAccountBindingRequired": false,
    }});
    std::fs::write(dir.path().join("pebble.json"), config.to_string()).unwrap();
    let mut child = std::process::Command::new(pebble)
        .arg("-config")
        .arg(dir.path().join("pebble.json"))
        .env("PEBBLE_VA_ALWAYS_VALID", "1")
        .env("PEBBLE_VA_NOSLEEP", "1")
        .env("PEBBLE_WFE_NONCEREJECT", "0")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let directory = format!("https://localhost:{port}/dir");
    let got = mcp_relay_client::acme::issue_cert_trusting(&MemoryTxt, LABEL, &directory, &NO_WAIT, &ca.pem()).await;
    let _ = child.kill();
    let _ = child.wait();
    let cert = got.expect("Pebble issued a certificate");
    assert!(cert.not_after_unix > 0);
    assert!(cert.cert_chain_pem.contains("BEGIN CERTIFICATE"));
}
