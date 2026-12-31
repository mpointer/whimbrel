//! What Ask reads for a question about one day ("Summarize what happened today", "what did Ana say yesterday").
//!
//! The general window retrieval ranks a day's raw screen text and transcript lines newest first into a small budget, so a
//! question about a whole day was answered from a meeting's goodbyes: no meeting summary was read, and episodes came last and
//! found no room. A day question needs what the recap needs, the whole day, so it reads the recap's context
//! ([`crate::recap_context::gather_recap_context`]), plus what the day holds about the question's own words.

use std::collections::HashSet;

use memory::find::{FindFilter, ReadError};

use crate::recap_context::{gather_recap_context, recap_budget_tokens, RecapPlan};
use crate::{ContextFilter, ContextItem, ContextItemRef, Provider};

/// The most input one day question spends, in tokens: a third of what the daily recap may, since a question is asked far more often.
const DAY_ASK_MAX_TOKENS: usize = 8_000;

/// How much a day question may read when any of `providers` may answer it: the smallest of what their windows take.
pub fn day_ask_budget_tokens(providers: impl IntoIterator<Item = Provider>) -> usize {
    providers.into_iter().map(recap_budget_tokens).min().unwrap_or(DAY_ASK_MAX_TOKENS).min(DAY_ASK_MAX_TOKENS)
}

/// The context for `query`, a question about `[start_unix_ms, end_unix_ms)`, in about `budget_tokens`: two parts in three the
/// whole day (meeting summaries, episodes, excerpts and screens spread over its hours), one part what matches the question's
/// words in it. The day comes first when the question is about all of it, the matches first otherwise.
#[allow(clippy::too_many_arguments)]
pub fn gather_day_ask_context(
    store: &memory::Store,
    query: &str,
    now_unix_ms: i64,
    start_unix_ms: i64,
    end_unix_ms: i64,
    context_limit: usize,
    budget_tokens: usize,
    filter: &ContextFilter,
) -> Result<Vec<ContextItem>, ReadError> {
    let mut day = gather_recap_context(store, &RecapPlan::day(start_unix_ms, end_unix_ms, budget_tokens * 2 / 3), filter);
    // The recap reads the episodes the person hid; a question does not.
    let hidden = store.list_hidden_episodes("")?;
    day.retain(|i| !matches!(i, ContextItem::Episode(e) if hidden.contains(&e.id)));
    let bounds = FindFilter { start_unix_ms: Some(start_unix_ms), end_unix_ms: Some(end_unix_ms), ..Default::default() };
    // The matches are cut to a third of the budget below, so they are packed at the smallest Ask budget, as before.
    let mut matches = crate::scoped::gather_and_assemble_context_scoped(
        store,
        query,
        now_unix_ms,
        context_limit,
        true,
        true,
        filter,
        &store.scope_ctx(&bounds)?,
        crate::ASK_BUDGET_MIN_TOKENS,
    )?;
    // What local MCP clients added that day, matching or not, as Ask's day questions have always read.
    matches.extend(filter.retain(store.mcp_items_in_window(start_unix_ms, end_unix_ms, context_limit)?.into_iter().map(ContextItem::McpItem).collect()));

    let (first, second) = if crate::meeting_ask::is_whole_meeting_intent(query) { (day, matches) } else { (matches, day) };
    let cap = budget_tokens * crate::CONTEXT_CHARS_PER_TOKEN_ESTIMATE / 3;
    let matches_first = !crate::meeting_ask::is_whole_meeting_intent(query);
    let mut seen: HashSet<ContextItemRef> = HashSet::new();
    let mut out = Vec::new();
    for (items, capped) in [(first, matches_first), (second, !matches_first)] {
        let mut used = 0;
        for item in items {
            let len = item.prompt_text().len();
            if (capped && used + len > cap) || !seen.insert(item.citation_ref()) {
                continue;
            }
            used += len;
            out.push(item);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_follows_the_smallest_window_and_never_passes_the_cap() {
        assert_eq!(day_ask_budget_tokens([Provider::Anthropic]), DAY_ASK_MAX_TOKENS);
        assert_eq!(day_ask_budget_tokens([Provider::Anthropic, Provider::Local]), recap_budget_tokens(Provider::Local));
        assert!(day_ask_budget_tokens([Provider::Local]) < 4_000);
        assert_eq!(day_ask_budget_tokens([]), DAY_ASK_MAX_TOKENS);
    }
}
