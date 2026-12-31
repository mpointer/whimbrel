//! Ask finds email by meaning as well as by its words, behind the same gate as the keyword search: a caller
//! without email access gets none of it.

use std::path::Path;
use std::sync::Arc;

use llm::{ContextFilter, ContextItem};
use memory::find::FindFilter;
use memory::{Embedder, EmbeddingError, NewEmailItem, Store, EMBEDDING_OUTPUT_DIM};

const NOW: i64 = 1_795_269_780_000; // 2026-11-21T14:03:00Z
/// Shares no word with the email ("kitesurf"), so only the meaning search can find it.
const QUESTION: &str = "kite";

/// Texts holding "kite" embed to one unit vector and every other text to an orthogonal one. The same
/// embedder is in `memory`'s lib tests and `ask_floor.rs`: `memory` exposes no test-support module to other crates' tests.
struct TwoAxisEmbedder;

impl Embedder for TwoAxisEmbedder {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        let mut v = vec![0.0; EMBEDDING_OUTPUT_DIM];
        v[usize::from(!text.to_lowercase().contains("kite"))] = 1.0;
        Ok(v)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// One Gmail message about kitesurfing, an hour old, embedded.
fn store_with_email() -> Store {
    let s = Store::open_with_embedder(Path::new(":memory:"), Arc::new(TwoAxisEmbedder)).unwrap();
    s.upsert_email_items(&[NewEmailItem {
        device_id: "d".into(),
        external_id: "m-1".into(),
        ts_unix_ms: NOW - 3_600_000,
        from: "Priya <priya@x.com>".into(),
        to: "me@x.com".into(),
        subject: "Saturday".into(),
        body_text: "kitesurf lessons start at nine".into(),
        gmail_thread_id: "t-1".into(),
        account_email: "me@x.com".into(),
        ..Default::default()
    }])
    .unwrap();
    while s.run_thread_state_sync_job(NOW).unwrap() {}
    while s.reindex_batch(100).unwrap() > 0 {}
    s
}

fn has_email_text(items: &[ContextItem]) -> bool {
    items.iter().any(|i| matches!(i, ContextItem::Thread(t) if t.summary.as_deref().is_some_and(|x| x.contains("Email from"))))
}

#[test]
fn ask_finds_email_by_meaning() {
    let s = store_with_email();
    assert!(s.search_email_thread_keyword(QUESTION, 5).unwrap().is_empty(), "no word in common");
    let items = llm::gather_and_assemble_context(&s, QUESTION, NOW, 5, true, true, &ContextFilter::none());
    assert!(
        items.iter().any(|i| matches!(i, ContextItem::Thread(t) if t.summary.as_deref().is_some_and(|x| x.contains("Email from Priya <priya@x.com>: kitesurf lessons")))),
        "{items:?}"
    );
}

#[test]
fn ask_without_email_access_gets_no_email_by_meaning() {
    let s = store_with_email();
    let items = llm::gather_and_assemble_context(&s, QUESTION, NOW, 5, true, /*include_email*/ false, &ContextFilter::none());
    assert!(!has_email_text(&items), "{items:?}");
    // Control: with email access the same question finds it.
    assert!(has_email_text(&llm::gather_and_assemble_context(&s, QUESTION, NOW, 5, true, true, &ContextFilter::none())));
}

#[test]
fn a_scoped_ask_finds_email_by_meaning_inside_its_bound_and_behind_the_same_gate() {
    let s = store_with_email();
    let ask = |f: &FindFilter, include_email: bool| {
        llm::scoped::gather_and_assemble_context_scoped(&s, QUESTION, NOW, 5, true, include_email, &ContextFilter::none(), &s.scope_ctx(f).unwrap(), llm::ASK_BUDGET_MIN_TOKENS).unwrap()
    };
    let today = FindFilter { start_unix_ms: Some(NOW - 86_400_000), end_unix_ms: Some(NOW), ..Default::default() };
    assert!(has_email_text(&ask(&today, true)), "{:?}", ask(&today, true));
    assert!(!has_email_text(&ask(&today, false)), "no email access");
    let last_week = FindFilter { start_unix_ms: Some(NOW - 8 * 86_400_000), end_unix_ms: Some(NOW - 7 * 86_400_000), ..Default::default() };
    assert!(!has_email_text(&ask(&last_week, true)), "outside the bound");
}

/// One Gmail thread of `messages` (external id, age in hours, body), embedded.
fn store_with_thread(messages: &[(&str, i64, &str)]) -> Store {
    let s = Store::open_with_embedder(Path::new(":memory:"), Arc::new(TwoAxisEmbedder)).unwrap();
    let mail: Vec<NewEmailItem> = messages
        .iter()
        .map(|(ext, hours, body)| NewEmailItem {
            device_id: "d".into(),
            external_id: (*ext).into(),
            ts_unix_ms: NOW - hours * 3_600_000,
            from: "Priya <priya@x.com>".into(),
            to: "me@x.com".into(),
            subject: "Saturday".into(),
            body_text: (*body).into(),
            gmail_thread_id: "t-1".into(),
            account_email: "me@x.com".into(),
            ..Default::default()
        })
        .collect();
    s.upsert_email_items(&mail).unwrap();
    while s.run_thread_state_sync_job(NOW).unwrap() {}
    while s.reindex_batch(100).unwrap() > 0 {}
    s
}

/// The packed threads' text, unscoped and under a date bound that holds the thread.
fn packed_thread_texts(s: &Store, question: &str) -> Vec<Vec<String>> {
    let texts = |items: Vec<ContextItem>| -> Vec<String> { items.into_iter().filter_map(|i| match i { ContextItem::Thread(t) => t.summary, _ => None }).collect() };
    let today = FindFilter { start_unix_ms: Some(NOW - 86_400_000), end_unix_ms: Some(NOW), ..Default::default() };
    vec![
        texts(llm::gather_and_assemble_context(s, question, NOW, 5, true, true, &ContextFilter::none())),
        texts(llm::scoped::gather_and_assemble_context_scoped(s, question, NOW, 5, true, true, &ContextFilter::none(), &s.scope_ctx(&today).unwrap(), llm::ASK_BUDGET_MIN_TOKENS).unwrap()),
    ]
}

#[test]
fn a_thread_found_by_both_searches_through_different_messages_carries_both() {
    // One message holds a word of the question, the other only its meaning.
    let s = store_with_thread(&[("m-1", 2, "the lessons are cancelled"), ("m-2", 1, "kitesurf starts at nine")]);
    assert_eq!(s.search_email_thread_keyword("kite lessons", 5).unwrap()[0].body, "the lessons are cancelled");
    assert_eq!(s.search_email_thread_semantic("kite lessons", 5).unwrap()[0].body, "kitesurf starts at nine");
    use chrono::TimeZone;
    let date = |hours: i64| chrono::Local.timestamp_millis_opt(NOW - hours * 3_600_000).single().unwrap().format("%Y-%m-%d %H:%M").to_string();
    for threads in packed_thread_texts(&s, "kite lessons") {
        assert_eq!(
            threads,
            [format!(
                "({}) Email from Priya <priya@x.com>: the lessons are cancelled\n\n({}) Email from Priya <priya@x.com>: kitesurf starts at nine",
                date(2),
                date(1)
            )],
            "the older message first, each with its date"
        );
    }
}

#[test]
fn a_message_found_by_both_searches_is_packed_once() {
    let s = store_with_thread(&[("m-1", 1, "the kite lessons start at nine")]);
    assert_eq!(s.search_email_thread_keyword("kite lessons", 5).unwrap().len(), 1);
    assert_eq!(s.search_email_thread_semantic("kite lessons", 5).unwrap().len(), 1);
    for threads in packed_thread_texts(&s, "kite lessons") {
        assert_eq!(threads, ["Email from Priya <priya@x.com>: the kite lessons start at nine"]);
    }
}

#[test]
fn a_credential_in_the_message_found_by_meaning_is_redacted_in_the_combined_text() {
    // The key is the existing redaction test's (`thread_with_matching_email_redacts_credentials_in_the_message`).
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789";
    let s = store_with_thread(&[("m-1", 2, "the lessons are cancelled"), ("m-2", 1, &format!("kitesurf booking: use api_key={key} for staging"))]);
    for threads in packed_thread_texts(&s, "kite lessons") {
        assert_eq!(threads.len(), 1, "{threads:?}");
        assert!(threads[0].contains("the lessons are cancelled") && threads[0].contains("kitesurf booking: use api_key="), "{threads:?}");
        assert!(!threads[0].contains(key), "{threads:?}");
    }
}
