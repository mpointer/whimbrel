//! Retrieval that leaves an excluded client's material out (X6 client controls, spec 7.2).
//!
//! [`ContextFilter`] decides, for each retrieved item, whether it may go into a prompt that can
//! reach a hosted model. An item is left out when it is filed under an excluded client (its
//! meeting, episode, email, thread, slide or capture is a member, following merges; an item in two
//! topics is out when either is excluded) or when its text, label, window title or URL names an
//! excluded client as whole words or holds a known contact's address (unlinked material, fail
//! closed). A name in an unfiled meeting excludes the whole meeting (the material itself, from
//! `memory`); an address keeps out only the items holding it (a transcript segment, a capture, a
//! message), not the rest of the meeting. When the setting cannot be read, everything is
//! left out. Both `gather_and_assemble_context*` take a filter, so no retrieval can skip the
//! decision: a caller whose prompt stays on this computer passes [`ContextFilter::none`].
//!
//! The filter never says why: callers show "left out material" locally, and the hosted prompt
//! carries neither the client's name nor the reason.

use std::cell::RefCell;
use std::collections::HashSet;

use crate::guard::ExclusionSet;
use crate::{ContextItem, ContextItemRef, Provider};

/// Whether an Ollama model runs on Ollama's servers rather than this computer: Ollama names its
/// cloud models with a `cloud` tag or suffix (`gpt-oss:120b-cloud`, `qwen3-coder:480b-cloud`,
/// `kimi-k2:1t-cloud`, `deepseek-v3.1:671b-cloud`, `glm-4.6:cloud`). Matched fail closed: any
/// model whose tag or name has a `cloud` word counts.
pub fn is_ollama_cloud_model(model: &str) -> bool {
    model
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w == "cloud")
}

/// Whether a request to `provider` at `model` leaves this computer. The one place that decides
/// it: an Ollama model that runs in Ollama's cloud is hosted, like any other provider's.
pub fn is_hosted(provider: Provider, model: &str) -> bool {
    match provider {
        Provider::Local => false,
        // A custom server on this computer can be Ollama, cloud models included.
        Provider::Ollama | Provider::CustomLocal => is_ollama_cloud_model(model),
        _ => true,
    }
}

/// The words every hosted path matches, read from `store` now: each excluded client's name and
/// aliases, then the addresses of its known contacts (`ExcludedMaterial::attendee_emails`: people
/// met only in excluded clients' material, never the user's own addresses nor someone also met in
/// another client's). One list for the hosted gate (`api::exclusion::current_gate`), retrieval
/// ([`ContextFilter::keeps`]), the request check and classify first, so no path matches less than
/// another. As text, the addresses only match where they are written: the material itself (whole
/// meetings, threads) is found by names and aliases, and by the contacts' addresses only in stored
/// attendee and actor fields (a meeting's attendees, an email's or event's senders and recipients:
/// `memory` `contact_hits`), which exclude the whole meeting, thread or item. Empty when nothing
/// is excluded; `None` when the setting cannot be read.
pub fn hosted_terms(store: &memory::Store) -> Option<Vec<String>> {
    read(store).map(|(terms, _)| terms)
}

/// [`hosted_terms`] and the material they were read with. The material is found by names and
/// aliases (`memory::Store::excluded_material_with`), its contacts' addresses added after.
fn read(store: &memory::Store) -> Option<(Vec<String>, memory::topics::exclusion::ExcludedMaterial)> {
    if store.exclusion_unreadable() {
        return None;
    }
    let mut terms = store.excluded_terms().ok()?;
    if terms.is_empty() {
        return Some((terms, Default::default()));
    }
    let names = ExclusionSet::new(terms.clone());
    let material = store.excluded_material_with(&|t| names.find_in(t)).ok()?;
    let mut contacts: Vec<String> = material.attendee_emails.iter().cloned().collect();
    contacts.sort();
    terms.extend(contacts);
    Some((terms, material))
}

/// Decides which retrieved items may go into a hosted prompt; counts the ones it leaves out.
pub struct ContextFilter {
    mode: Mode,
    left_out: RefCell<HashSet<ContextItemRef>>,
    /// For a prompt that stays on this computer: what would decide for a hosted one, and the inputs it refused
    /// ([`Self::noting`]).
    noting: Option<Box<(ContextFilter, RefCell<HashSet<String>>)>>,
    /// Whether this reader gets notes ([`Self::with_notes`]).
    notes: bool,
}

enum Mode {
    /// Everything passes: the prompt stays on this computer, or nothing is excluded.
    Open,
    /// The setting cannot be read: nothing passes.
    Closed,
    Excluding { set: ExclusionSet, material: memory::topics::exclusion::ExcludedMaterial },
}

impl ContextFilter {
    /// Lets everything through: for a prompt that stays on this computer.
    pub fn none() -> Self {
        Self { mode: Mode::Open, left_out: RefCell::default(), noting: None, notes: false }
    }

    /// Leaves everything out: the exclusion setting cannot be read.
    pub fn closed() -> Self {
        Self { mode: Mode::Closed, left_out: RefCell::default(), noting: None, notes: false }
    }

    /// The same filter for a reader that may have the person's own notes: Ask, window Ask and the day digest. Off by default,
    /// so a new reader gets none until someone decides it should. Without it today: routines (the same code runs in the
    /// cloud, which does not read notes in 1.0) and the live question draft. Claude's tools have them while notes are
    /// switched on.
    pub fn with_notes(mut self) -> Self {
        self.notes = true;
        if let Some(n) = &mut self.noting {
            n.0.notes = true;
        }
        self
    }

    /// Whether this reader gets notes.
    pub fn reads_notes(&self) -> bool {
        self.notes
    }

    /// Lets everything through, as [`Self::none`] does, and notes what `hosted` would leave out. Retrieval cuts a long item
    /// after it is checked, so an address in the part that was cut is no longer in the item a caller holds: [`Self::noted`]
    /// answers from the whole item. An excerpt of a meeting counts as its meeting.
    pub fn noting(hosted: ContextFilter) -> Self {
        Self { noting: hosted.is_active().then(|| Box::new((hosted, RefCell::default()))), ..Self::none() }
    }

    /// Whether any of `items`, retrieved with this filter ([`Self::noting`]), was cut from material a hosted prompt may not hold.
    pub fn noted(&self, items: &[ContextItem]) -> bool {
        self.noting.as_ref().is_some_and(|n| items.iter().any(|i| n.1.borrow().contains(&input_ref_of(i))))
    }

    /// Notes `item` without deciding anything: for a whole item that was cut before [`Self::keeps`] sees it.
    pub(crate) fn note(&self, item: &ContextItem) {
        if let Some(n) = self.noting.as_ref().filter(|n| !n.0.keeps(item)) {
            n.1.borrow_mut().insert(input_ref_of(item));
        }
    }

    /// Notes meeting `id` by its whole summary and notes, for a caller that holds a cut of them. A meeting that cannot be read is
    /// noted.
    pub(crate) fn note_meeting(&self, store: &memory::Store, id: i64) {
        let Some(n) = &self.noting else { return };
        let item = |title: String, text: String| {
            ContextItem::Transcript(memory::MeetingTranscriptSegment { id: -id, meeting_id: id, meeting_title: title, start_cs: 0, speaker_label: "summary".to_string(), text })
        };
        match store.get_meeting(id) {
            Ok(Some(m)) => {
                let mut text = [m.summary_tldr, m.notes].into_iter().flatten().collect::<Vec<_>>();
                text.extend([m.summary_decisions, m.summary_action_items, m.summary_open_questions].into_iter().flatten());
                self.note(&item(m.title, text.join("\n")));
            }
            _ => {
                n.1.borrow_mut().insert(input_ref_of(&item(String::new(), String::new())));
            }
        }
    }

    /// The filter for hosted prompts, read from `store` now: one predicate for every path
    /// (`memory::Store::excluded_material_with`: membership, names anywhere in a meeting or thread,
    /// client contacts' addresses, meetings recorded from the client's events, clean routine
    /// runs). Cached on the store until anything it reads changes.
    pub fn load(store: &memory::Store) -> Self {
        match read(store) {
            Some((terms, material)) if !material.is_empty() => {
                let set = ExclusionSet::new(terms);
                Self { mode: Mode::Excluding { set, material }, left_out: RefCell::default(), noting: None, notes: false }
            }
            Some(_) => Self::none(),
            None => Self::closed(),
        }
    }

    /// A fingerprint of the exclusion state this filter was read under: `Some("open")` when
    /// nothing is excluded, `None` when the setting could not be read (nothing may be cached
    /// then). A cache built under one version is never served under another. Never names a client.
    pub fn state_version(&self) -> Option<String> {
        match &self.mode {
            Mode::Open => Some("open".to_string()),
            Mode::Closed => None,
            Mode::Excluding { material, .. } => Some(material.material_version.clone()),
        }
    }

    /// Whether this filter can leave anything out.
    pub fn is_active(&self) -> bool {
        !matches!(self.mode, Mode::Open)
    }

    /// Whether the setting could not be read (every item is left out).
    pub fn is_closed(&self) -> bool {
        matches!(self.mode, Mode::Closed)
    }

    /// The excluded ids, when some client is excluded.
    pub fn material(&self) -> Option<&memory::topics::exclusion::ExcludedMaterial> {
        match &self.mode {
            Mode::Excluding { material, .. } => Some(material),
            _ => None,
        }
    }

    /// Whether `text` names an excluded client (always true when the setting cannot be read).
    pub fn names_client(&self, text: &str) -> bool {
        match &self.mode {
            Mode::Open => false,
            Mode::Closed => true,
            Mode::Excluding { set, .. } => set.find_in(text),
        }
    }

    /// Whether the text [`crate::guard::word_fingerprints`] were taken from names an excluded client.
    pub fn names_client_in_fingerprints(&self, fingerprints: &[u32]) -> bool {
        match &self.mode {
            Mode::Open => false,
            Mode::Closed => true,
            Mode::Excluding { set, .. } => set.find_in_fingerprints(fingerprints),
        }
    }

    /// Whether `item` may go into a hosted prompt. Records the ones it may not.
    pub fn keeps(&self, item: &ContextItem) -> bool {
        // Not an excluded client's doing, so it is not counted as left out.
        if matches!(item, ContextItem::Note(_)) && !self.notes {
            return false;
        }
        self.note(item);
        let keep = match &self.mode {
            Mode::Open => true,
            Mode::Closed => false,
            Mode::Excluding { set, material } => {
                !(filed_under(item, material)
                    || set.find_in(&item.display_label())
                    || set.find_in(item.text())
                    || matches!(item, ContextItem::Capture(c)
                        if set.find_in(&c.window_title) || c.url.as_deref().is_some_and(|u| set.find_in(u)))
                    // Every field of an added item that reaches a prompt (the fenced text holds the
                    // adding client's name, the label, the title and the text), and its link.
                    || matches!(item, ContextItem::McpItem(a)
                        if set.find_in(&item.prompt_text()) || a.url.as_deref().is_some_and(|u| set.find_in(u))))
            }
        };
        if !keep {
            self.left_out.borrow_mut().insert(item.citation_ref());
        }
        keep
    }

    /// `items` without the ones [`Self::keeps`] leaves out.
    pub fn retain(&self, items: Vec<ContextItem>) -> Vec<ContextItem> {
        items.into_iter().filter(|i| self.keeps(i)).collect()
    }

    /// Whether meeting `meeting_id`, titled `title` with `attendees`, belongs to an excluded client.
    pub fn excludes_meeting(&self, meeting_id: i64, title: &str, attendees: &[String]) -> bool {
        match &self.mode {
            Mode::Open => false,
            Mode::Closed => true,
            Mode::Excluding { set, material } => {
                material.meetings.contains(&meeting_id)
                    || set.find_in(title)
                    || attendees.iter().any(|a| set.find_in(a) || attendee_is_client(material, a))
            }
        }
    }

    /// Whether meeting `meeting_id` (as stored) belongs to an excluded client.
    pub fn excludes_meeting_id(&self, meeting_id: i64) -> bool {
        match &self.mode {
            Mode::Open => false,
            Mode::Closed => true,
            Mode::Excluding { material, .. } => material.meetings.contains(&meeting_id),
        }
    }

    /// Whether topic source `(kind, ref_id)` belongs to an excluded client: the same function
    /// [`Self::keeps`] uses for its retrieved items.
    pub fn excludes_source(&self, kind: &str, ref_id: i64) -> bool {
        match &self.mode {
            Mode::Open => false,
            Mode::Closed => true,
            Mode::Excluding { material, .. } => excluded_ref(material, kind, ref_id),
        }
    }

    /// Whether a calendar event (its calendar id, title and start) is an excluded client's: filed
    /// under one, or its title names one.
    pub fn excludes_event(&self, event_id: &str, title: &str, start_unix_ms: i64) -> bool {
        match &self.mode {
            Mode::Open => false,
            Mode::Closed => true,
            Mode::Excluding { set, material } => {
                material.event_ids.contains(event_id)
                    || (!event_id.is_empty() && material.event_series.contains(&memory::topics::exclusion::event_series_id(event_id)))
                    || material.events.contains(&(title.trim().to_lowercase(), start_unix_ms))
                    || set.find_in(title)
            }
        }
    }

    /// Whether any of `emails` (addresses, or `Name <address>` strings) is a client contact's.
    pub fn addresses_client(&self, emails: &[String]) -> bool {
        match &self.mode {
            Mode::Open => false,
            Mode::Closed => true,
            Mode::Excluding { material, .. } => emails.iter().any(|e| {
                attendee_is_client(material, e) || material.attendee_emails.contains(&e.trim().to_lowercase())
            }),
        }
    }

    /// How many distinct retrieved items were left out so far.
    pub fn left_out(&self) -> usize {
        self.left_out.borrow().len()
    }
}

/// Whether attendee string `a` (an address, `Name <address>`, or a name) carries an address met
/// only in an excluded client's material.
pub fn attendee_is_client(material: &memory::topics::exclusion::ExcludedMaterial, a: &str) -> bool {
    if material.attendee_emails.is_empty() {
        return false;
    }
    memory::topics::entities::parse_addresses(a)
        .iter()
        .any(|addr| material.attendee_emails.contains(&addr.email.to_lowercase()))
}

/// The one membership answer for `(kind, id)`, shared by [`ContextFilter::keeps`] (retrieved
/// items) and [`ContextFilter::excludes_source`] (topic sources) so they cannot diverge (fix
/// round 2, N2): [`memory::topics::exclusion::ExcludedMaterial::excludes`], which recorded inputs
/// go through too.
fn excluded_ref(m: &memory::topics::exclusion::ExcludedMaterial, kind: &str, id: i64) -> bool {
    m.excludes(kind, id)
}

/// The recorded input ([`memory::topics::exclusion::input_ref`]) a retrieved item stands for: the
/// same `(kind, id)` [`ContextFilter::keeps`] checks, so a stamp is clean exactly while every
/// item it records would still be kept (fix round 4, S2).
pub fn input_ref_of(item: &ContextItem) -> String {
    let (kind, id) = item_ref(item);
    memory::topics::exclusion::input_ref(kind, id)
}

/// The `(kind, id)` [`excluded_ref`] reads for a retrieved item. A transcript segment is its
/// meeting's; a slide is its own `items` row (the material lifts every slide of an excluded
/// meeting); a thread is its thread (the material lifts every email of an excluded thread).
fn item_ref(item: &ContextItem) -> (&'static str, i64) {
    match item {
        ContextItem::Capture(c) => ("capture", c.id),
        ContextItem::Transcript(t) => ("meeting", t.meeting_id),
        ContextItem::Snapshot(h) => ("snapshot", h.id),
        ContextItem::Episode(e) => ("episode", e.id),
        ContextItem::Thread(t) => ("thread", t.id),
        ContextItem::RoutineRun(r) => ("routine_run", r.id),
        ContextItem::McpItem(a) => ("mcp_item", a.id),
        ContextItem::Note(n) => ("note", n.id),
    }
}

fn filed_under(item: &ContextItem, m: &memory::topics::exclusion::ExcludedMaterial) -> bool {
    let (kind, id) = item_ref(item);
    excluded_ref(m, kind, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_cloud_models_are_hosted() {
        for m in ["gpt-oss:120b-cloud", "qwen3-coder:480b-cloud", "glm-4.6:cloud", "deepseek-v3.1:671b-CLOUD"] {
            assert!(is_ollama_cloud_model(m), "{m}");
            assert!(is_hosted(Provider::Ollama, m), "{m}");
        }
        for m in ["gemma4:12b", "llama3.2", "cloudy-7b", ""] {
            assert!(!is_hosted(Provider::Ollama, m), "{m}");
        }
        assert!(!is_hosted(Provider::Local, "anything-cloud"));
        assert!(is_hosted(Provider::Anthropic, "claude"));
    }

    #[test]
    fn closed_filter_leaves_everything_out_and_none_keeps_everything() {
        let item = ContextItem::Capture(memory::CaptureItem {
            id: 1,
            device_id: "d".into(),
            ts_unix_ms: 1,
            app_bundle_id: "a".into(),
            window_title: "w".into(),
            url: None,
            text: "hello".into(),
            hash: 1,
            source: Some("ax".into()),
            local_seq: None,
        });
        assert!(ContextFilter::none().keeps(&item));
        let closed = ContextFilter::closed();
        assert!(!closed.keeps(&item));
        assert_eq!(closed.left_out(), 1);
        assert!(closed.names_client("anything"));
    }
}
