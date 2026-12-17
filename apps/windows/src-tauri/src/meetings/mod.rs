//! Meetings (M3.3): recording, and (in later tasks) the post-meeting pipeline, detection
//! and calendar triggers. Plan: `docs/superpowers/plans/2026-09-17-m3.3-meetings.md`.

pub mod ask_handoff;
pub mod benchmark;
pub mod compress;
pub mod controller;
pub mod detect;
pub mod import_audio;
pub mod live;
pub mod level;
pub mod live_rows;
pub mod meeting_bar;
pub mod pause_clock;
pub mod perf;
pub mod pipeline;
pub mod quality;
pub mod recorder;
pub mod service;
pub mod snapshots;
pub mod speech_rule;
pub mod spoken;
pub mod still_here;
pub mod trim;
pub mod wav;
