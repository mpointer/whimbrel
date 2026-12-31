//! Settings in `%LOCALAPPDATA%\Whimbrel\data\settings.json` (plan Decision 7).
//!
//! The file is a flat JSON object keyed by the settings-sync field keys the Mac uses
//! (`routing.preferredProvider`, …), so settings sync can slot in later without a
//! mapping table. Keys this build doesn't know are preserved on save. Each typed
//! getter degrades a missing or wrong-typed field to its default on its own, the same
//! rule `api::RoutingConfig::from_json` follows: one bad field never resets the rest.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::profile::{Fact, Profile};
use crate::secrets::{accounts, SecretError, SecretStore, APP_SERVICE};

/// The settings-sync field keys (Mac: `SettingsSyncCoordinator.swift`).
pub mod keys {
    /// X4 launch settings (brief 2.8), the Mac's names. Device-local and NEVER in settings sync:
    /// core has no settings store before the database opens. Faster search (1 GiB page cache on
    /// the main store, read at the next launch); core pins the name.
    pub const FAST_SEARCH: &str = api::settings::FAST_SEARCH_KEY;
    /// The Settings opt-in finished; the migration runs at the next launch.
    pub const ENCRYPTION_MIGRATE_AT_NEXT_LAUNCH: &str = "encryption.migrateAtNextLaunch";
    /// Good launches since the migration, for the plain backup's cleanup (u32).
    pub const ENCRYPTION_GOOD_LAUNCHES: &str = "encryption.goodLaunches";
    pub const PREFERRED_PROVIDER: &str = "routing.preferredProvider";
    pub const OLLAMA_MODEL: &str = "routing.ollamaDefaultModel";
    pub const ANTHROPIC_MODEL: &str = "routing.anthropicDefaultModel";
    pub const OPENAI_MODEL: &str = "routing.openaiDefaultModel";
    pub const GOOGLE_MODEL: &str = "routing.googleDefaultModel";
    pub const OPENROUTER_MODEL: &str = "routing.openrouterDefaultModel";
    /// Device-local, as on the Mac (never synced): the Whimbrel AI pick, one of `whimbrel_ai::MODELS`.
    pub const WHIMBREL_MODEL: &str = "routing.whimbrelDefaultModel";
    pub const USER_DAILY_CAP_CENTS: &str = "routing.userDailyCapCents";
    pub const GLOBAL_DAILY_CAP_CENTS: &str = "routing.globalDailyCapCents";
    /// Synced, as on the Mac: `budget.monthlyCents.<provider>` for each paid provider, cents; unset
    /// or 0 is no budget (provider budgets spec).
    pub const MONTHLY_BUDGET_PREFIX: &str = "budget.monthlyCents.";
    pub const LOCAL_ONLY_MODE: &str = "routing.localOnlyMode";
    /// Cheap-first routing and the local-model switch (the Mac's keys;
    /// docs/superpowers/specs/2026-10-29-cheap-first-routing-and-key-on-ramp-design.md).
    pub const CHEAP_FIRST: &str = "routing.cheapFirst";
    pub const USE_LOCAL_MODEL: &str = "routing.useLocalModel";
    /// Google "Limited Use" switches (core `llm::limited_use`, 2026-11-12). Device-local: not in
    /// settings sync, since whether a key's project has billing on is this PC's key's business.
    pub const GOOGLE_AI_BILLING_CONFIRMED: &str = "routing.googleAIBillingConfirmed";
    pub const REMOTE_OLLAMA_GOOGLE_DATA: &str = "routing.remoteOllamaGoogleData";
    pub const LAN_SERVER_IS_LOCAL: &str = "routing.lanServerIsLocal";
    /// The user's own OpenAI-compatible server: its address, its model, and whether it is the
    /// preferred provider here. Device-local, all three: `localhost` or a LAN address means another
    /// machine, or none, on the user's other devices. `PREFERRED_PROVIDER` syncs, so it keeps the
    /// provider picked before and never holds `custom`.
    pub const CUSTOM_BASE_URL: &str = "routing.customBaseUrl";
    pub const CUSTOM_MODEL: &str = "routing.customModel";
    /// The server's context window in tokens as the user set it, for when the server reports none. Device-local too.
    pub const CUSTOM_CONTEXT_TOKENS: &str = "routing.customContextTokens";
    pub const CUSTOM_PREFERRED: &str = "routing.customPreferred";
    /// Device-local: OpenRouter prices cached from the catalogue when the key was last
    /// checked, `{model: {in, out}}` in cents per 1K tokens, the shape core parses.
    pub const OPENROUTER_PRICES: &str = "routing.openrouterPrices";
    /// Device-local, never synced: the "How is this summary?" answers (`crate::note_feedback`).
    pub const NOTE_FEEDBACK_LOG: &str = "noteFeedback.log";
    pub const SUMMARY_CUSTOM_PROMPT: &str = "summary.customPromptInstructions";
    pub const EXCLUDED_BUNDLE_IDS: &str = "captureExclusions.excludedBundleIds";
    /// Sites never captured: a list of lowercase domains, synced with the Mac under the Mac's key (`capture::sites`).
    pub const EXCLUDED_DOMAINS: &str = "captureExclusions.excludedDomains";
    /// Device-local, not synced (the Mac keeps its capture toggle local too).
    pub const CAPTURE_ENABLED: &str = "capture.enabled";
    /// Device-local, never synced: when a timed capture pause ends (unix ms). `capture.enabled` stays true
    /// while a pause runs; this is a separate deadline, so ending it can never turn on capture the person
    /// turned off. Absent means no timed pause.
    pub const CAPTURE_RESUME_AT: &str = "capture.resumeAtUnixMs";
    /// Device-local, never synced: where the in-meeting window sits, as "x,y" in screen pixels. Absent means
    /// the default place, top right of the work area.
    pub const MEETING_BAR_POSITION: &str = "meetingBar.position";
    /// Device-local. The Mac's equivalent (`showScreenCaptures`) defaults off; on
    /// Windows screen captures show in the Library by default (plan Task 4).
    pub const LIBRARY_SHOW_CAPTURES: &str = "library.showScreenCaptures";
    /// Device-local, Windows-only: apps whose episodes the Episodes list hides.
    pub const LIBRARY_HIDDEN_EPISODE_APPS: &str = "library.hiddenEpisodeApps";
    /// Device-local, as on the Mac (plain UserDefaults there, not settings-sync fields).
    pub const HEURISTIC_DETECTION: &str = "meetings.heuristicDetectionEnabled";
    pub const MEETING_AUTO_START: &str = "meetings.autoStart";
    pub const MEETING_LEAD_MINUTES: &str = "meetings.leadMinutes";
    /// Device-local, as on the Mac (`LiveQuestionSettings.enabled`): "Alert me when someone asks me
    /// something". On unless turned off. In parity item (a) it gates the popup for other devices' alerts.
    pub const LIVE_QUESTION_ENABLED: &str = "liveQuestion.enabled";
    /// Device-local, as on the Mac (`LiveTranscriptSettings`): "Live transcript during meetings".
    /// On unless turned off. The text stays on this PC either way.
    pub const LIVE_TRANSCRIPT_ENABLED: &str = "liveTranscript.enabled";
    /// Device-local, as on the Mac (`TopicSortSettings`): "Sort items into topics with TypeSafe".
    /// Off unless turned on.
    pub const TOPIC_SORT_ENABLED: &str = "topicSort.enabled";
    /// Device-local: the user pressed Start on the estimate, so judging may run.
    pub const TOPIC_SORT_STARTED: &str = "topicSort.started";
    /// Device-local, as on the Mac (`topicSteps`): "Find steps with TypeSafe". Off unless turned on;
    /// off, the local model finds steps.
    pub const TOPIC_STEPS_ENABLED: &str = "topicSteps.enabled";
    /// Device-local: the user pressed Start on the steps estimate, so TypeSafe may run.
    pub const TOPIC_STEPS_STARTED: &str = "topicSteps.started";
    /// Device-local, as on the Mac (`VaultSettings`): "Keep an Obsidian vault up to date", the folder,
    /// when it was last written (Unix ms) and whether the last write failed.
    pub const VAULT_ENABLED: &str = "vault.enabled";
    pub const VAULT_PATH: &str = "vault.path";
    pub const VAULT_LAST_UPDATED: &str = "vault.lastUpdated";
    pub const VAULT_FAILED: &str = "vault.failed";
    /// Device-local, as on the Mac (`SpeakerNamesSettings.rememberVoices`): "Remember people's
    /// voices". On unless turned off; off keeps no voice embeddings.
    pub const REMEMBER_VOICES: &str = "speakerNames.rememberVoices";
    /// Device-local, as on the Mac (`MeetingPrepSettings`): how long before a meeting its brief is made.
    pub const MEETING_PREP_LEAD_MINUTES: &str = "meetingPrep.leadMinutes";
    /// Device-local, as on the Mac (`RecordingCheckInSettings`): "Ask if I'm still recording after"
    /// 0 (Off) to 4 hours. Absent is 1.
    pub const RECORDING_CHECK_IN_HOURS: &str = "recordingCheckIn.hours";
    /// Device-local, as on the Mac (`RecordingNoticeSettings`, W-1.7): "Remind me to tell people I'm
    /// recording". Off unless the user turns it on.
    pub const RECORDING_NOTICE_ENABLED: &str = "recordingNotice.enabled";
    /// Device-local: the notice's wording. Absent or empty is the default, in the app's language.
    pub const RECORDING_NOTICE_TEXT: &str = "recordingNotice.text";
    /// Device-local, as on the Mac (`SnapshotSettings`): whether recorded meetings save their
    /// slides, on unless turned off, and the folder they go in (absent: Pictures\Whimbrel Snapshots).
    pub const MEETING_SNAPSHOTS_ENABLED: &str = "meetingSnapshots.enabled";
    pub const MEETING_SNAPSHOTS_ROOT: &str = "meetingSnapshots.root";
    /// Device-local, as on the Mac (UserDefaults): whether the MCP server runs. Off unless the user turns it on.
    pub const MCP_SERVER_ENABLED: &str = "mcpServer.enabled";
    pub const RETENTION_CAPTURE_DAYS: &str = "retention.captureItemDays";
    pub const RETENTION_CAPTURE_FOREVER: &str = "retention.captureItemKeepForever";
    pub const RETENTION_MEETING_DAYS: &str = "retention.meetingDays";
    pub const RETENTION_MEETING_FOREVER: &str = "retention.meetingKeepForever";
    pub const RETENTION_CONVERSATION_DAYS: &str = "retention.conversationDays";
    pub const RETENTION_CONVERSATION_FOREVER: &str = "retention.conversationKeepForever";
    /// Windows-only (the Mac sweeps on first launch without asking): set once the user
    /// has seen the first-run notice and let the sweep proceed.
    pub const RETENTION_ACKNOWLEDGED: &str = "retention.noticeAcknowledged";
    /// Device-local: start at login (Task 10). Unset until the first release launch.
    pub const GENERAL_AUTOSTART: &str = "general.autostart";
    /// Device-local: the hotkey panel's global shortcut, in the plugin's accelerator form
    /// (`Control+Alt+Space`). Absent is the default.
    pub const HOTKEY_PANEL_SHORTCUT: &str = "hotkeyPanel.shortcut";
    /// Device-local: calendar events already prompted, id -> event end (unix ms), kept
    /// until each ends so a relaunch mid-meeting doesn't prompt or record it again.
    pub const MEETINGS_PROMPTED: &str = "meetings.promptedEvents";
    /// The Profile (docs/superpowers/specs/2026-10-06-profile-design.md), under the Mac's settings-sync
    /// field keys. Synced between devices (`syncing::settings`).
    pub const PROFILE_NAME: &str = "profile.name";
    pub const PROFILE_ROLE: &str = "profile.role";
    pub const PROFILE_ORGANIZATION: &str = "profile.organization";
    pub const PROFILE_ABOUT: &str = "profile.about";
    /// A JSON array of `{id, text, sourceMeetingId}`.
    pub const PROFILE_FACTS: &str = "profile.facts";
    pub const PROFILE_ENABLED: &str = "profile.enabled";
    pub const PROFILE_SUGGEST_ENABLED: &str = "profile.suggest_enabled";
    /// "Other names people call you", comma-separated, for live question alerts. The Mac's field
    /// key; kept apart from `Profile`, since it never goes into a prompt as profile text.
    pub const PROFILE_OTHER_NAMES: &str = "profile.other_names";
    /// The word the person chose for the work they track (issue 1403): a listed word (`client`, `customer`, ...) or
    /// `custom`, whose own words for one and for many are the two keys after it. The same names on every device.
    pub const PROFILE_WORK_WORD: &str = "profile.workWord";
    pub const PROFILE_WORK_WORD_ONE: &str = "profile.workWordOne";
    pub const PROFILE_WORK_WORD_MANY: &str = "profile.workWordMany";
    /// Device-local, never synced: when each synced field was last edited on this PC or applied from
    /// another device, `{field_key: unix ms}` (the Mac's `SettingsFieldTimestamps`). Missing is 0.
    pub const SYNC_FIELD_TIMESTAMPS: &str = "sync.fieldTimestamps";
    /// Which device runs routines: that device's public key, or absent for "any device". The Mac's
    /// settings-sync field key, synced between devices (`syncing::settings`).
    pub const ROUTINES_PRIMARY_DEVICE: &str = "routines.primaryDeviceId";
    /// Device-local, never synced: the Language picker's choice, absent for Automatic. The Mac keeps
    /// its equivalent in `AppleLanguages`.
    pub const APP_LANGUAGE: &str = "app.language";
    /// Device-local, never synced: "Write notes and summaries in", absent for "Same as app language"
    /// (the Mac's `AppLanguage.writeInKey`).
    pub const OUTPUT_LANGUAGE_OVERRIDE: &str = "app.outputLanguageOverride";
    /// Device-local, never synced: "I have meetings in other languages" (the Mac's
    /// `AppLanguage.multilingualKey`). Absent follows the UI language.
    pub const TRANSCRIPTION_MULTILINGUAL: &str = "transcription.multilingual";
    /// Device-local, as on the Mac (`TranscriptionQuality.key`): Automatic, Better or Fast (W-1.2).
    /// Set once at launch by the migration, so an existing install starts on Fast.
    pub const TRANSCRIPTION_QUALITY: &str = "transcription.quality";
    /// Device-local: the one offer of better transcripts was dismissed or accepted.
    pub const TRANSCRIPTION_OFFER_DISMISSED: &str = "transcription.offerDismissed";
    /// Device-local: large-v3-turbo's estimated realtime speed on this PC, once the benchmark has run.
    pub const TRANSCRIPTION_TURBO_SPEED: &str = "transcription.turboSpeed";

    /// First-run state, not preferences: what Delete everything resets so the next launch takes
    /// the same first-run path as a new install (Mike's ruling, 2026-11-16, as the Mac's
    /// permissions sheet returns). The first-run retention notice, the one-time offer of better
    /// transcripts, the Start pressed on the TypeSafe estimates (made for the deleted library) and
    /// the calendar events already prompted. Every other key in the file stays.
    pub const FIRST_RUN_STATE: &[&str] = &[RETENTION_ACKNOWLEDGED, TRANSCRIPTION_OFFER_DISMISSED, TOPIC_SORT_STARTED, TOPIC_STEPS_STARTED, MEETINGS_PROMPTED];
    /// Device-local, never synced, no UI: the hidden switch that shows "Run in the cloud" and "Add Whimbrel
    /// Cloud" before a Whimbrel Cloud is on the account (author-only phase). Off unless set to `true` by hand
    /// in settings.json, as the Mac's `com.mpointer.whimbrel.cloudRoutines.enabled` default.
    pub const CLOUD_ROUTINES_ENABLED: &str = "cloudRoutines.enabled";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Ollama,
    Anthropic,
    Openai,
    Google,
    /// One key, any model on OpenRouter's catalogue, free ones included.
    Openrouter,
    /// Whimbrel AI: Anthropic models through Whimbrel's server, paid from prepaid credit. It signs in
    /// with the sync account, so it has no key of its own, and core uses it only when preferred.
    Whimbrel,
    /// The user's own OpenAI-compatible server. Core uses it only when preferred, too.
    Custom,
}

impl Provider {
    /// The string `api::RoutingConfig::preferred_provider` and the Mac store.
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Ollama => "ollama",
            Provider::Anthropic => "anthropic",
            Provider::Openai => "openai",
            Provider::Google => "google",
            Provider::Openrouter => "openrouter",
            Provider::Whimbrel => "whimbrel",
            Provider::Custom => "custom",
        }
    }

    /// The providers with an API key of their own (Whimbrel AI has none). The user's own server is
    /// not here: its key is optional, and has no budget, key page or sync.
    pub const HOSTED: [Provider; 4] = [Provider::Anthropic, Provider::Openai, Provider::Google, Provider::Openrouter];
}

/// Provider choice, default models and governance, as the Settings UI edits them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RoutingSettings {
    pub preferred_provider: Provider,
    pub ollama_model: String,
    pub anthropic_model: String,
    pub openai_model: String,
    pub google_model: String,
    /// The OpenRouter pick, also the model light tasks use there. Empty means none yet:
    /// core then leaves OpenRouter out of every chain, because their catalogue changes
    /// weekly and there is no fallback model to substitute.
    pub openrouter_model: String,
    /// The Whimbrel AI pick, one of `whimbrel_ai::MODELS`. Device-local (not synced), as on the Mac.
    pub whimbrel_model: String,
    /// The user's own server: its address, and the model it runs. Device-local.
    pub custom_base_url: String,
    pub custom_model: String,
    /// The server's context window in tokens, as the user set it; `None` leaves it to what the server reports (core
    /// `RoutingConfig::custom_context_tokens`). Device-local.
    pub custom_context_tokens: Option<u32>,
    /// `None` = the built-in default cap; `Some(0)` = no cap (Mac semantics).
    pub user_daily_cap_cents: Option<i64>,
    pub global_daily_cap_cents: Option<i64>,
    /// FR-CHAT-5 local-only mode: Ollama only, whatever else is configured.
    pub local_only: bool,
    /// Light tasks (titles, topic names, profile suggestions) use the cheapest model the
    /// user has. On by default, matching core.
    pub cheap_first: bool,
    /// Whether Ollama is a link in the chain at all; ignored in local-only mode. On by default.
    pub use_local_model: bool,
    /// The user says their Google AI Studio key's project has billing on, so Gemini may get
    /// Gmail and Calendar text (Google may train on the free tier). Off by default.
    pub google_ai_billing_confirmed: bool,
    /// Gmail and Calendar text may go to the user's own server at a public address, or to an Ollama
    /// cloud model. Off by default. A server on this PC, a private network or Tailscale doesn't need
    /// it (`llm::limited_use`). Windows only talks to Ollama on 127.0.0.1.
    pub remote_ollama_google_data: bool,
    /// A model server on the user's private network or Tailscale counts as local, so local-only mode and excluded
    /// clients allow it (`llm::set_lan_server_is_local`). On until turned off.
    pub lan_server_is_local: bool,
    /// Cents per 1K input and output per OpenRouter model id, cached from the catalogue by
    /// the key check. Device-local and never part of the DTO: the UI never edits it.
    #[serde(skip)]
    #[schemars(skip)]
    pub openrouter_prices: BTreeMap<String, (f64, f64)>,
    /// The tag notes, summaries and drafts are written in (`l10n::output_language`); `""` is English
    /// with byte-identical prompts. Device-local, from the language settings, never part of the DTO.
    #[serde(skip)]
    #[schemars(skip)]
    pub output_language: String,
}

impl Default for RoutingSettings {
    /// The Mac's defaults (`RoutingSettings.swift`). The hosted models come from core
    /// (`api::model_defaults`: the updates server's file, else core's table), never a literal here.
    fn default() -> Self {
        let hosted = api::model_defaults::cached();
        RoutingSettings {
            preferred_provider: Provider::Ollama,
            ollama_model: "gemma4:12b".into(),
            anthropic_model: hosted.model(llm::Provider::Anthropic).into(),
            openai_model: hosted.model(llm::Provider::OpenAI).into(),
            google_model: hosted.model(llm::Provider::Google).into(),
            openrouter_model: String::new(),
            whimbrel_model: crate::whimbrel_ai::DEFAULT_MODEL.into(),
            custom_base_url: String::new(),
            custom_model: String::new(),
            custom_context_tokens: None,
            user_daily_cap_cents: None,
            global_daily_cap_cents: None,
            local_only: false,
            cheap_first: true,
            use_local_model: true,
            google_ai_billing_confirmed: false,
            remote_ollama_google_data: false,
            lan_server_is_local: true,
            openrouter_prices: BTreeMap::new(),
            output_language: String::new(),
        }
    }
}

impl RoutingSettings {
    /// Core's Limited Use settings from these routing settings. Windows streams Ask, meeting Ask and
    /// window Ask against `ollama_model` on 127.0.0.1, so that is the streamed Ollama model.
    pub fn limited_use(&self) -> api::routing::LimitedUseSettings {
        let model = self.ollama_model.trim();
        api::routing::LimitedUseSettings {
            policy: llm::limited_use::GoogleDataPolicy {
                google_ai_billing_confirmed: self.google_ai_billing_confirmed,
                remote_ollama_google_data: self.remote_ollama_google_data,
            },
            streamed_ollama_model: (!model.is_empty()).then(|| model.to_string()),
            // Windows only talks to Ollama on 127.0.0.1: core's default host.
            streamed_ollama_base_url: None,
        }
    }

    /// The model the preferred provider is set to use.
    pub fn preferred_model(&self) -> &str {
        self.model_for(self.preferred_provider)
    }

    /// What the user's own server counts as when it answers first: `CustomLocal` on this PC, else
    /// `Custom`. `None` when it isn't preferred, isn't set up, or local-only mode rules it out;
    /// Ollama then answers. Core's `provider_for_streamed_answer` decides the same way.
    pub fn custom_provider(&self) -> Option<llm::Provider> {
        let model = self.custom_model.trim();
        if self.preferred_provider != Provider::Custom || model.is_empty() {
            return None;
        }
        let server = llm::CustomServer::parse(&self.custom_base_url).ok()?;
        llm::set_lan_server_is_local(self.lan_server_is_local);
        Some(server.provider_for(model)).filter(|p| !self.local_only || p.is_local())
    }

    /// `provider`'s default model as the Settings UI holds it.
    pub fn model_for(&self, provider: Provider) -> &str {
        match provider {
            Provider::Ollama => &self.ollama_model,
            Provider::Anthropic => &self.anthropic_model,
            Provider::Openai => &self.openai_model,
            Provider::Google => &self.google_model,
            Provider::Openrouter => &self.openrouter_model,
            Provider::Whimbrel => &self.whimbrel_model,
            Provider::Custom => &self.custom_model,
        }
    }

    /// One call's `RoutingConfig`. Built fresh per call, as the Mac does, because the
    /// instructions differ by surface (Ask, digest, …) and keys can change at any time.
    /// Never persisted: it carries API keys.
    pub fn routing_config(&self, keys: &ApiKeys, instructions: &Instructions) -> api::RoutingConfig {
        // Core keeps the Limited Use switches process-wide (not RoutingConfig fields). Every call
        // builds its config here from the current settings, so setting them here keeps core current
        // at startup and after any AI settings change, before any prompt is built.
        api::routing::set_limited_use_settings(self.limited_use());
        llm::set_lan_server_is_local(self.lan_server_is_local);
        self.routing_config_unpublished(keys, instructions)
    }

    /// [`RoutingSettings::routing_config`] without publishing the Limited Use switches to core. For a route
    /// preview, which sends nothing and must not change process-wide state.
    pub fn routing_config_unpublished(&self, keys: &ApiKeys, instructions: &Instructions) -> api::RoutingConfig {
        api::RoutingConfig {
            anthropic_key: keys.anthropic.clone(),
            openai_key: keys.openai.clone(),
            google_key: keys.google.clone(),
            // The calendar title check is Mac-only for now; Windows never sends a TypeSafe key.
            typesafe_key: None,
            user_daily_cap_cents: self.user_daily_cap_cents,
            global_daily_cap_cents: self.global_daily_cap_cents,
            sensitive: self.local_only,
            preferred_provider: self.preferred_provider.as_str().to_string(),
            preferred_model: self.preferred_model().to_string(),
            custom_instructions: instructions.custom.trim().to_string(),
            daily_digest_instructions: instructions.daily_digest.trim().to_string(),
            weekly_digest_instructions: instructions.weekly_digest.trim().to_string(),
            profile: instructions.profile.clone(),
            cheap_first: self.cheap_first,
            use_local_model: self.use_local_model,
            openrouter_key: keys.openrouter.clone(),
            // Core adds Whimbrel AI to a chain only when it is preferred and both are set.
            whimbrel_id_token: keys.whimbrel.as_ref().map(|c| c.id_token.clone()),
            whimbrel_device_key: keys.whimbrel.as_ref().map(|c| c.device_key.clone()),
            openrouter_model: self.openrouter_model.clone(),
            openrouter_prices: self.openrouter_prices.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            output_language: self.output_language.clone(),
            // Core treats an Ollama cloud model as hosted (exclusion, the destination line).
            ollama_model: self.ollama_model.clone(),
            // The Ask commands add the calendar for the question being asked (commands/calendar_ask.rs).
            calendar: None,
            custom_base_url: self.custom_base_url.trim().to_string(),
            custom_model: self.custom_model.trim().to_string(),
            custom_api_key: keys.custom.clone(),
            custom_context_tokens: self.custom_context_tokens.filter(|&n| n > 0).map(|n| n as usize),
        }
    }
}

/// The LLM call sites that carry their own free-text instructions — the Mac's
/// `PromptSurface` (`PromptLibrarySettings.swift`). Stored under `prompts.<raw value>`,
/// the Mac's settings-sync field key; empty means "no extra instructions".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PromptSurface {
    Ask,
    MeetingSummary,
    DailyDigest,
    WeeklyDigest,
    EpisodeSummary,
    ThreadSummary,
}

impl PromptSurface {
    pub const ALL: [PromptSurface; 6] = [
        PromptSurface::Ask,
        PromptSurface::MeetingSummary,
        PromptSurface::DailyDigest,
        PromptSurface::WeeklyDigest,
        PromptSurface::EpisodeSummary,
        PromptSurface::ThreadSummary,
    ];

    /// The Mac's `rawValue`.
    pub fn raw(self) -> &'static str {
        match self {
            PromptSurface::Ask => "ask",
            PromptSurface::MeetingSummary => "meetingSummary",
            PromptSurface::DailyDigest => "dailyDigest",
            PromptSurface::WeeklyDigest => "weeklyDigest",
            PromptSurface::EpisodeSummary => "episodeSummary",
            PromptSurface::ThreadSummary => "threadSummary",
        }
    }

    pub fn key(self) -> String {
        format!("prompts.{}", self.raw())
    }
}

/// Per-surface prompt instructions for one call.
#[derive(Debug, Clone, Default)]
pub struct Instructions {
    pub custom: String,
    pub daily_digest: String,
    pub weekly_digest: String,
    /// The composed Profile block, empty when the Profile is off or blank. Core trims, caps and
    /// redacts it before it reaches a prompt.
    pub profile: String,
}

/// Hosted-provider API keys, read fresh from Credential Manager for each call.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ApiKeys {
    pub anthropic: Option<String>,
    pub openai: Option<String>,
    pub google: Option<String>,
    pub openrouter: Option<String>,
    /// Whimbrel AI's sync ID token and device key, from `whimbrel_ai::cached`; None when sync isn't ready.
    pub whimbrel: Option<crate::whimbrel_ai::Credentials>,
    /// The user's own server's key; None when it needs none.
    pub custom: Option<String>,
}

impl ApiKeys {
    /// Whether a key is saved for `provider` (Ollama needs none, and the user's own server may not).
    pub fn has(&self, provider: Provider) -> bool {
        let key = match provider {
            Provider::Ollama | Provider::Custom => return true,
            Provider::Anthropic => &self.anthropic,
            Provider::Openai => &self.openai,
            Provider::Google => &self.google,
            Provider::Openrouter => &self.openrouter,
            Provider::Whimbrel => return self.whimbrel.is_some(),
        };
        key.as_deref().is_some_and(|k| !k.is_empty())
    }
}

impl std::fmt::Debug for ApiKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiKeys")
            .field("anthropic", &self.anthropic.is_some())
            .field("openai", &self.openai.is_some())
            .field("google", &self.google.is_some())
            .field("openrouter", &self.openrouter.is_some())
            .field("whimbrel", &self.whimbrel.is_some())
            .field("custom", &self.custom.is_some())
            .finish()
    }
}

impl ApiKeys {
    pub fn load(secrets: &dyn SecretStore) -> Result<Self, SecretError> {
        Ok(ApiKeys {
            anthropic: secrets.get_string(APP_SERVICE, accounts::ANTHROPIC_API_KEY)?,
            openai: secrets.get_string(APP_SERVICE, accounts::OPENAI_API_KEY)?,
            google: secrets.get_string(APP_SERVICE, accounts::GOOGLE_API_KEY)?,
            openrouter: secrets.get_string(APP_SERVICE, accounts::OPENROUTER_API_KEY)?,
            whimbrel: crate::whimbrel_ai::cached(),
            custom: secrets.get_string(APP_SERVICE, accounts::CUSTOM_SERVER_API_KEY)?.filter(|k| !k.trim().is_empty()),
        })
    }
}

/// Pre-#180 names of the device-local keys, copied forward on load. The old keys stay so
/// an older build still reads its settings.
const LEGACY_KEYS: [(&str, &str); 10] = [
    ("littlebird.meetingHeuristicDetectionEnabled", keys::HEURISTIC_DETECTION),
    ("littlebird.meetingAutoStart", keys::MEETING_AUTO_START),
    ("littlebird.meetingLeadMinutes", keys::MEETING_LEAD_MINUTES),
    ("littlebird.retentionCaptureItemDays", keys::RETENTION_CAPTURE_DAYS),
    ("littlebird.retentionCaptureItemKeepForever", keys::RETENTION_CAPTURE_FOREVER),
    ("littlebird.retentionMeetingDays", keys::RETENTION_MEETING_DAYS),
    ("littlebird.retentionMeetingKeepForever", keys::RETENTION_MEETING_FOREVER),
    ("littlebird.retentionConversationDays", keys::RETENTION_CONVERSATION_DAYS),
    ("littlebird.retentionConversationKeepForever", keys::RETENTION_CONVERSATION_FOREVER),
    ("littlebird.retentionNoticeAcknowledged", keys::RETENTION_ACKNOWLEDGED),
];

/// The providers a monthly budget applies to (`llm::Provider::as_str`); Ollama and local models are free.
pub const PAID_PROVIDERS: [&str; 4] = ["anthropic", "openai", "google", "openrouter"];

/// `budget.monthlyCents.<provider>`.
pub fn monthly_budget_key(provider: &str) -> String {
    format!("{}{provider}", keys::MONTHLY_BUDGET_PREFIX)
}

/// The word for the work the person tracks: a listed word or `custom`, and their own words for one and for many.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkWord {
    pub word: String,
    pub one: String,
    pub many: String,
}

/// The settings file.
#[derive(Debug, Clone)]
pub struct SettingsFile {
    path: PathBuf,
    fields: BTreeMap<String, Value>,
}

impl SettingsFile {
    /// Loads `path`. A missing file is empty settings. A corrupt one is renamed to
    /// `settings.json.corrupt` (kept for the user, never silently overwritten) and
    /// replaced by empty settings.
    pub fn load(path: &Path) -> Self {
        let mut fields = match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<BTreeMap<String, Value>>(&text) {
                Ok(fields) => fields,
                Err(e) => {
                    let aside = path.with_extension("json.corrupt");
                    tracing::warn!(error = %e, aside = %aside.display(), "settings file is corrupt; starting from defaults");
                    let _ = std::fs::rename(path, &aside);
                    BTreeMap::new()
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => {
                tracing::warn!(error = %e, "could not read the settings file; starting from defaults");
                BTreeMap::new()
            }
        };
        for (old, new) in LEGACY_KEYS {
            if let (false, Some(v)) = (fields.contains_key(new), fields.get(old).cloned()) {
                fields.insert(new.to_string(), v);
            }
        }
        SettingsFile { path: path.to_path_buf(), fields }
    }

    /// Removes the first-run state ([`keys::FIRST_RUN_STATE`]) for Delete everything, with the
    /// pre-#180 name of any of those keys: [`load`](Self::load) would copy a legacy value
    /// forward again. Every other key stays.
    pub fn clear_first_run_state(&mut self) {
        for key in keys::FIRST_RUN_STATE {
            self.fields.remove(*key);
            for (old, new) in LEGACY_KEYS {
                if new == *key {
                    self.fields.remove(old);
                }
            }
        }
    }

    /// Writes atomically: a temp file next to the target, then a rename over it.
    pub fn save(&self) -> io::Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(&self.fields).map_err(io::Error::other)?;
        std::fs::write(&tmp, text + "\n")?;
        std::fs::rename(&tmp, &self.path)
    }

    /// The field's value, or `None` if it is missing or has the wrong type.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.fields.get(key).and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    /// When `key` was last edited here or applied from another device (unix ms); 0 if never, so the
    /// account's copy wins on a first sync. A missing or malformed stamps object reads as all zeros.
    pub fn stamp_of(&self, key: &str) -> i64 {
        self.fields
            .get(keys::SYNC_FIELD_TIMESTAMPS)
            .and_then(|v| v.get(key))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }

    /// Records `key`'s timestamp. Saved with the value in the same atomic write.
    pub fn set_stamp(&mut self, key: &str, unix_ms: i64) {
        let stamps = self.fields.entry(keys::SYNC_FIELD_TIMESTAMPS.to_string()).or_insert_with(|| Value::Object(Default::default()));
        if !stamps.is_object() {
            *stamps = Value::Object(Default::default());
        }
        if let Value::Object(map) = stamps {
            map.insert(key.to_string(), Value::from(unix_ms));
        }
    }

    /// Sets a field; `None` removes it (so "use the default" is an absent key).
    pub fn set<T: Serialize>(&mut self, key: &str, value: Option<T>) {
        match value.and_then(|v| serde_json::to_value(v).ok()) {
            Some(v) => {
                self.fields.insert(key.to_string(), v);
            }
            None => {
                self.fields.remove(key);
            }
        }
    }

    /// The preferred provider the user's devices share: the stored one, which the user's own server
    /// never replaces ([`keys::CUSTOM_PREFERRED`]).
    pub fn shared_provider(&self) -> Provider {
        self.get(keys::PREFERRED_PROVIDER).filter(|p| *p != Provider::Custom).unwrap_or(RoutingSettings::default().preferred_provider)
    }

    pub fn routing(&self) -> RoutingSettings {
        let d = RoutingSettings::default();
        RoutingSettings {
            preferred_provider: if self.get(keys::CUSTOM_PREFERRED).unwrap_or(false) { Provider::Custom } else { self.shared_provider() },
            // An installed model stands in for a configured one that isn't installed, chosen or
            // the default (`ollama_default`); Settings → AI still shows a chosen one, with a warning.
            ollama_model: {
                let (configured, _) = self.ollama_model_choice();
                crate::ollama_default::pick_for(&configured).unwrap_or(configured)
            },
            // Every routing save stored the default too, so a stored copy of a default (current or
            // earlier) reads as never chosen and follows the current one; a real choice is kept.
            anthropic_model: self.hosted_model(keys::ANTHROPIC_MODEL, llm::Provider::Anthropic),
            openai_model: self.hosted_model(keys::OPENAI_MODEL, llm::Provider::OpenAI),
            google_model: self.hosted_model(keys::GOOGLE_MODEL, llm::Provider::Google),
            openrouter_model: self.get(keys::OPENROUTER_MODEL).unwrap_or(d.openrouter_model),
            whimbrel_model: crate::whimbrel_ai::resolve_pick(self.get(keys::WHIMBREL_MODEL), &crate::whimbrel_ai::offered()),
            custom_base_url: self.get(keys::CUSTOM_BASE_URL).unwrap_or(d.custom_base_url),
            custom_model: self.get(keys::CUSTOM_MODEL).unwrap_or(d.custom_model),
            custom_context_tokens: self.get::<u32>(keys::CUSTOM_CONTEXT_TOKENS).filter(|&n| n > 0),
            user_daily_cap_cents: self.get(keys::USER_DAILY_CAP_CENTS),
            global_daily_cap_cents: self.get(keys::GLOBAL_DAILY_CAP_CENTS),
            local_only: self.get(keys::LOCAL_ONLY_MODE).unwrap_or(d.local_only),
            cheap_first: self.get(keys::CHEAP_FIRST).unwrap_or(d.cheap_first),
            use_local_model: self.get(keys::USE_LOCAL_MODEL).unwrap_or(d.use_local_model),
            google_ai_billing_confirmed: self.get(keys::GOOGLE_AI_BILLING_CONFIRMED).unwrap_or(d.google_ai_billing_confirmed),
            remote_ollama_google_data: self.get(keys::REMOTE_OLLAMA_GOOGLE_DATA).unwrap_or(d.remote_ollama_google_data),
            lan_server_is_local: self.get(keys::LAN_SERVER_IS_LOCAL).unwrap_or(d.lan_server_is_local),
            openrouter_prices: self.openrouter_prices(),
            output_language: crate::l10n::output_language(&self.output_language_override(), self.multilingual()),
        }
    }

    /// A hosted provider's model: the stored one when the user chose it, else core's current
    /// default (`api::model_defaults::resolve`).
    fn hosted_model(&self, key: &str, provider: llm::Provider) -> String {
        api::model_defaults::resolve(provider, self.get::<String>(key).as_deref(), &api::model_defaults::cached())
    }

    /// The stored Ollama model (else the app's default) and whether it is the user's own choice:
    /// set to something other than the default. Saving routing used to store the default too, so
    /// a stored default still counts as no choice.
    pub fn ollama_model_choice(&self) -> (String, bool) {
        let default = RoutingSettings::default().ollama_model;
        match self.get::<String>(keys::OLLAMA_MODEL).filter(|m| !m.trim().is_empty()) {
            Some(m) if m != default => (m, true),
            _ => (default, false),
        }
    }

    /// The UI's half of the routing settings; the cached OpenRouter prices stay as they are
    /// (`set_openrouter_prices` is the only writer).
    pub fn set_routing(&mut self, r: &RoutingSettings) {
        // A route preview keeps what it learned about Ollama for a few seconds; new settings may change it.
        crate::chat::forget_ollama_probe();
        let custom = r.preferred_provider == Provider::Custom;
        self.set(keys::CUSTOM_PREFERRED, custom.then_some(true));
        if !custom {
            self.set(keys::PREFERRED_PROVIDER, Some(r.preferred_provider));
        }
        let filled = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        self.set(keys::CUSTOM_BASE_URL, filled(&r.custom_base_url));
        self.set(keys::CUSTOM_MODEL, filled(&r.custom_model));
        self.set(keys::CUSTOM_CONTEXT_TOKENS, r.custom_context_tokens.filter(|&n| n > 0));
        // The in-memory stand-in isn't the user's choice: a save of other routing fields that
        // sends it back leaves the stored model as it was, so the pick is never saved or synced.
        let stand_in = crate::ollama_default::pick_for(&self.ollama_model_choice().0).as_deref() == Some(r.ollama_model.as_str());
        if !stand_in {
            self.set(keys::OLLAMA_MODEL, Some(&r.ollama_model));
        }
        self.set(keys::ANTHROPIC_MODEL, Some(&r.anthropic_model));
        self.set(keys::OPENAI_MODEL, Some(&r.openai_model));
        self.set(keys::GOOGLE_MODEL, Some(&r.google_model));
        self.set(keys::OPENROUTER_MODEL, Some(r.openrouter_model.trim()));
        self.set(keys::WHIMBREL_MODEL, Some(&r.whimbrel_model));
        self.set(keys::USER_DAILY_CAP_CENTS, r.user_daily_cap_cents);
        self.set(keys::GLOBAL_DAILY_CAP_CENTS, r.global_daily_cap_cents);
        self.set(keys::LOCAL_ONLY_MODE, Some(r.local_only));
        self.set(keys::CHEAP_FIRST, Some(r.cheap_first));
        self.set(keys::USE_LOCAL_MODEL, Some(r.use_local_model));
        self.set(keys::GOOGLE_AI_BILLING_CONFIRMED, Some(r.google_ai_billing_confirmed));
        self.set(keys::REMOTE_OLLAMA_GOOGLE_DATA, Some(r.remote_ollama_google_data));
        self.set(keys::LAN_SERVER_IS_LOCAL, Some(r.lan_server_is_local));
    }

    /// The note feedback this PC keeps; an unreadable value reads as an empty log.
    pub fn note_feedback_log(&self) -> crate::note_feedback::NoteFeedbackLog {
        self.get(keys::NOTE_FEEDBACK_LOG).unwrap_or_default()
    }

    pub fn set_note_feedback_log(&mut self, log: &crate::note_feedback::NoteFeedbackLog) {
        self.set(keys::NOTE_FEEDBACK_LOG, Some(log));
    }

    /// Stored as `{model: {"in": cents, "out": cents}}`, the shape core's parser reads.
    pub fn openrouter_prices(&self) -> BTreeMap<String, (f64, f64)> {
        self.get::<BTreeMap<String, Value>>(keys::OPENROUTER_PRICES)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(model, price)| Some((model, (price.get("in")?.as_f64()?, price.get("out")?.as_f64()?))))
            .collect()
    }

    pub fn set_openrouter_prices(&mut self, prices: &BTreeMap<String, (f64, f64)>) {
        let map: BTreeMap<String, Value> =
            prices.iter().map(|(model, (input, output))| (model.clone(), serde_json::json!({"in": input, "out": output}))).collect();
        self.set(keys::OPENROUTER_PRICES, (!map.is_empty()).then_some(map));
    }

    /// The hidden cloud switch ([`keys::CLOUD_ROUTINES_ENABLED`]). Off unless set by hand.
    pub fn cloud_routines_enabled(&self) -> bool {
        self.get(keys::CLOUD_ROUTINES_ENABLED).unwrap_or(false)
    }

    /// Whether the user has the MCP server switched on. Off by default: it opens memory to other programs.
    pub fn mcp_server_enabled(&self) -> bool {
        self.get(keys::MCP_SERVER_ENABLED).unwrap_or(false)
    }

    pub fn set_mcp_server_enabled(&mut self, enabled: bool) {
        self.set(keys::MCP_SERVER_ENABLED, Some(enabled));
    }

    /// FR-MTG-2: whether the audio/app heuristic may prompt at all. On by default, as on
    /// the Mac: a prompt-only feature.
    pub fn heuristic_detection_enabled(&self) -> bool {
        self.get(keys::HEURISTIC_DETECTION).unwrap_or(true)
    }

    /// FR-MTG-1: start recording without asking once the alert's countdown runs out.
    /// Off by default, as on the Mac.
    pub fn auto_start_enabled(&self) -> bool {
        self.get(keys::MEETING_AUTO_START).unwrap_or(false)
    }

    /// FR-MTG-1: how many minutes before a calendar meeting the prompt appears (1–10).
    pub fn lead_minutes(&self) -> f64 {
        self.get::<f64>(keys::MEETING_LEAD_MINUTES).filter(|m| *m > 0.0).unwrap_or(1.0).clamp(1.0, 10.0)
    }

    /// How many minutes before a calendar meeting its Meeting Prep brief is made (5-120, default 30,
    /// the Mac's range). Separate from the 1-10 minute alert lead above.
    pub fn prep_lead_minutes(&self) -> f64 {
        self.get::<f64>(keys::MEETING_PREP_LEAD_MINUTES).filter(|m| *m > 0.0).unwrap_or(30.0).clamp(5.0, 120.0)
    }

    /// Live question alerts: on by default, as on the Mac.
    pub fn live_question_enabled(&self) -> bool {
        self.get(keys::LIVE_QUESTION_ENABLED).unwrap_or(true)
    }

    pub fn set_live_question_enabled(&mut self, enabled: bool) {
        self.set(keys::LIVE_QUESTION_ENABLED, Some(enabled));
    }

    /// The live transcript: on by default, as on the Mac.
    pub fn live_transcript_enabled(&self) -> bool {
        self.get(keys::LIVE_TRANSCRIPT_ENABLED).unwrap_or(true)
    }

    pub fn set_live_transcript_enabled(&mut self, enabled: bool) {
        self.set(keys::LIVE_TRANSCRIPT_ENABLED, Some(enabled));
    }

    /// Topic sorting with TypeSafe: off by default, as on the Mac.
    pub fn topic_sort_enabled(&self) -> bool {
        self.get(keys::TOPIC_SORT_ENABLED).unwrap_or(false)
    }

    pub fn set_topic_sort_enabled(&mut self, enabled: bool) {
        self.set(keys::TOPIC_SORT_ENABLED, Some(enabled));
    }

    pub fn topic_sort_started(&self) -> bool {
        self.get(keys::TOPIC_SORT_STARTED).unwrap_or(false)
    }

    pub fn set_topic_sort_started(&mut self, started: bool) {
        self.set(keys::TOPIC_SORT_STARTED, Some(started));
    }

    /// Finding steps with TypeSafe: off by default, as on the Mac.
    pub fn topic_steps_enabled(&self) -> bool {
        self.get(keys::TOPIC_STEPS_ENABLED).unwrap_or(false)
    }

    pub fn set_topic_steps_enabled(&mut self, enabled: bool) {
        self.set(keys::TOPIC_STEPS_ENABLED, Some(enabled));
    }

    pub fn topic_steps_started(&self) -> bool {
        self.get(keys::TOPIC_STEPS_STARTED).unwrap_or(false)
    }

    pub fn set_topic_steps_started(&mut self, started: bool) {
        self.set(keys::TOPIC_STEPS_STARTED, Some(started));
    }

    /// The living vault: off by default, as on the Mac.
    pub fn vault_enabled(&self) -> bool {
        self.get(keys::VAULT_ENABLED).unwrap_or(false)
    }

    pub fn set_vault_enabled(&mut self, enabled: bool) {
        self.set(keys::VAULT_ENABLED, Some(enabled));
    }

    /// The folder the user chose; empty until one is.
    pub fn vault_path(&self) -> String {
        self.get(keys::VAULT_PATH).unwrap_or_default()
    }

    pub fn set_vault_path(&mut self, path: &str) {
        self.set(keys::VAULT_PATH, Some(path.to_string()));
    }

    pub fn vault_last_updated(&self) -> Option<i64> {
        self.get(keys::VAULT_LAST_UPDATED)
    }

    pub fn set_vault_last_updated(&mut self, unix_ms: i64) {
        self.set(keys::VAULT_LAST_UPDATED, Some(unix_ms));
    }

    /// A new folder hasn't been written yet: no "Last updated" from the old one.
    pub fn clear_vault_last_updated(&mut self) {
        self.set::<i64>(keys::VAULT_LAST_UPDATED, None);
    }

    pub fn vault_failed(&self) -> bool {
        self.get(keys::VAULT_FAILED).unwrap_or(false)
    }

    pub fn set_vault_failed(&mut self, failed: bool) {
        self.set(keys::VAULT_FAILED, Some(failed));
    }

    /// Each paid provider's monthly budget in cents, 0 for none, in [`PAID_PROVIDERS`] order: what
    /// `api::budget::set_budgets` takes.
    pub fn monthly_budgets(&self) -> std::collections::BTreeMap<String, i64> {
        PAID_PROVIDERS
            .iter()
            .map(|p| (p.to_string(), self.get::<i64>(&monthly_budget_key(p)).filter(|c| *c > 0).unwrap_or(0)))
            .collect()
    }

    /// Sets one provider's monthly budget; `None` or 0 removes it.
    pub fn set_monthly_budget(&mut self, provider: &str, cents: Option<i64>) {
        self.set(&monthly_budget_key(provider), cents.filter(|c| *c > 0));
    }

    /// Speaker names learn voices: on by default, as on the Mac.
    pub fn remember_voices(&self) -> bool {
        self.get(keys::REMEMBER_VOICES).unwrap_or(true)
    }

    pub fn set_remember_voices(&mut self, remember: bool) {
        self.set(keys::REMEMBER_VOICES, Some(remember));
    }

    pub fn other_names(&self) -> String {
        self.get(keys::PROFILE_OTHER_NAMES).unwrap_or_default()
    }

    /// Blank removes the key.
    pub fn set_other_names(&mut self, names: &str) {
        self.set(keys::PROFILE_OTHER_NAMES, (!names.trim().is_empty()).then(|| names.to_string()));
    }

    /// The chosen word for the work the person tracks, as stored: what a word means, and one this build does not know,
    /// is the UI's to decide (`ui/src/workWord.ts`), so a newer version's word is kept.
    pub fn work_word(&self) -> WorkWord {
        let text = |key| self.get::<String>(key).unwrap_or_default();
        WorkWord { word: text(keys::PROFILE_WORK_WORD), one: text(keys::PROFILE_WORK_WORD_ONE), many: text(keys::PROFILE_WORK_WORD_MANY) }
    }

    /// Blank removes a key.
    pub fn set_work_word(&mut self, w: &WorkWord) {
        for (key, value) in [(keys::PROFILE_WORK_WORD, &w.word), (keys::PROFILE_WORK_WORD_ONE, &w.one), (keys::PROFILE_WORK_WORD_MANY, &w.many)] {
            self.set(key, (!value.trim().is_empty()).then(|| value.clone()));
        }
    }

    /// The names live question alerts listen for (`live_question::names`).
    pub fn live_question_names(&self) -> Vec<String> {
        crate::live_question::names(&self.get::<String>(keys::PROFILE_NAME).unwrap_or_default(), &self.other_names())
    }

    /// Alerts run only with the switch on and a name to listen for, as on the Mac.
    pub fn live_question_armed(&self) -> bool {
        self.live_question_enabled() && !self.live_question_names().is_empty()
    }

    pub fn set_prep_lead_minutes(&mut self, minutes: f64) {
        self.set(keys::MEETING_PREP_LEAD_MINUTES, Some(minutes.clamp(5.0, 120.0)));
    }

    /// "Ask if I'm still recording after": 0 is Off, else 1-4 hours. Nothing stored, or a value out
    /// of range, is 1 (the Mac's `RecordingCheckInSettings`); a stored choice is kept as it is.
    pub fn recording_check_in_hours(&self) -> u8 {
        self.get::<u8>(keys::RECORDING_CHECK_IN_HOURS).filter(|h| *h <= 4).unwrap_or(1)
    }

    pub fn set_recording_check_in_hours(&mut self, hours: u8) {
        self.set(keys::RECORDING_CHECK_IN_HOURS, Some(if hours <= 4 { hours } else { 1 }));
    }

    pub fn recording_notice_enabled(&self) -> bool {
        self.get(keys::RECORDING_NOTICE_ENABLED).unwrap_or(false)
    }

    /// What the notice shows: a stored choice always wins; with none stored it is on.
    pub fn recording_notice_on(&self) -> bool {
        self.get(keys::RECORDING_NOTICE_ENABLED).unwrap_or(true)
    }

    /// The custom wording, or "" for the default.
    pub fn recording_notice_text(&self) -> String {
        self.get(keys::RECORDING_NOTICE_TEXT).unwrap_or_default()
    }

    /// Blank wording clears it, back to the default.
    pub fn set_recording_notice(&mut self, enabled: bool, text: &str) {
        self.set(keys::RECORDING_NOTICE_ENABLED, Some(enabled));
        let text = text.trim();
        self.set(keys::RECORDING_NOTICE_TEXT, (!text.is_empty()).then_some(text));
    }

    pub fn set_meeting_settings(&mut self, heuristic: bool, auto_start: bool, lead_minutes: f64) {
        self.set(keys::HEURISTIC_DETECTION, Some(heuristic));
        self.set(keys::MEETING_AUTO_START, Some(auto_start));
        self.set(keys::MEETING_LEAD_MINUTES, Some(lead_minutes.clamp(1.0, 10.0)));
    }

    /// FR-MEM-4: how long each kind of data is kept. The Mac stores the window and a
    /// "keep forever" flag separately, so a user who turns keeping-forever off gets their
    /// old number back; Windows reads and writes the same pair.
    pub fn retention(&self) -> crate::retention::RetentionSettings {
        use crate::retention::{DEFAULT_CAPTURE_DAYS, DEFAULT_CONVERSATION_DAYS, DEFAULT_MEETING_DAYS};
        let window = |days_key: &str, forever_key: &str, default: u32| {
            if self.get::<bool>(forever_key).unwrap_or(false) {
                return None;
            }
            Some(self.get::<u32>(days_key).filter(|d| *d > 0).unwrap_or(default))
        };
        crate::retention::RetentionSettings {
            capture_days: window(keys::RETENTION_CAPTURE_DAYS, keys::RETENTION_CAPTURE_FOREVER, DEFAULT_CAPTURE_DAYS),
            meeting_days: window(keys::RETENTION_MEETING_DAYS, keys::RETENTION_MEETING_FOREVER, DEFAULT_MEETING_DAYS),
            conversation_days: window(keys::RETENTION_CONVERSATION_DAYS, keys::RETENTION_CONVERSATION_FOREVER, DEFAULT_CONVERSATION_DAYS),
        }
    }

    /// Saves the windows. A `None` sets "keep forever" and leaves the stored number, so
    /// turning it off again restores what the user had.
    pub fn set_retention(&mut self, settings: crate::retention::RetentionSettings) {
        for (days, days_key, forever_key) in [
            (settings.capture_days, keys::RETENTION_CAPTURE_DAYS, keys::RETENTION_CAPTURE_FOREVER),
            (settings.meeting_days, keys::RETENTION_MEETING_DAYS, keys::RETENTION_MEETING_FOREVER),
            (settings.conversation_days, keys::RETENTION_CONVERSATION_DAYS, keys::RETENTION_CONVERSATION_FOREVER),
        ] {
            self.set(forever_key, Some(days.is_none()));
            if let Some(days) = days {
                self.set(days_key, Some(days.max(1)));
            }
        }
    }

    /// Whether the user has seen the first-run retention notice. Until they have, the
    /// scheduled sweep only counts — nothing on this PC is deleted before someone has
    /// been told what the windows are.
    pub fn retention_acknowledged(&self) -> bool {
        self.get(keys::RETENTION_ACKNOWLEDGED).unwrap_or(false)
    }

    /// Calendar events already prompted that haven't ended yet.
    pub fn prompted_meetings(&self, now_unix_ms: i64) -> std::collections::HashMap<String, i64> {
        let mut prompted: std::collections::HashMap<String, i64> = self.get(keys::MEETINGS_PROMPTED).unwrap_or_default();
        prompted.retain(|_, end| *end > now_unix_ms);
        prompted
    }

    pub fn set_prompted_meetings(&mut self, prompted: &std::collections::HashMap<String, i64>) {
        self.set(keys::MEETINGS_PROMPTED, Some(prompted));
    }

    pub fn set_retention_acknowledged(&mut self, acknowledged: bool) {
        self.set(keys::RETENTION_ACKNOWLEDGED, Some(acknowledged));
    }

    /// Ambient capture is on by default.
    pub fn capture_enabled(&self) -> bool {
        self.get(keys::CAPTURE_ENABLED).unwrap_or(true)
    }

    pub fn set_capture_enabled(&mut self, enabled: bool) {
        self.set(keys::CAPTURE_ENABLED, Some(enabled));
    }

    /// When a timed capture pause ends, if one is set ([`keys::CAPTURE_RESUME_AT`]). A stored deadline that
    /// has passed is still returned here; whoever reads it compares it with the clock.
    pub fn capture_resume_at(&self) -> Option<i64> {
        self.get(keys::CAPTURE_RESUME_AT)
    }

    /// `None` removes the key.
    pub fn set_capture_resume_at(&mut self, resume_at_unix_ms: Option<i64>) {
        self.set(keys::CAPTURE_RESUME_AT, resume_at_unix_ms);
    }

    /// Where the in-meeting window was last left ([`keys::MEETING_BAR_POSITION`]), as "x,y".
    pub fn meeting_bar_position(&self) -> Option<String> {
        self.get(keys::MEETING_BAR_POSITION)
    }

    pub fn set_meeting_bar_position(&mut self, position: &str) {
        self.set(keys::MEETING_BAR_POSITION, Some(position.to_string()));
    }

    /// User-excluded app identities or exe names.
    pub fn excluded_bundle_ids(&self) -> Vec<String> {
        self.get(keys::EXCLUDED_BUNDLE_IDS).unwrap_or_default()
    }

    /// Sites never captured, normalized (`capture::sites::normalized_list`): what capture checks pages against.
    pub fn excluded_domains(&self) -> Vec<String> {
        crate::capture::sites::normalized_list(&self.get::<Vec<String>>(keys::EXCLUDED_DOMAINS).unwrap_or_default())
    }

    /// Replaces the list of sites never captured (normalized; an empty list removes the key).
    pub fn set_excluded_domains(&mut self, domains: &[String]) {
        let list = crate::capture::sites::normalized_list(domains);
        self.set(keys::EXCLUDED_DOMAINS, (!list.is_empty()).then_some(list));
    }

    pub fn prompt(&self, surface: PromptSurface) -> String {
        self.get(&surface.key()).unwrap_or_default()
    }

    /// Empty text removes the key (back to "no extra instructions").
    pub fn set_prompt(&mut self, surface: PromptSurface, text: &str) {
        let text = text.trim();
        self.set(&surface.key(), (!text.is_empty()).then_some(text));
    }

    /// One call's instructions for `surface`, plus the digest surfaces' text, which
    /// `RoutingConfig` carries alongside for the daily and weekly digests.
    pub fn instructions(&self, surface: PromptSurface) -> Instructions {
        Instructions {
            custom: self.prompt(surface),
            daily_digest: self.prompt(PromptSurface::DailyDigest),
            weekly_digest: self.prompt(PromptSurface::WeeklyDigest),
            profile: self.profile().routing_profile(),
        }
    }

    /// The Profile. A missing or wrong-typed field reads as its default on its own, and one bad
    /// entry in the facts list drops only that entry, like every other getter here.
    pub fn profile(&self) -> Profile {
        let d = Profile::default();
        let facts = match self.fields.get(keys::PROFILE_FACTS) {
            Some(Value::Array(items)) => items.iter().filter_map(|v| serde_json::from_value::<Fact>(v.clone()).ok()).collect(),
            _ => Vec::new(),
        };
        Profile {
            name: self.get(keys::PROFILE_NAME).unwrap_or_default(),
            role: self.get(keys::PROFILE_ROLE).unwrap_or_default(),
            organization: self.get(keys::PROFILE_ORGANIZATION).unwrap_or_default(),
            about: self.get(keys::PROFILE_ABOUT).unwrap_or_default(),
            facts,
            enabled: self.get(keys::PROFILE_ENABLED).unwrap_or(d.enabled),
            suggest_enabled: self.get(keys::PROFILE_SUGGEST_ENABLED).unwrap_or(d.suggest_enabled),
        }
    }

    /// The device the user chose to run routines (a public key), or empty for "any device".
    pub fn primary_device_id(&self) -> String {
        self.get::<String>(keys::ROUTINES_PRIMARY_DEVICE).map(|s| s.trim().to_string()).unwrap_or_default()
    }

    /// Blank removes the key, which is "any device".
    pub fn set_primary_device_id(&mut self, id: &str) {
        let id = id.trim();
        self.set(keys::ROUTINES_PRIMARY_DEVICE, (!id.is_empty()).then(|| id.to_string()));
    }

    /// An empty field or list removes its key (back to the default); the switches are always stored,
    /// so a choice is explicit.
    pub fn set_profile(&mut self, p: &Profile) {
        let text = |s: &str| (!s.trim().is_empty()).then(|| s.to_string());
        self.set(keys::PROFILE_NAME, text(&p.name));
        self.set(keys::PROFILE_ROLE, text(&p.role));
        self.set(keys::PROFILE_ORGANIZATION, text(&p.organization));
        self.set(keys::PROFILE_ABOUT, text(&p.about));
        self.set(keys::PROFILE_FACTS, (!p.facts.is_empty()).then_some(&p.facts));
        self.set(keys::PROFILE_ENABLED, Some(p.enabled));
        self.set(keys::PROFILE_SUGGEST_ENABLED, Some(p.suggest_enabled));
    }

    pub fn meeting_snapshots_enabled(&self) -> bool {
        self.get(keys::MEETING_SNAPSHOTS_ENABLED).unwrap_or(true)
    }

    pub fn set_meeting_snapshots_enabled(&mut self, enabled: bool) {
        self.set(keys::MEETING_SNAPSHOTS_ENABLED, Some(enabled));
    }

    /// The folder the user chose for snapshots, or `None` for the default.
    pub fn meeting_snapshots_root(&self) -> Option<PathBuf> {
        self.get::<String>(keys::MEETING_SNAPSHOTS_ROOT).filter(|p| !p.trim().is_empty()).map(PathBuf::from)
    }

    /// `None` goes back to the default.
    pub fn set_meeting_snapshots_root(&mut self, root: Option<&Path>) {
        self.set(keys::MEETING_SNAPSHOTS_ROOT, root.map(|p| p.display().to_string()));
    }

    pub fn show_screen_captures(&self) -> bool {
        self.get(keys::LIBRARY_SHOW_CAPTURES).unwrap_or(true)
    }

    pub fn set_show_screen_captures(&mut self, show: bool) {
        self.set(keys::LIBRARY_SHOW_CAPTURES, Some(show));
    }

    /// App identities whose episodes the Library hides. Captures stay searchable.
    pub fn hidden_episode_apps(&self) -> Vec<String> {
        self.get(keys::LIBRARY_HIDDEN_EPISODE_APPS).unwrap_or_default()
    }

    /// Adds or removes `app`, compared case-insensitively.
    pub fn set_episode_app_hidden(&mut self, app: &str, hidden: bool) {
        let mut apps = self.hidden_episode_apps();
        apps.retain(|a| !a.eq_ignore_ascii_case(app));
        if hidden {
            apps.push(app.to_string());
        }
        self.set(keys::LIBRARY_HIDDEN_EPISODE_APPS, Some(apps));
    }

    /// The recorded start-at-login choice; `None` before the first release launch.
    pub fn autostart(&self) -> Option<bool> {
        self.get(keys::GENERAL_AUTOSTART)
    }

    pub fn set_autostart(&mut self, enabled: bool) {
        self.set(keys::GENERAL_AUTOSTART, Some(enabled));
    }

    /// The hotkey panel's shortcut; the default when unset or blank.
    pub fn hotkey_panel_shortcut(&self) -> String {
        self.get::<String>(keys::HOTKEY_PANEL_SHORTCUT)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| crate::hotkey_panel::DEFAULT_SHORTCUT.to_string())
    }

    pub fn set_hotkey_panel_shortcut(&mut self, shortcut: &str) {
        self.set(keys::HOTKEY_PANEL_SHORTCUT, Some(shortcut.to_string()));
    }

    /// The Language picker's choice; `""` is Automatic.
    pub fn app_language(&self) -> String {
        self.get(keys::APP_LANGUAGE).unwrap_or_default()
    }

    /// `""` goes back to Automatic.
    pub fn set_app_language(&mut self, tag: &str) {
        self.set(keys::APP_LANGUAGE, (!tag.is_empty()).then_some(tag));
    }

    /// "Write notes and summaries in"; `""` is "Same as app language".
    pub fn output_language_override(&self) -> String {
        self.get(keys::OUTPUT_LANGUAGE_OVERRIDE).unwrap_or_default()
    }

    pub fn set_output_language_override(&mut self, tag: &str) {
        self.set(keys::OUTPUT_LANGUAGE_OVERRIDE, (!tag.is_empty()).then_some(tag));
    }

    /// "I have meetings in other languages": the stored choice, else on when the app's language
    /// isn't English.
    pub fn multilingual(&self) -> bool {
        multilingual_or_default(self.get(keys::TRANSCRIPTION_MULTILINGUAL), &crate::l10n::ui_language())
    }

    /// Written only when the user flips the toggle, so an unset choice keeps following the UI language.
    pub fn set_multilingual(&mut self, on: bool) {
        self.set(keys::TRANSCRIPTION_MULTILINGUAL, Some(on));
    }

    /// Settings → Meeting models → Quality. Unset only before the launch migration has run.
    pub fn transcription_quality(&self) -> transcribe::engine::Quality {
        self.get(keys::TRANSCRIPTION_QUALITY).unwrap_or(transcribe::engine::Quality::Automatic)
    }

    pub fn set_transcription_quality(&mut self, quality: transcribe::engine::Quality) {
        self.set(keys::TRANSCRIPTION_QUALITY, Some(quality));
    }

    /// The Mac's `TranscriptionQuality.migrate`, run at launch before the launch download can fetch
    /// anything: a small model already on disk means an existing install, which keeps Fast until it
    /// accepts the offer. Returns whether it stored a choice.
    pub fn migrate_transcription_quality(&mut self, small_model_exists: bool) -> bool {
        if self.get::<transcribe::engine::Quality>(keys::TRANSCRIPTION_QUALITY).is_some() {
            return false;
        }
        use transcribe::engine::Quality;
        self.set_transcription_quality(if small_model_exists { Quality::Fast } else { Quality::Automatic });
        true
    }

    pub fn better_offer_dismissed(&self) -> bool {
        self.get(keys::TRANSCRIPTION_OFFER_DISMISSED).unwrap_or(false)
    }

    pub fn dismiss_better_offer(&mut self) {
        self.set(keys::TRANSCRIPTION_OFFER_DISMISSED, Some(true));
    }

    pub fn turbo_speed(&self) -> Option<f64> {
        self.get(keys::TRANSCRIPTION_TURBO_SPEED)
    }

    pub fn set_turbo_speed(&mut self, speed: f64) {
        self.set(keys::TRANSCRIPTION_TURBO_SPEED, Some(speed));
    }
}

/// The Mac's `AppLanguage.multilingual`: the stored choice, else on for a UI language other than English.
pub fn multilingual_or_default(stored: Option<bool>, ui_language: &str) -> bool {
    stored.unwrap_or_else(|| !ui_language.to_ascii_lowercase().starts_with("en"))
}

#[cfg(test)]
mod language_tests {
    use super::*;

    #[test]
    fn language_keys_are_the_macs_device_local_keys() {
        // Settings sync never gathers these; they are the names the Mac keeps out of it.
        assert_eq!(keys::OUTPUT_LANGUAGE_OVERRIDE, "app.outputLanguageOverride");
        assert_eq!(keys::APP_LANGUAGE, "app.language");
        assert_eq!(keys::TRANSCRIPTION_MULTILINGUAL, "transcription.multilingual");
        assert_eq!(keys::TRANSCRIPTION_QUALITY, "transcription.quality");
        assert_eq!(keys::TRANSCRIPTION_OFFER_DISMISSED, "transcription.offerDismissed");
        assert_eq!(keys::TRANSCRIPTION_TURBO_SPEED, "transcription.turboSpeed");
    }

    #[test]
    fn multilingual_default_follows_ui_language() {
        assert!(!multilingual_or_default(None, "en-US"));
        assert!(!multilingual_or_default(None, "en-GB"));
        assert!(multilingual_or_default(None, "es-US"));
        assert!(multilingual_or_default(None, "fr-CA"));
        assert!(multilingual_or_default(Some(true), "en-US"), "the toggle wins");
        assert!(!multilingual_or_default(Some(false), "fr-CA"));
    }

    #[test]
    fn an_existing_install_migrates_to_fast_and_a_new_one_to_automatic_once() {
        use transcribe::engine::Quality;
        let dir = std::env::temp_dir().join(format!("whimbrel-quality-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = SettingsFile::load(&dir.join("settings.json"));
        assert!(s.migrate_transcription_quality(true));
        assert_eq!(s.transcription_quality(), Quality::Fast, "a model on disk is an existing install");
        assert_eq!(s.get::<String>(keys::TRANSCRIPTION_QUALITY).as_deref(), Some("fast"), "the Mac's raw value");
        assert!(!s.migrate_transcription_quality(false), "runs once");
        assert_eq!(s.transcription_quality(), Quality::Fast);

        let mut fresh = SettingsFile::load(&dir.join("fresh.json"));
        assert!(fresh.migrate_transcription_quality(false));
        assert_eq!(fresh.transcription_quality(), Quality::Automatic);
        assert_eq!((fresh.better_offer_dismissed(), fresh.turbo_speed()), (false, None));
        fresh.dismiss_better_offer();
        fresh.set_turbo_speed(5.5);
        assert_eq!((fresh.better_offer_dismissed(), fresh.turbo_speed()), (true, Some(5.5)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_multilingual_toggle_round_trips() {
        let dir = std::env::temp_dir().join(format!("whimbrel-multilingual-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = SettingsFile::load(&dir.join("settings.json"));
        assert!(s.get::<bool>(keys::TRANSCRIPTION_MULTILINGUAL).is_none(), "unset until the user flips it");
        s.set_multilingual(true);
        assert!(s.multilingual());
        s.set_multilingual(false);
        assert!(!s.multilingual());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_language_choices_round_trip_and_blank_clears() {
        let dir = std::env::temp_dir().join(format!("whimbrel-lang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = SettingsFile::load(&dir.join("settings.json"));
        assert_eq!((s.app_language(), s.output_language_override()), (String::new(), String::new()));
        s.set_app_language("en-GB");
        s.set_output_language_override("es-US");
        assert_eq!((s.app_language(), s.output_language_override()), ("en-GB".to_string(), "es-US".to_string()));
        assert_eq!(s.routing().output_language, "es-US", "the write-in reaches every routing config");
        s.set_app_language("");
        s.set_output_language_override("");
        assert!(s.get::<String>(keys::APP_LANGUAGE).is_none() && s.get::<String>(keys::OUTPUT_LANGUAGE_OVERRIDE).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;

    #[test]
    fn prompt_keys_are_the_macs_field_keys() {
        let keys: Vec<String> = PromptSurface::ALL.iter().map(|s| s.key()).collect();
        assert_eq!(
            keys,
            ["prompts.ask", "prompts.meetingSummary", "prompts.dailyDigest", "prompts.weeklyDigest", "prompts.episodeSummary", "prompts.threadSummary"]
        );
        // The serde form is the same raw value, so the UI and the file agree.
        assert_eq!(serde_json::to_value(PromptSurface::MeetingSummary).unwrap(), "meetingSummary");
    }

    #[test]
    fn prompts_round_trip_and_blank_clears() {
        let dir = std::env::temp_dir().join(format!("whimbrel-settings-prompts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let mut s = SettingsFile::load(&path);
        assert_eq!(s.prompt(PromptSurface::Ask), "");
        s.set_prompt(PromptSurface::Ask, "  answer in bullets \n");
        s.set_prompt(PromptSurface::DailyDigest, "be terse");
        s.save().unwrap();
        let mut s = SettingsFile::load(&path);
        assert_eq!(s.prompt(PromptSurface::Ask), "answer in bullets");
        let i = s.instructions(PromptSurface::Ask);
        assert_eq!((i.custom.as_str(), i.daily_digest.as_str(), i.weekly_digest.as_str()), ("answer in bullets", "be terse", ""));
        s.set_prompt(PromptSurface::Ask, "   ");
        assert!(s.get::<String>("prompts.ask").is_none(), "blank removes the key");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod capture_settings_tests {
    use super::*;

    #[test]
    fn capture_defaults_on_with_no_exclusions_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("whimbrel-settings-capture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let mut s = SettingsFile::load(&path);
        assert!(s.capture_enabled());
        assert!(s.excluded_bundle_ids().is_empty());
        s.set_capture_enabled(false);
        s.set(keys::EXCLUDED_BUNDLE_IDS, Some(vec!["spotify.exe"]));
        s.save().unwrap();
        let s = SettingsFile::load(&path);
        assert!(!s.capture_enabled());
        assert_eq!(s.excluded_bundle_ids(), vec!["spotify.exe".to_string()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_timed_pause_deadline_round_trips_and_clears() {
        let dir = std::env::temp_dir().join(format!("whimbrel-settings-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let mut s = SettingsFile::load(&path);
        assert_eq!(keys::CAPTURE_RESUME_AT, "capture.resumeAtUnixMs");
        assert_eq!(s.capture_resume_at(), None, "no pause by default");
        s.set_capture_resume_at(Some(1_800_000_000_000));
        s.save().unwrap();
        let mut s = SettingsFile::load(&path);
        assert_eq!(s.capture_resume_at(), Some(1_800_000_000_000));
        assert!(s.capture_enabled(), "a pause leaves the on setting alone");
        s.set_capture_resume_at(None);
        s.save().unwrap();
        assert_eq!(SettingsFile::load(&path).capture_resume_at(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whimbrel-settings-{name}-{}", std::process::id()));
        // Windows reuses process ids, and the self-hosted runner keeps its temp directory
        // between runs, so a test that saved here last time would otherwise be read back as
        // this run's "fresh" file (the prep-lead default read as 45 on main, 2026-10-21).
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("settings.json")
    }

    #[test]
    fn the_prep_lead_defaults_to_thirty_and_stays_between_five_and_one_twenty() {
        let path = temp_path("prep-lead");
        let mut s = SettingsFile::load(&path);
        assert_eq!(s.prep_lead_minutes(), 30.0);
        s.set_prep_lead_minutes(2.0);
        assert_eq!(s.prep_lead_minutes(), 5.0);
        s.set_prep_lead_minutes(500.0);
        assert_eq!(s.prep_lead_minutes(), 120.0);
        s.set_prep_lead_minutes(45.0);
        s.save().unwrap();
        assert_eq!(SettingsFile::load(&path).prep_lead_minutes(), 45.0, "kept on this PC between launches");
        let mut hand_edited = SettingsFile::load(&path);
        hand_edited.set(keys::MEETING_PREP_LEAD_MINUTES, Some(-3.0_f64));
        assert_eq!(hand_edited.prep_lead_minutes(), 30.0, "a nonsense stored value falls back to the default");
        hand_edited.set(keys::MEETING_PREP_LEAD_MINUTES, Some(2.0_f64));
        assert_eq!(hand_edited.prep_lead_minutes(), 5.0, "a stored value below the range is raised on read");
        hand_edited.set(keys::MEETING_PREP_LEAD_MINUTES, Some(999.0_f64));
        assert_eq!(hand_edited.prep_lead_minutes(), 120.0, "and one above it lowered");
    }

    #[test]
    fn the_still_recording_check_defaults_to_one_hour_and_keeps_a_stored_choice() {
        let path = temp_path("check-in-hours");
        let mut s = SettingsFile::load(&path);
        assert_eq!(s.recording_check_in_hours(), 1, "nothing stored: 1 hour");
        for hours in 0..=4 {
            s.set_recording_check_in_hours(hours);
            s.save().unwrap();
            assert_eq!(SettingsFile::load(&path).recording_check_in_hours(), hours, "kept on this PC between launches");
        }
        let mut hand_edited = SettingsFile::load(&path);
        hand_edited.set(keys::RECORDING_CHECK_IN_HOURS, Some(9_u8));
        assert_eq!(hand_edited.recording_check_in_hours(), 1, "out of range falls back to 1");
        assert!(!crate::syncing::settings::synced_keys().iter().any(|k| k == keys::RECORDING_CHECK_IN_HOURS), "kept on this PC");
    }

    #[test]
    fn prompted_meetings_survive_a_reload_until_they_end() {
        let path = temp_path("prompted-meetings");
        let mut s = SettingsFile::load(&path);
        s.set_prompted_meetings(&std::collections::HashMap::from([("ended".to_string(), 100), ("live".to_string(), 5_000)]));
        s.save().unwrap();
        let reloaded = SettingsFile::load(&path);
        assert_eq!(reloaded.prompted_meetings(1_000), std::collections::HashMap::from([("live".to_string(), 5_000)]));
    }

    #[test]
    fn load_copies_pre_rename_keys_forward_without_overwriting() {
        let path = temp_path("legacy-keys");
        std::fs::write(
            &path,
            r#"{"littlebird.meetingAutoStart": false, "littlebird.retentionMeetingDays": 30, "retention.meetingDays": 90}"#,
        )
        .unwrap();
        let s = SettingsFile::load(&path);
        assert_eq!(s.get::<bool>(keys::MEETING_AUTO_START), Some(false));
        assert_eq!(s.get::<i64>(keys::RETENTION_MEETING_DAYS), Some(90), "an existing new key wins");
        assert_eq!(s.get::<bool>("littlebird.meetingAutoStart"), Some(false), "old keys stay for downgrades");
    }

    #[test]
    fn missing_file_gives_the_mac_defaults() {
        let s = SettingsFile::load(&temp_path("missing"));
        assert_eq!(s.routing(), RoutingSettings::default());
        assert_eq!(s.routing().preferred_model(), "gemma4:12b");
    }

    #[test]
    fn round_trips_through_the_file_under_the_sync_field_keys() {
        let path = temp_path("roundtrip");
        let mut s = SettingsFile::load(&path);
        let routing = RoutingSettings {
            preferred_provider: Provider::Anthropic,
            anthropic_model: "claude-sonnet-5".into(),
            user_daily_cap_cents: Some(500),
            local_only: true,
            ..RoutingSettings::default()
        };
        s.set_routing(&routing);
        s.save().unwrap();

        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["routing.preferredProvider"], "anthropic");
        assert_eq!(raw["routing.anthropicDefaultModel"], "claude-sonnet-5");
        assert_eq!(raw["routing.userDailyCapCents"], 500);
        assert!(raw.get("routing.globalDailyCapCents").is_none(), "an unset cap is an absent key");

        assert_eq!(SettingsFile::load(&path).routing(), routing);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// What the switch does is core's (`api/tests/lan_switch.rs`); it is process-wide, so this only checks storage.
    #[test]
    fn the_network_server_switch_defaults_on_and_is_stored() {
        let mut s = SettingsFile::load(&temp_path("lanlocal"));
        let r = s.routing();
        assert!(r.lan_server_is_local, "on until the user turns it off");
        s.set_routing(&RoutingSettings { lan_server_is_local: false, ..r });
        assert!(!s.routing().lan_server_is_local);
    }

    #[test]
    fn the_limited_use_switches_default_off_round_trip_and_name_the_streamed_ollama_model() {
        let mut s = SettingsFile::load(&temp_path("limiteduse"));
        let r = s.routing();
        assert!(!r.google_ai_billing_confirmed && !r.remote_ollama_google_data, "both off until the user turns them on");
        s.set_routing(&RoutingSettings { google_ai_billing_confirmed: true, remote_ollama_google_data: true, ollama_model: "qwen3:8b".into(), ..r });
        let r = s.routing();
        assert!(r.google_ai_billing_confirmed && r.remote_ollama_google_data);
        let lu = r.limited_use();
        assert!(lu.policy.google_ai_billing_confirmed && lu.policy.remote_ollama_google_data);
        assert_eq!(lu.streamed_ollama_model.as_deref(), Some("qwen3:8b"));
        let none = RoutingSettings { ollama_model: "  ".into(), ..RoutingSettings::default() }.limited_use();
        assert_eq!(none.streamed_ollama_model, None, "an empty model is unknown, which core treats as not on this device");
    }

    #[test]
    fn cheap_first_local_model_and_openrouter_round_trip_and_default_like_core() {
        let path = temp_path("cheapfirst");
        let mut s = SettingsFile::load(&path);
        let r = s.routing();
        assert!(r.cheap_first && r.use_local_model, "unset reads as core's defaults");
        assert_eq!(r.openrouter_model, "");
        assert!(r.openrouter_prices.is_empty());

        s.set_routing(&RoutingSettings { cheap_first: false, use_local_model: false, openrouter_model: " vendor/model:free ".into(), ..RoutingSettings::default() });
        s.set_openrouter_prices(&[("vendor/model".to_string(), (0.1, 0.5))].into_iter().collect());
        s.save().unwrap();
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["routing.cheapFirst"], false);
        assert_eq!(raw["routing.useLocalModel"], false);
        assert_eq!(raw["routing.openrouterDefaultModel"], "vendor/model:free", "trimmed");
        assert_eq!(raw["routing.openrouterPrices"]["vendor/model"]["in"], 0.1);

        let loaded = SettingsFile::load(&path);
        let r = loaded.routing();
        assert!(!r.cheap_first && !r.use_local_model);
        assert_eq!(r.openrouter_prices.get("vendor/model"), Some(&(0.1, 0.5)));

        // The UI's save never touches the cached prices.
        let mut s = loaded;
        s.set_routing(&RoutingSettings::default());
        assert_eq!(s.openrouter_prices().get("vendor/model"), Some(&(0.1, 0.5)));

        let keys = ApiKeys { openrouter: Some("sk-or-1".into()), ..ApiKeys::default() };
        let cfg = r.routing_config(&keys, &Instructions::default());
        assert!(!cfg.cheap_first && !cfg.use_local_model);
        assert_eq!(cfg.openrouter_key.as_deref(), Some("sk-or-1"));
        assert_eq!(cfg.openrouter_model, "vendor/model:free");
        assert_eq!(cfg.openrouter_prices.get("vendor/model"), Some(&(0.1, 0.5)));
        assert!(keys.has(Provider::Openrouter) && !keys.has(Provider::Google) && keys.has(Provider::Ollama));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn unknown_keys_survive_a_save() {
        let path = temp_path("unknown");
        std::fs::write(&path, r#"{"prompts.ask":"be brief","episode.hidden.42":true}"#).unwrap();
        let mut s = SettingsFile::load(&path);
        s.set_routing(&RoutingSettings::default());
        s.save().unwrap();
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["prompts.ask"], "be brief");
        assert_eq!(raw["episode.hidden.42"], true);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_wrong_typed_field_degrades_only_that_field() {
        let path = temp_path("wrongtype");
        std::fs::write(
            &path,
            r#"{"routing.preferredProvider":"google","routing.googleDefaultModel":"gemini-2.5-pro","routing.localOnlyMode":"yes","routing.userDailyCapCents":"lots"}"#,
        )
        .unwrap();
        let r = SettingsFile::load(&path).routing();
        assert_eq!(r.preferred_provider, Provider::Google);
        assert_eq!(r.google_model, "gemini-2.5-pro");
        // The old default, saved with an earlier routing change, moves to the current alias.
        let old_path = temp_path("oldgoogle");
        std::fs::write(&old_path, r#"{"routing.googleDefaultModel":"gemini-2.5-flash"}"#).unwrap();
        assert_eq!(SettingsFile::load(&old_path).routing().google_model, llm::GOOGLE_FALLBACK_MODEL);
        // So do the other old defaults; a chosen model stays.
        std::fs::write(&old_path, r#"{"routing.anthropicDefaultModel":"claude-haiku-4-5","routing.openaiDefaultModel":"gpt-4o-mini"}"#).unwrap();
        let old = SettingsFile::load(&old_path).routing();
        let current = api::model_defaults::cached();
        assert_eq!(old.anthropic_model, current.model(llm::Provider::Anthropic));
        assert_eq!(old.openai_model, current.model(llm::Provider::OpenAI));
        assert_ne!(old.openai_model, "gpt-4o-mini");
        std::fs::write(&old_path, r#"{"routing.openaiDefaultModel":"gpt-4.1"}"#).unwrap();
        assert_eq!(SettingsFile::load(&old_path).routing().openai_model, "gpt-4.1");
        let _ = std::fs::remove_dir_all(old_path.parent().unwrap());
        assert!(!r.local_only);
        assert_eq!(r.user_daily_cap_cents, None);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_corrupt_file_is_moved_aside_not_overwritten() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "{ not json").unwrap();
        let s = SettingsFile::load(&path);
        assert_eq!(s.routing(), RoutingSettings::default());
        assert!(!path.exists());
        assert_eq!(std::fs::read_to_string(path.with_extension("json.corrupt")).unwrap(), "{ not json");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn whimbrel_ai_is_keyless_device_local_and_rides_the_routing_config() {
        assert!(!Provider::HOSTED.contains(&Provider::Whimbrel), "no API key of its own");
        assert_eq!(serde_json::to_value(Provider::Whimbrel).unwrap(), "whimbrel");
        let path = temp_path("whimbrel");
        let mut s = SettingsFile::load(&path);
        assert_eq!(s.routing().whimbrel_model, "claude-sonnet-5-5");
        let routing = RoutingSettings { preferred_provider: Provider::Whimbrel, whimbrel_model: "claude-sonnet-5".into(), ..RoutingSettings::default() };
        s.set_routing(&routing);
        assert_eq!(s.routing().whimbrel_model, "claude-sonnet-5");
        assert_eq!(s.routing().preferred_model(), "claude-sonnet-5");
        // A model the server doesn't price never reaches a call.
        s.set(keys::WHIMBREL_MODEL, Some("claude-made-up"));
        assert_eq!(s.routing().whimbrel_model, "claude-sonnet-5-5");

        let creds = crate::whimbrel_ai::Credentials { id_token: "jwt".into(), device_key: "pk".into() };
        let keys = ApiKeys { whimbrel: Some(creds), ..ApiKeys::default() };
        assert!(keys.has(Provider::Whimbrel) && !ApiKeys::default().has(Provider::Whimbrel));
        assert!(!format!("{keys:?}").contains("jwt"));
        let cfg = routing.routing_config(&keys, &Instructions::default());
        assert_eq!((cfg.preferred_provider.as_str(), cfg.preferred_model.as_str()), ("whimbrel", "claude-sonnet-5"));
        assert_eq!((cfg.whimbrel_id_token.as_deref(), cfg.whimbrel_device_key.as_deref()), (Some("jwt"), Some("pk")));
        let signed_out = routing.routing_config(&ApiKeys::default(), &Instructions::default());
        assert_eq!((signed_out.whimbrel_id_token, signed_out.whimbrel_device_key), (None, None));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn routing_config_carries_keys_model_caps_and_local_only() {
        let secrets = MemorySecrets::default();
        secrets.set_string(APP_SERVICE, accounts::GOOGLE_API_KEY, "goog").unwrap();
        let keys = ApiKeys::load(&secrets).unwrap();
        let routing = RoutingSettings {
            preferred_provider: Provider::Google,
            google_model: "gemini-2.5-pro".into(),
            global_daily_cap_cents: Some(0),
            ..RoutingSettings::default()
        };
        let cfg = routing.routing_config(&keys, &Instructions { custom: "  be terse \n".into(), ..Default::default() });
        assert_eq!(cfg.preferred_provider, "google");
        assert_eq!(cfg.preferred_model, "gemini-2.5-pro");
        assert_eq!(cfg.google_key.as_deref(), Some("goog"));
        assert!(cfg.anthropic_key.is_none() && cfg.openai_key.is_none());
        assert_eq!(cfg.global_daily_cap_cents, Some(0));
        assert_eq!(cfg.user_daily_cap_cents, None);
        assert_eq!(cfg.custom_instructions, "be terse");
        assert!(!cfg.sensitive);

        let local = RoutingSettings { local_only: true, ..routing }.routing_config(&keys, &Instructions::default());
        assert!(local.sensitive, "local-only mode must reach the core as `sensitive`");
    }

    #[test]
    fn api_keys_debug_never_prints_a_key() {
        let keys = ApiKeys { anthropic: Some("sk-ant-secret".into()), ..Default::default() };
        assert!(!format!("{keys:?}").contains("sk-ant-secret"));
    }
}

#[cfg(test)]
mod profile_settings_tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("whimbrel-settings-profile-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn fact(id: &str, text: &str, source: Option<i64>) -> Fact {
        Fact { id: id.into(), text: text.into(), source_meeting_id: source }
    }

    #[test]
    fn nothing_stored_is_an_empty_profile_with_both_switches_on_and_nothing_sent() {
        let d = dir("empty");
        let s = SettingsFile::load(&d.join("settings.json"));
        assert_eq!(s.profile(), Profile::default());
        assert!(s.profile().enabled && s.profile().suggest_enabled);
        assert_eq!(s.instructions(PromptSurface::Ask).profile, "");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_profile_round_trips_through_the_file_under_the_macs_field_keys() {
        let d = dir("round-trip");
        let path = d.join("settings.json");
        let mut s = SettingsFile::load(&path);
        let p = Profile {
            name: "Mike".into(),
            role: "Founder".into(),
            organization: "Whimbrel".into(),
            about: "Builds a meeting notebook.".into(),
            facts: vec![fact("a", "Works in UTC-5", None), fact("b", "Dana is the designer", Some(42))],
            enabled: false,
            suggest_enabled: false,
        };
        s.set_profile(&p);
        s.save().unwrap();
        let raw: BTreeMap<String, Value> = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for key in ["profile.name", "profile.role", "profile.organization", "profile.about", "profile.facts", "profile.enabled", "profile.suggest_enabled"] {
            assert!(raw.contains_key(key), "{key}");
        }
        assert_eq!(raw["profile.facts"][1]["sourceMeetingId"], 42, "camelCase, the Mac's fact shape");
        assert_eq!(SettingsFile::load(&path).profile(), p);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn blank_fields_and_an_empty_list_remove_their_keys_but_the_switches_are_stored() {
        let d = dir("blank");
        let mut s = SettingsFile::load(&d.join("settings.json"));
        s.set_profile(&Profile { name: "Mike".into(), facts: vec![fact("a", "x", None)], ..Profile::default() });
        s.set_profile(&Profile { name: "   ".into(), ..Profile::default() });
        for key in ["profile.name", "profile.role", "profile.organization", "profile.about", "profile.facts"] {
            assert!(s.get::<Value>(key).is_none(), "{key} should be absent");
        }
        assert_eq!(s.get::<bool>("profile.enabled"), Some(true));
        assert_eq!(s.get::<bool>("profile.suggest_enabled"), Some(true));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn one_wrong_typed_field_degrades_on_its_own() {
        let d = dir("wrong-types");
        let path = d.join("settings.json");
        std::fs::write(&path, r#"{"profile.name": 5, "profile.role": "CTO", "profile.facts": "not a list", "profile.enabled": "yes", "profile.suggest_enabled": false}"#).unwrap();
        let p = SettingsFile::load(&path).profile();
        assert_eq!(p.name, "");
        assert_eq!(p.role, "CTO");
        assert!(p.facts.is_empty());
        assert!(p.enabled, "a wrong-typed switch reads as its default");
        assert!(!p.suggest_enabled);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn one_bad_fact_drops_only_itself() {
        let d = dir("bad-fact");
        let path = d.join("settings.json");
        std::fs::write(
            &path,
            r#"{"profile.facts": [{"id": "a", "text": "kept"}, 7, {"id": "b"}, {"id": "c", "text": "also kept", "sourceMeetingId": 3}]}"#,
        )
        .unwrap();
        let p = SettingsFile::load(&path).profile();
        assert_eq!(p.facts, vec![fact("a", "kept", None), fact("c", "also kept", Some(3))]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn every_surface_carries_the_composed_profile_and_the_switch_off_sends_none() {
        let d = dir("instructions");
        let mut s = SettingsFile::load(&d.join("settings.json"));
        s.set_profile(&Profile { name: "Mike".into(), role: "Founder".into(), facts: vec![fact("a", "Works in UTC-5", None)], ..Profile::default() });
        let expected = "Name: Mike\nRole: Founder\nFacts:\n- Works in UTC-5";
        for surface in PromptSurface::ALL {
            assert_eq!(s.instructions(surface).profile, expected, "{surface:?}");
        }
        let mut off = s.profile();
        off.enabled = false;
        s.set_profile(&off);
        for surface in PromptSurface::ALL {
            assert_eq!(s.instructions(surface).profile, "", "{surface:?}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn routing_config_carries_the_profile_and_a_call_without_instructions_carries_none() {
        let d = dir("routing");
        let mut s = SettingsFile::load(&d.join("settings.json"));
        s.set_profile(&Profile { role: "CTO".into(), ..Profile::default() });
        let keys = ApiKeys::default();
        let config = s.routing().routing_config(&keys, &s.instructions(PromptSurface::MeetingSummary));
        assert_eq!(config.profile, "Role: CTO");
        let title = s.routing().routing_config(&keys, &Instructions::default());
        assert_eq!(title.profile, "", "the conversation-title call does not need to know who the user is");
        std::fs::remove_dir_all(&d).unwrap();
    }
}

#[cfg(test)]
mod routine_host_settings_tests {
    use super::*;

    fn file(name: &str) -> (SettingsFile, PathBuf) {
        let d = std::env::temp_dir().join(format!("whimbrel-settings-host-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        (SettingsFile::load(&d.join("settings.json")), d)
    }

    #[test]
    fn meeting_snapshots_are_on_by_default_and_their_folder_can_be_chosen_and_reset() {
        let (mut s, d) = file("snapshots");
        assert!(s.meeting_snapshots_enabled());
        assert_eq!(s.meeting_snapshots_root(), None);
        s.set_meeting_snapshots_enabled(false);
        s.set_meeting_snapshots_root(Some(Path::new(r"D:\Slides")));
        s.save().unwrap();
        let reloaded = SettingsFile::load(&d.join("settings.json"));
        assert!(!reloaded.meeting_snapshots_enabled());
        assert_eq!(reloaded.meeting_snapshots_root(), Some(PathBuf::from(r"D:\Slides")));
        s.set_meeting_snapshots_root(None);
        s.save().unwrap();
        assert_eq!(SettingsFile::load(&d.join("settings.json")).meeting_snapshots_root(), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn nothing_chosen_means_any_device_and_uses_the_macs_field_key() {
        let (s, d) = file("unset");
        assert_eq!(s.primary_device_id(), "");
        assert_eq!(keys::ROUTINES_PRIMARY_DEVICE, "routines.primaryDeviceId");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_choice_round_trips_through_the_file_trimmed_and_blank_clears_it() {
        let (mut s, d) = file("round-trip");
        s.set_primary_device_id("  AbC123+/= \n");
        s.save().unwrap();
        let mut again = SettingsFile::load(&d.join("settings.json"));
        assert_eq!(again.primary_device_id(), "AbC123+/=");
        again.set_primary_device_id("   ");
        assert!(again.get::<String>("routines.primaryDeviceId").is_none(), "blank removes the key");
        assert_eq!(again.primary_device_id(), "");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_wrong_typed_value_reads_as_any_device() {
        let (_, d) = file("wrong-type");
        let path = d.join("settings.json");
        std::fs::write(&path, r#"{"routines.primaryDeviceId": 7}"#).unwrap();
        assert_eq!(SettingsFile::load(&path).primary_device_id(), "");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
