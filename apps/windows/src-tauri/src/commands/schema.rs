//! The JSON Schema bundle the UI's TypeScript types are generated from (plan
//! Decision 11): schemars 1, pinned to draft-07 for `json-schema-to-typescript`.
//!
//! `cargo run --example gen-schema` writes it to `ui/src/generated/schema.json`, and
//! `npm run gen:types` turns that into `types.ts`. The test below fails when a DTO
//! changes without regenerating, so a shape change breaks the build, not the runtime.

use schemars::generate::SchemaSettings;
use serde_json::{json, Map, Value};

use super::AppStatus;
use crate::error::CommandError;
use crate::settings::RoutingSettings;

/// Where the committed bundle lives, relative to `src-tauri/`.
pub const SCHEMA_PATH: &str = "../ui/src/generated/schema.json";

/// Every DTO the UI sees, as one draft-07 schema whose `definitions` hold each type.
pub fn schema_bundle() -> Value {
    let mut generator = SchemaSettings::draft07().into_generator();
    generator.subschema_for::<AppStatus>();
    generator.subschema_for::<crate::feedback::FeedbackResult>();
    generator.subschema_for::<CommandError>();
    generator.subschema_for::<RoutingSettings>();
    generator.subschema_for::<crate::capture::service::CaptureStatus>();
    generator.subschema_for::<super::library::LibraryRow>();
    generator.subschema_for::<super::library::CaptureDetail>();
    generator.subschema_for::<super::library::MeetingDetail>();
    generator.subschema_for::<super::library::LibrarySettings>();
    generator.subschema_for::<crate::syncing::controller::SyncView>();
    generator.subschema_for::<crate::syncing::billing::WhimbrelAiView>();
    generator.subschema_for::<crate::plus_prompt::PlusAiPromptView>();
    generator.subschema_for::<crate::plus_prompt::PlusAiPromptAnswer>();
    generator.subschema_for::<crate::syncing::controller::DeviceView>();
    generator.subschema_for::<super::backup::BackupCardView>();
    generator.subschema_for::<super::backup_recovery::RecoveryBegun>();
    generator.subschema_for::<super::backup_recovery::RecoveryConfirmed>();
    generator.subschema_for::<super::backup_recovery::RecoveryGiven>();
    generator.subschema_for::<super::backup_recovery::RecoveryProved>();
    generator.subschema_for::<super::backup_recovery::RecoveryFileChosen>();
    generator.subschema_for::<super::backup_recovery::RecoveryFileResult>();
    generator.subschema_for::<super::backup_restore::RestoreAction>();
    generator.subschema_for::<super::backup_restore::RestoreReply>();
    generator.subschema_for::<super::backup_restore::RestoreFileResult>();
    generator.subschema_for::<super::restored_library::BannerAction>();
    generator.subschema_for::<super::restored_library::BannerView>();
    generator.subschema_for::<super::ai::AiSettings>();
    generator.subschema_for::<super::ai::ServerCheckView>();
    generator.subschema_for::<super::ai::ProviderKey>();
    generator.subschema_for::<super::ai::KeyCheckView>();
    generator.subschema_for::<super::ai::UsageRowView>();
    generator.subschema_for::<super::capture::CaptureSettings>();
    generator.subschema_for::<super::models::ModelStatus>();
    generator.subschema_for::<super::models::DownloadView>();
    generator.subschema_for::<super::models::MeetingModelsStatus>();
    generator.subschema_for::<super::meetings::RecordingNoticeSettings>();
    generator.subschema_for::<crate::meetings::still_here::StillHerePrompt>();
    generator.subschema_for::<super::models::TranscriptionQualityStatus>();
    generator.subschema_for::<super::models::LocalModelStatus>();
    generator.subschema_for::<super::import::ImportView>();
    generator.subschema_for::<crate::settings::PromptSurface>();
    generator.subschema_for::<crate::chat::ChatEvent>();
    generator.subschema_for::<super::meeting_ask::MeetingAskExchange>();
    generator.subschema_for::<super::chat::ConversationRow>();
    generator.subschema_for::<super::chat::ConversationView>();
    generator.subschema_for::<super::chat::StarterPromptView>();
    generator.subschema_for::<super::chat::ChatSpend>();
    generator.subschema_for::<super::today::TodayOverview>();
    generator.subschema_for::<super::today::TodayRecap>();
    generator.subschema_for::<super::schedule::ScheduleView>();
    generator.subschema_for::<super::schedule::ScheduleEvent>();
    generator.subschema_for::<crate::tray::TrayStatus>();
    generator.subschema_for::<crate::meetings::controller::MeetingRecordingView>();
    generator.subschema_for::<crate::meetings::controller::AudioLevel>();
    generator.subschema_for::<super::meetings::MeetingMarkerView>();
    generator.subschema_for::<crate::meetings::pipeline::Processing>();
    generator.subschema_for::<crate::meetings::pipeline::PipelineFailure>();
    generator.subschema_for::<super::workspace::WorkspaceView>();
    generator.subschema_for::<super::snapshots::SnapshotsView>();
    generator.subschema_for::<super::snapshots::Thumbnail>();
    generator.subschema_for::<super::snapshots::SnapshotSettings>();
    generator.subschema_for::<crate::skin_maker::SkinSources>();
    generator.subschema_for::<crate::app::update::UpdateCheck>();
    generator.subschema_for::<crate::skin_maker::SkinTurnResult>();
    generator.subschema_for::<crate::skin_maker::SkinLine>();
    generator.subschema_for::<crate::skin_maker::ChatLine>();
    generator.subschema_for::<super::skins::ImageCandidateView>();
    generator.subschema_for::<super::workspace::TranscriptView>();
    generator.subschema_for::<super::workspace::TranscriptLinesView>();
    generator.subschema_for::<super::workspace::NoteSourcesView>();
    generator.subschema_for::<super::workspace::VoicePersonView>();
    generator.subschema_for::<crate::budget_alert::BudgetNoticeView>();
    generator.subschema_for::<super::ai::ProviderBudgetView>();
    generator.subschema_for::<super::workspace::TrimInfo>();
    generator.subschema_for::<super::workspace::ActionItemView>();
    generator.subschema_for::<super::launch::LaunchView>();
    generator.subschema_for::<super::launch::LaunchAnswer>();
    generator.subschema_for::<super::launch::ChosenFile>();
    generator.subschema_for::<super::launch::UseKeyResult>();
    generator.subschema_for::<super::launch::SetupScope>();
    generator.subschema_for::<super::launch::SetupBegun>();
    generator.subschema_for::<super::launch::SaveFileResult>();
    generator.subschema_for::<super::encryption::EncryptionSkip>();
    generator.subschema_for::<super::encryption::EncryptionCardView>();
    generator.subschema_for::<super::encryption::NoteAction>();
    generator.subschema_for::<super::encryption::NoteActionResult>();
    generator.subschema_for::<super::encryption::SetupRefusal>();
    generator.subschema_for::<super::encryption::EncryptOutcome>();
    generator.subschema_for::<super::delete_everything::DeleteEverythingPreview>();
    generator.subschema_for::<super::foreign_files::ForeignFilesView>();
    generator.subschema_for::<super::foreign_files::ForeignFilesDeleted>();
    generator.subschema_for::<super::encryption::SpeedCheckResult>();
    generator.subschema_for::<super::recap::RecapSummaryInput>();
    generator.subschema_for::<super::recap::RecapRecipient>();
    generator.subschema_for::<super::recap::RecapDraft>();
    generator.subschema_for::<super::recap::RecapSentView>();
    generator.subschema_for::<super::recap::RecapMailto>();
    generator.subschema_for::<super::meetings::MeetingSettings>();
    generator.subschema_for::<crate::meetings::service::AlertView>();
    generator.subschema_for::<crate::live_alerts::QuestionNotice>();
    generator.subschema_for::<crate::live_alerts::LiveAlertView>();
    generator.subschema_for::<crate::commands::workspace::LiveTranscriptView>();
    generator.subschema_for::<super::topics::TopicSortView>();
    generator.subschema_for::<super::topics::TopicNamingView>();
    generator.subschema_for::<super::topics::TopicSortEstimate>();
    generator.subschema_for::<super::topics::TopicSeedView>();
    generator.subschema_for::<super::topics::TopicSuggestionView>();
    generator.subschema_for::<crate::topics::SeedInput>();
    generator.subschema_for::<super::topic_page::TopicListItemView>();
    generator.subschema_for::<super::vault::VaultView>();
    generator.subschema_for::<super::schedule::UpcomingDay>();
    generator.subschema_for::<super::schedule::UpcomingView>();
    generator.subschema_for::<super::topic_page::TopicPageView>();
    generator.subschema_for::<super::topic_page::StepActionInput>();
    generator.subschema_for::<super::topic_page::TopicLookup>();
    generator.subschema_for::<super::topic_page::TopicNamesView>();
    generator.subschema_for::<super::topic_page::TopicStepsView>();
    generator.subschema_for::<super::notes::NoteResult>();
    generator.subschema_for::<super::notes::TopicNotesView>();
    generator.subschema_for::<super::notes::WaitingDevice>();
    generator.subschema_for::<crate::question_alert::OpenMeetingRequest>();
    generator.subschema_for::<super::connectors::CalendarAccounts>();
    generator.subschema_for::<super::mcp::McpServerView>();
    generator.subschema_for::<super::mcp::McpClientView>();
    generator.subschema_for::<super::mcp::McpNewClient>();
    generator.subschema_for::<super::connectors::GmailAccounts>();
    generator.subschema_for::<super::connectors::GoogleClientStatus>();
    generator.subschema_for::<super::connectors::GmailAccount>();
    generator.subschema_for::<crate::retention::RetentionSettings>();
    generator.subschema_for::<super::retention::RetentionView>();
    generator.subschema_for::<crate::retention::RetentionPreview>();
    generator.subschema_for::<super::general::GeneralSettings>();
    generator.subschema_for::<super::language::LanguageSettings>();
    generator.subschema_for::<super::prep::NextMeetingView>();
    generator.subschema_for::<super::prep::MeetingChipsView>();
    generator.subschema_for::<super::prep::PrepBriefView>();
    generator.subschema_for::<super::prep::PrepAttendee>();
    generator.subschema_for::<super::prep::PrepClaim>();
    generator.subschema_for::<super::prep::PrepSourceView>();
    generator.subschema_for::<super::profile::ProfileView>();
    generator.subschema_for::<super::profile::ProfileFields>();
    generator.subschema_for::<super::profile::ProfileSwitches>();
    generator.subschema_for::<super::profile::SuggestionView>();
    generator.subschema_for::<crate::settings::WorkWord>();
    generator.subschema_for::<super::routines::RoutineView>();
    generator.subschema_for::<super::routines::RunView>();
    generator.subschema_for::<super::routines::HostView>();
    generator.subschema_for::<super::routines::HostOption>();
    generator.subschema_for::<super::routines::ModelOptionView>();
    generator.subschema_for::<super::routines::RunNowView>();
    generator.subschema_for::<super::routines::TickProblemView>();
    generator.subschema_for::<super::approvals::ApprovalView>();
    generator.subschema_for::<super::approvals::ApproveResult>();
    generator.subschema_for::<super::approvals::ActionView>();
    generator.subschema_for::<super::status::StatusView>();
    generator.subschema_for::<super::storage::StorageView>();
    generator.subschema_for::<crate::storage::CompactView>();
    generator.subschema_for::<crate::storage::FreeUpOptions>();
    generator.subschema_for::<super::storage::CompressView>();
    generator.subschema_for::<crate::hotkey_panel::HotkeyStatus>();
    generator.subschema_for::<crate::hotkey_panel::HotkeyPanelRead>();
    generator.subschema_for::<super::window_ask::WindowAskReply>();
    generator.subschema_for::<super::find::FindFilterInput>();
    generator.subschema_for::<super::find::FindOrderInput>();
    generator.subschema_for::<super::find::FoundPage>();
    generator.subschema_for::<super::find::SourcedConversationView>();
    generator.subschema_for::<super::find::RoutePreviewView>();
    generator.subschema_for::<super::conversations::ConversationScopeView>();
    generator.subschema_for::<super::conversations::ConversationListRow>();
    generator.subschema_for::<super::conversations::SavedExchangeInput>();
    generator.subschema_for::<super::conversations::SavedExchangeResult>();
    generator.subschema_for::<super::conversations::ConversationTopicView>();
    generator.subschema_for::<super::conversations::ConversationPageView>();
    generator.subschema_for::<super::client_threads::ClientThreadsView>();
    generator.subschema_for::<super::client_threads::ClientThreadDetailView>();
    let mut definitions: Map<String, Value> = generator.definitions().clone().into_iter().collect();
    for schema in definitions.values_mut() {
        ref_siblings_to_all_of(schema);
    }
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "WhimbrelDtos",
        "description": "Generated from apps/windows/src-tauri's command DTOs. Do not edit; run `cargo run --example gen-schema`.",
        "type": "object",
        "additionalProperties": false,
        "definitions": definitions,
    })
}

/// Draft-07 ignores every keyword next to a `$ref`. schemars puts an internally tagged
/// enum's `kind` property beside each newtype variant's `$ref`, so a draft-07 consumer
/// (`json-schema-to-typescript`) keeps the `kind` and drops the referenced struct's
/// fields. Rewrites `{ "$ref": R, ...rest }` as `{ "allOf": [{ "$ref": R }, { ...rest }] }`,
/// which means the same thing and which draft-07 tools read correctly.
fn ref_siblings_to_all_of(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                ref_siblings_to_all_of(child);
            }
            if map.contains_key("$ref") && map.len() > 1 {
                let reference = map.remove("$ref").unwrap();
                let rest = std::mem::take(map);
                map.insert("allOf".into(), json!([{ "$ref": reference }, Value::Object(rest)]));
            }
        }
        Value::Array(items) => items.iter_mut().for_each(ref_siblings_to_all_of),
        _ => {}
    }
}

pub fn schema_bundle_text() -> String {
    serde_json::to_string_pretty(&schema_bundle()).unwrap() + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_schema_is_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SCHEMA_PATH);
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            committed.replace("\r\n", "\n") == schema_bundle_text(),
            "{} is stale: run `cargo run --example gen-schema` then `npm run gen:types` in apps/windows/ui",
            path.display()
        );
    }

    #[test]
    fn bundle_is_draft_07_with_every_dto() {
        let bundle = schema_bundle();
        assert_eq!(bundle["$schema"], "http://json-schema.org/draft-07/schema#");
        for name in ["AppStatus", "CommandError", "RoutingSettings", "QueueWaitStats", "Provider", "SpendScope", "CaptureStatus", "LibraryRow", "CaptureDetail", "MeetingDetail", "EpisodeRow", "DeviceTag", "LibrarySettings", "SyncView", "SyncState", "DeviceView"] {
            assert!(bundle["definitions"].get(name).is_some(), "missing {name}");
        }
        assert!(!schema_bundle_text().contains("$defs"), "draft-07 uses `definitions`, not `$defs`");
    }

    fn assert_no_ref_siblings(value: &Value, path: &str) {
        match value {
            Value::Object(map) => {
                assert!(!(map.contains_key("$ref") && map.len() > 1), "{path} has keywords next to $ref: {map:?}");
                for (k, v) in map {
                    assert_no_ref_siblings(v, &format!("{path}/{k}"));
                }
            }
            Value::Array(items) => items.iter().enumerate().for_each(|(i, v)| assert_no_ref_siblings(v, &format!("{path}/{i}"))),
            _ => {}
        }
    }

    #[test]
    fn no_ref_carries_sibling_keywords_draft_07_would_ignore() {
        assert_no_ref_siblings(&schema_bundle(), "#");
    }

    #[test]
    fn ref_siblings_become_all_of() {
        let mut v = json!({ "$ref": "#/definitions/CaptureRow", "properties": { "kind": { "const": "capture" } }, "required": ["kind"] });
        ref_siblings_to_all_of(&mut v);
        assert_eq!(
            v,
            json!({ "allOf": [
                { "$ref": "#/definitions/CaptureRow" },
                { "properties": { "kind": { "const": "capture" } }, "required": ["kind"] }
            ] })
        );
        let mut lone = json!({ "$ref": "#/definitions/X" });
        ref_siblings_to_all_of(&mut lone);
        assert_eq!(lone, json!({ "$ref": "#/definitions/X" }), "a bare $ref is left alone");
    }
}
