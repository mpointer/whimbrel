//! Ask's meaning searches keep only rows near the question (`memory::find::meaning_floor_for`): a
//! question nothing answers gets no context, not the nearest unrelated rows.

use std::path::Path;
use std::sync::Arc;

use llm::{ContextFilter, ContextItem};
use memory::find::FindFilter;
use memory::{Embedder, EmbeddingError, NewCaptureItem, Store, EMBEDDING_OUTPUT_DIM};

const NOW: i64 = 1_795_269_780_000; // 2026-11-21T14:03:00Z

/// Texts holding "kite" embed to one unit vector and every other text to an orthogonal one. The same
/// embedder is in `memory`'s lib tests: `memory` exposes no test-support module to other crates' tests.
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

fn store_with(texts: &[&str]) -> Store {
    let s = Store::open_with_embedder(Path::new(":memory:"), Arc::new(TwoAxisEmbedder)).unwrap();
    for (i, text) in texts.iter().enumerate() {
        let i = i as i64;
        s.insert_capture_item(&NewCaptureItem {
            device_id: "d".into(),
            ts_unix_ms: NOW - 3_600_000 * (i + 1),
            app_bundle_id: "com.apple.Notes".into(),
            window_title: "Notes".into(),
            url: None,
            text: (*text).into(),
            hash: i + 1,
            source: "ax".into(),
        })
        .unwrap();
    }
    s
}

#[test]
fn a_question_nothing_answers_packs_no_meaning_filler() {
    // The library is all on the kite axis; the question shares no word with it and sits on the other.
    let s = store_with(&["kite festival is on the fourth", "the kite shop opens at ten", "bring a spare kite string"]);
    let items = llm::gather_and_assemble_context(&s, "zebra quantum harmonica", NOW, 5, true, true, &ContextFilter::none());
    assert!(items.is_empty(), "{items:?}");
}

#[test]
fn a_scoped_ask_is_floored_like_the_general_one() {
    // "kitesurf" shares no keyword with either question, so only the meaning leg can bring it back.
    let s = store_with(&["kitesurf lessons on saturday"]);
    let today = FindFilter { start_unix_ms: Some(NOW - 86_400_000), end_unix_ms: Some(NOW), ..Default::default() };
    let ask = |q: &str| {
        llm::scoped::gather_and_assemble_context_scoped(&s, q, NOW, 5, true, true, &ContextFilter::none(), &s.scope_ctx(&today).unwrap(), llm::ASK_BUDGET_MIN_TOKENS).unwrap()
    };
    let far = ask("zebra quantum harmonica");
    assert!(far.is_empty(), "{far:?}");
    let near = ask("kite");
    assert!(matches!(near.as_slice(), [ContextItem::Capture(c)] if c.text == "kitesurf lessons on saturday"), "{near:?}");
}
