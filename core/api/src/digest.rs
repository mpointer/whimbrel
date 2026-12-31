//! FR-MEM-3: the end-of-day digest, through the same governance pipeline as every other
//! LLM call (spend-cap check → provider chain → usage logging). Moved from
//! `core/ffi::whimbrel_llm_daily_digest` (M3.0); the C function is now a thin wrapper.

use crate::envelope::ApiResult;
use crate::routing::{build_chain_for, RoutingConfig};
use crate::util::now_unix_ms;

/// Digest over `[start_unix_ms, end_unix_ms)`; the caller computes the bounds (e.g.
/// local-time day boundaries). Skips the model call *and* the spend-cap check entirely
/// when there were no items in range — no reason to spend, or to be refused, over
/// nothing. `ollama_model` names the Ollama link's model; hosted links come from
/// `routing` (see [`build_chain_for`]).
pub fn daily_digest(
    store: &memory::Store,
    ollama_model: &str,
    start_unix_ms: i64,
    end_unix_ms: i64,
    routing: &RoutingConfig,
) -> ApiResult<llm::DailyDigest> {
    let chain = build_chain_for(llm::TaskKind::Digest, ollama_model, routing, &crate::exclusion::current_gate(store));
    daily_digest_with(store, start_unix_ms, end_unix_ms, routing, chain)
}

/// [`daily_digest`] over `chain`. A chain that can reach a hosted model gets the day without
/// any excluded client's material (spec 7.2).
pub(crate) fn daily_digest_with(
    store: &memory::Store,
    start_unix_ms: i64,
    end_unix_ms: i64,
    routing: &RoutingConfig,
    chain: Vec<llm::ChainLink>,
) -> ApiResult<llm::DailyDigest> {
    let filter = crate::exclusion::filter_for_chain(store, &chain).with_notes();
    // The whole window, not its newest items: every meeting, then the screen spread over its hours,
    // sized to the smallest window of any link the chain may fall back to.
    let budget = chain.iter().map(|e| llm::recap_context::recap_budget_tokens(e.provider)).min().unwrap_or(llm::recap_context::RECAP_MAX_BUDGET_TOKENS);
    let plan = llm::recap_context::RecapPlan::day(start_unix_ms, end_unix_ms, budget);
    let items = llm::recap_context::gather_recap_context(store, &plan, &filter);

    if items.is_empty() {
        return Ok(llm::DailyDigest {
            summary: crate::l10n::text(&routing.output_language, crate::l10n::keys::NO_ACTIVITY_TODAY, &[]),
            open_loops: Vec::new(),
            token_usage: llm::TokenUsage::default(),
        });
    }

    let cap_config = routing.spend_cap_config();
    llm::check_spend_cap(store, &cap_config, None, Some("digest"), now_unix_ms())?;

    let chain = crate::budget::apply_budgets(store, chain, false, now_unix_ms())?;
    let policy = routing.google_data_policy();
    let (digest, entry) = llm::try_chain_with_failures(&chain, |entry| {
        // Limited Use: Gmail threads only for a link that may receive them.
        crate::util::logging_unread(store, entry, "digest", |client| {
            llm::generate_day_digest_from_context(
                client,
                &llm::limited_use::context_for_link_in(store, &items, entry, policy),
                &llm::profile::compose_instructions(&routing.daily_digest_instructions, &routing.profile, &routing.output_language),
                start_unix_ms,
                &routing.output_language,
                llm::DayLog::Today,
            )
        })
        .0
    })
    .map_err(crate::chain_failed)?;
    crate::util::log_link_usage(store, entry, "digest", digest.token_usage);
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mirrors `core/ffi`'s `daily_digest_empty_items_skips_spend_cap_even_when_over_cap`
    /// at the typed layer: an empty window short-circuits before the cap check, so a
    /// tripped cap can't turn "nothing happened today" into a spend_cap error.
    #[test]
    fn empty_window_returns_placeholder_without_consulting_the_cap() {
        let store = memory::Store::open_in_memory().unwrap();
        let now = now_unix_ms();
        store
            .log_usage(&memory::NewUsageLogEntry {
                user_id: None,
                provider: "anthropic".into(),
                model: "claude-haiku-4-5".into(),
                route: Some("ask".into()),
                input_tokens: None,
                output_tokens: None,
                estimated_cost_cents: 10_000,
                cache_hit: false,
                trace_id: "t".into(),
                ts_unix_ms: now,
            })
            .unwrap();
        let routing = RoutingConfig {
            global_daily_cap_cents: Some(1),
            ..RoutingConfig::default()
        };
        // A window with no items at all; the store is otherwise empty.
        let digest = daily_digest(&store, "gemma4:12b", 0, 1, &routing).unwrap();
        assert_eq!(digest.summary, "No activity captured today.");
        assert!(digest.open_loops.is_empty());
    }

    /// The model was paid for its answer whether or not it can be read (#1570).
    #[test]
    fn an_unreadable_today_digest_is_logged() {
        struct Prose;
        impl llm::LlmClient for Prose {
            fn complete(&self, _prompt: &str) -> Result<llm::Completion, llm::LlmError> {
                Ok(llm::Completion { text: "You had a busy day.".into(), token_usage: llm::TokenUsage { input_tokens: Some(1000), output_tokens: Some(100) } })
            }
        }
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem { device_id: "d".into(), ts_unix_ms: 1_000, app_bundle_id: "com.editor".into(), window_title: "Doc".into(), url: None, text: "Work on the router".into(), hash: 1, source: "ax".into() })
            .unwrap();
        let chain = vec![llm::ChainLink { provider: llm::Provider::Ollama, model: "m".into(), client: Box::new(Prose) }];
        assert!(daily_digest_with(&store, 0, 2_000, &RoutingConfig::default(), chain).is_err());
        let rows = store.list_usage(0, i64::MAX, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].route.as_deref(), rows[0].input_tokens), (Some("digest"), Some(1000)));
    }

    /// The Today digest read the newest 20 items of its window; it reads the whole window now.
    #[test]
    fn the_today_digest_reads_from_the_start_of_the_window_not_just_its_newest_items() {
        use chrono::TimeZone;
        let store = memory::Store::open_in_memory().unwrap();
        let at = |h: u32| chrono::Local.with_ymd_and_hms(2026, 11, 26, h, 0, 0).unwrap().timestamp_millis();
        let mut put = |ts: i64, text: String, hash: i64| {
            store
                .insert_capture_item(&memory::NewCaptureItem {
                    device_id: "d".to_string(),
                    ts_unix_ms: ts,
                    app_bundle_id: "com.apple.Xcode".to_string(),
                    window_title: "Window".to_string(),
                    url: None,
                    text,
                    hash,
                    source: "ax".to_string(),
                })
                .unwrap();
        };
        put(at(8) + 5 * 60_000, "first thing this morning: the invoice export bug".to_string(), 99_999);
        for i in 0..300i64 {
            put(at(14) + i * 10_000, format!("afternoon pass {i} {}", "word ".repeat(200)), i);
        }
        let prompts = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        struct Rec(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        impl llm::LlmClient for Rec {
            fn complete(&self, prompt: &str) -> Result<llm::Completion, llm::LlmError> {
                self.0.lock().unwrap().push(prompt.to_string());
                Ok(llm::Completion { text: r#"{"summary":"s","open_loops":[]}"#.into(), token_usage: llm::TokenUsage::default() })
            }
        }
        let link = llm::ChainLink { provider: llm::Provider::Anthropic, model: "claude-haiku-4-5".into(), client: Box::new(Rec(prompts.clone())) };
        daily_digest_with(&store, at(0), at(17), &RoutingConfig::default(), vec![link]).unwrap();
        let prompt = prompts.lock().unwrap()[0].clone();
        assert!(prompt.contains("first thing this morning: the invoice export bug"), "{prompt}");
        assert!(prompt.contains("afternoon pass"));
        assert!(prompt.contains("second person throughout") && prompt.contains("your day so far"));
    }
}
