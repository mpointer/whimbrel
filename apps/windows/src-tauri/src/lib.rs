//! Whimbrel Windows shell — docs/12-windows-app-design.md.
//!
//! M3.1 (capture spike) landed the capture layer; M3.2 builds the Tauri app on top of
//! the same modules (`docs/superpowers/plans/2026-09-10-m3.2-shell-skeleton.md`).

#![cfg(windows)]

pub mod alert;
pub mod away;
pub mod away_presence;
pub mod backup;
pub mod app;
pub mod capture;
pub mod chat;
pub mod commands;
pub mod connectors;
pub mod crash_report;
pub mod device_labels;
pub mod diagnostics;
pub mod error;
pub mod feedback;
pub mod note_feedback;
pub mod notes_closing;
pub mod gpu;
pub mod hotkey_panel;
pub mod identity;
pub mod install_counts;
pub mod job;
pub mod jobs;
pub mod l10n;
pub mod link_check;
pub mod live_alerts;
pub mod live_question;
pub mod local_model;
pub mod logging;
pub mod mcp_server;
pub mod model_defaults;
mod model_id_guard;
pub mod meetings;
pub mod budget_alert;
pub mod ollama_default;
pub mod paths;
pub mod plus_prompt;
pub mod perf_log;
pub mod perf_report;
pub mod meeting_load;
pub mod whimbrel_ai;
pub mod profile;
pub mod question_alert;
pub mod restart;
pub mod storage;
pub mod disk_alert;
pub mod retention;
pub mod routines;
pub mod secret_clipboard;
pub mod secrets;
pub mod db_key;
pub mod delete_everything;
pub mod launch;
pub mod db_open;
pub mod settings;
pub mod signal;
pub mod skin_maker;
pub mod skin_sync;
pub mod state;
pub mod store_actor;
pub mod syncing;
pub mod tell_friend;
pub mod topic_vault;
pub mod text_scale;
pub mod topics;
pub mod tray;
pub mod user_model_gate;
