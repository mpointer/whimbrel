//! The Tauri shell (M3.2): process lifecycle, the main window, the tray.
//!
//! Whimbrel is tray-resident. Closing the main window destroys the window *and its
//! WebView2 renderer* (docs/12 W2: a renderer is 80–150 MB, and the window is closed
//! most of the day) while the process keeps running in the tray. Reopening builds the
//! window again from its `tauri.conf.json` entry. Only an explicit Quit exits.

pub(crate) mod update;

use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewWindowBuilder, WindowEvent};

use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::commands;
use crate::launch::app::{LaunchState, Opened};
use crate::launch::presenter::{CloseAnswer, Stage, StageSink};
use crate::launch::LaunchOutcome;
use crate::logging;
use crate::paths::Paths;
use crate::secrets::{CredentialManager, SecretStore};
use crate::settings::SettingsFile;
use crate::state::{AppState, Launched};
use crate::store_actor::StoreHandle;

/// The main window's label in `tauri.conf.json`.
pub(crate) const MAIN_WINDOW: &str = "main";
/// How long `.setup()` waits for a launch that needs no one (the Mac's `startAndWait(10)`).
const FAST_PATH_WAIT: Duration = Duration::from_secs(10);
/// A launch whose window never renders (autostart) counts as good after this long up.
const FIRST_WINDOW_FALLBACK: Duration = Duration::from_secs(10);
/// How often the store's queue-wait percentiles go to the log (Task 10's NFR-PRF-1 run
/// reads them there, next to the sync and answer lines they coincide with).
const QUEUE_LOG_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

pub fn run() {
    // First, while this is the only thread: keep the Vulkan loader away from Dozen, which crashes
    // the process on Windows on Arm. The supervisor and every helper inherit the setting.
    crate::gpu::avoid_broken_vulkan_drivers();
    // Then, before anything opens a file in it: move the data folder from its old name.
    let (paths, settled) = Paths::settle_from_env().expect("LOCALAPPDATA is not set");
    if let Err(e) = paths.ensure_dirs() {
        // No log file yet; stderr is all there is.
        eprintln!("could not create {}: {e}", paths.root.display());
    }
    // Before logging starts: a release launch hands over to a supervisor here (Task 10).
    crate::restart::supervise_or_continue(&paths.logs);
    // A scheduled Delete everything empties the logs before this launch writes to them (it
    // waits for the old instance first); the rest of it runs in `.setup()`, which reports both.
    let logs_step = crate::delete_everything::clear_logs(&paths.root, &mut crate::delete_everything::old_instance_running, crate::delete_everything::WAIT);
    if logs_step == crate::delete_everything::LogsStep::NotOwner {
        // Another launch (the one restarted for Delete everything) owns the delete and stays
        // the running instance: this one, say a double-click meanwhile, leaves without logging
        // or opening anything. The owner's window comes up by itself.
        // No log file yet, and stderr goes nowhere in a release launch: the supervisor's log.
        crate::restart::note(&paths.logs, "another Whimbrel launch is running Delete everything; this launch exits");
        std::process::exit(0);
    }
    let _log_guard = logging::init(&paths.logs);
    crate::restart::install_panic_log(&paths.logs);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), root = %paths.root.display(), "Whimbrel starting");
    tracing::info!(
        vulkan_drivers_disabled = std::env::var(crate::gpu::DRIVERS_DISABLE_ENV).unwrap_or_default(),
        build = std::env::consts::ARCH,
        machine = crate::gpu::native_machine(),
        "GPU setup"
    );
    // A release launch moves the folder before handing over, so the supervised child
    // usually finds it in place; the re-root count in `state` shows a move happened.
    match &settled {
        crate::paths::Settled::InPlace => {}
        crate::paths::Settled::Moved => tracing::info!("moved the data folder here from its old name"),
        crate::paths::Settled::BothExist => {
            tracing::warn!(old = ?paths.legacy_root, "the old data folder is still there beside this one; it's left as it is")
        }
        crate::paths::Settled::MoveFailed(e) => {
            tracing::warn!(error = %e, "could not move the data folder to its new name; using the old one until the next launch")
        }
    }

    let app = tauri::Builder::default()
        // Must be the first plugin: a second launch hands over and exits before any
        // other plugin or window initializes.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            tracing::info!("second launch; focusing the running instance");
            show_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        // No shortcuts at build time: one another app owns would fail plugin setup and end
        // the launch. `hotkey_panel::setup` registers it and records a failure instead.
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(move |app| {
            // X4 two-phase start (Task 11c, brief 2.7). Phase 1: THE settings file, the UI
            // language, and the launch, which decides and opens the database (core's launch
            // rules) on its own thread. `AppState` does not exist until it opened.
            // Asked before anything writes either file: a PC that had Whimbrel is never counted.
            let existing_install = paths.db.is_file() || paths.settings.is_file();
            let settings = Arc::new(Mutex::new(SettingsFile::load(&paths.settings)));
            crate::install_counts::establish(&mut settings.lock().unwrap_or_else(|p| p.into_inner()), existing_install, chrono::Utc::now());
            // Before anything renders text: the launch screens, the tray, the jobs and every window read it.
            let language = crate::l10n::apply_ui_language(&settings.lock().unwrap_or_else(|p| p.into_inner()).app_language());
            tracing::info!(language, "UI language");
            let secrets: Arc<dyn SecretStore> = Arc::new(CredentialManager);
            // A Delete everything scheduled by the last instance runs here, before the launch
            // decides (X4 Task 12): files first, keys only once no database file is left. What
            // it could not remove is said now, before any encryption screen; never retried.
            {
                let keys = crate::db_key::DbKeyStore::new(secrets.clone());
                let mut steps = crate::delete_everything::live_steps(&keys, &*settings);
                if let Some(mut out) = crate::delete_everything::run_pending(&paths.root, &paths.db, &mut steps, logs_step.wait()) {
                    logs_step.report_into(&mut out, &paths.logs);
                    crate::delete_everything::leave_fresh_library_marker(&paths.root, &out);
                    tracing::info!(
                        did_not_run = out.did_not_run,
                        not_removed = out.not_removed.len(),
                        database_files_left = out.database_files_remaining.len(),
                        keys_left = out.keys_not_removed.len(),
                        keys_deleted = out.keys_deleted,
                        logs = ?logs_step,
                        "ran a scheduled Delete everything"
                    );
                    if let Some(alert) = out.alert() {
                        crate::delete_everything::show_alert(&alert);
                    }
                }
            }
            // The main window starts hidden (tauri.conf.json): Tauri creates it before `setup`,
            // and it would sit there blank and unresponsive through the wait and the alert above.
            show_main_window(app.handle());
            // A restored library waiting for its switch is swapped in now, before anything opens the library (c4a).
            let _ = crate::backup::swap_launch::resume_at_launch(&paths.root, &secrets, crate::backup::swap_launch::unix_ms());
            app.manage(LaunchState::new(
                paths.db.clone(),
                paths.minilm.clone(),
                secrets,
                settings,
                Box::new(TauriStageSink(app.handle().clone())),
                crate::launch::live::physical_ram_bytes(),
            ));
            app.manage(LaunchPaths(paths));
            app.manage(crate::commands::backup_recovery::RecoveryState::default());
            app.manage(crate::commands::backup_restore::RestoreState::default());
            let outcomes = app.state::<LaunchState>().start();
            // Fast path: a launch that needs no one (a plain or keyed open) is waited for, so an
            // existing install opens before the first paint, as before. The wait ends at once
            // when the launch needs the window (a screen, the setup, the migration).
            let deadline = Instant::now() + FAST_PATH_WAIT;
            loop {
                match outcomes.recv_timeout(Duration::from_millis(25)) {
                    Ok(outcome) => {
                        finish_launch(app.handle(), outcome);
                        return Ok(());
                    }
                    Err(RecvTimeoutError::Timeout) if Instant::now() < deadline && !app.state::<LaunchState>().presenter.needs_window() => {}
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        // Nothing will ever show a window or finish the launch: exit rather
                        // than leave an invisible process (review of 83e2b079).
                        tracing::error!("the launch thread ended without an outcome; exiting");
                        app.handle().exit(1);
                        return Ok(());
                    }
                }
            }
            // Phase 2 later: the launch waits for the user (or is slow). The window shows the
            // launch screens meanwhile; the rest starts on the main thread once it decided.
            show_main_window(app.handle());
            let app = app.handle().clone();
            std::thread::spawn(move || {
                match outcomes.recv() {
                    Ok(outcome) => {
                        let handle = app.clone();
                        if let Err(e) = app.run_on_main_thread(move || finish_launch(&handle, outcome)) {
                            tracing::error!(error = %e, "could not finish the launch on the main thread; exiting");
                            app.exit(1);
                        }
                    }
                    Err(_) => {
                        // The launch thread died: the window would show a spinner forever.
                        tracing::error!("the launch thread ended without an outcome; exiting");
                        app.exit(1);
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_status,
            commands::capture_status,
            commands::set_capture_enabled,
            commands::capture_pause_until,
            commands::capture_resume_now,
            commands::library::library_recent,
            commands::library::library_episodes,
            commands::library::library_search,
            commands::library::library_search_filtered,
            commands::library::library_capture_apps,
            commands::library::library_day_blocks,
            commands::library::library_capture,
            commands::library::library_meeting,
            commands::library::library_episode,
            commands::library::library_settings,
            commands::find::library_find,
            commands::library::set_show_screen_captures,
            commands::library::set_episode_app_hidden,
            commands::sync::sync_status,
            commands::sync::sync_sign_in,
            commands::sync::sync_cancel_sign_in,
            commands::sync::sync_check_again,
            commands::sync::sync_request_join_again,
            commands::sync::sync_refresh_plan,
            commands::sync::sync_upgrade,
            commands::sync::sync_manage_subscription,
            commands::sync::whimbrel_ai_status,
            commands::sync::whimbrel_ai_refresh,
            commands::sync::whimbrel_ai_buy,
            commands::sync::plus_ai_prompt,
            commands::sync::plus_ai_prompt_answer,
            commands::sync::plus_ai_prompt_displayed,
            commands::sync::sync_devices,
            commands::sync::sync_set_device_name,
            commands::sync::sync_approve_device,
            commands::sync::sync_revoke_device,
            commands::sync::sync_register_runner,
            commands::ai::ai_settings,
            commands::ai::set_api_key,
            commands::ai::set_api_key_sync,
            commands::ai::set_image_search_key,
            commands::ai::set_custom_server_key,
            commands::ai::custom_server_check,
            commands::ai::custom_server_on_network,
            commands::client_threads::client_threads_enabled,
            commands::client_threads::client_threads,
            commands::client_threads::client_thread_detail,
            commands::topic_page::topics_page_list,
            commands::topic_page::topic_page,
            commands::topic_page::topic_step_action,
            commands::topic_page::topic_role_set,
            commands::topic_page::topic_lookup,
            commands::topic_page::topics_named_in,
            commands::topic_page::topic_names,
            commands::topic_page::set_topic_names,
            commands::topic_page::topic_steps_state,
            commands::topic_page::set_topic_steps_enabled,
            commands::topic_page::topic_steps_estimate,
            commands::topic_page::start_topic_steps,
            commands::notes::notes_enabled,
            commands::notes::note_create,
            commands::notes::note_save,
            commands::notes::note_get,
            commands::notes::note_list,
            commands::notes::note_delete,
            commands::notes::note_editor_closed,
            commands::notes::note_for_item,
            commands::notes::note_topics,
            commands::notes::note_file,
            commands::notes::note_unfile,
            commands::notes::note_suggest_topic,
            commands::notes::note_leave_unfiled,
            commands::notes::note_create_topic_and_file,
            commands::notes::topic_notes,
            commands::notes::notes_waiting_devices,
            commands::notes::notes_unsaved,
            commands::notes::notes_saved_now,
            commands::vault::vault_settings,
            commands::vault::set_vault_enabled,
            commands::vault::choose_vault_folder,
            commands::topics::topic_sort_state,
            commands::topics::topic_naming_status,
            commands::topics::set_typesafe_key,
            commands::topics::set_topic_sort_enabled,
            commands::topics::topic_sort_estimate,
            commands::topics::start_topic_sort,
            commands::topics::topic_seeds,
            commands::topics::save_topic_seed,
            commands::topics::delete_topic_seed,
            commands::topics::merge_topic_seeds,
            commands::topics::topic_suggestions,
            commands::topics::accept_topic_suggestion,
            commands::topics::dismiss_topic_suggestion,
            commands::client_controls::client_inventory,
            commands::client_controls::client_delete,
            commands::client_controls::client_cancel_wait,
            commands::client_controls::client_jobs_running,
            commands::client_controls::client_pending_devices,
            commands::client_controls::client_pending_device_ids,
            commands::client_controls::client_retire_device,
            commands::client_controls::client_control_get,
            commands::client_controls::client_control_update,
            commands::client_controls::client_resummary_offer,
            commands::client_controls::client_due_items,
            commands::client_controls::client_retention_decide,
            commands::client_controls::client_review_flag,
            commands::client_controls::client_review_flag_dismiss,
            commands::client_controls::client_expire,
            commands::client_controls::client_export,
            commands::ai::set_prompt,
            commands::ai::set_summary_instructions,
            commands::ai::provider_models,
            commands::ai::key_check,
            commands::ai::key_format_hint,
            commands::ai::usage_rows,
            commands::ai::open_external,
            crate::away_presence::away_device_label,
            commands::capture::capture_settings,
            commands::capture::set_excluded_apps,
            commands::capture::set_excluded_sites,
            commands::models::model_status,
            commands::models::model_download_start,
            commands::models::model_download_poll,
            commands::models::model_download_cancel,
            commands::models::meeting_models_status,
            commands::models::meeting_models_download_start,
            commands::models::set_meeting_multilingual,
            commands::models::transcription_quality_status,
            commands::models::set_transcription_quality,
            commands::models::dismiss_better_offer,
            commands::models::turbo_download_start,
            commands::models::local_model_status,
            commands::models::local_model_download_start,
            commands::models::local_model_remove,
            commands::models::transcription_benchmark,
            commands::meetings::meeting_record_start,
            commands::meetings::meeting_record_stop,
            commands::meetings::meeting_record_pause,
            commands::meetings::meeting_record_resume,
            commands::meetings::meeting_audio_level,
            commands::meetings::meeting_bar_ask,
            commands::meetings::meeting_bar_take_ask,
            commands::meetings::meeting_bar_cancel_ask,
            commands::meetings::meeting_bar_show,
            commands::meetings::meeting_marker_add,
            commands::meetings::meeting_marker_list,
            commands::meetings::meeting_marker_delete,
            commands::meetings::meeting_marker_set_label,
            commands::meetings::meeting_recording_status,
            commands::workspace::meeting_list,
            commands::workspace::meeting_total,
            commands::workspace::meeting_workspace,
            commands::workspace::meeting_transcript,
            commands::workspace::meeting_transcript_lines,
            commands::workspace::meeting_note_sources,
            commands::workspace::set_meeting_speaker,
            commands::workspace::confirm_meeting_speaker,
            commands::workspace::voice_people,
            commands::workspace::forget_voice,
            commands::workspace::meeting_trim_info,
            commands::workspace::meeting_trim,
            crate::meetings::still_here::still_here_prompt,
            crate::meetings::still_here::still_here_keep,
            crate::meetings::still_here::still_here_stop,
            commands::workspace::meeting_save_notes,
            commands::workspace::meeting_save_overrides,
            commands::workspace::meeting_reset_overrides,
            commands::workspace::meeting_seed_action_items,
            commands::workspace::meeting_add_action_item,
            commands::workspace::meeting_update_action_item,
            commands::workspace::meeting_delete_action_item,
            commands::workspace::meeting_reorder_action_items,
            commands::workspace::meeting_regenerate,
            commands::workspace::meeting_set_spoken_language,
            commands::workspace::meeting_transcribe_again,
            commands::workspace::meeting_live_alerts,
            commands::workspace::meeting_live_transcript,
            crate::question_alert::question_alert_status,
            crate::question_alert::question_alert_open,
            crate::question_alert::question_alert_dismiss,
            crate::question_alert::take_pending_open_meeting,
            crate::tray::popup_open_topic,
            crate::tray::take_pending_open_topic,
            crate::budget_alert::budget_alert_status,
            crate::budget_alert::budget_alert_raise,
            crate::budget_alert::budget_alert_dismiss,
            crate::disk_alert::disk_alert_status,
            crate::disk_alert::disk_alert_open,
            crate::disk_alert::disk_alert_dismiss,
            commands::ai::set_provider_budget,
            commands::ai::open_ai_settings,
            commands::workspace::meeting_regeneration_conflict,
            commands::workspace::meeting_forget,
            commands::workspace::meeting_most_relevant,
            commands::snapshots::meeting_snapshots,
            commands::snapshots::meeting_snapshot_thumbnail,
            commands::snapshots::meeting_snapshot_delete,
            commands::snapshots::meeting_set_keep_snapshots,
            commands::snapshots::meeting_snapshot_open,
            commands::snapshots::meeting_snapshot_copy,
            commands::snapshots::meeting_snapshots_show,
            commands::snapshots::meeting_snapshot_settings,
            commands::snapshots::set_meeting_snapshots_enabled,
            commands::snapshots::choose_meeting_snapshots_folder,
            commands::snapshots::reset_meeting_snapshots_folder,
            crate::alert::alert_status,
            crate::alert::alert_accept,
            crate::alert::alert_dismiss,
            commands::meetings::meeting_settings,
            commands::meetings::set_meeting_settings,
            commands::import::import_transcripts,
            commands::import::import_markdown_folder,
            commands::import::import_recordings,
            commands::meetings::recording_notice_settings,
            commands::meetings::set_recording_notice_settings,
            commands::connectors::calendar_accounts,
            commands::connectors::calendar_connect,
            commands::connectors::calendar_reconnect,
            commands::connectors::calendar_disconnect,
            commands::connectors::calendar_sync_now,
            commands::mcp::mcp_server_state,
            commands::mcp::mcp_set_enabled,
            commands::mcp::mcp_clients,
            commands::mcp::mcp_create_client,
            commands::mcp::mcp_revoke_client,
            commands::connectors::gmail_accounts,
            commands::connectors::gmail_connect,
            commands::connectors::gmail_reconnect,
            commands::connectors::gmail_disconnect,
            commands::connectors::gmail_delete_stored_mail,
            commands::connectors::google_client_status,
            commands::connectors::google_client_save,
            commands::connectors::google_client_clear,
            commands::retention::retention_settings,
            commands::retention::set_retention_settings,
            commands::retention::retention_run_now,
            commands::retention::retention_preview,
            commands::prep::next_meeting_prep,
            commands::prep::meeting_prep_brief,
            commands::prep::meeting_chips,
            commands::profile::profile_get,
            commands::profile::profile_set_fields,
            commands::profile::profile_set_switches,
            commands::profile::profile_add_fact,
            commands::profile::profile_update_fact,
            commands::profile::profile_remove_fact,
            commands::profile::profile_suggestions,
            commands::profile::profile_accept_suggestion,
            commands::profile::profile_dismiss_suggestion,
            commands::profile::work_word_get,
            commands::profile::work_word_set,
            commands::routines::routines_list,
            commands::routines::routine_set_enabled,
            commands::routines::routine_set_schedule,
            commands::routines::routine_runs,
            commands::routines::routine_set_auto_approve,
            commands::routines::routine_custom_save,
            commands::routines::routine_custom_delete,
            commands::routines::routine_run_now,
            commands::routines::routines_tick_problem,
            commands::routines::routine_set_model_pref,
            commands::routines::routine_model_options,
            commands::routines::routines_host,
            commands::routines::routines_set_host,
            commands::routines::routines_cloud,
            commands::routines::routine_set_cloud,
            commands::routines::routine_set_ready_by,
            commands::status::status_overview,
            commands::storage::storage_overview,
            commands::storage::storage_compact,
            commands::storage::storage_free_up_options,
            commands::storage::storage_delete_old_recordings,
            commands::storage::storage_delete_old_captures,
            commands::storage::storage_compress_recordings,
            commands::approvals::approvals_list,
            commands::approvals::approvals_count,
            commands::approvals::approval_approve,
            commands::approvals::approval_reject,
            commands::approvals::approval_open_in_gmail,
            commands::models::restart_app,
            commands::chat::chat_ask,
            commands::find::chat_ask_sourced,
            commands::find::chat_route_preview,
            commands::find::chat_conversation_sourced,
            commands::find::chat_conversation_find_filter,
            commands::conversations::conversations_list,
            commands::conversations::topic_conversations_list,
            commands::conversations::conversation_scope,
            commands::conversations::conversation_page,
            commands::conversations::conversation_set_topic,
            commands::conversations::conversation_save_exchange,
            commands::conversations::chat_ask_topic,
            commands::chat::chat_stop,
            commands::meeting_ask::meeting_ask,
            commands::window_ask::window_ask,
            crate::hotkey_panel::hotkey_panel_read,
            crate::hotkey_panel::hotkey_panel_close,
            crate::hotkey_panel::hotkey_panel_ask,
            crate::hotkey_panel::hotkey_status,
            crate::hotkey_panel::set_hotkey_shortcut,
            commands::chat::chat_conversations,
            commands::chat::chat_conversation,
            commands::chat::chat_rename_conversation,
            commands::chat::chat_star_conversation,
            commands::chat::chat_delete_conversation,
            commands::chat::chat_starter_prompts,
            commands::chat::chat_spend,
            commands::today::today_overview,
            commands::today::today_recap,
            commands::schedule::today_schedule,
            commands::schedule::today_upcoming,
            commands::schedule::meeting_record_start_event,
            commands::schedule::meeting_record_continue,
            commands::skins::skins_list,
            commands::skins::skin_image,
            commands::skins::skin_sources,
            commands::skins::skin_turn,
            commands::skins::skin_turn_stop,
            commands::skins::skin_chat_load,
            commands::skins::skin_chat_post,
            commands::skins::skin_undo,
            commands::skins::skins_revision,
            commands::skins::skin_rename,
            commands::skins::skin_delete,
            commands::skins::skin_export,
            commands::skins::skin_import,
            commands::skins::skin_image_search,
            commands::skins::skin_image_generate,
            commands::skins::skin_image_thumbnail,
            commands::skins::skin_image_reject,
            commands::skins::skin_image_unshown,
            commands::skins::skin_image_approve,
            commands::skins::skin_image_add_file,
            crate::tray::tray_status,
            crate::feedback::send_feedback,
            crate::perf_report::perf_report_text,
            crate::tray::popup_open_main,
            crate::tray::popup_quit,
            crate::tray::popup_close,
            commands::general::general_settings,
            commands::general::set_autostart,
            commands::general::set_install_counts,
            commands::general::ack_install_counts_notice,
            commands::language::language_settings,
            commands::language::set_language,
            commands::language::set_write_in,
            commands::get_routing_settings,
            commands::set_routing_settings,
            commands::launch::launch_state,
            commands::launch::launch_respond,
            commands::launch::launch_first_window_rendered,
            commands::launch::launch_fresh_library_notice,
            commands::launch::launch_library_missing,
            commands::launch::launch_dismiss_library_missing,
            commands::launch::launch_recovery_choose_file,
            commands::launch::launch_recovery_unlock_file,
            commands::launch::launch_recovery_unlock_words,
            commands::launch::setup_begin,
            commands::launch::setup_save_file,
            commands::launch::setup_verify,
            commands::launch::setup_start_over,
            commands::launch::setup_continue,
            commands::launch::setup_saved_to,
            commands::launch::setup_reuses_key,
            commands::launch::setup_has_fresh_material,
            commands::encryption::encryption_card,
            commands::backup::backup_card,
            commands::backup::backup_card_now,
            commands::backup::backup_back_up_now,
            commands::backup::backup_test_restore_now,
            commands::backup::backup_pause,
            commands::backup::backup_resume,
            commands::backup::backup_try_again,
            commands::backup_recovery::backup_recovery_begin,
            commands::backup_restore::backup_restore_entry,
            commands::backup_restore::backup_restore_do,
            commands::backup_restore::backup_restore_view,
            commands::backup_restore::backup_restore_choose_file,
            commands::restored_library::restored_library_view,
            commands::restored_library::restore_indexing_percent,
            commands::restored_library::restored_library_do,
            commands::backup_recovery::backup_recovery_prove,
            commands::backup_recovery::backup_recovery_choose_file,
            commands::backup_recovery::backup_recovery_ask,
            commands::backup_recovery::backup_recovery_save_file,
            commands::backup_recovery::backup_recovery_copy,
            commands::backup_recovery::backup_recovery_confirm,
            commands::backup_recovery::backup_recovery_cancel,
            commands::encryption::encryption_precheck_for_setup,
            commands::encryption::encryption_encrypt,
            commands::delete_everything::delete_everything_preview,
            commands::delete_everything::delete_everything_now,
            commands::foreign_files::foreign_files_list,
            commands::foreign_files::foreign_files_delete,
            commands::encryption::encryption_note_action,
            commands::encryption::set_fast_search,
            commands::encryption::speed_check_run,
            commands::encryption::speed_check_cancel,
            commands::encryption::speed_check_save,
            commands::recap::recap_text,
            commands::recap::recap_draft,
            commands::recap::recap_send,
            commands::recap::recap_mailto,
            commands::recap::recap_open_mail,
            commands::recap::recap_sent,
            commands::note_feedback::note_feedback_settled,
            commands::note_feedback::note_feedback_record,
            commands::note_feedback::note_feedback_hide,
            commands::workspace::meeting_resummarize_whimbrel,
            commands::connectors::google_removal_revokes,
            update::update_ready,
            crate::gpu::running_emulated,
            update::install_update,
            update::check_for_updates,
            update::update_check_status,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build the Whimbrel app");

    app.run(|app, event| match event {
        // Closing the last window asks to exit with no code; staying in the tray is the
        // point. Tray → Quit calls `exit(0)`, which carries a code and goes through.
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        // Quit and a requested restart: a note being typed is saved first (notes_closing). A plain Tauri restart (an
        // unsupervised debug build) can't be held.
        RunEvent::ExitRequested { code: Some(code), api, .. } if code != tauri::RESTART_EXIT_CODE => {
            if crate::notes_closing::hold(app, move |app| app.exit(code), crate::restart::exit_was_stopped) {
                api.prevent_exit();
            }
        }
        // Before the store opened there is no tray: closing the main window is the screen's
        // Quit (the setup with fresh words asks first; the migration refuses), so no
        // invisible process is left behind (brief 2.7).
        RunEvent::WindowEvent { label, event: WindowEvent::CloseRequested { api, .. }, .. }
            if label == MAIN_WINDOW && app.try_state::<AppState>().is_none() =>
        {
            let Some(launch) = app.try_state::<LaunchState>() else { return };
            let fresh_words = launch.launch_setup.lock().unwrap_or_else(|p| p.into_inner()).has_fresh_material();
            match launch.presenter.close_requested(fresh_words) {
                CloseAnswer::Quit => {}
                CloseAnswer::Refuse => api.prevent_close(),
                CloseAnswer::AskFirst => {
                    api.prevent_close();
                    let _ = app.emit("launch://quit-requested", ());
                }
            }
        }
        // The main window closing (to the tray) while "Use Whimbrel AI?" is up is Not now.
        RunEvent::WindowEvent { label, event: event @ (WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed), .. } if label == MAIN_WINDOW => {
            // A note being typed is saved before its page is destroyed; then the window closes.
            if let WindowEvent::CloseRequested { api, .. } = &event {
                let close = |app: &AppHandle| {
                    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                        let _ = window.destroy();
                    }
                };
                if crate::notes_closing::hold(app, close, || {}) {
                    api.prevent_close();
                    return;
                }
            }
            crate::plus_prompt::window_closed();
        }
        // The user came back to the main window (focus, or restored from the tray): a content sync
        // round now, not up to a minute later.
        RunEvent::WindowEvent { label, event: WindowEvent::Focused(true), .. } if label == MAIN_WINDOW => {
            crate::syncing::content::nudge_activation();
        }
        // Tauri ends the process with 0 whatever code was asked for, but the supervisor
        // needs `RESTART_REQUESTED` to relaunch. Tauri's own cleanup (the tray icon, …)
        // would run after this callback, so it runs here first.
        RunEvent::Exit => {
            // `AppState` exists only once the store opened: a Quit from a launch screen has
            // none, and must still exit with 0 (the supervisor relaunches on anything else).
            if let Some(state) = app.try_state::<AppState>() {
                // A meeting recording at Quit is stopped properly: its WAVs finalize and its
                // row completes, instead of waiting for the next launch's repair.
                if let Some(meetings) = &state.meetings {
                    if meetings.is_recording() {
                        let _ = meetings.stop();
                    }
                }
                // A backup that is running stops at its next piece and is waited for, so nothing still holds the
                // library when the process goes.
                if let Some(backups) = &state.backups {
                    backups.shutdown();
                }
                // Quitting during the engine benchmark isn't the crash its marker stands for.
                let _ = std::fs::remove_file(crate::meetings::benchmark::marker(&state.paths));
            }
            api::local_model::stop();
            // The long-lived Google connector processes (node.exe) go with the app.
            crate::connectors::node::shutdown();
            let code = crate::restart::requested_exit_code();
            if code != 0 {
                tracing::info!(code, "exiting with a requested code");
                app.cleanup_before_exit();
                std::process::exit(code);
            }
        }
        _ => {}
    });
    tracing::info!("Whimbrel exiting");
}

/// The data folder, for phase 2 of the start (`finish_launch`).
pub(crate) struct LaunchPaths(pub(crate) Paths);

/// The launch's stage changes as Tauri events; a screen also brings the window forward.
struct TauriStageSink(AppHandle);

impl StageSink for TauriStageSink {
    fn stage_changed(&self, stage: &Stage, waiting: bool) {
        let _ = self.0.emit("launch://stage", ());
        if waiting || matches!(stage, Stage::Migrating { .. }) {
            show_main_window(&self.0);
        }
    }
    fn progress(&self, overall: f64) {
        let _ = self.0.emit("launch://progress", serde_json::json!({ "overall": overall }));
    }
}

/// Phase 2 (brief 2.7 step 3): the launch decided. Builds `AppState` from what it opened,
/// starts everything as before (the MCP server last, and only through the launch's gate),
/// then tells the webview. A Quit exits with 0.
fn finish_launch(app: &AppHandle, outcome: LaunchOutcome<StoreHandle>) {
    let launch = app.state::<LaunchState>();
    let (store, opened) = match outcome {
        LaunchOutcome::Quit => {
            launch.presenter.finish(Stage::Quitting);
            app.exit(0);
            return;
        }
        LaunchOutcome::Opened(o) => {
            let with_key = o.key.is_some();
            (Some(o.store), Some(Opened { with_key, open_ms: o.open_ms }))
        }
        LaunchOutcome::OpenedWithoutStore => (None, None),
    };
    let paths = app.state::<LaunchPaths>().0.clone();
    // Said on the onboarding after a Delete everything, or never: not at some later launch.
    crate::delete_everything::take_fresh_library(&paths.root);
    // The connected Google accounts a Delete everything kept are listed again before anything
    // reads the list. Without the database their file waits for a launch that opens it.
    let restored = crate::connectors::kept_accounts::restore_at_launch(&paths.root, store.as_ref(), launch.secrets.clone());
    if restored > 0 {
        tracing::info!(accounts = restored, "the Google accounts kept by Delete everything are connected again");
    }
    // A restore over this computer's library gave it a new device identity: what becomes of the old one is settled now,
    // before sync starts, because the first push round must already know the old id (backups phase 3, c4c).
    let identity_outcome = crate::backup::restore_identity::at_launch(
        &paths.root,
        &launch.secrets,
        store.as_ref().map(|s| s as &dyn crate::backup::restore_identity::Kv),
    );
    if identity_outcome != crate::backup::restore_identity::Launch::Nothing {
        tracing::info!(outcome = ?identity_outcome, "the earlier device identity after a restore");
    }
    if let Some(store) = &store {
        crate::backup::restore_identity::list_kept(&paths.root, store);
        // A library begun again gets a new sync identity before anything is stamped with one (#1510).
        crate::syncing::new_library::at_launch(&paths.root, &launch.secrets, &launch.settings, store);
    }
    let mcp_gate = launch.mcp.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let mut state = AppState::start(paths, launch.secrets.clone(), launch.settings.clone(), Launched { store, mcp_gate });
    state.start_capture();
    state.start_jobs();
    commands::notes::set_app(app);
    state.start_sync();
    // A restored library on a new computer is kept at once; its key becomes db-key and the sync hold is released.
    crate::backup::swap_launch::finish_new_computer(&state.paths.root, &launch.secrets, state.sync.as_ref());
    // A restore over a library that was kept (by choice or at day 30) gets its key made db-key.
    crate::backup::swap_launch::promote_at_launch(&state.paths.root, &launch.secrets);
    state.start_detection(app.clone());
    state.start_retention();
    state.start_backups();
    state.start_model_defaults();
    state.start_routines();
    state.start_mcp_server();
    if let Some(store) = &state.store {
        store.log_queue_wait_every("main", QUEUE_LOG_EVERY);
    }
    if let Some(slow) = &state.slow_store {
        slow.log_queue_wait_every("slow", QUEUE_LOG_EVERY);
    }
    if let Some(bg) = &state.bg_store {
        bg.log_queue_wait_every("background", QUEUE_LOG_EVERY);
    }
    if let Some(io) = &state.io_store {
        io.log_queue_wait_every("io", QUEUE_LOG_EVERY);
    }
    app.manage(state);
    if let Err(e) = crate::tray::build(app) {
        tracing::error!(error = %e, "could not build the tray");
    }
    crate::hotkey_panel::setup(app);
    commands::general::apply_autostart_at_launch(app, &app.state::<AppState>());
    crate::restart::schedule_crash_test(app);
    update::start(app);
    launch.opened(opened);
    let _ = app.emit("launch://opened", ());
    // The good-launch counter waits for the first window (`launch_first_window_rendered`). A
    // launch at login may never show it: then 10 s up counts (question 6 in the brief).
    if opened.is_some() {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(FIRST_WINDOW_FALLBACK);
            if app.state::<LaunchState>().first_window_rendered() {
                tracing::info!("good launch counted after 10 s up (no window rendered)");
            }
        });
    }
}

/// Brings the main window to the front, recreating it if it was closed.
pub(crate) fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let Some(config) = app.config().app.windows.iter().find(|w| w.label == MAIN_WINDOW).cloned() else {
        tracing::error!("tauri.conf.json has no `{MAIN_WINDOW}` window");
        return;
    };
    // tauri.conf.json makes it hidden (the launch shows it once its first step is done): a window
    // rebuilt from that config would stay hidden too, so this one is shown outright.
    match WebviewWindowBuilder::from_config(app, &config).and_then(|b| b.visible(true).build()) {
        Ok(window) => {
            let _ = window.show();
            let _ = window.set_focus();
        }
        Err(e) => tracing::error!("could not reopen the main window: {e}"),
    }
}

#[cfg(test)]
mod tests {
    /// Plan Task 10's version hand-check, automated: the shell's three version fields
    /// equal the repo's VERSION.
    #[test]
    fn the_shell_versions_match_the_repo_version() {
        let repo = include_str!("../../../../../VERSION").trim();
        assert_eq!(env!("CARGO_PKG_VERSION"), repo, "src-tauri/Cargo.toml");
        let conf: serde_json::Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert_eq!(conf["version"], repo, "tauri.conf.json");
        let ui: serde_json::Value = serde_json::from_str(include_str!("../../../ui/package.json")).unwrap();
        assert_eq!(ui["version"], repo, "ui/package.json");
        let cli: serde_json::Value = serde_json::from_str(include_str!("../../../package.json")).unwrap();
        assert_eq!(cli["version"], repo, "apps/windows/package.json");
    }

    /// The main window starts hidden (tauri.conf.json), so every way it is brought back shows it:
    /// an existing window is shown, and one rebuilt from the config after it was closed is built
    /// visible and shown (Tray > Open, an alert, a second launch). A source check: building a
    /// window needs a running app.
    #[test]
    fn a_main_window_rebuilt_after_it_closed_is_shown_not_left_hidden() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert_eq!(conf["app"]["windows"][0]["visible"], false, "the premise: it starts hidden");
        let src = include_str!("mod.rs").replace("\r\n", "\n");
        let body = src.split("pub(crate) fn show_main_window(").nth(1).unwrap();
        let body = &body[..body.find("\n}\n").unwrap()];
        let (existing, rebuilt) = body.split_at(body.find("from_config").unwrap());
        assert!(existing.contains("window.show()"), "an existing window is shown");
        assert!(rebuilt.contains(".visible(true)") && rebuilt.contains("window.show()"), "a rebuilt one is built visible and shown");
    }
}
