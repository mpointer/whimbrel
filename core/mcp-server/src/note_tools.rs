//! Notes (issue 1402, task 7): `list_notes` and `get_note`, under the `memory` permission like the other
//! memory reads, and only while `memory::notes::notes_enabled()`: otherwise neither is in the router, so
//! neither is listed or callable. Both doors (local and relay) serve this router.
//!
//! A note is read from its `items` copy (secrets redacted) and passes the same
//! [`llm::ContextFilter::keeps`] as every retrieved item, so an excluded client's note, filed or only
//! named, reads as one that does not exist.

use rmcp::{
    handler::server::{
        tool::Extension,
        wrapper::{Json, Parameters},
    },
    tool, tool_router, ErrorData,
};
use serde::{Deserialize, Serialize};

use crate::{checked, default_limit, WhimbrelMcpServer};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListNotesParams {
    /// Maximum notes to return, last edited first (default 20).
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GetNoteParams {
    /// Note id from list_notes or a search_memory hit.
    pub note_id: i64,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListedNote {
    pub id: i64,
    /// The note's first line.
    pub title: String,
    pub edited_unix_ms: i64,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListNotesOutput {
    pub notes: Vec<ListedNote>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FoundNote {
    pub id: i64,
    pub edited_unix_ms: i64,
    pub text: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GetNoteOutput {
    pub note: Option<FoundNote>,
}

/// `hits` as a tool may return them.
pub(crate) fn kept(filter: &llm::ContextFilter, hits: Vec<memory::notes::NoteHit>) -> impl Iterator<Item = memory::notes::NoteHit> + '_ {
    hits.into_iter().filter(|n| filter.keeps(&llm::ContextItem::Note(n.clone())))
}

#[tool_router(router = note_tool_router, vis = "pub(crate)")]
impl WhimbrelMcpServer {
    #[tool(
        name = "list_notes",
        description = "List the notes the user wrote in Whimbrel, last edited first, with id, first line and time of the last edit. Use get_note for a note's text. Read-only, no LLM cost."
    )]
    pub(crate) async fn list_notes(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<checked::Checked<ListNotesParams>>,
    ) -> Result<Json<ListNotesOutput>, ErrorData> {
        self.check_scope(&parts, "memory")?;
        let params = params.read("list_notes takes {\"limit\": N}, a whole number.")?;
        let filter = self.load_note_filter()?;
        let store = self
            .store
            .lock()
            .map_err(|_| ErrorData::internal_error("store lock poisoned".to_string(), None))?;
        // ponytail: reads every note so the limit counts only the ones that may be returned; page if notes run to thousands.
        let all = store
            .notes_in_window(i64::MIN, i64::MAX, usize::MAX)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let notes = kept(&filter, all)
            .take(params.limit)
            .map(|n| ListedNote { id: n.id, title: n.title, edited_unix_ms: n.ts_unix_ms })
            .collect();
        Ok(Json(ListNotesOutput { notes }))
    }

    #[tool(
        name = "get_note",
        description = "Fetch the text of one note the user wrote in Whimbrel, by id. Returns `note: null` for an unknown id rather than an error. Read-only, no LLM cost."
    )]
    pub(crate) async fn get_note(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<checked::Checked<GetNoteParams>>,
    ) -> Result<Json<GetNoteOutput>, ErrorData> {
        self.check_scope(&parts, "memory")?;
        let params = params.read("get_note takes {\"note_id\": N}, a whole number.")?;
        let filter = self.load_note_filter()?;
        let store = self
            .store
            .lock()
            .map_err(|_| ErrorData::internal_error("store lock poisoned".to_string(), None))?;
        let hit = store.note_hit(params.note_id).map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let note = kept(&filter, hit.into_iter().collect())
            .next()
            .map(|n| FoundNote { id: n.id, edited_unix_ms: n.ts_unix_ms, text: n.text });
        Ok(Json(GetNoteOutput { note }))
    }
}
