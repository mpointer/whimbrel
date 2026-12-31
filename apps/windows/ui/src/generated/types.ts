// Generated from apps/windows/src-tauri's command DTOs by `npm run gen:types`.
// Do not edit. Change the Rust type, run `cargo run --example gen-schema`, then `npm run gen:types`.

/**
 * What a pending action would do, in the user's terms.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ActionView".
 */
export type ActionView =
  | {
      endUnixMs: number;
      kind: "createCalendarEvent";
      startUnixMs: number;
      title: string;
    }
  | {
      body: string;
      kind: "sendEmail";
      subject: string;
      to: string;
    }
  | {
      body: string;
      kind: "emailDraft";
      subject: string;
      to: string;
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Provider".
 */
export type Provider =
  ("ollama" | "anthropic" | "openai" | "google") | "openrouter" | "whimbrel" | "custom";
/**
 * The LLM call sites that carry their own free-text instructions — the Mac's
 * `PromptSurface` (`PromptLibrarySettings.swift`). Stored under `prompts.<raw value>`,
 * the Mac's settings-sync field key; empty means "no extra instructions".
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PromptSurface".
 */
export type PromptSurface =
  "ask" | "meetingSummary" | "dailyDigest" | "weeklyDigest" | "episodeSummary" | "threadSummary";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BackupHealthView".
 */
export type BackupHealthView = "noBackupYet" | "healthy" | "behind" | "overdue" | "failing";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BackupRunView".
 */
export type BackupRunView =
  | {
      kind: "idle";
    }
  | {
      doneBytes: number;
      elapsedSeconds: number;
      fraction: number;
      kind: "running";
      manual: boolean;
      totalBytes: number;
    }
  | {
      doneBytes: number;
      kind: "paused";
      totalBytes: number;
    };
/**
 * Where the test restore stands. Times are unix milliseconds.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BackupTestView".
 */
export type BackupTestView =
  | {
      kind: "notRun";
    }
  | {
      kind: "needsBackup";
    }
  | {
      kind: "running";
    }
  | {
      atMs: number;
      kind: "passed";
    }
  | {
      atMs: number;
      kind: "failed";
    };
/**
 * Why the last look did not run a backup.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BackupWaitView".
 */
export type BackupWaitView =
  | {
      kind: "off";
    }
  | {
      kind: "needsKey";
    }
  | {
      kind: "signedOut";
    }
  | {
      kind: "notDue";
    }
  | {
      kind: "asleep";
    }
  | {
      kind: "power";
    }
  | {
      kind: "disk";
      neededBytes: number;
    }
  | {
      kind: "dailyLimit";
    }
  | {
      kind: "backoff";
      untilMs: number;
    }
  | {
      kind: "wifi";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BannerAction".
 */
export type BannerAction =
  | {
      kind: "keep";
    }
  | {
      kind: "startFresh";
    }
  | {
      kind: "goBack";
    }
  | {
      kind: "restart";
    }
  | {
      kind: "dismiss";
    };
/**
 * What the banner shows. Times are unix milliseconds; the screen formats them.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Shown".
 */
export type Shown =
  | {
      kind: "none";
    }
  | {
      kind: "choose";
      untilMs: number;
    }
  | {
      kind: "restartToGoBack";
    }
  | {
      kind: "removed";
      onMs: number;
    }
  | {
      kind: "failed";
    };
/**
 * Why Start fresh did not finish, for the banner's words. Finishing has no value.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Problem2".
 */
export type Problem2 = "notAvailable" | "busy" | "nothingChanged" | "unfinished";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CardBadge".
 */
export type CardBadge = ("encrypted" | "notEncrypted") | "needsAttention";
/**
 * What the UI hears about one question, over a Tauri `Channel`.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ChatEvent".
 */
export type ChatEvent =
  | {
      context: ContextEntry[];
      kind: "started";
      model: string;
      provider: string;
      runId?: string | null;
    }
  | {
      kind: "delta";
      text: string;
    }
  | {
      kind: "progress";
      label: string;
    }
  | {
      kind: "fell_back";
    }
  | {
      answer: string;
      citations: ContextItemRef[];
      conversationId?: number | null;
      kind: "completed";
      leftOut?: number | null;
      narrowed: boolean;
    }
  | {
      kind: "cancelled";
    }
  | {
      error: CommandError;
      kind: "failed";
      partial: boolean;
    }
  | {
      conversationId: number;
      kind: "titled";
      title: string;
    }
  | {
      kind: "waiting";
    }
  | {
      kind: "routed_locally";
    }
  | {
      excludedClient: boolean;
      kind: "answered_by";
      model: string;
    }
  | {
      answeredLocally: boolean;
      /**
       * The date range retrieval used (the filter's own, or a day question's window); null for no date bound.
       */
      dateRange?: UsedRangeView | null;
      kind: "sourced";
      provider: string;
      sources: NumberedSourceView[];
    }
  | {
      answeredLocally: boolean;
      cited: number[];
      kind: "cited";
      leftOut: number;
      provider: string;
    }
  | {
      kind: "scope_empty";
    };
/**
 * A citation pointing back to one retrieved context item, tagged with which table
 * (`capture_item` or `transcript_segment`) the id belongs to — see [`ContextItem`]'s
 * doc comment for why a bare `i64` isn't safe here. `PartialOrd`/`Ord` (variant
 * declaration order, then field order) give `assemble_context` a deterministic tiebreak
 * for score ties, independent of `HashMap` iteration order in `rrf_fuse`.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ContextItemRef".
 */
export type ContextItemRef =
  | {
      id: number;
      kind: "capture";
    }
  | {
      id: number;
      kind: "transcript";
    }
  | {
      id: number;
      kind: "routine_run";
    }
  | {
      id: number;
      kind: "episode";
    }
  | {
      id: number;
      kind: "thread";
    }
  | {
      id: number;
      kind: "snapshot";
    }
  | {
      id: number;
      kind: "mcp_item";
    }
  | {
      id: number;
      kind: "note";
    };
/**
 * A Library detail view a citation can open (the UI's `Selection`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LibraryTarget".
 */
export type LibraryTarget =
  | {
      id: number;
      kind: "capture";
    }
  | {
      id: number;
      kind: "meeting";
    }
  | {
      id: number;
      kind: "episode";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CommandError".
 */
export type CommandError =
  | {
      cap_cents: number;
      kind: "spend_cap";
      scope: SpendScope;
      spent_cents: number;
    }
  | {
      kind: "provider_failure";
      reason?: ProviderFailureReason | null;
    }
  | {
      budget_cents: number;
      kind: "budget_spent";
      provider: string;
      spent_cents: number;
    }
  | {
      kind: "store";
      message: string;
    }
  | {
      kind: "secrets";
      message: string;
    }
  | {
      kind: "network";
      message: string;
    }
  | {
      kind: "not_configured";
      message: string;
    }
  | {
      kind: "invalid_input";
      message: string;
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SpendScope".
 */
export type SpendScope = "user" | "global";
/**
 * Why a provider failed, as core's `llm::ProviderFailureKind` serializes it (`provider` is
 * `Provider::as_str`). Never the provider's own error text.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ProviderFailureReason".
 */
export type ProviderFailureReason =
  | {
      kind: "ollama_not_running";
    }
  | {
      kind: "ollama_model_missing";
      model: string;
    }
  | {
      kind: "no_provider_configured";
    }
  | {
      kind: "local_model_missing";
    }
  | {
      kind: "unauthorized";
      provider: string;
    }
  | {
      kind: "rate_limited";
      provider: string;
    }
  | {
      kind: "network";
      provider: string;
    }
  | {
      kind: "credit_exhausted";
      plus: boolean;
    }
  | {
      kind: "other";
      provider: string;
      status?: number | null;
    }
  | {
      kind: "model_unavailable";
      model: string;
      provider: string;
    }
  | {
      kind: "excluded_client";
    }
  | {
      kind: "exclusion_unreadable";
    }
  | {
      kind: "google_data_withheld";
      provider: string;
    }
  | {
      kind: "ollama_cut_off";
      model: string;
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ChosenFile".
 */
export type ChosenFile =
  | {
      kind: "chosen";
      name: string;
    }
  | {
      kind: "cancelled";
    }
  | {
      kind: "unreadable";
    }
  | {
      kind: "refused";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DueStateView".
 */
export type DueStateView = ("overdue" | "due_soon" | "later" | "none") | "check";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MarkKindView".
 */
export type MarkKindView = "meeting" | "screen_work" | "email" | "note" | "next_meeting" | "due";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ThreadStatusView".
 */
export type ThreadStatusView = "overdue" | "due_soon" | "waiting" | "on_track" | "quiet";
/**
 * What a conversation asks about: everything, one topic, or one meeting.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ConversationScopeView".
 */
export type ConversationScopeView =
  | {
      kind: "everything";
    }
  | {
      id: number;
      kind: "topic";
    }
  | {
      id: number;
      kind: "meeting";
    };
/**
 * When a custom routine runs. The time of day is the routine's `schedule_hhmm`.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CustomCadence".
 */
export type CustomCadence =
  | {
      kind: "daily";
    }
  | {
      days: number[];
      kind: "weekdays";
    }
  | {
      day: number;
      kind: "weekly";
    }
  | {
      kind: "after_meeting";
    };
/**
 * A source a custom routine may read. Each is something the app already stores.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CustomSource".
 */
export type CustomSource =
  "meetings" | "transcripts" | "calendar" | "routine_results" | "captured_notes" | "gmail";
/**
 * How far back a run reads. An after-meeting routine reads its meeting only.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CustomWindow".
 */
export type CustomWindow = ("last_day" | "last_week") | "since_last_run";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DamageReasonView".
 */
export type DamageReasonView = ("damaged" | "noAccess") | "openElsewhere";
/**
 * Where the question and window text will go (core's `window_ask::Destination`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DestinationView".
 */
export type DestinationView =
  | {
      kind: "local_only";
    }
  | {
      kind: "local";
    }
  | {
      kind: "hosted";
      provider: string;
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "EncryptOutcome".
 */
export type EncryptOutcome = ("twoKeysFound" | "failed") | "atNextLaunch" | "notReady";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteAction".
 */
export type NoteAction = "retryAfterFailedBefore" | "resetEncryptionStatus" | "deletePlainBackup";
/**
 * A coordinator note, typed (no diagnostic text reaches the webview).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteView".
 */
export type NoteView =
  | {
      kind: "keyStoreUnavailable";
    }
  | {
      attempts: number;
      kind: "failedBefore";
    }
  | {
      kind: "migrationSkipped";
      skip?: EncryptionSkip | null;
      stateUnreadable: boolean;
    }
  | {
      kind: "migrationFailed";
    }
  | {
      kind: "encryptionAvailable";
    }
  | {
      kind: "plainBackupKept";
    }
  | {
      kind: "libraryMissing";
    }
  | {
      kind: "restoredCopy";
      movedAside: number;
      warning?: string | null;
    }
  | {
      failure: KeyFailureView;
      kind: "pendingKeyNotPromoted";
    }
  | {
      failure: KeyFailureView;
      kind: "pendingKeyNotDeleted";
    }
  | {
      failure: KeyFailureView;
      kind: "recoveredKeyNotStored";
    }
  | {
      kind: "recoveredKeyStoreUnverified";
    }
  | {
      kind: "memoryDatabaseUnavailable";
    };
/**
 * Why a migration did not start (core's `SkipReason`), for the notes.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "EncryptionSkip".
 */
export type EncryptionSkip =
  | {
      reason: "recording";
    }
  | {
      free_bytes: number;
      need_bytes: number;
      reason: "low_disk";
    }
  | {
      message: string;
      reason: "free_space_unknown";
    }
  | {
      reason: "open_elsewhere";
    }
  | {
      reason: "not_plain";
    }
  | {
      phase: string;
      reason: "interrupted_run";
    }
  | {
      reason: "plain_backup_exists";
    }
  | {
      attempts: number;
      last?: string | null;
      reason: "failed_before";
    }
  | {
      message: string;
      reason: "unreadable";
    }
  | {
      reason: "open_in_this_process";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "KeyFailureView".
 */
export type KeyFailureView =
  | "keychainUnavailable"
  | "differentKeyStored"
  | "noPreviousSlot"
  | "pendingDiffers"
  | "unverified"
  | "keyChangedMeanwhile"
  | "other";
/**
 * Why an app is excluded, so the panel can say so.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ExcludeReasonView".
 */
export type ExcludeReasonView =
  ("password_manager" | "private_window") | "own_app" | "system" | "user" | "site";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FailureKind".
 */
export type FailureKind =
  | {
      kind: "interrupted";
    }
  | {
      kind: "lowDisk";
      neededBytes: number;
    }
  | {
      kind: "newer";
    }
  | {
      kind: "server";
    }
  | {
      kind: "keyDidNotOpen";
    }
  | {
      kind: "switchFailed";
    }
  | {
      kind: "snapshotFailed";
    }
  | {
      kind: "generic";
    };
/**
 * A file action's end when it did not finish.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FileActionView".
 */
export type FileActionView =
  | {
      result: "done";
    }
  | {
      result: "refused";
    }
  | {
      movedAside: number;
      result: "partlyDone";
    }
  | {
      result: "failed";
    };
/**
 * How a page of results is ordered.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FindOrderInput".
 */
export type FindOrderInput = "time" | "rank";
/**
 * What was read, without the text.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "WindowReadView".
 */
export type WindowReadView =
  | {
      appName: string;
      isSelection: boolean;
      kind: "read";
      title: string;
      truncated: boolean;
    }
  | {
      appName: string;
      kind: "excluded";
      reason: ExcludeReasonView;
    }
  | {
      appName: string;
      kind: "unreadable";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "KeyCheckStatus".
 */
export type KeyCheckStatus = ("valid" | "other") | "refused" | "unreachable";
/**
 * The webview's answers (`launch_respond`). A restored key is not one of them: it is made in
 * Rust by the unlock commands.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LaunchAnswer".
 */
export type LaunchAnswer =
  "retry" | "quit" | "restoreRollbackCopy" | "resetEncryptionStatus" | "continueWithoutStore";
/**
 * Why the launch stopped on its error screen (no diagnostic text).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LaunchErrorView".
 */
export type LaunchErrorView =
  | {
      kind: "decisionUnavailable";
    }
  | {
      kind: "tooManyDecisions";
    }
  | {
      code: number;
      kind: "stepOutOfOrder";
    }
  | {
      kind: "plainOpenFailed";
    }
  | {
      kind: "keyedOpenFailed";
      open: string;
    }
  | {
      kind: "onboardingKeyMismatch";
    }
  | {
      kind: "freshKeyRefused";
    }
  | {
      kind: "keyMissing";
      source: string;
    }
  | {
      kind: "databaseMissingForRecoveredKey";
    };
/**
 * A blocking screen drawn from its type (brief 3.3.6).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LaunchScreenView".
 */
export type LaunchScreenView =
  | {
      kind: "keyStorageUnavailable";
    }
  | {
      kind: "migrationInterrupted";
    }
  | {
      kind: "damaged";
      reason: DamageReasonView;
    }
  | {
      backupPresent: boolean;
      encryptedCopyPresent: boolean;
      kind: "encryptedFileMissing";
    }
  | {
      error: LaunchErrorView;
      kind: "error";
    }
  | {
      kind: "keyUnavailable";
    }
  | {
      kind: "recovery";
      reason: RecoveryReasonView;
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecoveryReasonView".
 */
export type RecoveryReasonView = "needsKey" | "keyRejected";
/**
 * Where the launch is (brief 4.2 `launch_state`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LaunchStageView".
 */
export type LaunchStageView =
  | {
      kind: "starting";
    }
  | {
      kind: "onboarding";
      reusesKey: boolean;
    }
  | {
      kind: "migrating";
      overall: number;
    }
  | {
      kind: "recovery";
      reason: RecoveryReasonView;
    }
  | {
      kind: "keyUnavailable";
      stillUnavailable: boolean;
    }
  | {
      kind: "screen";
      lastAction?: LastActionView | null;
      offers: LaunchAnswer[];
      screen: LaunchScreenView;
    }
  | {
      kind: "opened";
    }
  | {
      kind: "openedWithoutStore";
    }
  | {
      kind: "quitting";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LibraryRow".
 */
export type LibraryRow =
  | (CaptureRow & {
      kind: "capture";
    })
  | (MeetingRow & {
      kind: "meeting";
    })
  | (EpisodeRow & {
      kind: "episode";
    })
  | (TranscriptRow & {
      kind: "transcript";
    })
  | (SnapshotRow & {
      kind: "snapshot";
    });
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Stage".
 */
export type Stage = "transcribing" | "summarizing" | "identifying_speakers";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecordingState".
 */
export type RecordingState = "idle" | "starting" | "recording";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteActionResult".
 */
export type NoteActionResult = ("done" | "failed") | "partlyDone" | "refused";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteResult".
 */
export type NoteResult =
  | {
      note: NoteTextView;
      status: "ok";
    }
  | {
      note: NoteTextView;
      status: "unchanged";
    }
  | {
      note: NoteTextView;
      status: "newer";
    }
  | {
      copy: NoteTextView;
      note: NoteTextView;
      status: "conflict";
    }
  | {
      status: "deleted";
    }
  | {
      note: NoteTextView;
      status: "changed";
    }
  | {
      status: "empty";
    }
  | {
      limit: number;
      status: "full";
    }
  | {
      status: "missing";
    }
  | {
      status: "purged";
    }
  | {
      status: "unknownTopic";
    }
  | {
      status: "emptyName";
    }
  | {
      existed: boolean;
      note: NoteTextView;
      status: "filed";
      topic: TopicRefView;
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PickerNotice".
 */
export type PickerNotice = "newer" | "cannotOpen";
/**
 * The three ways out of the question.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PlusAiPromptAnswer".
 */
export type PlusAiPromptAnswer = "use_whimbrel" | "keep" | "not_now";
/**
 * What the window does next.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PlusAiPromptState".
 */
export type PlusAiPromptState = "show" | "wait" | "not_plus" | "done";
/**
 * What the screen shows under the key fields.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Problem".
 */
export type Problem =
  | {
      kind: "badWord";
      position: number;
    }
  | {
      kind: "badChecksum";
    }
  | {
      kind: "wrongKey";
    }
  | {
      kind: "wrongFilePassphrase";
    }
  | {
      kind: "unreachable";
    }
  | {
      kind: "deviceUnavailable";
    }
  | {
      kind: "generic";
    }
  | {
      kind: "recording";
    };
/**
 * Which question the window asks.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PromptKind".
 */
export type PromptKind = "quiet" | "hourly" | "paused";
/**
 * The Quality picker, as the UI sees it (core's `transcribe::engine::Quality`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "QualityChoice".
 */
export type QualityChoice = "automatic" | "better" | "fast";
/**
 * What opening the screen found. `Words` carries the key's words: they are shown, printed and drawn as a QR, and are
 * not logged (this type has no `Debug`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecoveryBegun".
 */
export type RecoveryBegun =
  | {
      kind: "words";
      minPassphraseChars: number;
      words: string[];
    }
  | {
      kind: "alreadySaved";
    }
  | {
      kind: "noSyncKey";
    }
  | {
      kind: "unavailable";
    };
/**
 * How "Check" ended.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecoveryConfirmed".
 */
export type RecoveryConfirmed =
  | {
      kind: "saved";
    }
  | {
      kind: "wrong";
    }
  | {
      kind: "alreadySaved";
    }
  | {
      kind: "unreachable";
    }
  | {
      kind: "noSyncKey";
    }
  | {
      kind: "notSaved";
    }
  | {
      kind: "notOpen";
    };
/**
 * What the file picker found. The text stays in the session.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecoveryFileChosen".
 */
export type RecoveryFileChosen =
  | {
      kind: "chosen";
      name: string;
    }
  | {
      kind: "cancelled";
    }
  | {
      kind: "unreadable";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecoveryFileResult".
 */
export type RecoveryFileResult =
  | {
      kind: "saved";
    }
  | {
      kind: "cancelled";
    }
  | {
      kind: "refused";
    }
  | {
      kind: "failed";
    };
/**
 * The key on file, as the person gives it: typed, or the file chosen before with its passphrase. Comes in, never out:
 * no `Debug`, no `Serialize`.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecoveryGiven".
 */
export type RecoveryGiven =
  | {
      kind: "words";
      words: string[];
    }
  | {
      kind: "file";
      passphrase: string;
    };
/**
 * How "Confirm key" or "Replace key" went with the key given. Not logged (`NewWords` carries the new key's words).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecoveryProved".
 */
export type RecoveryProved =
  | {
      kind: "confirmed";
    }
  | {
      kind: "newWords";
      minPassphraseChars: number;
      words: string[];
    }
  | {
      kind: "badWord";
      position: number;
    }
  | {
      kind: "badChecksum";
    }
  | {
      kind: "wrongPassphrase";
    }
  | {
      kind: "wrongKey";
    }
  | {
      kind: "paused";
      retryAfterS?: number | null;
    }
  | {
      kind: "noSyncKey";
    }
  | {
      kind: "unreachable";
    }
  | {
      kind: "notConfirmed";
    }
  | {
      kind: "closed";
    };
/**
 * What the person does. Carries the words and the passphrase in, never out: no `Debug`, no `Serialize`.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RestoreAction".
 */
export type RestoreAction =
  | {
      kind: "open";
    }
  | {
      kind: "chooseWords";
    }
  | {
      kind: "chooseNoKey";
    }
  | {
      kind: "back";
    }
  | {
      kind: "submitWords";
      words: string[];
    }
  | {
      kind: "submitFile";
      passphrase: string;
    }
  | {
      kind: "cancelNotice";
    }
  | {
      kind: "continue";
    }
  | {
      id: string;
      kind: "select";
    }
  | {
      kind: "restore";
    }
  | {
      kind: "confirmGoBack";
    }
  | {
      kind: "cancelGoBack";
    }
  | {
      kind: "stop";
    }
  | {
      kind: "tryAgain";
    }
  | {
      kind: "continueWithoutRestore";
    }
  | {
      kind: "restart";
    }
  | {
      kind: "close";
    };
/**
 * What the file picker found. The text stays in the session.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RestoreFileResult".
 */
export type RestoreFileResult =
  | {
      kind: "chosen";
      name: string;
      view: View;
    }
  | {
      kind: "cancelled";
    }
  | {
      kind: "unreadable";
    }
  | {
      kind: "off";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RowKind".
 */
export type RowKind = ("openable" | "unreadable") | "newer";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Step".
 */
export type Step =
  | {
      kind: "choose";
    }
  | {
      kind: "words";
    }
  | {
      kind: "filePassphrase";
    }
  | {
      kind: "signOutNotice";
    }
  | {
      kind: "working";
    }
  | {
      kind: "noKey";
    }
  | {
      kind: "locked";
      untilMs: number;
    }
  | {
      kind: "noBackups";
    }
  | {
      kind: "picker";
    }
  | {
      kind: "checking";
    }
  | {
      doneBytes: number;
      kind: "downloading";
      totalBytes: number;
    }
  | {
      kind: "confirmGoBack";
    }
  | {
      kind: "ready";
    }
  | {
      failure: FailureKind;
      kind: "failed";
    };
/**
 * The built-in routines, as the UI names them.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RoutineKind".
 */
export type RoutineKind =
  | ("dailyBrief" | "focusTime" | "eodRecap" | "weeklyDigest" | "replyPriorities" | "meetingPrep")
  | "custom";
/**
 * Why a due routine did not run (#1273), from core's `api::routine_runs::SkipReason`. The words are the
 * UI's (`skipReasonText`), as the Mac's are.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SkipView".
 */
export type SkipView =
  | {
      reason: "spendCap";
      resetAtUnixMs: number;
    }
  | {
      provider: string;
      reason: "budgetSpent";
    }
  | {
      failures: ProviderFailureReason[];
      reason: "noModelAnswered";
    }
  | {
      detail: string;
      reason: "lastRunUnreadable";
    }
  | {
      detail: string;
      reason: "notSaved";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RunOutcome".
 */
export type RunOutcome = ("success" | "failed" | "rejected") | "pending";
/**
 * What Run now did, for the screen.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RunNowView".
 */
export type RunNowView =
  | {
      count: number;
      outcome: "ran";
      skipped?: SkipView | null;
    }
  | {
      outcome: "recording";
    }
  | {
      outcome: "notRunnable";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SaveFileResult".
 */
export type SaveFileResult =
  | {
      kind: "saved";
      path: string;
      sameDiskAsDatabase: boolean;
    }
  | {
      kind: "cancelled";
    }
  | {
      kind: "failed";
    }
  | {
      kind: "refused";
    };
/**
 * Where the user's own server is.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ServerPlace".
 */
export type ServerPlace = ("thisComputer" | "public") | "privateNetwork";
/**
 * Why the user's own server can't be used, or its models can't be listed.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ServerProblem".
 */
export type ServerProblem =
  | ("becamePublic" | "unreachable")
  | "invalid"
  | "hasCredentials"
  | "needsHttps"
  | "notFound"
  | "refused"
  | "noModelList";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SetupBegun".
 */
export type SetupBegun =
  | {
      kind: "made";
      words: string[];
    }
  | {
      kind: "passphraseTooShort";
    }
  | {
      kind: "alreadyMade";
    }
  | {
      kind: "keyExists";
    }
  | {
      kind: "failed";
    }
  | {
      kind: "refused";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SetupRefusal".
 */
export type SetupRefusal =
  | ("twoKeysFound" | "recording" | "lowDisk" | "openElsewhere" | "failedBefore" | "other")
  | "keychainUnavailable"
  | "notAvailable";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SetupScope".
 */
export type SetupScope = "launch" | "settings";
/**
 * What a `SkinLine` reports, for the callers that act on it.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SkinLineKind".
 */
export type SkinLineKind = "note" | "placed" | "local_only";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SpeedCheckResult".
 */
export type SpeedCheckResult =
  | {
      kind: "done";
      report: SpeedCheckView;
    }
  | {
      kind: "recording";
    }
  | {
      kind: "draining";
    }
  | {
      kind: "cancelled";
    }
  | {
      kind: "noStore";
    }
  | {
      kind: "failed";
    };
/**
 * What the user does to a step: core's `StepAction`, with a schema.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "StepActionInput".
 */
export type StepActionInput =
  | {
      action: "done";
    }
  | {
      action: "reopen";
    }
  | {
      action: "dismiss";
      reason: string;
    }
  | {
      action: "confirm";
      confirmed: boolean;
    }
  | {
      action: "note";
      text: string;
    }
  | {
      action: "edit";
      dueDate?: string | null;
      text: string;
    };
/**
 * What the summary line leads with.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SummaryLeadView".
 */
export type SummaryLeadView =
  | {
      date: string;
      kind: "date";
      label: string;
    }
  | {
      dueDate?: string | null;
      kind: "step";
      text: string;
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SyncState".
 */
export type SyncState =
  | "notConfigured"
  | "notSignedIn"
  | "signingIn"
  | "waitingForApproval"
  | "waitingForGroupKey"
  | "ready"
  | "error";
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TickProblemKind".
 */
export type TickProblemKind = "paused" | "failed" | "noStore";
/**
 * One thing a page shows a topic chip for.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicLookup".
 */
export type TopicLookup =
  | {
      id: number;
      kind: "meeting";
    }
  | {
      id: string;
      kind: "event";
      title: string;
    };
/**
 * What a finished meeting with no transcript says on its page, from the markers next to
 * its audio. `None` when neither marker is there (never run, or interrupted).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TranscriptionNotice".
 */
export type TranscriptionNotice =
  | {
      kind: "failed";
      message: string;
    }
  | {
      kind: "no_speech";
    };
/**
 * Settings → General's "Check for Updates", as the Mac's shows it.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "UpdateCheck".
 */
export type UpdateCheck =
  | {
      state: "idle";
    }
  | {
      state: "checking";
    }
  | {
      state: "upToDate";
      version: string;
    }
  | {
      state: "downloading";
      version: string;
    }
  | {
      state: "ready";
      version: string;
    }
  | {
      state: "failed";
    };
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "UseKeyResult".
 */
export type UseKeyResult =
  | ("wrongPassphrase" | "notARecoveryFile" | "badWords" | "noFileChosen")
  | "opened"
  | "keyRejected"
  | "failed";
/**
 * `window_ask`'s answer. The answer itself arrives on the channel as `ChatEvent`s.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "WindowAskReply".
 */
export type WindowAskReply =
  | {
      destination: DestinationView;
      kind: "started";
      requestId: number;
      truncated: boolean;
    }
  | {
      kind: "stale";
      requestId: number;
    }
  | {
      destination: DestinationView;
      kind: "destination_changed";
      requestId: number;
    };
/**
 * The workspace's phase, matching core's `WorkspaceState`.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "WorkspacePhase".
 */
export type WorkspacePhase = "before" | "during" | "after" | "cancelled";

/**
 * Generated from apps/windows/src-tauri's command DTOs. Do not edit; run `cargo run --example gen-schema`.
 */
export interface WhimbrelDtos {}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ActionItemView".
 */
export interface ActionItemView {
  completed: boolean;
  id: number;
  /**
   * "generated" (from the summary) or "user".
   */
  source: string;
  text: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "AiSettings".
 */
export interface AiSettings {
  /**
   * Each paid provider's monthly budget.
   */
  budgets: ProviderBudgetView[];
  /**
   * The key of the user's own server, masked; `None` when unset.
   */
  customServerKey?: string | null;
  /**
   * The Brave Search key the skin maker finds images with, masked; `None` when unset.
   */
  imageSearchKey?: string | null;
  keys: ProviderKey[];
  /**
   * Hosted providers whose chosen model they said they don't have, with the default that
   * answers meanwhile (`api::model_defaults`). The choice itself is kept.
   */
  modelWarnings: ModelWarning[];
  /**
   * The Ollama model the user chose isn't installed: what stands in meanwhile (Mac #581).
   */
  ollamaWarning?: OllamaWarning | null;
  prompts: PromptText[];
  providers: ProviderInfoView[];
  routing: RoutingSettings;
  spend?: SpendView | null;
  /**
   * Extra instructions for every summary (`summary.customPromptInstructions`).
   */
  summaryInstructions: string;
  usage?: UsageView | null;
}
/**
 * A paid provider's monthly budget (Settings → AI); `None` is no budget.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ProviderBudgetView".
 */
export interface ProviderBudgetView {
  cents?: number | null;
  provider: Provider;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ProviderKey".
 */
export interface ProviderKey {
  /**
   * The key with all but its last four characters hidden; `None` when unset.
   */
  masked?: string | null;
  provider: Provider;
  /**
   * Whether this key syncs to the account's other devices (off unless turned on).
   */
  syncEnabled: boolean;
}
/**
 * "{model} isn't available to your {provider} key; using {using} for now."
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ModelWarning".
 */
export interface ModelWarning {
  model: string;
  provider: Provider;
  using: string;
}
/**
 * "{model} isn't installed. Whimbrel is using {fallback} until you install it or choose another model."
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "OllamaWarning".
 */
export interface OllamaWarning {
  fallback: string;
  model: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PromptText".
 */
export interface PromptText {
  surface: PromptSurface;
  text: string;
}
/**
 * One row of the key on-ramp table (core/api::providers): where to get a key, its data
 * policy, what a key looks like, and the dated data-terms note where a free tier may
 * use prompts.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ProviderInfoView".
 */
export interface ProviderInfoView {
  /**
   * The light-tier model; empty where the user picks it (OpenRouter) or there is none.
   */
  cheapModel: string;
  dataTerms?: DataTermsView | null;
  id: Provider;
  keyPageUrl?: string | null;
  keyPrefix?: string | null;
  name: string;
  policyUrl?: string | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DataTermsView".
 */
export interface DataTermsView {
  /**
   * ISO date the policy page was last read.
   */
  checked: string;
  text: string;
}
/**
 * Provider choice, default models and governance, as the Settings UI edits them.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RoutingSettings".
 */
export interface RoutingSettings {
  anthropicModel: string;
  /**
   * Light tasks (titles, topic names, profile suggestions) use the cheapest model the
   * user has. On by default, matching core.
   */
  cheapFirst: boolean;
  /**
   * The user's own server: its address, and the model it runs. Device-local.
   */
  customBaseUrl: string;
  /**
   * The server's context window in tokens, as the user set it; `None` leaves it to what the server reports (core
   * `RoutingConfig::custom_context_tokens`). Device-local.
   */
  customContextTokens?: number | null;
  customModel: string;
  globalDailyCapCents?: number | null;
  /**
   * The user says their Google AI Studio key's project has billing on, so Gemini may get
   * Gmail and Calendar text (Google may train on the free tier). Off by default.
   */
  googleAiBillingConfirmed: boolean;
  googleModel: string;
  /**
   * A model server on the user's private network or Tailscale counts as local, so local-only mode and excluded
   * clients allow it (`llm::set_lan_server_is_local`). On until turned off.
   */
  lanServerIsLocal: boolean;
  /**
   * FR-CHAT-5 local-only mode: Ollama only, whatever else is configured.
   */
  localOnly: boolean;
  ollamaModel: string;
  openaiModel: string;
  /**
   * The OpenRouter pick, also the model light tasks use there. Empty means none yet:
   * core then leaves OpenRouter out of every chain, because their catalogue changes
   * weekly and there is no fallback model to substitute.
   */
  openrouterModel: string;
  preferredProvider: Provider;
  /**
   * Gmail and Calendar text may go to the user's own server at a public address, or to an Ollama
   * cloud model. Off by default. A server on this PC, a private network or Tailscale doesn't need
   * it (`llm::limited_use`). Windows only talks to Ollama on 127.0.0.1.
   */
  remoteOllamaGoogleData: boolean;
  /**
   * Whether Ollama is a link in the chain at all; ignored in local-only mode. On by default.
   */
  useLocalModel: boolean;
  /**
   * `None` = the built-in default cap; `Some(0)` = no cap (Mac semantics).
   */
  userDailyCapCents?: number | null;
  /**
   * The Whimbrel AI pick, one of `whimbrel_ai::MODELS`. Device-local (not synced), as on the Mac.
   */
  whimbrelModel: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SpendView".
 */
export interface SpendView {
  globalCents: number;
  userCents: number;
}
/**
 * Spend in cents for the Model usage section (core/api::usage::totals), UTC days.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "UsageView".
 */
export interface UsageView {
  byProvider: ProviderSpendView[];
  last30DaysCents: number;
  /**
   * This UTC month's spend per provider, including the user's other computers (budgets).
   */
  monthByProvider: ProviderSpendView[];
  monthToDateCents: number;
  todayCents: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ProviderSpendView".
 */
export interface ProviderSpendView {
  cents: number;
  provider: string;
}
/**
 * What the alert window shows.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "AlertView".
 */
export interface AlertView {
  /**
   * Whether the countdown runs (Settings → Meetings → start recording automatically).
   */
  autoStart: boolean;
  countdownSeconds: number;
  meeting?: DetectedMeeting | null;
}
/**
 * A meeting Whimbrel is offering to record: a call it noticed, or a calendar event whose
 * lead window has opened (M3.3 Task 7).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DetectedMeeting".
 */
export interface DetectedMeeting {
  appId: string;
  /**
   * A calendar meeting's invitees, which become the expected speaker count.
   */
  attendees: string[];
  /**
   * `detected-<app>-<epoch seconds>` from core's debounce, or the calendar event's id.
   */
  id: string;
  /**
   * When the alert appeared, for its countdown.
   */
  promptedUnixMs: number;
  /**
   * The process tree to record, or 0 for a calendar meeting with no app in sight.
   */
  rootPid: number;
  /**
   * "detected" or "calendar": which trigger the meeting row gets.
   */
  source: string;
  /**
   * A calendar meeting's own start, so the row spans the event, not the moment Accept
   * was pressed.
   */
  startUnixMs?: number | null;
  /**
   * "Zoom", "Google Meet", or the event's title.
   */
  title: string;
}
/**
 * What Settings → About shows.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "AppStatus".
 */
export interface AppStatus {
  dataDir: string;
  /**
   * This device's sync id (base64 public key), if the identity loaded.
   */
  deviceId?: string | null;
  embeddingModelLoaded: boolean;
  startupErrors: string[];
  storeOpen: boolean;
  storeQueueWait?: QueueWaitStats | null;
  version: string;
}
/**
 * How long jobs waited for the store, over the last 4,096 jobs.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "QueueWaitStats".
 */
export interface QueueWaitStats {
  /**
   * Jobs run since launch.
   */
  jobs: number;
  maxMs: number;
  p50Ms: number;
  p95Ms: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ApprovalView".
 */
export interface ApprovalView {
  account?: string | null;
  /**
   * The accounts this could be done with, and the one used unless the user picks another.
   */
  accounts: string[];
  /**
   * `None` when the draft could not be read; it can still be rejected.
   */
  action?: ActionView | null;
  /**
   * Why Approve cannot work yet (no account connected), or `None`.
   */
  blocked?: string | null;
  ranAtUnixMs: number;
  routineName: string;
  runId: number;
  /**
   * The routine's own one-line description of the draft.
   */
  summary: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ApproveResult".
 */
export interface ApproveResult {
  /**
   * The list as it is now.
   */
  approvals: ApprovalView[];
  /**
   * What to tell the user: why it is still waiting, or that someone else already handled it.
   */
  message?: string | null;
}
/**
 * The audio level meter's reading, 0 to 1 for each source. Read, drawn and thrown away.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "AudioLevel".
 */
export interface AudioLevel {
  /**
   * The microphone.
   */
  mic: number;
  /**
   * What the meeting app and the PC play.
   */
  system: number;
}
/**
 * Every fact the Backups card turns into words.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BackupCardView".
 */
export interface BackupCardView {
  busyElsewhere: boolean;
  enabled: boolean;
  failuresInRow: number;
  groupKeyPresent: boolean;
  health: BackupHealthView;
  keyConfirmed: boolean;
  lastFailureCode?: string | null;
  /**
   * For "Copy details". The library's own words: never a token or a key.
   */
  lastFailureMessage?: string | null;
  lastVerifiedMs?: number | null;
  nowMs: number;
  run: BackupRunView;
  status?: BackupStatusView | null;
  /**
   * The last status call failed (its code). With a `status` it is a stale answer.
   */
  statusFailureCode?: string | null;
  testRestore: BackupTestView & {
    [k: string]: unknown;
  };
  wait?: BackupWaitView | null;
}
/**
 * What the card reads from `/v1/backup/status`: only the fields it has words for.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BackupStatusView".
 */
export interface BackupStatusView {
  /**
   * `full`, `restore_only` or `none`, as the server said it.
   */
  access: string;
  available: boolean;
  bytesStored: number;
  eligible: boolean;
  hardCapBytes: number;
  hardCapReached: boolean;
  message?: string | null;
  reason?: string | null;
  reconfirmNeeded: boolean;
  recoveryKeyExists: boolean;
  restorableUntil?: number | null;
  softCapBytes: number;
  softCapReached: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BannerView".
 */
export interface BannerView {
  /**
   * "Start fresh with this library" can be offered: sync is set up and the library is open.
   */
  canStartFresh: boolean;
  /**
   * The last action did not work (the screen has its own words for it).
   */
  failed: boolean;
  /**
   * A meeting is recording: the restart waits ("Finish the recording to restart.").
   */
  recording: boolean;
  shown: Shown;
  /**
   * Why the last "Start fresh" did not finish.
   */
  startFreshProblem?: Problem2 | null;
}
/**
 * Today's Daily Brief as the recap: the routine's own summary, from this PC or a synced device
 * (docs/superpowers/plans/2026-10-17-today-recap-daily-brief-windows.md).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BriefRecap".
 */
export interface BriefRecap {
  /**
   * The device that ran it, when that is not this PC.
   */
  from?: DeviceTag | null;
  ranAtUnixMs: number;
  summary: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DeviceTag".
 */
export interface DeviceTag {
  deviceId: string;
  label: string;
  thisDevice: boolean;
}
/**
 * One notice as the popup shows it.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "BudgetNoticeView".
 */
export interface BudgetNoticeView {
  budgetCents: number;
  /**
   * UTC month, "YYYY-MM"; the popup names it in the UI language.
   */
  month: string;
  provider: string;
  spentCents: number;
  /**
   * 80 or 100.
   */
  threshold: number;
}
/**
 * One account Google keeps from the Calendar API (core::connectors::google_error).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CalendarAccessIssue".
 */
export interface CalendarAccessIssue {
  /**
   * `calendar_access_not_granted` (the calendar box was left unticked) or `calendar_access_blocked`.
   */
  code: string;
  email: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CalendarAccounts".
 */
export interface CalendarAccounts {
  /**
   * Accounts Google keeps from the Calendar API: why, per account. An expired sign-in wins, so an
   * account in `sign_in_expired` is never here.
   */
  accessIssues: CalendarAccessIssue[];
  /**
   * Why calendar syncing can't run right now (no Node, connector not staged, sync not
   * configured), or `None` when it can.
   */
  blocked?: string | null;
  emails: string[];
  /**
   * When the last round finished, and why it failed if it did.
   */
  lastSyncedUnixMs?: number | null;
  /**
   * The next one's title and start, for the card's line.
   */
  nextMeeting?: string | null;
  nextStartUnixMs?: number | null;
  /**
   * The accounts that need signing in again: Google's sign-in expired, or the Google client
   * they were signed in with changed (Advanced → your own Google Cloud project).
   */
  signInExpired: string[];
  syncError?: string | null;
  /**
   * Meetings still to come that a prompt could fire for.
   */
  upcoming: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CaptureDetail".
 */
export interface CaptureDetail {
  app: string;
  device: DeviceTag;
  id: number;
  snippet: string;
  /**
   * `uia`, `ocr` (Windows) or `ax` (Mac); `None` for rows older than the field.
   */
  source?: string | null;
  text: string;
  title: string;
  tsUnixMs: number;
  url?: string | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CaptureRow".
 */
export interface CaptureRow {
  app: string;
  device: DeviceTag;
  id: number;
  snippet: string;
  /**
   * `uia`, `ocr` (Windows) or `ax` (Mac); `None` for rows older than the field.
   */
  source?: string | null;
  title: string;
  tsUnixMs: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CaptureSettings".
 */
export interface CaptureSettings {
  excluded: string[];
  /**
   * Sites never captured, normalized (lowercase domains); synced with the Mac.
   */
  excludedSites: string[];
  ocr: OcrLanguages;
  runningApps: RunningApp[];
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "OcrLanguages".
 */
export interface OcrLanguages {
  /**
   * Languages Windows can OCR (installed language packs with OCR).
   */
  available: string[];
  /**
   * Whether the most preferred language has an OCR pack.
   */
  covered: boolean;
  /**
   * The user's preferred languages, most preferred first.
   */
  profile: string[];
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RunningApp".
 */
export interface RunningApp {
  /**
   * The §4.3 identity capture stores (normalized); what an exclusion matches.
   */
  appId: string;
  exe: string;
  title: string;
}
/**
 * What Settings shows about capture.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CaptureStatus".
 */
export interface CaptureStatus {
  enabled: boolean;
  /**
   * Reads skipped because the window is excluded.
   */
  excluded: number;
  lastApp?: string | null;
  lastError?: string | null;
  lastStoredAtMs?: number | null;
  /**
   * How screen-text reading (OCR) last went wrong: "unavailable" (it could not start this session) or "failed" (a window's picture could not be read). Cleared when an OCR read works again.
   */
  ocrProblem?: string | null;
  /**
   * When `ocr_problem` was recorded (unix ms).
   */
  ocrProblemAtUnixMs?: number | null;
  ocrRuns: number;
  /**
   * Why capture is paused right now, if it is.
   */
  paused?: string | null;
  /**
   * When a timed pause ends (unix ms). Set only while one runs; `enabled` stays true during it.
   */
  resumeAtUnixMs?: number | null;
  /**
   * False if the service could not start (see `last_error`).
   */
  running: boolean;
  /**
   * Reads that produced new stored items.
   */
  stored: number;
  /**
   * Reads skipped as near-identical to the window's last stored text.
   */
  unchanged: number;
}
/**
 * One item the answer may cite. The UI matches a citation to it by `item`. A saved
 * exchange stores the entries it cited in this shape.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ContextEntry".
 */
export interface ContextEntry {
  item: ContextItemRef & {
    [k: string]: unknown;
  };
  label: string;
  /**
   * Where clicking the citation goes; `None` for routine runs and threads, which have
   * no Library view yet.
   */
  open?: LibraryTarget | null;
  tsUnixMs?: number | null;
}
/**
 * The date range retrieval used: the filter's own, or a day question's window. A side is null when left open.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "UsedRangeView".
 */
export interface UsedRangeView {
  /**
   * Exclusive.
   */
  endUnixMs?: number | null;
  /**
   * Inclusive.
   */
  startUnixMs?: number | null;
}
/**
 * One item the model was given, by its number in the prompt.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NumberedSourceView".
 */
export interface NumberedSourceView {
  card: FoundCard;
  n: number;
  /**
   * The row could not be read just now (a database error). Not the same as gone: `card.found` is false either
   * way, but an unreadable source may well exist, so the page must not say it is no longer on this PC.
   */
  unreadable?: boolean;
}
/**
 * One result or source, read from its live row. Keys that do not apply are null.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FoundCard".
 */
export interface FoundCard {
  /**
   * Captures and episodes: the app, as stored.
   */
  app?: string | null;
  device?: DeviceTag | null;
  /**
   * False when the row is gone from this PC: no title, no text.
   */
  found: boolean;
  id: number;
  /**
   * `capture`, `transcript`, `snapshot` (a slide), `thread`, `episode`, `routine_run`, `meeting` or `note`.
   */
  kind: string;
  /**
   * Transcript lines, slides and meetings.
   */
  meetingId?: number | null;
  meetingStartUnixMs?: number | null;
  meetingTitle?: string | null;
  /**
   * A note: its own id, to open it by.
   */
  noteId?: string | null;
  /**
   * An email thread's last sender.
   */
  sender?: string | null;
  /**
   * A transcript line's speaker, as the meeting names it.
   */
  speaker?: string | null;
  speakerIsGuess?: boolean | null;
  /**
   * A transcript line's offset into its meeting, in centiseconds.
   */
  startCs?: number | null;
  /**
   * The stored text, cut to length. Never a model's wording.
   */
  text?: string | null;
  title: string;
  tsUnixMs?: number | null;
  /**
   * Why a transcript line matched a person: `speaker` or `attendee`.
   */
  via?: string | null;
}
/**
 * One message in a skin's chat, stored as `chat.json` in the skin's folder in the Mac's shape.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ChatLine".
 */
export interface ChatLine {
  /**
   * Seconds since 2001-01-01 UTC, as Swift's `JSONEncoder` writes a `Date`.
   */
  date: number;
  /**
   * `"user"` or `"whimbrel"`.
   */
  role: string;
  text: string;
}
/**
 * The Ask composer's "X¢ / cap¢ today". Spend is the anonymous identity's, which is
 * what the user cap gates.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ChatSpend".
 */
export interface ChatSpend {
  /**
   * `None`: no cap (the setting is 0).
   */
  capCents?: number | null;
  userCents: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CitedPointerInput".
 */
export interface CitedPointerInput {
  id: number;
  kind: string;
  n: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ClientThreadDetailView".
 */
export interface ClientThreadDetailView {
  owedToYou: ThreadItemView[];
  row: ThreadRowView;
  youOwe: ThreadItemView[];
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ThreadItemView".
 */
export interface ThreadItemView {
  askedAtUnixMs: number;
  /**
   * `mine` or `owed`.
   */
  direction: string;
  dueDate?: string | null;
  dueState: DueStateView;
  /**
   * Pass to `topic_step_action`.
   */
  key: string;
  open?: LibraryTarget | null;
  sourceKind: string;
  sourceTitle: string;
  text: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ThreadRowView".
 */
export interface ThreadRowView {
  dueDate?: string | null;
  excluded: boolean;
  /**
   * customer, product, project or subject.
   */
  kind?: string | null;
  lastActivityUnixMs?: number | null;
  lastContactUnixMs?: number | null;
  /**
   * Oldest first.
   */
  marks: ThreadMarkView[];
  nextMeeting?: ThreadMeetingView | null;
  overdue: number;
  owedToYou: number;
  quietDays?: number | null;
  quietHereOnly: boolean;
  status: ThreadStatusView;
  toReview: number;
  topic: TopicRefView;
  youOwe: number;
}
/**
 * Everything of one kind on one local day.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ThreadMarkView".
 */
export interface ThreadMarkView {
  atUnixMs: number;
  count: number;
  /**
   * `YYYY-MM-DD`, local.
   */
  day: string;
  kind: MarkKindView;
  noteId?: string | null;
  open?: LibraryTarget | null;
  title: string;
  /**
   * Due marks only.
   */
  tone?: DueStateView | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ThreadMeetingView".
 */
export interface ThreadMeetingView {
  eventId?: string | null;
  startUnixMs: number;
  title: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicRefView".
 */
export interface TopicRefView {
  key: string;
  name: string;
  topicId: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ClientThreadsView".
 */
export interface ClientThreadsView {
  /**
   * 0 is the first-use state.
   */
  namedTopics: number;
  /**
   * Already in order.
   */
  rows: ThreadRowView[];
}
/**
 * What a compaction did, for Settings.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CompactView".
 */
export interface CompactView {
  fileBytesAfter: number;
  fileBytesBefore: number;
  /**
   * For `"not_enough_disk"`: the free space the rewrite needs.
   */
  needBytes?: number | null;
  ran: boolean;
  /**
   * `"ran"`, `"not_worth_it"`, `"not_enough_disk"` or `"recording"` (a recording is starting or running).
   */
  reason: string;
  /**
   * It ran, but another reader kept the last checkpoint from finishing, so the freed space
   * reaches the disk a little later.
   */
  spacePending: boolean;
}
/**
 * What "Compress all" did.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CompressView".
 */
export interface CompressView {
  compressed: number;
  /**
   * Why the first of those failed.
   */
  error?: string | null;
  /**
   * Meetings left as they were, recordings intact.
   */
  failed: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ConversationListRow".
 */
export interface ConversationListRow {
  id: number;
  latestAnswerLine?: string | null;
  starred: boolean;
  title: string;
  topic?: TopicRefView | null;
  updatedAtUnixMs: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ConversationPageView".
 */
export interface ConversationPageView {
  citedTopics: TopicRefView[];
  conversation: SourcedConversationView;
  localOnly: boolean[];
  scope: ConversationScopeView;
  scopeMeetingStartUnixMs?: number | null;
  scopeMeetingTitle?: string | null;
  scopeTopicName?: string | null;
  topic?: TopicRefView | null;
  topicSetByUser: boolean;
  topics: TopicRefView[];
}
/**
 * A saved conversation with its cited sources read from the live rows now.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SourcedConversationView".
 */
export interface SourcedConversationView {
  exchanges: SourcedExchangeView[];
  id: number;
  starred: boolean;
  title: string;
}
/**
 * One saved exchange. `legacy` ones were saved before numbered sources: they carry `citations` (what the old Ask
 * saved) and no `sources`.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SourcedExchangeView".
 */
export interface SourcedExchangeView {
  answer: string;
  answeredLocally?: boolean | null;
  citations: ContextEntry[];
  /**
   * The numbers the saved answer cited (the `n` of each source): the page draws a mark for `[n]` only for these.
   */
  cited: number[];
  createdAtUnixMs: number;
  leftOut?: number | null;
  legacy: boolean;
  model?: string | null;
  /**
   * The provider that answered, an id such as `anthropic`.
   */
  provider?: string | null;
  query: string;
  sources: SavedSourceView[];
}
/**
 * One source a saved answer cited.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SavedSourceView".
 */
export interface SavedSourceView {
  card: FoundCard;
  n: number;
  /**
   * The card could not be read just now (a database error): not a deleted row, so never "no longer on this PC".
   */
  unreadable?: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ConversationRow".
 */
export interface ConversationRow {
  id: number;
  starred: boolean;
  title: string;
  updatedAtUnixMs: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ConversationTopicView".
 */
export interface ConversationTopicView {
  setByUser: boolean;
  topic?: TopicRefView | null;
}
/**
 * A saved conversation.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ConversationView".
 */
export interface ConversationView {
  exchanges: ExchangeView[];
  id: number;
  starred: boolean;
  title: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ExchangeView".
 */
export interface ExchangeView {
  answer: string;
  /**
   * The entries the answer cited, as saved. Empty for exchanges saved before
   * citations were stored.
   */
  citations: ContextEntry[];
  createdAtUnixMs: number;
  /**
   * The model that answered; `None` for exchanges saved before it was stored.
   */
  model?: string | null;
  query: string;
}
/**
 * The person's own part of a custom routine, as `Routine::custom` carries it.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "CustomRoutine".
 */
export interface CustomRoutine {
  cadence: CustomCadence;
  instructions: string;
  notify: boolean;
  /**
   * May propose an email draft. It waits in Pending Approvals, the person opens it in Gmail and
   * sends it themselves; Whimbrel never sends it and saves nothing to Gmail.
   */
  propose_gmail_draft: boolean;
  sources: CustomSource[];
  uid: string;
  updated_at_unix_ms: number;
  window: CustomWindow;
}
/**
 * What the confirmation shows.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DeleteEverythingPreview".
 */
export interface DeleteEverythingPreview {
  dataBytes: number;
  /**
   * The data folder; everything in it goes, the logs too, except the models and the settings file.
   */
  dataFolder: string;
  /**
   * The meeting being recorded or processed, which Delete everything ends first, if any.
   */
  endsMeeting?: string | null;
  /**
   * The connected Google accounts (Calendar and Gmail), which stay connected; `None` when they
   * can't be listed (the app runs without its database, or the database couldn't list them).
   */
  googleAccounts?: string[] | null;
  snapshotsBytes: number;
  /**
   * The slide-image folder, when it is outside the data folder and holds meetings Whimbrel made.
   */
  snapshotsFolder?: string | null;
  /**
   * Why the slide-image folder is left alone, if it is (a link, or a user folder).
   */
  snapshotsRefused?: string | null;
  /**
   * The memory database is open: an unlisted `google_accounts` means the list failed, not
   * that Whimbrel runs without its database.
   */
  storeOpen: boolean;
  /**
   * Sync is on: the dialog offers to delete the sync account too.
   */
  syncOn: boolean;
  /**
   * A sync sign-in is stored in Credential Manager (on or not, Ready or not). It stays unless
   * the sync account is deleted too.
   */
  syncSignedIn: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DeviceCount".
 */
export interface DeviceCount {
  captures: number;
  device: DeviceTag;
  /**
   * The newest capture today; `None` when the device captured nothing today.
   */
  lastTsUnixMs?: number | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DeviceView".
 */
export interface DeviceView {
  /**
   * Short code both devices show while approving (`None` for an unparseable key).
   */
  comparisonCode?: string | null;
  enrolledAtUnixMs: number;
  /**
   * The Worker's device id (what approve / revoke take).
   */
  id: string;
  /**
   * When the device last synced (`None` when the relay does not say).
   */
  lastSeenUnixMs?: number | null;
  name?: string | null;
  platform?: string | null;
  /**
   * The device's public key, which is its `device_id` on timeline rows.
   */
  publicKey: string;
  /**
   * `pending`, `approved` or `revoked`.
   */
  status: string;
  thisDevice: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "DownloadView".
 */
export interface DownloadView {
  cancelled: boolean;
  done: boolean;
  error?: string | null;
  fraction: number;
  jobId: string;
  status: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "EncryptionCardView".
 */
export interface EncryptionCardView {
  badge: CardBadge;
  /**
   * The deferred backup cleanup runs: every note button is off meanwhile.
   */
  cleanupRunning: boolean;
  fastSearch: FastSearchView;
  notes: NoteRow[];
  /**
   * Encrypt finished in Settings and the migration waits for the next launch.
   */
  pendingNextLaunch: boolean;
  /**
   * `<db>.plain.bak` exists and the `PlainBackupKept` note is not showing.
   */
  plainBackupPresent: boolean;
  /**
   * Faster search and the speed check (hidden without the memory database).
   */
  showsStoreTools: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FastSearchView".
 */
export interface FastSearchView {
  available: boolean;
  enabled: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteRow".
 */
export interface NoteRow {
  /**
   * The note's only button, if it has one.
   */
  action?: NoteAction | null;
  note: NoteView;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "EpisodeRow".
 */
export interface EpisodeRow {
  app: string;
  /**
   * Its app is in this PC's hidden-apps list.
   */
  appHidden: boolean;
  device: DeviceTag;
  endTsUnixMs: number;
  /**
   * Hidden on its own (synced across devices by episode identity).
   */
  hidden: boolean;
  id: number;
  itemCount: number;
  /**
   * The core's summary state, e.g. `pending` or `summarize_failed`.
   */
  status: string;
  summary?: string | null;
  title?: string | null;
  tsUnixMs: number;
}
/**
 * One cited source under a draft this PC made: its title and, when known, its date.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Evidence".
 */
export interface Evidence {
  label: string;
  tsUnixMs?: number | null;
}
/**
 * One learned fact: a single line, with the meeting it was suggested from when it came from a
 * suggestion.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Fact".
 */
export interface Fact {
  id: string;
  sourceMeetingId?: number | null;
  text: string;
}
/**
 * What Send feedback did with the diagnostics bundle, for the About card.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FeedbackResult".
 */
export interface FeedbackResult {
  /**
   * Why there is no bundle, when making it failed.
   */
  bundleError?: string | null;
  /**
   * Where the bundle was saved, for the user to attach.
   */
  bundlePath?: string | null;
}
/**
 * The filters the page holds: dates (`[start, end)` in unix ms), one app, one person. Leave a filter out (null) to
 * leave it off. A filter that could widen a search is refused, not read as no filter: an unknown key, an app or
 * person that is present but blank, a person key with no person, or a range whose start is not before its end.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FindFilterInput".
 */
export interface FindFilterInput {
  /**
   * The app's id, as captures store it.
   */
  app?: string | null;
  /**
   * Exclusive.
   */
  endUnixMs?: number | null;
  /**
   * The person's name, as the People filter offers it.
   */
  person?: string | null;
  personKey?: string | null;
  /**
   * Inclusive.
   */
  startUnixMs?: number | null;
}
/**
 * What Whimbrel keeps on this PC, by part, in bytes.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Footprint".
 */
export interface Footprint {
  /**
   * The database file with its write-ahead log.
   */
  database: number;
  /**
   * Speech and embedding models.
   */
  models: number;
  /**
   * Everything else in the data folder: logs, skins, snapshots, diagnostics.
   */
  other: number;
  /**
   * Meeting recordings and transcripts.
   */
  recordings: number;
  total: number;
}
/**
 * What a delete did, from core's fresh listing at that moment.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ForeignFilesDeleted".
 */
export interface ForeignFilesDeleted {
  /**
   * Names that matched but could not be removed.
   */
  failed: string[];
  removed: number;
  removedBytes: number;
}
/**
 * What the card shows: nothing at all while `count` is 0.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ForeignFilesView".
 */
export interface ForeignFilesView {
  bytes: number;
  count: number;
}
/**
 * One page of results.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FoundPage".
 */
export interface FoundPage {
  /**
   * A list hit its pool: more may exist beyond the candidates.
   */
  capped: boolean;
  /**
   * Candidates per kind, and `mentions`.
   */
  counts: {
    [k: string]: number;
  };
  /**
   * Meaning search ran while new rows still wait for their embedding: the same words can find more soon. The page searches
   * again then and replaces these results.
   */
  meaningCatchingUp: boolean;
  /**
   * With a person: captures that mention them, listed apart.
   */
  mentions: FoundCard[];
  mentionsTotal: number;
  /**
   * More results follow this page.
   */
  more: boolean;
  results: FoundCard[];
  semanticAvailable: boolean;
  /**
   * The search model is installed and was used.
   */
  semanticUsed: boolean;
  /**
   * How many candidates there are across pages.
   */
  total: number;
}
/**
 * What each Free up space row would free at `days`, for the dialog. `None` hides a row.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "FreeUpOptions".
 */
export interface FreeUpOptions {
  /**
   * The captures' text, about what deleting them frees.
   */
  capturesBytes?: number | null;
  capturesCount?: number | null;
  /**
   * Free space inside the database file.
   */
  compactBytes?: number | null;
  /**
   * Full-quality (WAV) recordings that "Compress all" would compress, whatever their age.
   */
  compressBytes?: number | null;
  days: number;
  /**
   * Audio of meetings older than `days` that can go (every part transcribed).
   */
  recordingsBytes?: number | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "GeneralSettings".
 */
export interface GeneralSettings {
  /**
   * Windows starts Whimbrel at sign-in (the `Run` entry exists).
   */
  autostart: boolean;
  /**
   * False in debug builds, where the toggle is read-only.
   */
  autostartAvailable: boolean;
  /**
   * "Send anonymous install counts". On unless turned off.
   */
  installCounts: boolean;
  /**
   * A new install that has not seen the notice with the switch yet.
   */
  installCountsNotice: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "GmailAccount".
 */
export interface GmailAccount {
  email: string;
  /**
   * When Whimbrel last read this account's mail, and why the last round failed if it did.
   */
  lastReadUnixMs?: number | null;
  /**
   * The stored grant can no longer send: its tokens are gone, or Google did not grant the
   * permission to send. Connecting the same address again fixes it.
   */
  needsReconnect: boolean;
  readError?: string | null;
  /**
   * Google granted sending but not reading (the app's own client since 2026-11-12), so
   * Whimbrel does not read this account's mail. Reading needs the user's own Google project.
   */
  sendOnly: boolean;
  /**
   * Google's sign-in for this account expired, or the Google client it was signed in with
   * changed: only "Sign in again" fixes it.
   */
  signInExpired: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "GmailAccounts".
 */
export interface GmailAccounts {
  accounts: GmailAccount[];
  /**
   * Why Gmail can't be connected right now (no Google client, no Node, connector not staged), or `None`.
   */
  blocked?: string | null;
}
/**
 * What Settings shows about the custom Google client. The secret never leaves Credential Manager.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "GoogleClientStatus".
 */
export interface GoogleClientStatus {
  /**
   * The saved client's ID, or `None` when Gmail and Calendar use the app's own client.
   */
  clientId?: string | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "HostOption".
 */
export interface HostOption {
  /**
   * The device's public key: what the choice is stored as.
   */
  id: string;
  label: string;
}
/**
 * The "Routines run on" picker.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "HostView".
 */
export interface HostView {
  caption?: string | null;
  /**
   * The approved devices to choose from, this PC first.
   */
  options: HostOption[];
  /**
   * What is stored; empty means any device. A choice that is no longer an approved device is kept
   * here (it means "any device" to the gate) but not shown as selected.
   */
  primaryDeviceId: string;
  /**
   * What the picker shows as selected: the stored choice if it is still an option, else empty.
   */
  selected: string;
}
/**
 * `hotkey_panel_read`'s answer: the context and destination lines' facts.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "HotkeyPanelRead".
 */
export interface HotkeyPanelRead {
  /**
   * False when the destination's provider can't answer from here (a hosted provider
   * with no key, or local-only with neither Ollama nor the local model), or when that
   * could not be worked out within the read deadline: the panel refuses rather than
   * let another provider answer.
   */
  canAnswer: boolean;
  /**
   * Why it can't, when known: the same reason `window_ask` would fail with.
   */
  cannotAnswer?: ProviderFailureReason | null;
  destination: DestinationView;
  /**
   * Echoed back by `window_ask`; a newer press makes it stale.
   */
  requestId: number;
  window: WindowReadView;
}
/**
 * Whether the shortcut is registered, for Settings.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "HotkeyStatus".
 */
export interface HotkeyStatus {
  /**
   * Why registering failed (Windows' or the parser's text), for Settings to show beside
   * its own sentence. `None` when registered.
   */
  error?: string | null;
  registered: boolean;
  shortcut: string;
}
/**
 * A found or made image waiting for approval (`llm::images::ImageCandidate`). A made one has a
 * `generated:` url, and its bytes wait here until it is approved or rejected.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ImageCandidateView".
 */
export interface ImageCandidateView {
  /**
   * `"web"` or `"generated"`.
   */
  source: string;
  thumbnailUrl: string;
  title: string;
  url: string;
}
/**
 * What one import did, for the line above the Meetings list (the Mac's `ImportSummary`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ImportView".
 */
export interface ImportView {
  /**
   * The files that couldn't be read.
   */
  failed: string[];
  meetings: number;
  notes: number;
  /**
   * Export rows skipped because a meeting recorded here ran at that time.
   */
  overlapping: number;
  /**
   * Already here: the same meeting, or the same note unchanged.
   */
  skipped: number;
  /**
   * How many of the new meetings get a summary now.
   */
  summaryLimit: number;
}
/**
 * A calendar invitee, for the speaker menu.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "InviteeView".
 */
export interface InviteeView {
  email?: string | null;
  name: string;
}
/**
 * What saving a key found out (core/api::hosted_models::validate_key).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "KeyCheckView".
 */
export interface KeyCheckView {
  /**
   * The one line the key row shows.
   */
  message: string;
  models: string[];
  status: KeyCheckStatus;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LanguageSettings".
 */
export interface LanguageSettings {
  /**
   * The Language picker's choice; `""` is Automatic.
   */
  choice: string;
  /**
   * The Language picker's options besides Automatic.
   */
  languages: string[];
  /**
   * Show "Local models may write less well in …": the output isn't English and Ollama does the work.
   */
  localModelNote: boolean;
  /**
   * The tag notes and summaries are written in; `""` is English.
   */
  outputLanguage: string;
  /**
   * What the app shows: the choice, or Windows' language, resolved (`en-US`, `en-GB`, …).
   */
  uiLanguage: string;
  /**
   * "Write notes and summaries in"; `""` is "Same as app language".
   */
  writeIn: string;
  writeInOptions: string[];
}
/**
 * The previous press on the encrypted-file-missing screen, when it did not finish.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LastActionView".
 */
export interface LastActionView {
  /**
   * `restore` or `reset`.
   */
  action: string;
  outcome: FileActionView;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LaunchView".
 */
export interface LaunchView {
  /**
   * The launch is working (not waiting for the user, not finished).
   */
  busy: boolean;
  /**
   * Moves on every screen shown, even the same screen again (a Retry that changed
   * nothing): the webview re-enables its buttons when it changes.
   */
  generation: number;
  stage: LaunchStageView;
  waitingForUser: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MeetingRow".
 */
export interface MeetingRow {
  /**
   * The summary's action items.
   */
  actionItemCount: number;
  /**
   * The invitees on the meeting, not counting you.
   */
  attendeeCount: number;
  device: DeviceTag;
  endUnixMs?: number | null;
  /**
   * The summary's TL;DR is there and not empty.
   */
  hasSummary: boolean;
  id: number;
  status: string;
  title: string;
  /**
   * How it started: "calendar", "detected" or "manual".
   */
  trigger: string;
  tsUnixMs: number;
}
/**
 * A transcript search hit. Transcript segments carry no device of their own.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TranscriptRow".
 */
export interface TranscriptRow {
  id: number;
  meetingId: number;
  meetingTitle: string;
  snippet: string;
  speaker: string;
  /**
   * Offset from the meeting start, in centiseconds.
   */
  startCs: number;
}
/**
 * A slide-text search hit: a snapshot saved during a meeting (local to this device).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SnapshotRow".
 */
export interface SnapshotRow {
  /**
   * The `items` row id, as Ask cites it.
   */
  id: number;
  meetingId: number;
  meetingTitle: string;
  snippet: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LibrarySettings".
 */
export interface LibrarySettings {
  /**
   * Apps whose episodes the Episodes list hides, on this PC only.
   */
  hiddenEpisodeApps: string[];
  showScreenCaptures: boolean;
}
/**
 * One "Questions for you" card.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LiveAlertView".
 */
export interface LiveAlertView {
  /**
   * When it was asked, "m:ss" from the meeting's start.
   */
  askedAt: string;
  asker?: string | null;
  createdAtUnixMs: number;
  /**
   * The draft answer's markdown; model output, rendered without links or images.
   */
  draft?: string | null;
  /**
   * What the draft cites, for an alert this PC made (empty for a peer's).
   */
  evidence: Evidence[];
  id: number;
  quote: string;
  restatement: string;
  /**
   * The draft cites sources this PC can't resolve: another device recorded the meeting.
   */
  sourcesElsewhere: boolean;
}
/**
 * One line of the live transcript, as the meeting page shows it.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LiveTranscriptLine".
 */
export interface LiveTranscriptLine {
  /**
   * Negative, as a meeting Ask citation to this line carries it (`transcript_for_meeting`).
   */
  id: number;
  /**
   * The stored label, "Me" or "Others" (`sentinels.ts` translates it).
   */
  speaker: string;
  /**
   * Centiseconds from the start of the recording.
   */
  startCs: number;
  text: string;
}
/**
 * The live transcript pane: off (the setting), or the lines heard so far.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LiveTranscriptView".
 */
export interface LiveTranscriptView {
  /**
   * True when `lines` holds only what is new since `afterId`; false when it is the whole transcript.
   */
  delta: boolean;
  enabled: boolean;
  /**
   * The whole transcript, or, when `delta` is true, only the lines after the cursor the caller passed.
   */
  lines: LiveTranscriptLine[];
  /**
   * How many lines the whole transcript holds now. A caller whose own count plus a delta does not add up
   * to this missed a change (a trim, a clear) and asks again without a cursor.
   */
  total: number;
}
/**
 * The small local model behind Ask (W-1.3).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LocalModelStatus".
 */
export interface LocalModelStatus {
  /**
   * The helper ships in this build and the PC has the memory and the disk for it.
   */
  canOffer: boolean;
  /**
   * The helper and the model are both here, and every chain ends with it.
   */
  installed: boolean;
}
/**
 * A disk under the warning line.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "LowDisk".
 */
export interface LowDisk {
  freeBytes: number;
  /**
   * The drive, such as `C:\`.
   */
  volume: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "McpClientView".
 */
export interface McpClientView {
  createdUnixMs: number;
  id: number;
  name: string;
  revokedUnixMs?: number | null;
  scopes: string[];
}
/**
 * Returned once, when a client is made. The token is not recoverable afterwards.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "McpNewClient".
 */
export interface McpNewClient {
  id: number;
  token: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "McpServerView".
 */
export interface McpServerView {
  address: string;
  /**
   * The user's switch. It can be on while the server is not running (it failed).
   */
  enabled: boolean;
  error?: string | null;
  /**
   * `stopped`, `running` or `failed`.
   */
  status: string;
}
/**
 * One answered exchange from the page, sent back as history for a follow-up.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MeetingAskExchange".
 */
export interface MeetingAskExchange {
  answer: string;
  /**
   * What the model was asked: a preset's prompt, not its label.
   */
  query: string;
}
/**
 * One recorded meeting's chips that need the store: its Prep chip key and its topic.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MeetingChipsView".
 */
export interface MeetingChipsView {
  meetingId: number;
  prepKey?: string | null;
  topic?: TopicRefView | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MeetingDetail".
 */
export interface MeetingDetail {
  /**
   * The summary's action items.
   */
  actionItemCount: number;
  actionItems: string[];
  /**
   * The invitees on the meeting, not counting you.
   */
  attendeeCount: number;
  attendees: string[];
  decisions: string[];
  device: DeviceTag;
  endUnixMs?: number | null;
  /**
   * The summary's TL;DR is there and not empty.
   */
  hasSummary: boolean;
  id: number;
  notes?: string | null;
  openQuestions: string[];
  status: string;
  summaryTldr?: string | null;
  title: string;
  /**
   * How it started: "calendar", "detected" or "manual".
   */
  trigger: string;
  tsUnixMs: number;
}
/**
 * A moment marked while a meeting recorded ("Mark this moment"), kept on this PC with its meeting.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MeetingMarkerView".
 */
export interface MeetingMarkerView {
  /**
   * Centiseconds from the start of the recording on the clock live transcript lines use; includes paused time.
   */
  atCs: number;
  createdUnixMs: number;
  id: number;
  /**
   * The note line being written when it was marked, if any.
   */
  label?: string | null;
  meetingId: number;
}
/**
 * Which meeting models are on disk.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MeetingModelsStatus".
 */
export interface MeetingModelsStatus {
  dir: string;
  installed: boolean;
  /**
   * Display names of the models still missing.
   */
  missing: string[];
  /**
   * "I have meetings in other languages" (`transcription.multilingual`), device-local.
   */
  multilingual: boolean;
}
/**
 * What the UI and the tray show about meeting recording.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MeetingRecordingView".
 */
export interface MeetingRecordingView {
  /**
   * Why this recording may be missing audio, while it runs.
   */
  degraded?: string | null;
  /**
   * The last meeting whose transcript or summary failed.
   */
  failure?: PipelineFailure | null;
  meetingId?: number | null;
  /**
   * The recording is paused; the state stays `recording`, so a paused meeting is still a recording.
   */
  paused: boolean;
  /**
   * When the running pause began, while paused.
   */
  pausedSinceUnixMs?: number | null;
  /**
   * Time spent paused so far, a running pause included. Recorded time is wall time minus this.
   */
  pausedTotalMs: number;
  /**
   * The meeting being transcribed or summarized right now, if any (M3.3 Task 4).
   */
  processing?: Processing | null;
  /**
   * Resume was asked for and audio has not arrived yet.
   */
  resuming: boolean;
  startedUnixMs?: number | null;
  state: RecordingState;
}
/**
 * A meeting whose pipeline failed, kept until another one runs.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PipelineFailure".
 */
export interface PipelineFailure {
  meetingId: number;
  message: string;
}
/**
 * What the pipeline is doing, for the Meetings tab.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Processing".
 */
export interface Processing {
  label: string;
  meetingId: number;
  stage: Stage;
}
/**
 * Settings → Meetings: how calls are detected and started.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "MeetingSettings".
 */
export interface MeetingSettings {
  /**
   * Start recording when the alert's countdown ends, instead of waiting. Off by default.
   */
  autoStart: boolean;
  /**
   * "Ask if I'm still recording after": 0 is Off, else 1-4 hours. 1 until someone chooses. Kept on this PC.
   */
  checkInHours?: number;
  /**
   * Whether there is a name to listen for (the profile name or an other name). Without one,
   * alerts can't run and the switch shows off. Read-only: ignored when saving.
   */
  hasNames?: boolean;
  /**
   * Watch for calls at all (FR-MTG-2). On by default.
   */
  heuristicDetection: boolean;
  /**
   * Minutes before a calendar meeting the alert appears, 1–10 (FR-MTG-1).
   */
  leadMinutes: number;
  /**
   * "Alert me when someone asks me something". On by default.
   */
  liveQuestionAlerts: boolean;
  /**
   * "Live transcript during meetings". On by default, kept on this PC. Turning it off
   * deletes every live transcript line stored.
   */
  liveTranscript?: boolean;
  /**
   * "Other names people call you", comma-separated, as typed.
   */
  otherNames?: string;
  /**
   * Minutes before a calendar meeting its Meeting Prep brief is made, 5-120. Kept on this PC.
   */
  prepLeadMinutes: number;
  /**
   * "Remember people's voices" (speaker names). On by default, kept on this PC.
   */
  rememberVoices?: boolean;
}
/**
 * One entry of a routine's Model picker.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ModelOptionView".
 */
export interface ModelOptionView {
  label: string;
  /**
   * The `model_pref` value this entry sets.
   */
  value: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ModelStatus".
 */
export interface ModelStatus {
  dir: string;
  /**
   * Every file in core's embedding manifest is on disk.
   */
  installed: boolean;
  /**
   * The running store has the model loaded (it loads on the first search or embed after install).
   */
  loaded: boolean;
}
/**
 * The next meeting Today shows, with its brief when one exists.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NextMeetingView".
 */
export interface NextMeetingView {
  brief?: PrepBriefView | null;
  eventId: string;
  startUnixMs: number;
  title: string;
}
/**
 * A prepared brief, flattened for the card. Claims keep the ids of the sources they rest on.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PrepBriefView".
 */
export interface PrepBriefView {
  attendees: PrepAttendee[];
  generatedAtUnixMs: number;
  openItems: PrepClaim[];
  openQuestions: PrepClaim[];
  sources: PrepSourceView[];
  summary: string;
  summarySources: string[];
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PrepAttendee".
 */
export interface PrepAttendee {
  note: string;
  sources: string[];
  who: string;
}
/**
 * An open item or question and the ids of the sources it rests on.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PrepClaim".
 */
export interface PrepClaim {
  sources: string[];
  text: string;
}
/**
 * A source the brief cites: the id the claims name ("M1", "E2") and what it was.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PrepSourceView".
 */
export interface PrepSourceView {
  id: string;
  /**
   * The meeting on **this** PC the source is, when it provably is one (see `local_meeting`); the
   * chip opens it. Absent for an email, and for a meeting this PC cannot vouch for.
   */
  meetingId?: number | null;
  title: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteTextView".
 */
export interface NoteTextView {
  authorDeviceId: string;
  body: string;
  conflictOf?: string | null;
  createdMs: number;
  editedMs: number;
  id: string;
}
/**
 * The transcript line a note line came from, as the meeting holds it now.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteSourceView".
 */
export interface NoteSourceView {
  /**
   * The id `meeting_transcript_lines` gives that line.
   */
  segmentId: number;
  /**
   * The speaker as shown (a name when one is assigned).
   */
  speaker: string;
  /**
   * Centiseconds from the start of the recording.
   */
  startCs: number;
  /**
   * The line's own stored words, never the model's wording.
   */
  text: string;
}
/**
 * The note's lines with the sources that still hold (redesign only); device-local, never synced.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteSourcesView".
 */
export interface NoteSourcesView {
  actionItems: SourcedActionItemView[];
  decisions: SourcedLineView[];
  openQuestions: SourcedLineView[];
}
/**
 * An action item with the owner and due the model gave and its source, each only when stored and still valid.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SourcedActionItemView".
 */
export interface SourcedActionItemView {
  due?: string | null;
  /**
   * The `ActionItemView` id; null before the items are seeded from the summary.
   */
  itemId?: number | null;
  owner?: string | null;
  source?: NoteSourceView | null;
  text: string;
}
/**
 * A decision or open question, with its source when one still holds.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SourcedLineView".
 */
export interface SourcedLineView {
  source?: NoteSourceView | null;
  text: string;
}
/**
 * A note as a list shows it.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "NoteSummaryView".
 */
export interface NoteSummaryView {
  conflictOf?: string | null;
  createdMs: number;
  editedMs: number;
  id: string;
  preview: string;
  title: string;
  /**
   * None: the note is unfiled.
   */
  topicKeys: string[];
}
/**
 * A meeting the main window should open: `meeting_id` null opens Meetings with nothing
 * selected (the other device's meeting hasn't synced here yet).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "OpenMeetingRequest".
 */
export interface OpenMeetingRequest {
  meetingId?: number | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "OrgCount".
 */
export interface OrgCount {
  count: number;
  /**
   * An email domain.
   */
  org: string;
}
/**
 * The plan as Settings → Sync & Devices draws it.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PlanView".
 */
export interface PlanView {
  /**
   * Billing is open: Upgrade and Manage show only when it is.
   */
  billing: boolean;
  /**
   * `month` or `year`.
   */
  interval?: string | null;
  /**
   * `free` or `cloud` (a Plus plan is `cloud` with `plan_tier` `plus`).
   */
  plan: string;
  /**
   * `cloud` or `plus` on a paid plan; None on free and from an older server.
   */
  planTier?: string | null;
  /**
   * The server sells Plus: the free plan's buttons are the Plus ones, in place of Cloud's.
   */
  plusAvailable: boolean;
  /**
   * False once a Cloud subscription is cancelled ("Cloud ends …"); None on free, or from an older
   * server, which the UI reads as renewing.
   */
  renews?: boolean | null;
  /**
   * When a Cloud plan runs to (it renews unless cancelled).
   */
  untilUnixMs?: number | null;
}
/**
 * The question's state and, while it shows, core's data note.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "PlusAiPromptView".
 */
export interface PlusAiPromptView {
  /**
   * Core's `whimbrel_ai_passthrough` text, while `state` is `show`.
   */
  note?: string | null;
  state: PlusAiPromptState;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ProfileFields".
 */
export interface ProfileFields {
  about: string;
  name: string;
  organization: string;
  role: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ProfileSwitches".
 */
export interface ProfileSwitches {
  enabled: boolean;
  suggestEnabled: boolean;
}
/**
 * Everything the pane shows.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ProfileView".
 */
export interface ProfileView {
  about: string;
  /**
   * The block's length before the cap, for the counter. Above `maxChars`, the rest is not sent.
   */
  composedChars: number;
  /**
   * "Use my profile in summaries and answers".
   */
  enabled: boolean;
  facts: Fact[];
  maxChars: number;
  maxFactChars: number;
  maxFacts: number;
  name: string;
  organization: string;
  /**
   * "What Whimbrel sees": exactly the block sent with a prompt. Empty when the switch is off.
   */
  preview: string;
  role: string;
  /**
   * "Suggest additions from my meetings".
   */
  suggestEnabled: boolean;
  /**
   * Whether the daily job would run now: the suggest switch is on and something is written.
   */
  suggestionsActive: boolean;
}
/**
 * One popup notice.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "QuestionNotice".
 */
export interface QuestionNotice {
  body: string;
  /**
   * `live-alert-<origin>-<source id>`, or `live-alert-more-<origin>-<source meeting>`; a
   * notice with the same id replaces the queued one.
   */
  id: string;
  /**
   * This PC's id for the meeting when it had synced at the time of the pull.
   */
  meetingId?: number | null;
  /**
   * The device that heard it and its own id for the meeting, resolved to this PC's id
   * when the notice is opened.
   */
  origin: string;
  sourceMeetingId: number;
  /**
   * The meeting's title: another device's alert isn't about the meeting on screen here.
   */
  subtitle?: string | null;
  title: string;
}
/**
 * What the Send recap sheet opens with.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecapDraft".
 */
export interface RecapDraft {
  /**
   * The email body: the recap with the "Sent with Whimbrel" footer.
   */
  body: string;
  /**
   * The Gmail account the recap is sent from; `None` opens the mail app instead.
   */
  gmailFrom?: string | null;
  /**
   * The invitees with a usable address, minus the user's own (all ticked to start).
   */
  recipients: RecapRecipient[];
}
/**
 * One invitee the recap can go to.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecapRecipient".
 */
export interface RecapRecipient {
  email: string;
  name: string;
}
/**
 * The mail-app draft: open `url`. When `body_in_url` is false the body was too long for the
 * link, so the UI put it on the clipboard first and the draft says to paste it.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecapMailto".
 */
export interface RecapMailto {
  bodyInUrl: boolean;
  url: string;
}
/**
 * "Sent the recap to N people" on the meeting page.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecapSentView".
 */
export interface RecapSentView {
  recipientCount: number;
  sentUnixMs: number;
}
/**
 * The summary as the meeting page shows it (unsaved edits included).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecapSummaryInput".
 */
export interface RecapSummaryInput {
  actionItems: string[];
  decisions: string[];
  openQuestions: string[];
  summary: string;
  title: string;
}
/**
 * Settings → Meetings → "Remind me to tell people I'm recording" (W-1.7).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RecordingNoticeSettings".
 */
export interface RecordingNoticeSettings {
  enabled: boolean;
  /**
   * The custom wording; "" is the default, which the UI writes in the app's language.
   */
  text: string;
}
/**
 * Everything the screen reads. Holds no word, key, token or passphrase.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "View".
 */
export interface View {
  /**
   * The account has a recovery key (or is locked, which the screen explains): the entry may be offered.
   */
  canOffer: boolean;
  /**
   * This is a restore over a library the PC already has (the screen's words differ).
   */
  existingLibrary: boolean;
  /**
   * Sync is held (an enrolment was saved and nothing has been chosen): the screen offers a way out even after a restart.
   */
  held: boolean;
  /**
   * Other computers are signed in: "Approve on another computer" comes first.
   */
  otherComputers: boolean;
  pickerNotice?: PickerNotice | null;
  problem?: Problem | null;
  rows: Row[];
  selected?: string | null;
  step: Step;
}
/**
 * One listed backup.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Row".
 */
export interface Row {
  bytes: number;
  createdAtMs: number;
  /**
   * The computer the backup was made on, from its manifest.
   */
  deviceName?: string | null;
  id: string;
  state: RowKind;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RestoreReply".
 */
export interface RestoreReply {
  /**
   * False in a build where this feature is not offered: nothing else is set.
   */
  enabled: boolean;
  view?: View | null;
}
/**
 * What a sweep would remove right now, for the first-run notice. The shell's own shape
 * so it can cross to TypeScript; the numbers are core's.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RetentionPreview".
 */
export interface RetentionPreview {
  captures: number;
  conversations: number;
  meetings: number;
  orphanBytes: number;
  /**
   * Recordings no meeting claims any more, and what they take up.
   */
  orphans: number;
}
/**
 * What one sweep removed, for the Settings card.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RetentionRun".
 */
export interface RetentionRun {
  capturesDeleted: number;
  conversationsDeleted: number;
  finishedUnixMs: number;
  meetingsDeleted: number;
  /**
   * Recordings on disk that no meeting claimed any more.
   */
  orphansDeleted: number;
}
/**
 * Settings → Retention. `None` days means "keep forever", which is how core reads a
 * missing window too.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RetentionSettings".
 */
export interface RetentionSettings {
  captureDays?: number | null;
  conversationDays?: number | null;
  meetingDays?: number | null;
}
/**
 * The windows, what the last sweep removed, and whether the first-run notice is behind
 * us — until it is, the schedule counts but never deletes.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RetentionView".
 */
export interface RetentionView {
  acknowledged: boolean;
  lastRun?: RetentionRun | null;
  settings: RetentionSettings;
}
/**
 * Where a question would be answered. `destination` is `local`, `hosted`, `refused` or `unknown`; the button says
 * "on this PC" only for `local`. `require_local` says to pass it to the ask.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RoutePreviewView".
 */
export interface RoutePreviewView {
  destination: string;
  local: boolean;
  mayFallBack: boolean;
  model?: string | null;
  provider?: string | null;
  reason: string;
  requireLocal: boolean;
}
/**
 * A routine scheduled checks skip: since the first check in a row that skipped it, and why.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RoutineSkipView".
 */
export interface RoutineSkipView {
  sinceUnixMs: number;
  why: SkipView;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RoutineView".
 */
export interface RoutineView {
  /**
   * Whether a write routine acts without a click. Off unless the user turned it on.
   */
  autoApprove: boolean;
  /**
   * Whether this routine's runs call a model through its own preference (daily brief,
   * end-of-day recap, weekly digest, custom routines). Reply Priorities calls none; Meeting Prep
   * runs through the standard chain.
   */
  callsModel: boolean;
  /**
   * The person's own part of a custom routine; `None` for a built-in.
   */
  custom?: CustomRoutine | null;
  enabled: boolean;
  id: number;
  kind: RoutineKind;
  lastRun?: RunView | null;
  /**
   * Which model chain the routine's runs use: `default`, `cheapest`, or `<provider>/<model>`
   * (core `routine.model_pref`). Shown only where `calls_model` is true.
   */
  modelPref: string;
  name: string;
  /**
   * Whether Run now is offered: every routine but Meeting Prep, which runs per meeting.
   */
  runNow: boolean;
  /**
   * `HH:MM`, local time. Unused by Meeting Prep, which is event-driven.
   */
  schedule: string;
  /**
   * Why scheduled checks skip this routine now (#1273); `None` once a check no longer does.
   */
  skip?: RoutineSkipView | null;
  /**
   * Why this routine cannot run on this PC yet; the tab shows it and will not let it be switched on.
   */
  unavailable?: string | null;
  /**
   * Whether this routine ends in something that needs approving (an event, an email).
   */
  writes: boolean;
}
/**
 * One run, for the history and for a routine's "last ran" line.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RunView".
 */
export interface RunView {
  /**
   * The run's full result, for its history row when it opens (#1184). `None` when the output
   * has no part this reads (Reply Priorities, Meeting Prep, a failed run).
   */
  detail?: RunDetail | null;
  id: number;
  /**
   * The device that made this run, set only when it was **another** device's (the run synced
   * here); `None` for a run this PC made.
   */
  originDeviceId?: string | null;
  /**
   * That device as a person reads it, for "from <device>".
   */
  originLabel?: string | null;
  outcome: RunOutcome;
  ranAtUnixMs: number;
  routineId: number;
  routineName: string;
  /**
   * What a custom routine's run read (its output's `sources`); empty for a built-in.
   */
  sources: CustomSource[];
  /**
   * What the routine reported: the brief itself, or why it failed.
   */
  summary: string;
}
/**
 * A routine result's full content, from the run's `output_json`. The shapes come from core: the
 * Daily Brief writes `digest_summary`, `open_loops` and `today_events`; EOD Recap and the Weekly
 * Digest write `summary` and `open_loops`; a custom routine writes `result`. The Mac reads the same
 * three shapes (`WRoutineRunDetail`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RunDetail".
 */
export interface RunDetail {
  events: RunEvent[];
  openLoops: string[];
  /**
   * The whole text: the summary, or a custom routine's result. Empty when the run has none.
   */
  text: string;
}
/**
 * One of today's calendar events in a Daily Brief's result.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "RunEvent".
 */
export interface RunEvent {
  startUnixMs: number;
  title: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SavedExchangeInput".
 */
export interface SavedExchangeInput {
  answer: string;
  answeredLocally: boolean;
  cited: CitedPointerInput[];
  leftOut: number;
  model: string;
  provider: string;
  query: string;
  requireLocal: boolean;
  routedLocally: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SavedExchangeResult".
 */
export interface SavedExchangeResult {
  citedTopics: TopicRefView[];
  conversationId: number;
  topic?: TopicRefView | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ScheduleEvent".
 */
export interface ScheduleEvent {
  /**
   * The recorded meeting's summary action items; 0 when there is no recording.
   */
  actionItemCount: number;
  attendees: string[];
  endUnixMs: number;
  eventId: string;
  /**
   * The recorded meeting has a non-empty summary; false when there is no recording.
   */
  hasSummary: boolean;
  /**
   * The Prep chip's key (the stored brief's own id) when a readable brief exists; Today only.
   */
  prepKey?: string | null;
  /**
   * The local meeting recorded for this event, when there is one (recording now or done).
   */
  recordedMeetingId?: number | null;
  /**
   * The recorded meeting can be recorded again while this event is on (#1438).
   */
  resumable: boolean;
  startUnixMs: number;
  title: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ScheduleView".
 */
export interface ScheduleView {
  /**
   * Meetings that started today and are not one of the events above, newest first.
   */
  earlierToday: MeetingRow[];
  /**
   * Today's events that are not over yet, soonest first.
   */
  events: ScheduleEvent[];
  /**
   * A meeting is recording now, so no row offers Start.
   */
  recording: boolean;
}
/**
 * A seed topic as Settings → Topics edits it: no key creates one.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SeedInput".
 */
export interface SeedInput {
  aliases?: string[];
  key?: string | null;
  /**
   * customer, product, project or subject; none when absent.
   */
  kind?: string | null;
  name: string;
}
/**
 * What the user's own server said (core/api::hosted_models::check_custom_server).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ServerCheckView".
 */
export interface ServerCheckView {
  models: string[];
  place?: ServerPlace | null;
  problem?: ServerProblem | null;
}
/**
 * A chat line from an image action, and whether it was stored in the skin's chat.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SkinLine".
 */
export interface SkinLine {
  kind?: SkinLineKind & string;
  stored: boolean;
  /**
   * In the shell's language, so callers compare `kind`, never the text.
   */
  text: string;
}
/**
 * What the skin chat may use on this device. Chat follows Ask's rule on the preferred provider
 * (`TodayComposer.askAvailable` on the Mac, so local-only mode blocks a hosted one); search and
 * image generation are hosted, so local-only mode turns them off too. `provider` is the preferred
 * provider, which the chat sends to (the page names it in its status line).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SkinSources".
 */
export interface SkinSources {
  chat: boolean;
  /**
   * Making an image: needs an OpenAI or Google key.
   */
  generate: boolean;
  provider: Provider;
  /**
   * A web image search: needs the image search key.
   */
  search: boolean;
}
/**
 * What a turn did, for the page.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SkinTurnResult".
 */
export interface SkinTurnResult {
  /**
   * The skin whose chat the turn belongs to: the one saved, or the one asked about.
   */
  chatSkinId: string;
  /**
   * Images to make, likewise.
   */
  imagePrompts: string[];
  /**
   * Web searches to run for images, already limited to what this device may use and the request asked for.
   */
  imageQueries: string[];
  /**
   * `"new"`, `"refine"`, `"clarify"` or `"decline"`; `None` when the turn was stopped, so nothing changed.
   */
  intent?: string | null;
  /**
   * Whimbrel's chat lines for the turn, in order.
   */
  lines: string[];
  /**
   * The model's status lines, one per part of the skin.
   */
  notes: string[];
  /**
   * The skin saved, which the page switches to; `None` when nothing was saved.
   */
  savedSkinId?: string | null;
  /**
   * Whether the request and `lines` were stored in `chat_skin_id`'s chat.
   */
  stored: boolean;
}
/**
 * Settings → Meetings' snapshot rows. Local to this PC, never synced.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SnapshotSettings".
 */
export interface SnapshotSettings {
  /**
   * "Save slides and shared screens". On by default.
   */
  enabled: boolean;
  /**
   * Where new meetings' folders go.
   */
  folder: string;
  /**
   * No folder has been chosen, so `folder` is the default.
   */
  isDefault: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SnapshotView".
 */
export interface SnapshotView {
  capturedUnixMs: number;
  fileName: string;
  height: number;
  id: number;
  /**
   * The file's modification time: a build that replaces a slide can reuse an earlier
   * file name, so the strip keys its thumbnails on this too.
   */
  modifiedUnixMs: number;
  /**
   * The start of the slide's text.
   */
  text: string;
  width: number;
}
/**
 * One meeting's snapshots, oldest first, leaving out any whose file is gone.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SnapshotsView".
 */
export interface SnapshotsView {
  /**
   * "Keep snapshots": retention leaves this meeting's folder alone.
   */
  keep: boolean;
  snapshots: SnapshotView[];
}
/**
 * The report as the card shows it (timings and hardware class only).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SpeedCheckView".
 */
export interface SpeedCheckView {
  cpuArch: string;
  encrypted: boolean;
  keywordP50Ms?: number | null;
  keywordP95Ms?: number | null;
  openMs?: number | null;
  os: string;
  ramGib?: number | null;
  semanticP50Ms?: number | null;
  semanticP95Ms?: number | null;
  semanticUnavailable: boolean;
  tooLittleData: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "StarterPromptView".
 */
export interface StarterPromptView {
  id: string;
  query: string;
  title: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "StatusView".
 */
export interface StatusView {
  /**
   * Meeting audio on disk, counted from the stored paths (both tracks of each part).
   */
  audioBytes: number;
  /**
   * Meeting snapshot images on disk, counted from the stored paths.
   */
  imageBytes: number;
  /**
   * When the oldest of them was made, if there are any.
   */
  outboxOldestMs?: number | null;
  /**
   * Sync operations not yet delivered.
   */
  outboxPending: number;
}
/**
 * What the window shows (`still_here_prompt`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "StillHerePrompt".
 */
export interface StillHerePrompt {
  /**
   * "Still recording?" only: when it stops with no answer, unix ms.
   */
  deadlineUnixMs?: number | null;
  kind: PromptKind;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "StorageView".
 */
export interface StorageView {
  /**
   * The day choices for Free up space, and the default.
   */
  days: number[];
  /**
   * Free space inside the database file, which compacting gives back.
   */
  dbFreeBytes: number;
  defaultDays: number;
  footprint: Footprint;
  /**
   * Drives under the warning line (10 GB free).
   */
  lowDisks: LowDisk[];
}
/**
 * A fact the daily job proposed, waiting for Add or Dismiss.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SuggestionView".
 */
export interface SuggestionView {
  createdAtUnixMs: number;
  id: number;
  sourceMeetingId?: number | null;
  /**
   * The meeting it came from, when that meeting still exists.
   */
  sourceMeetingTitle?: string | null;
  text: string;
}
/**
 * Why a summary meant for Whimbrel AI was written by another model (core's
 * `SummaryFallback`; content-free).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SummaryFallbackView".
 */
export interface SummaryFallbackView {
  model: string;
  /**
   * A `fallback_reason` code: "not_signed_in", "budget", "timeout", ...
   */
  reason: string;
  /**
   * The provider that wrote it ("ollama", "local", "anthropic", ...).
   */
  used: string;
}
/**
 * What Settings → Sync shows. Never carries the Turso token or database URL.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "SyncView".
 */
export interface SyncView {
  /**
   * The last content-sync failure, cleared by the next success.
   */
  contentError?: string | null;
  /**
   * When content last synced successfully (Task 6), if it has this session.
   */
  contentLastSyncedMs?: number | null;
  deviceId: string;
  /**
   * Stopped at the free plan's device limit: Settings offers Cloud here.
   */
  deviceLimit: boolean;
  /**
   * Why the last "Ask to Join Again" did not go through.
   */
  joinError?: string | null;
  /**
   * How far the one-time history indexing (the `kind_tag` backfill) has got, 0 to 99, for "Indexing history: N%". `None` when it is not running: not started, finished, or nothing to count.
   */
  kindBackfillPercent?: number | null;
  message?: string | null;
  /**
   * The account's plan, as last read (Cloud v1); `None` until a read succeeds.
   */
  plan?: PlanView | null;
  /**
   * The last plan read failed and no plan is known: "Couldn't check your plan."
   */
  planUnknown: boolean;
  /**
   * This PC was removed from sync on another device: Settings offers "Ask to Join Again".
   */
  removed?: boolean;
  /**
   * The last settings-sync failure, cleared by the next success.
   */
  settingsError?: string | null;
  /**
   * When settings (the Profile) last synced successfully, if they have this session.
   */
  settingsLastSyncedMs?: number | null;
  state: SyncState;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "ThreadRow".
 */
export interface ThreadRow {
  id: number;
  lastActivityTsUnixMs: number;
  lastMessageFrom: string;
  /**
   * `waiting_on_me` or `waiting_on_them`.
   */
  status: string;
  subject?: string | null;
  summary?: string | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "Thumbnail".
 */
export interface Thumbnail {
  /**
   * A `data:image/png;base64,` URL, which the CSP's `img-src data:` allows.
   */
  dataUrl: string;
  height: number;
  width: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TickProblemView".
 */
export interface TickProblemView {
  /**
   * The database's own error, in English, when the routine check failed on it (#1273).
   */
  databaseDetail?: string | null;
  kind: TickProblemKind;
  sinceUnixMs: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TodayOverview".
 */
export interface TodayOverview {
  /**
   * Today's Daily Brief, when one has run on any device. It is shown in place of the recap.
   */
  briefRecap?: BriefRecap | null;
  day: string;
  devices: DeviceCount[];
  latestMeeting?: MeetingRow | null;
  openLoops: ThreadRow[];
  /**
   * Today's cached recap; `None` until one is generated.
   */
  recap?: TodayRecap | null;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TodayRecap".
 */
export interface TodayRecap {
  /**
   * Served from the cache, so no model was called this time.
   */
  cached: boolean;
  /**
   * The local calendar day, `YYYY-MM-DD`: the digest cache's key.
   */
  day: string;
  /**
   * Nothing to summarize yet today: no model was called and nothing was cached.
   */
  emptyDay: boolean;
  openLoops: string[];
  summary: string;
}
/**
 * A Recent row.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicItemView".
 */
export interface TopicItemView {
  /**
   * email, meeting, calendar, episode…
   */
  kind: string;
  open?: LibraryTarget | null;
  title: string;
  tsUnixMs: number;
}
/**
 * A row in the Topics list.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicListItemView".
 */
export interface TopicListItemView {
  /**
   * customer, product, project or subject; none for Other.
   */
  kind?: string | null;
  nextMeetingUnixMs?: number | null;
  /**
   * Open steps the user owes (the hint's "2 steps").
   */
  openMine: number;
  topic: TopicRefView;
}
/**
 * "Names I go by", and names from the user's accounts to offer.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicNamesView".
 */
export interface TopicNamesView {
  names: string[];
  suggested: string[];
}
/**
 * Settings → Topics: how many suggested topics still show a placeholder name (PR 720).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicNamingView".
 */
export interface TopicNamingView {
  placeholderCount: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicNextMeetingView".
 */
export interface TopicNextMeetingView {
  /**
   * Attendees other than the user, by email domain, largest first.
   */
  attendeesByOrg: OrgCount[];
  /**
   * Attendees whose address is one of the user's: "1 you".
   */
  me: number;
  startUnixMs: number;
  title: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicNotesView".
 */
export interface TopicNotesView {
  notes: NoteSummaryView[];
  total: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicPageView".
 */
export interface TopicPageView {
  done: TopicStepView[];
  kind?: string | null;
  lead?: SummaryLeadView | null;
  nextMeeting?: TopicNextMeetingView | null;
  /**
   * Open steps of a topic quiet for 60 days.
   */
  older: TopicStepView[];
  owedToYou: TopicStepView[];
  /**
   * The newest 20 items.
   */
  recent: TopicItemView[];
  recentTotal: number;
  /**
   * "lead consultant", "supporting"…
   */
  role: string;
  /**
   * The user wrote the role.
   */
  roleEdited: boolean;
  topic: TopicRefView;
  youOwe: TopicStepView[];
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicStepView".
 */
export interface TopicStepView {
  askedAtUnixMs: number;
  /**
   * What closed it, for a step a newer item marked done.
   */
  closedBy?: string | null;
  confirmed: boolean;
  /**
   * Counts on Home. An open step of an active topic that does not is "To review".
   */
  counted: boolean;
  /**
   * `mine` (You owe) or `owed` (Owed to you).
   */
  direction: string;
  /**
   * `YYYY-MM-DD` when one was stated.
   */
  dueDate?: string | null;
  /**
   * overdue, due_soon, later, check (a date read from the screen that nobody confirmed) or
   * none.
   */
  dueState: string;
  /**
   * Found on a screen (a Teams episode): captures are partial, so the page says so.
   */
  fromScreen: boolean;
  /**
   * Pass to `topic_step_action`.
   */
  key: string;
  note?: string | null;
  open?: LibraryTarget | null;
  /**
   * email, meeting or episode.
   */
  sourceKind: string;
  sourceTitle: string;
  /**
   * open, done or dismissed.
   */
  status: string;
  text: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicSeedView".
 */
export interface TopicSeedView {
  aliases: string[];
  itemCount: number;
  key: string;
  /**
   * customer, product, project or subject.
   */
  kind?: string | null;
  name: string;
}
/**
 * "About N items, about $X. Start?"
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicSortEstimate".
 */
export interface TopicSortEstimate {
  /**
   * Sorting isn't done: show "Still sorting" and no Start.
   */
  indexing: boolean;
  sources: number;
  tokens: number;
  usd: number;
}
/**
 * Settings → AI's TypeSafe section.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicSortView".
 */
export interface TopicSortView {
  enabled: boolean;
  /**
   * The TypeSafe key, masked; `None` when unset.
   */
  key?: string | null;
  keyRejected: boolean;
  localOnly: boolean;
  overBudget: boolean;
  /**
   * Start was pressed on the estimate.
   */
  started: boolean;
}
/**
 * Settings → Topics' "Find steps with TypeSafe".
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicStepsView".
 */
export interface TopicStepsView {
  enabled: boolean;
  /**
   * A TypeSafe key is saved (Settings → AI); the switch needs one.
   */
  hasKey: boolean;
  keyRejected: boolean;
  localOnly: boolean;
  /**
   * The last local run found no local model: "Finding steps needs a local model (Settings → AI)."
   */
  noModel: boolean;
  overBudget: boolean;
  /**
   * Start was pressed on the estimate.
   */
  started: boolean;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TopicSuggestionView".
 */
export interface TopicSuggestionView {
  itemCount: number;
  name: string;
  topicId: number;
}
/**
 * One line of a meeting's transcript with its id and numeric times, for the redesigned note (redesign only).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TranscriptLineView".
 */
export interface TranscriptLineView {
  /**
   * Centiseconds from the start of the recording, when this device stored the line's end.
   */
  endCs?: number | null;
  /**
   * The name is a guess, shown as "Name?".
   */
  guess: boolean;
  /**
   * The stored line's id: what a note source and the speaker lanes point at.
   */
  id: number;
  /**
   * What to show: the speaker's name when one is assigned, else `speaker`.
   */
  label: string;
  /**
   * The named person, for "Yes, that's {name}".
   */
  personKey?: string | null;
  /**
   * The label as stored: "Me", "Others", "Speaker 2".
   */
  speaker: string;
  /**
   * The diarized speaker ("Speaker 2" is 1), the ones the speaker menu can name.
   */
  speakerId?: number | null;
  /**
   * Centiseconds from the start of the recording.
   */
  startCs: number;
  text: string;
}
/**
 * A page of a meeting's transcript lines, none merged, in order.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TranscriptLinesView".
 */
export interface TranscriptLinesView {
  /**
   * The speaker menu is offered: see [`can_name_speakers`].
   */
  canName: boolean;
  invitees: InviteeView[];
  lines: TranscriptLineView[];
  /**
   * How many lines the meeting has in all.
   */
  total: number;
}
/**
 * A meeting's transcript for display: turns from the file when it's on this device,
 * else from the stored segments.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TranscriptTurn".
 */
export interface TranscriptTurn {
  /**
   * The name is a guess, shown as "Name?".
   */
  guess: boolean;
  /**
   * What to show: the speaker's name when one is assigned, else `speaker`.
   */
  label: string;
  /**
   * The named person, for "Yes, that's {name}".
   */
  personKey?: string | null;
  /**
   * The label as stored: "Me", "Others", "Speaker 2".
   */
  speaker: string;
  /**
   * The diarized speaker ("Speaker 2" is 1), the ones the speaker menu can name.
   */
  speakerId?: number | null;
  text: string;
  timestamp: string;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TranscriptView".
 */
export interface TranscriptView {
  /**
   * The speaker menu is offered: see [`can_name_speakers`].
   */
  canName: boolean;
  invitees: InviteeView[];
  /**
   * More segments remain beyond this page.
   */
  more: boolean;
  /**
   * "file" or "segments" — the segments are what a synced meeting has.
   */
  source: string;
  turns: TranscriptTurn[];
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TranscriptionQualityStatus".
 */
export interface TranscriptionQualityStatus {
  /**
   * Show the one offer of better transcripts: this PC is fast enough for large-v3-turbo,
   * which isn't downloaded, and the offer wasn't dismissed (the Mac's `shouldOffer`).
   */
  offer: boolean;
  quality: QualityChoice;
  turboInstalled: boolean;
  /**
   * large-v3-turbo's estimated realtime speed here; None until the benchmark has run.
   */
  turboSpeed?: number | null;
}
/**
 * The popup's view of the tray state.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TrayStatus".
 */
export interface TrayStatus {
  captureEnabled: boolean;
  /**
   * A Calendar or Gmail sign-in expired and needs signing in again (redesign only; false with the switch off).
   */
  googleSignInExpired: boolean;
  /**
   * "Capturing · Synced 2:05 PM", also the tray tooltip.
   */
  line: string;
  /**
   * When that recording pause began.
   */
  pausedSinceUnixMs?: number | null;
  /**
   * The recording meeting is paused (recording pause, not capture pause).
   */
  recordingPaused: boolean;
  /**
   * When the recording meeting started, if one is recording.
   */
  recordingStartedUnixMs?: number | null;
  /**
   * When a timed capture pause ends, if one is running.
   */
  resumeAtUnixMs?: number | null;
  /**
   * Sync is in error: the same fact as the tooltip's "Sync error" (`SyncLine::Error`).
   */
  syncError: boolean;
  /**
   * The sync half of `line` in the words people see ("Synced 2:05 PM", "Sync setting up"), or empty while sync is off or in error.
   */
  syncText: string;
}
/**
 * Whether "Trim recording…" is offered for a meeting, and its length on the transcript clock.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "TrimInfo".
 */
export interface TrimInfo {
  lengthMs: number;
  offered: boolean;
}
/**
 * One day in Upcoming: its local date and the meetings that start on it, soonest first.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "UpcomingDay".
 */
export interface UpcomingDay {
  /**
   * `YYYY-MM-DD`, local.
   */
  date: string;
  events: ScheduleEvent[];
  /**
   * The first day after today: the UI calls it "Tomorrow".
   */
  tomorrow: boolean;
}
/**
 * Today's Upcoming, and why it may be empty.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "UpcomingView".
 */
export interface UpcomingView {
  days: UpcomingDay[];
  /**
   * The calendar's last sync failed (a Google sign-in that expired, say): the week may look empty
   * only because nothing could be read.
   */
  syncError?: string | null;
}
/**
 * One call as the Model usage list shows it (core/api::usage::UsageRow).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "UsageRowView".
 */
export interface UsageRowView {
  estimatedCostCents: number;
  inputTokens?: number | null;
  /**
   * A local call is not metered; the list says "local", never a zero.
   */
  local: boolean;
  model: string;
  outputTokens?: number | null;
  provider: string;
  task: string;
  tsUnixMs: number;
}
/**
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "VaultView".
 */
export interface VaultView {
  enabled: boolean;
  /**
   * The last write failed: "Couldn't update the vault…".
   */
  failed: boolean;
  /**
   * When the vault was last written, after this folder was chosen.
   */
  lastUpdatedUnixMs?: number | null;
  /**
   * The chosen folder; empty until one is.
   */
  path: string;
}
/**
 * A person with a remembered voice (Settings → Meetings → Remembered voices…).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "VoicePersonView".
 */
export interface VoicePersonView {
  confirmedCount: number;
  name: string;
  personKey: string;
}
/**
 * A device that holds notes sync back until it is updated or removed.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "WaitingDevice".
 */
export interface WaitingDevice {
  /**
   * Pass to `client_retire_device`.
   */
  id: string;
  name: string;
}
/**
 * Settings → AI's Whimbrel AI card (the Mac's `whimbrelAICard`).
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "WhimbrelAiView".
 */
export interface WhimbrelAiView {
  /**
   * The Plus allowance left this month, in micro-dollars; 0 when none or expired.
   */
  allowanceMicros: number;
  /**
   * When the allowance resets, only while some is left and the date is still ahead.
   */
  allowanceResetsUnixMs?: number | null;
  /**
   * The prepaid credit left, in micro-dollars (1,000,000 = $1); None until a read succeeds.
   */
  balanceMicros?: number | null;
  /**
   * Under 10% of the newest purchase is left and no Plus allowance is: "Credit is running low."
   */
  low: boolean;
  /**
   * The balance read says this is a Plus account: the allowance lines show.
   */
  plus: boolean;
  /**
   * The plan renews (None on free and from an older server, read as renewing): a used-up
   * allowance "renews with your plan" only then.
   */
  renews?: boolean | null;
  /**
   * Sync is ready: the balance and the Add buttons show. Otherwise "Sign in to sync to use Whimbrel AI".
   */
  signedIn: boolean;
}
/**
 * The word for the work the person tracks: a listed word or `custom`, and their own words for one and for many.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "WorkWord".
 */
export interface WorkWord {
  many: string;
  one: string;
  word: string;
}
/**
 * One meeting's workspace: what to show, and which parts the user has edited.
 *
 * This interface was referenced by `WhimbrelDtos`'s JSON-Schema
 * via the `definition` "WorkspaceView".
 */
export interface WorkspaceView {
  actionItems: ActionItemView[];
  attendees: string[];
  /**
   * "Transcript language" is offered: multilingual mode is on, and this PC still has the
   * meeting's audio to transcribe again (the Mac's `MeetingOptionsMenu`).
   */
  canChooseLanguage: boolean;
  /**
   * "Resume recording" is offered: the meeting's calendar event is still on (#1438).
   */
  canResume: boolean;
  /**
   * Its summary can be written again here, and the new one reaches every device: a meeting this PC may edit, or
   * one recorded by the computer this library was restored from (core's `meeting_edit`).
   */
  canResummarize: boolean;
  /**
   * The meeting app or conference link, when the row has one.
   */
  conferenceLink?: string | null;
  decisions: string[];
  decisionsAreEdited: boolean;
  /**
   * Seconds recorded so far, while this process is the one recording.
   */
  elapsedSeconds?: number | null;
  hasTranscript: boolean;
  openQuestions: string[];
  openQuestionsAreEdited: boolean;
  /**
   * While it records: how far along the meeting clock the running recording begins, in
   * centiseconds. 0 unless the meeting was recorded again.
   */
  partOffsetCs: number;
  personalNotes: string;
  phase: WorkspacePhase;
  /**
   * "Transcribing…" and friends, while the pipeline is on this meeting.
   */
  processingStage?: string | null;
  /**
   * A meeting recorded on another device: its audio isn't here, so it can't be
   * re-summarized, and Forget would only remove this device's copy.
   */
  readOnly: boolean;
  row: MeetingRow;
  /**
   * The language the meeting was transcribed in (`meeting.spoken_language`), once known.
   */
  spokenLanguage?: string | null;
  summary?: string | null;
  /**
   * Why the last summary of this device's transcribed meeting failed, shown beside
   * Regenerate. `None` once a summary succeeds.
   */
  summaryFailure?: string | null;
  /**
   * Whimbrel AI was meant to write this summary and another model did (#805): who wrote it
   * and why, for the line under the summary.
   */
  summaryFallback?: SummaryFallbackView | null;
  summaryIsEdited: boolean;
  /**
   * The model that wrote the summary on screen and where it ran, as stored on the meeting.
   * The note's feedback answer is logged with them.
   */
  summaryModel?: string | null;
  summaryProvider?: string | null;
  /**
   * Why this finished meeting has no transcript, when its last run said so: it failed, or
   * it heard nothing. The page shows it with Transcribe again (the Mac's #530).
   */
  transcription?: TranscriptionNotice | null;
  trigger: string;
}
