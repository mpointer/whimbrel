//! Home's client threads (issue 1403). Core decides what is owed, the status and the order
//! (`memory::topics::threads`); these views give the UI camelCase names and turn a link into
//! the page Windows has for it. Plan: `docs/superpowers/plans/2026-12-27-home-client-threads.md`.

use memory::topics::owed::DueState;
use memory::topics::threads::{
    self, ClientThreadDetail, ClientThreads, MarkKind, ThreadItem, ThreadMark, ThreadMeeting,
    ThreadRow, ThreadStatus,
};
use schemars::JsonSchema;
use serde::Serialize;
use tauri::State;

use crate::chat::LibraryTarget;
use crate::commands::topic_page::{open_target, TopicRefView};
use crate::error::CommandError;
use crate::state::AppState;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn store_error(e: impl std::fmt::Display) -> CommandError {
    CommandError::store(e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatusView {
    Overdue,
    DueSoon,
    Waiting,
    OnTrack,
    Quiet,
}

impl From<ThreadStatus> for ThreadStatusView {
    fn from(s: ThreadStatus) -> Self {
        match s {
            ThreadStatus::Overdue => Self::Overdue,
            ThreadStatus::DueSoon => Self::DueSoon,
            ThreadStatus::Waiting => Self::Waiting,
            ThreadStatus::OnTrack => Self::OnTrack,
            ThreadStatus::Quiet => Self::Quiet,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkKindView {
    Meeting,
    ScreenWork,
    Email,
    Note,
    NextMeeting,
    Due,
}

impl From<MarkKind> for MarkKindView {
    fn from(k: MarkKind) -> Self {
        match k {
            MarkKind::Meeting => Self::Meeting,
            MarkKind::ScreenWork => Self::ScreenWork,
            MarkKind::Email => Self::Email,
            MarkKind::Note => Self::Note,
            MarkKind::NextMeeting => Self::NextMeeting,
            MarkKind::Due => Self::Due,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DueStateView {
    Overdue,
    DueSoon,
    Later,
    /// A date read from the screen that nobody confirmed: never amber or red.
    Check,
    None,
}

impl From<DueState> for DueStateView {
    fn from(s: DueState) -> Self {
        match s {
            DueState::Overdue => Self::Overdue,
            DueState::DueSoon => Self::DueSoon,
            DueState::Later => Self::Later,
            DueState::Check => Self::Check,
            DueState::None => Self::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMeetingView {
    pub title: String,
    pub start_unix_ms: i64,
    pub event_id: Option<String>,
}

impl From<ThreadMeeting> for ThreadMeetingView {
    fn from(m: ThreadMeeting) -> Self {
        Self { title: m.title, start_unix_ms: m.start_unix_ms, event_id: m.event_id }
    }
}

/// Everything of one kind on one local day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMarkView {
    /// `YYYY-MM-DD`, local.
    pub day: String,
    pub kind: MarkKindView,
    pub count: i64,
    pub at_unix_ms: i64,
    pub title: String,
    pub open: Option<LibraryTarget>,
    pub note_id: Option<String>,
    /// Due marks only.
    pub tone: Option<DueStateView>,
}

impl From<ThreadMark> for ThreadMarkView {
    fn from(m: ThreadMark) -> Self {
        Self {
            day: m.day,
            kind: m.kind.into(),
            count: m.count,
            at_unix_ms: m.at_unix_ms,
            title: m.title,
            open: open_target(m.open),
            note_id: m.note_id,
            tone: m.tone.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRowView {
    pub topic: TopicRefView,
    /// customer, product, project or subject.
    pub kind: Option<String>,
    pub status: ThreadStatusView,
    pub overdue: i64,
    pub due_date: Option<String>,
    pub quiet_days: Option<i64>,
    pub quiet_here_only: bool,
    pub you_owe: i64,
    pub owed_to_you: i64,
    pub to_review: i64,
    pub excluded: bool,
    pub next_meeting: Option<ThreadMeetingView>,
    pub last_contact_unix_ms: Option<i64>,
    pub last_activity_unix_ms: Option<i64>,
    /// Oldest first.
    pub marks: Vec<ThreadMarkView>,
}

impl From<ThreadRow> for ThreadRowView {
    fn from(r: ThreadRow) -> Self {
        Self {
            topic: r.topic.into(),
            kind: r.kind,
            status: r.status.into(),
            overdue: r.overdue,
            due_date: r.due_date,
            quiet_days: r.quiet_days,
            quiet_here_only: r.quiet_here_only,
            you_owe: r.you_owe,
            owed_to_you: r.owed_to_you,
            to_review: r.to_review,
            excluded: r.excluded,
            next_meeting: r.next_meeting.map(Into::into),
            last_contact_unix_ms: r.last_contact_unix_ms,
            last_activity_unix_ms: r.last_activity_unix_ms,
            marks: r.marks.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientThreadsView {
    /// 0 is the first-use state.
    pub named_topics: i64,
    /// Already in order.
    pub rows: Vec<ThreadRowView>,
}

impl From<ClientThreads> for ClientThreadsView {
    fn from(t: ClientThreads) -> Self {
        Self { named_topics: t.named_topics, rows: t.rows.into_iter().map(Into::into).collect() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadItemView {
    /// Pass to `topic_step_action`.
    pub key: String,
    pub text: String,
    /// `mine` or `owed`.
    pub direction: String,
    pub due_date: Option<String>,
    pub due_state: DueStateView,
    pub source_kind: String,
    pub source_title: String,
    pub open: Option<LibraryTarget>,
    pub asked_at_unix_ms: i64,
}

impl From<ThreadItem> for ThreadItemView {
    fn from(i: ThreadItem) -> Self {
        Self {
            key: i.key,
            text: i.text,
            direction: i.direction,
            due_date: i.due_date,
            due_state: i.due_state.into(),
            source_kind: i.source_kind,
            source_title: i.source_title,
            open: open_target(i.open),
            asked_at_unix_ms: i.asked_at_unix_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientThreadDetailView {
    pub row: ThreadRowView,
    pub you_owe: Vec<ThreadItemView>,
    pub owed_to_you: Vec<ThreadItemView>,
}

impl From<ClientThreadDetail> for ClientThreadDetailView {
    fn from(d: ClientThreadDetail) -> Self {
        Self {
            row: d.row.into(),
            you_owe: d.you_owe.into_iter().map(Into::into).collect(),
            owed_to_you: d.owed_to_you.into_iter().map(Into::into).collect(),
        }
    }
}

#[tauri::command]
pub fn client_threads_enabled() -> bool {
    threads::enabled()
}

#[tauri::command]
pub async fn client_threads(
    state: State<'_, AppState>,
    start_unix_ms: i64,
    end_unix_ms: i64,
) -> Result<ClientThreadsView, CommandError> {
    let now = now_ms();
    let found = state
        .store()?
        .call(move |s| s.client_threads(start_unix_ms, end_unix_ms, now))
        .await?
        .map_err(store_error)?;
    Ok(found.into())
}

#[tauri::command]
pub async fn client_thread_detail(
    state: State<'_, AppState>,
    topic_id: i64,
) -> Result<Option<ClientThreadDetailView>, CommandError> {
    let now = now_ms();
    let found = state.store()?.call(move |s| s.client_thread_detail(topic_id, now)).await?.map_err(store_error)?;
    Ok(found.map(Into::into))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: &str = include_str!("../../../../../core/memory/testdata/client_threads.json");
    const DETAIL: &str = include_str!("../../../../../core/memory/testdata/client_thread_detail.json");

    /// The UI's copy of a made-up file is the view of core's. `WHIMBREL_WRITE_FIXTURES=1`
    /// rewrites it.
    fn check(name: &str, view: &impl Serialize) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/generated").join(name);
        let want = serde_json::to_string_pretty(view).unwrap() + "\n";
        if std::env::var_os("WHIMBREL_WRITE_FIXTURES").is_some() {
            std::fs::write(&path, &want).unwrap();
        }
        let have = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(have == want, "{name} is stale: run this test with WHIMBREL_WRITE_FIXTURES=1");
    }

    #[test]
    fn the_uis_made_up_files_are_the_views_of_cores() {
        let rows: ClientThreads = serde_json::from_str(ROWS).unwrap();
        check("clientThreads.json", &ClientThreadsView::from(rows));
        let detail: ClientThreadDetail = serde_json::from_str(DETAIL).unwrap();
        check("clientThreadDetail.json", &ClientThreadDetailView::from(detail));
    }
}
