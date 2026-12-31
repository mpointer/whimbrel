//! The post-meeting pipeline (M3.3 Task 4): transcript, then summary, then speaker labels,
//! then speaker names and, when a speaker got one, the summary again with the names (speaker
//! names, Mike 2026-11-05: the first summary keeps the speed described below).
//!
//! The order is M3.3 Decision 5(a). Transcription runs at about 0.09× real time here,
//! diarization at about 0.27× even with 8 threads, so waiting for speaker labels would
//! put a long meeting's summary far past NFR-PRF-5's two minutes. So the transcript is
//! written with "Me" and "Others", the summary is generated from that text, and
//! diarization follows: it relabels the system channel, the transcript file is rewritten,
//! and only then are the searchable transcript rows inserted — once, with their final
//! labels, because content sync has no way to update a segment it has already pushed.
//!
//! Nothing here runs on a store actor for longer than one call: the models and the audio
//! are handled on this thread, and only the short reads and writes go to the store. The
//! summary holds the slow lane (M3.3 Decision 2) for its provider call.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use memory::{Meeting, MeetingStatus, NewTranscriptSegment};
use schemars::JsonSchema;
use serde::Serialize;
use transcribe::postprocess::Line;

use super::perf::{pipeline_threads, FullSpeed};
use super::recorder::RecordingFiles;
use super::spoken::{self, Plan, Speech};
use crate::paths::Paths;
use crate::secrets::SecretStore;
use crate::error::CommandError;
use crate::settings::{ApiKeys, PromptSurface, SettingsFile};
use crate::store_actor::StoreHandle;
use crate::l10n::tr;

/// The Mac's labels for the two channels (`TranscriptionService.Speaker`).
pub const ME: &str = "Me";
pub const OTHERS: &str = "Others";
/// How many recent rows the launch repair considers.
pub const REPAIR_WINDOW: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Transcribing,
    Summarizing,
    IdentifyingSpeakers,
}

impl Stage {
    /// What the workspace shows while this stage runs (the Mac's `processingStage`).
    pub fn label(self) -> String {
        match self {
            Stage::Transcribing => tr("Transcribing…", &[]),
            Stage::Summarizing => tr("Summarizing…", &[]),
            Stage::IdentifyingSpeakers => tr("Identifying speakers…", &[]),
        }
    }
}

/// What the pipeline is doing, for the Meetings tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Processing {
    pub meeting_id: i64,
    pub stage: Stage,
    pub label: String,
}

/// A meeting whose pipeline failed, kept until another one runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PipelineFailure {
    pub meeting_id: i64,
    pub message: String,
}

pub struct Pipeline {
    store: StoreHandle,
    slow_store: StoreHandle,
    settings: Arc<Mutex<SettingsFile>>,
    secrets: Arc<dyn SecretStore>,
    paths: Paths,
    state: Mutex<(Option<Processing>, Option<PipelineFailure>)>,
    /// Held for each meeting's whole run, so a recording that ends during an import's
    /// summaries waits its turn instead of sharing the one `Processing` slot (W-1.6).
    work: Mutex<()>,
    /// Meetings stopped by "Still in a meeting?": trimmed to their last words once transcribed.
    trim_after: Mutex<std::collections::HashSet<i64>>,
    /// Meetings recorded again by someone who chose the new summary over their edits (#1438).
    /// In memory only: after a quit the edits are kept.
    replace_edits: Mutex<std::collections::HashSet<i64>>,
}

/// The most summaries one import starts, newest first, so a long history can't run up a
/// provider bill (the Mac's `importSummaryLimit`).
pub const IMPORT_SUMMARY_LIMIT: usize = 25;

/// Far above any real meeting; the stored transcript is read in one page.
const ALL_SEGMENTS: usize = 100_000;

/// The stored segments as the summary's `[HH:mm:ss] Speaker: text` lines, timed from the
/// meeting's start: the transcript of a meeting with no file here, imported or synced.
pub fn segments_text(segments: &[memory::MeetingTranscriptSegment], start_unix_ms: i64) -> String {
    let started = chrono::DateTime::from_timestamp_millis(start_unix_ms).unwrap_or_default().with_timezone(&chrono::Local);
    segments
        .iter()
        .map(|s| {
            let at = started + chrono::Duration::milliseconds(s.start_cs * 10);
            format!("[{}] {}: {}", at.format("%H:%M:%S"), s.speaker_label, s.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The summary's transcript with speaker names, as core's `meeting_transcript_text` writes
/// it: each "Speaker N" reads as its name (a guess as "Sam (unconfirmed)"), and a transcript
/// with lines starts with `Invitees: a, b`. Works on the file's own lines, so the times stay
/// the recording's wall clock (a calendar row starts at the event, not the recording).
pub fn named_transcript(raw: &str, speakers: &[memory::speaker_names::MeetingSpeaker], invitees: &[memory::speaker_names::Attendee]) -> String {
    let lines: Vec<String> = raw
        .lines()
        .map(|line| {
            let Some((stamp, rest)) = line.split_once("] ") else { return line.to_string() };
            let Some((label, text)) = rest.split_once(": ") else { return line.to_string() };
            if !stamp.starts_with('[') || !label.starts_with("Speaker ") {
                return line.to_string();
            }
            format!("{stamp}] {}: {text}", memory::speaker_names::transcript_label(label, speakers))
        })
        .collect();
    if lines.iter().all(|l| l.trim().is_empty()) || invitees.is_empty() || raw.starts_with("Invitees: ") {
        return lines.join("\n");
    }
    let names: Vec<&str> = invitees.iter().map(|a| a.name.as_str()).collect();
    format!("Invitees: {}\n{}", names.join(", "), lines.join("\n"))
}

/// [`named_transcript`] with the meeting's speakers and invitees from the store; a store
/// error leaves the text as it was.
fn with_names(s: &memory::Store, meeting_id: i64, raw: &str) -> String {
    match (s.meeting_speakers(meeting_id), s.meeting_attendee_details(meeting_id)) {
        (Ok(speakers), Ok(invitees)) => named_transcript(raw, &speakers, &invitees),
        _ => raw.to_string(),
    }
}

/// Room for one part's speaker numbers, the Mac's `speakerIdStride`: diarization starts again
/// at "Speaker 1" in every recording.
const SPEAKER_STRIDE: i64 = 100;

/// Which of its meeting's recordings a pipeline run is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub index: i64,
    /// The meeting has more than this one recording (#1438).
    pub continued: bool,
}

/// The part recorded to `audio`, matched on the file stamp so the mic's file or a compressed
/// one still finds it. A meeting of one recording is that part; in a longer one a file no part
/// names is an error, so its lines can't replace another recording's.
pub fn part_of(s: &memory::Store, meeting_id: i64, audio: &Path) -> Result<Part, String> {
    let parts = s.meeting_parts(meeting_id).map_err(|e| e.to_string())?;
    let stamp = stamp_of(audio);
    let named = parts
        .iter()
        .find(|p| stamp.is_some() && p.audio_path.as_deref().and_then(|a| stamp_of(Path::new(a))) == stamp);
    let index = match (named, parts.as_slice()) {
        (Some(part), _) => part.part_index,
        (None, []) => 1,
        (None, [only]) => only.part_index,
        (None, _) => return Err(tr("This meeting has no audio to transcribe.", &[])),
    };
    Ok(Part { index, continued: index > 1 || parts.len() > 1 })
}

/// The recordings of a meeting this PC can still transcribe, in part order. A part still
/// being recorded, or whose audio is gone, is left out. A meeting of one recording goes by
/// its row.
pub fn stored_recordings(s: &memory::Store, meeting: &Meeting, recordings: &Path) -> Result<Vec<RecordingFiles>, String> {
    let parts = s.meeting_parts(meeting.id).map_err(|e| e.to_string())?;
    let stored = |audio: &str| {
        stamp_of(Path::new(audio))
            .map(|stamp| RecordingFiles::stored(recordings, &stamp))
            .filter(|files| files.audio_path().is_some())
    };
    Ok(if parts.len() > 1 {
        parts.iter().filter(|p| p.end_unix_ms.is_some()).filter_map(|p| p.audio_path.as_deref().and_then(stored)).collect()
    } else {
        meeting.audio_path.as_deref().and_then(stored).into_iter().collect()
    })
}

/// Every part's stored lines as one transcript, for a meeting of more than one recording:
/// its transcript file holds part 1 alone. `None` for a single recording, or with no lines.
fn continued_transcript(s: &memory::Store, meeting_id: i64) -> Result<Option<String>, String> {
    if s.meeting_parts(meeting_id).map_err(|e| e.to_string())?.len() < 2 {
        return Ok(None);
    }
    let whole = s.meeting_transcript_text(meeting_id).map_err(|e| e.to_string())?;
    Ok(Some(whole).filter(|text| !text.trim().is_empty()))
}

/// Records a part's saved transcript file and the notes. The meeting row's file stays part 1's.
fn store_transcript_file(s: &memory::Store, meeting_id: i64, part: Part, file: &str, notes: Option<&str>) -> Result<(), String> {
    if part.index == 1 {
        s.update_meeting_transcript_and_notes(meeting_id, file, notes).map_err(|e| e.to_string())?;
    } else if notes.is_some() {
        s.set_meeting_notes(meeting_id, notes).map_err(|e| e.to_string())?;
    }
    // Compress and Delete old recordings skip a meeting with a part not yet transcribed.
    s.set_meeting_part_transcript(meeting_id, part.index, file).map_err(|e| e.to_string())
}

/// Stores a part's lines at its place in the meeting, its speakers numbered clear of the
/// other parts'.
fn store_lines(s: &memory::Store, meeting_id: i64, part: Part, lines: &[Line]) -> Result<(), String> {
    let offset = (part.index - 1) * SPEAKER_STRIDE;
    let segments: Vec<NewTranscriptSegment> = lines
        .iter()
        .map(|line| NewTranscriptSegment {
            meeting_id,
            start_cs: line.start_cs,
            speaker_label: shifted_label(&line.speaker_label, offset),
            text: line.text.clone(),
        })
        .collect();
    // Each line's end is kept on this device too (the speaker lanes). A line
    // whose end is missing or not after its start has no end to keep.
    let ends: Vec<Option<i64>> = lines.iter().map(|line| (line.end_cs > line.start_cs).then_some(line.end_cs)).collect();
    // A replace, not an insert, so transcribing a meeting again doesn't add a second copy.
    s.replace_part_transcript_segments_with_ends(meeting_id, part.index, &segments, &ends).map_err(|e| e.to_string())?;
    // The real transcript replaces the provisional live one (`live_rows`), unless a later
    // part is recording and the live rows are its own.
    let recording = matches!(s.get_meeting(meeting_id), Ok(Some(m)) if m.status == MeetingStatus::Recording);
    // Nor when an earlier part lands after a later one stopped: the rows are the later one's.
    let latest = s.meeting_parts(meeting_id).map_or(true, |parts| parts.iter().all(|p| p.part_index <= part.index || p.transcribed));
    if !recording && latest {
        if let Err(e) = s.clear_live_segments(meeting_id) {
            tracing::warn!(error = %e, "could not clear the live transcript");
        }
    }
    Ok(())
}

fn shifted_label(label: &str, offset: i64) -> String {
    match label.strip_prefix("Speaker ").and_then(|n| n.parse::<i64>().ok()) {
        Some(n) if offset > 0 => format!("Speaker {}", n + offset),
        _ => label.to_string(),
    }
}

/// Later parts of this device's finished meetings that have audio and no transcript yet. A
/// part 1 is [`needs_pipeline`]'s, which goes by the meeting row.
pub(super) fn later_parts_needing_pipeline(s: &memory::Store, meetings: &[Meeting], own_device_id: &str) -> Vec<(i64, String)> {
    let mut due = Vec::new();
    for m in meetings.iter().filter(|m| m.device_id == own_device_id && m.status == MeetingStatus::Completed) {
        let Ok(parts) = s.meeting_parts(m.id) else { continue };
        for part in parts.into_iter().filter(|p| p.part_index > 1 && !p.transcribed) {
            let Some(audio) = part.audio_path else { continue };
            if Path::new(&audio).is_file() && transcription_notice(Path::new(&audio)).is_none() {
                due.push((m.id, audio));
            }
        }
    }
    due
}

/// The text of the meeting's saved slides, for the summary's "Slides shown" input: one
/// block per snapshot in capture order, as the Mac joins them. Core caps the total. A
/// store error gives no slides rather than no summary.
pub fn slides_text(s: &memory::Store, meeting_id: i64) -> String {
    let snapshots = s.list_meeting_snapshots(meeting_id).unwrap_or_default();
    snapshots.iter().map(|snap| snap.ocr_text.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// The transcript file for a recording, next to its WAVs (the Mac's naming).
pub fn transcript_path(recordings: &Path, stamp: &str) -> PathBuf {
    recordings.join(format!("transcript-{stamp}.txt"))
}

/// Recovers the stamp a recording's files share: `system-audio-<stamp>.wav`.
pub fn stamp_of(audio_path: &Path) -> Option<String> {
    let stem = audio_path.file_stem()?.to_str()?;
    stem.strip_prefix("system-audio-").or_else(|| stem.strip_prefix("mic-audio-")).map(str::to_string)
}

/// The marker the pipeline leaves next to a recording it found silent. The launch repair
/// re-runs every finished meeting without a transcript, and a silent one never gets a
/// transcript, so without this it was transcribed again at every launch. Local only: it
/// changes no meeting row and syncs nowhere. Deleting it makes the repair try again.
pub fn no_speech_marker(audio_path: &Path) -> Option<PathBuf> {
    let stamp = stamp_of(audio_path)?;
    Some(audio_path.parent()?.join(format!("no-speech-{stamp}.marker")))
}

/// The stretches of a recording that were paused (`pause_clock::PausedSpans`), written by the controller
/// beside the recording as it pauses and resumes. Local only, like the other markers.
pub fn paused_spans_marker_in(dir: &Path, stamp: &str) -> PathBuf {
    dir.join(format!("paused-spans-{stamp}.marker"))
}

/// Removes the paused-spans markers of deleted meetings, named by their audio paths. Core deletes a meeting's audio and
/// transcript only; this local marker would otherwise stay in the recordings folder.
pub fn remove_paused_spans_for(audio_paths: &[String], recordings: &Path) {
    for path in audio_paths {
        let Some(stamp) = stamp_of(Path::new(path)) else { continue };
        let marker = paused_spans_marker_in(recordings, &stamp);
        if let Err(e) = std::fs::remove_file(&marker) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(marker = %marker.display(), error = %e, "could not remove a paused-spans marker");
            }
        }
    }
}

/// Removes paused-spans markers whose recording is gone (a retention sweep deleted the meeting, or its files were freed): no
/// WAV or compressed copy of either stream under the stamp. A marker newer than `min_age` stays, since a recording that just
/// started may not have its files listed yet. Returns how many went.
pub fn remove_stray_paused_spans(recordings: &Path, min_age: std::time::Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(recordings) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(stamp) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("paused-spans-")).and_then(|n| n.strip_suffix(".marker")) else {
            continue;
        };
        let has_audio = ["system-audio", "mic-audio"].iter().any(|stem| ["wav", "m4a"].iter().any(|ext| recordings.join(format!("{stem}-{stamp}.{ext}")).is_file()));
        let old_enough = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= min_age);
        if !has_audio && old_enough && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// The paused stretches noted beside `audio_path`; none when there is no marker.
fn paused_spans(audio_path: &Path) -> super::pause_clock::PausedSpans {
    let marker = stamp_of(audio_path).and_then(|stamp| Some(paused_spans_marker_in(audio_path.parent()?, &stamp)));
    marker
        .and_then(|m| std::fs::read_to_string(m).ok())
        .map(|text| super::pause_clock::PausedSpans::from_text(&text))
        .unwrap_or_default()
}

/// A transcript without what the model heard in the silence written for a pause. A line whisper timed from inside a pause
/// (the first one after Resume) is kept and moved to where the pause ended (`PausedSpans::outside`).
fn without_paused(segments: Vec<transcribe::TranscriptSegment>, spans: &super::pause_clock::PausedSpans) -> Vec<transcribe::TranscriptSegment> {
    if spans.is_empty() {
        return segments;
    }
    segments
        .into_iter()
        .filter_map(|s| {
            let (start_cs, end_cs) = spans.outside(s.start_cs, s.end_cs)?;
            Some(transcribe::TranscriptSegment { start_cs, end_cs, text: s.text })
        })
        .collect()
}

/// The marker the pipeline leaves next to a recording whose transcription failed, holding
/// the message to show. Like [`no_speech_marker`] it is local only, and the launch repair
/// leaves a marked meeting for the user's Transcribe again instead of retrying it every
/// launch (the Mac's #530). A successful run, or Transcribe again, removes it.
pub fn failure_marker(audio_path: &Path) -> Option<PathBuf> {
    let stamp = stamp_of(audio_path)?;
    Some(audio_path.parent()?.join(format!("transcription-failed-{stamp}.marker")))
}

/// The marker the pipeline leaves next to a recording whose summary failed, holding the
/// message to show beside Regenerate. A summary failure used to reach only the log, so a
/// meeting showed its transcript and no word on why it had no summary (first support
/// report, 2026-11-04). Local only. The next successful summary removes it.
pub fn summary_failure_marker(audio_path: &Path) -> Option<PathBuf> {
    let stamp = stamp_of(audio_path)?;
    Some(audio_path.parent()?.join(format!("summary-failed-{stamp}.marker")))
}

/// Why the last summary of `audio_path`'s meeting failed, if it did.
pub fn summary_failure(audio_path: &Path) -> Option<String> {
    let marker = summary_failure_marker(audio_path).filter(|m| m.is_file())?;
    Some(std::fs::read_to_string(&marker).unwrap_or_default().trim().to_string())
}

/// Leaves or removes the summary marker after a summary run.
fn record_summary<T>(meeting_id: i64, audio_path: Option<&Path>, outcome: &Result<T, String>) {
    let Some(marker) = audio_path.and_then(summary_failure_marker) else { return };
    let written = match outcome {
        Err(message) => std::fs::write(&marker, message),
        Ok(_) => match std::fs::remove_file(&marker) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    if let Err(e) = written {
        tracing::warn!(meeting_id, error = %e, "could not update the summary marker");
    }
}

/// What a finished meeting with no transcript says on its page, from the markers next to
/// its audio. `None` when neither marker is there (never run, or interrupted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptionNotice {
    Failed { message: String },
    NoSpeech,
}

/// Reads the markers next to `audio_path`. A failure wins over silence: it is the later
/// run's word (a silent recording that then fails to load has both).
pub fn transcription_notice(audio_path: &Path) -> Option<TranscriptionNotice> {
    if let Some(marker) = failure_marker(audio_path).filter(|m| m.is_file()) {
        let message = std::fs::read_to_string(&marker).unwrap_or_default().trim().to_string();
        return Some(TranscriptionNotice::Failed { message });
    }
    no_speech_marker(audio_path).filter(|m| m.is_file()).map(|_| TranscriptionNotice::NoSpeech)
}

/// The notice for a finished meeting's page. With one recording it is that recording's,
/// while there is no transcript. With more, a failure of any of them shows even beside the
/// others' transcript, and silence only when none of them has a line.
pub fn meeting_notice(s: &memory::Store, meeting: &Meeting, has_transcript: bool) -> Result<Option<TranscriptionNotice>, String> {
    let parts = s.meeting_parts(meeting.id).map_err(|e| e.to_string())?;
    if parts.len() < 2 {
        let audio = meeting.audio_path.as_deref().filter(|_| !has_transcript);
        return Ok(audio.and_then(|audio| transcription_notice(Path::new(audio))));
    }
    let failed = parts
        .iter()
        .filter_map(|p| p.audio_path.as_deref().and_then(|audio| transcription_notice(Path::new(audio))))
        .find(|notice| matches!(notice, TranscriptionNotice::Failed { .. }));
    if failed.is_some() {
        return Ok(failed);
    }
    // A silent part leaves no marker and an empty transcript file, so go by the lines.
    let (_, lines) = s.get_transcript_segments_page(meeting.id, 0, 0).map_err(|e| e.to_string())?;
    // A recording has been run if it is marked transcribed, or was found silent while it was
    // the only one.
    let all_run = parts.iter().all(|p| {
        p.transcribed || p.audio_path.as_deref().is_some_and(|audio| transcription_notice(Path::new(audio)).is_some())
    });
    Ok((lines == 0 && all_run).then_some(TranscriptionNotice::NoSpeech))
}

/// Puts a new summary's action items on the note, unless the user has edited it.
fn apply_generated_action_items(s: &memory::Store, meeting_id: i64, now_unix_ms: i64) -> Result<(), String> {
    if !crate::commands::workspace::regeneration_conflict(s, meeting_id)? {
        let generated = s.get_meeting(meeting_id).map_err(|e| e.to_string())?.map(|m| m.summary_action_items).unwrap_or_default();
        s.replace_meeting_action_items_from_generated(meeting_id, &generated, now_unix_ms).map_err(|e| e.to_string())?;
    }
    s.mark_meeting_regeneration_seen(meeting_id, now_unix_ms).map_err(|e| e.to_string())
}

/// "Replace with the new summary", chosen when the meeting was recorded again: what Regenerate
/// does without keeping edits, ticked and edited items included.
fn replace_note_with_summary(s: &memory::Store, meeting_id: i64, now_unix_ms: i64) -> Result<(), String> {
    s.reset_meeting_note_draft(meeting_id, now_unix_ms).map_err(|e| e.to_string())?;
    let generated = s.get_meeting(meeting_id).map_err(|e| e.to_string())?.map(|m| m.summary_action_items).unwrap_or_default();
    s.replace_meeting_action_items_from_generated(meeting_id, &generated, now_unix_ms).map_err(|e| e.to_string())?;
    s.mark_meeting_regeneration_seen(meeting_id, now_unix_ms).map_err(|e| e.to_string())
}

/// For a meeting of several recordings, which isn't named automatically: transcribing one
/// again can hand its speaker numbers to other voices, so core drops a name whose voice no
/// longer matches. Only speakers the meeting already holds are touched.
fn recheck_part_names(s: &memory::Store, meeting_id: i64, part: Part, voices: &[(i32, Vec<f32>)], remember: bool) -> Result<(), String> {
    // As the labels are shifted: "Speaker n + 1" is speaker n.
    let offset = i32::try_from((part.index - 1) * SPEAKER_STRIDE).map_err(|e| e.to_string())?;
    let held = s.meeting_speakers(meeting_id).map_err(|e| e.to_string())?;
    let again: Vec<(i32, Vec<f32>)> = voices
        .iter()
        .map(|(id, voice)| (id + offset, voice.clone()))
        .filter(|(id, _)| held.iter().any(|speaker| speaker.speaker_id == *id))
        .collect();
    s.save_meeting_voices(meeting_id, &again, remember).map_err(|e| e.to_string())
}

/// Removes both markers, before a new run of the same recording.
fn clear_markers(audio_path: &Path) {
    for marker in [failure_marker(audio_path), no_speech_marker(audio_path)].into_iter().flatten() {
        match std::fs::remove_file(&marker) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(marker = %marker.display(), error = %e, "could not remove a transcription marker"),
        }
    }
}

/// The Mac's `[HH:mm:ss] Speaker: text` transcript, with each line's local wall-clock
/// time. `started` is the recording's start; a line's offset is centiseconds from it.
pub fn transcript_text(lines: &[Line], started: chrono::DateTime<chrono::Local>) -> String {
    lines
        .iter()
        .map(|line| {
            let at = started + chrono::Duration::milliseconds(line.start_cs * 10);
            format!("[{}] {}: {}", at.format("%H:%M:%S"), line.speaker_label, line.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// When a recording started, from its file stamp (`2026-09-17T10-42-25.531Z`).
pub fn started_at(stamp: &str) -> Option<chrono::DateTime<chrono::Local>> {
    let (date, rest) = stamp.split_once('T')?;
    let rest = rest.strip_suffix('Z')?;
    let time = rest.replacen('-', ":", 2);
    let parsed = chrono::NaiveDateTime::parse_from_str(&format!("{date}T{time}"), "%Y-%m-%dT%H:%M:%S%.3f").ok()?;
    Some(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(parsed, chrono::Utc).with_timezone(&chrono::Local))
}

/// How many speakers the recording has, when that's known: the invited attendees, else
/// the count a detected meeting estimated. The Mac's rule.
pub fn expected_speakers(meeting: &Meeting) -> Option<i32> {
    match meeting.attendees.len() {
        0 => meeting.estimated_speaker_count.map(|n| n as i32),
        n => Some(n as i32),
    }
}

/// Completed meetings of this device that have audio but no transcript: a pipeline that
/// never finished (a crash, or a quit while it ran). Recordings the pipeline already found
/// silent ([`no_speech_marker`]) or failed on ([`failure_marker`]) are left for Transcribe
/// again. Reads the file system only to check the audio and the markers. Every candidate
/// it skips is logged with the reason (the Mac's #530), so a missing transcript leaves a trace.
pub fn needs_pipeline(meetings: &[Meeting], own_device_id: &str) -> Vec<i64> {
    meetings
        .iter()
        .filter(|m| m.device_id == own_device_id && m.status == MeetingStatus::Completed && m.transcript_path.is_none())
        .filter(|m| {
            let skip = match m.audio_path.as_deref().map(Path::new) {
                None => Some("it has no audio"),
                Some(audio) if !audio.is_file() => Some("its audio is no longer on this PC"),
                Some(audio) => match transcription_notice(audio) {
                    Some(TranscriptionNotice::Failed { .. }) => Some("its last transcription failed (Transcribe again can)"),
                    Some(TranscriptionNotice::NoSpeech) => Some("it was found silent (Transcribe again can)"),
                    None => None,
                },
            };
            if let Some(reason) = skip {
                tracing::info!(meeting_id = m.id, reason, "launch repair: not transcribing a meeting without a transcript");
            }
            skip.is_none()
        })
        .map(|m| m.id)
        .collect()
}

/// A WAV whose header still says zero bytes (a recording that didn't stop cleanly) gets
/// its RIFF and data sizes filled in from the file's real length, so `hound` can read it.
/// Returns whether it patched anything.
pub fn repair_wav_header(path: &Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let length = file.metadata()?.len();
    if length < 44 {
        return Ok(false);
    }
    let mut header = [0u8; 44];
    file.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" || &header[36..40] != b"data" {
        return Ok(false);
    }
    let riff = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let data = u32::from_le_bytes(header[40..44].try_into().unwrap());
    if riff != 0 && data != 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&((length - 8) as u32).to_le_bytes())?;
    file.seek(SeekFrom::Start(40))?;
    file.write_all(&((length - 44) as u32).to_le_bytes())?;
    tracing::info!(path = %path.display(), bytes = length, "repaired an unfinalized WAV header");
    Ok(true)
}

impl Pipeline {
    pub fn new(
        store: StoreHandle,
        slow_store: StoreHandle,
        settings: Arc<Mutex<SettingsFile>>,
        secrets: Arc<dyn SecretStore>,
        paths: Paths,
    ) -> Self {
        Pipeline {
            store,
            slow_store,
            settings,
            secrets,
            paths,
            state: Mutex::new((None, None)),
            work: Mutex::new(()),
            trim_after: Mutex::new(Default::default()),
            replace_edits: Mutex::new(Default::default()),
        }
    }

    /// The next summary of `meeting_id` replaces the user's edits: they chose that when they
    /// recorded it again.
    pub fn replace_edits_after_summary(&self, meeting_id: i64) {
        self.replace_edits.lock().unwrap().insert(meeting_id);
    }

    /// The recording that was to replace the edits came to nothing: they stay.
    pub fn drop_edit_replacement(&self, meeting_id: i64) {
        self.replace_edits.lock().unwrap().remove(&meeting_id);
    }

    /// Summarizes a finished meeting that has all its transcripts and no summary: what is left
    /// when a resume that recorded nothing was holding the meeting open as they landed.
    pub fn summarize_if_missing(self: &Arc<Self>, meeting_id: i64) {
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("whimbrel-meeting-summary".into()).spawn(move || {
            let _work = me.work.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let due = me.store.call_blocking(move |s| {
                let unsummarized = matches!(s.get_meeting(meeting_id), Ok(Some(m)) if m.status == MeetingStatus::Completed && m.summary_tldr.is_none());
                unsummarized && s.meeting_parts(meeting_id).is_ok_and(|parts| !parts.is_empty() && parts.iter().all(|p| p.transcribed))
            });
            if !matches!(due, Ok(true)) {
                return;
            }
            let outcome = me.summarize_whole(meeting_id);
            me.finished(meeting_id, outcome.map_or_else(Some, Result::err));
        });
        if let Err(e) = spawned {
            tracing::error!(meeting_id, error = %e, "could not start the meeting summary");
        }
    }

    /// The next run of `meeting_id` trims it to 30 s after its last words, right after
    /// transcription ("Still in a meeting?" stopped it).
    pub fn trim_after_transcription(&self, meeting_id: i64) {
        self.trim_after.lock().unwrap().insert(meeting_id);
    }

    pub fn processing(&self) -> Option<Processing> {
        self.state.lock().unwrap().0.clone()
    }

    pub fn failure(&self) -> Option<PipelineFailure> {
        self.state.lock().unwrap().1.clone()
    }

    fn set_stage(&self, meeting_id: i64, stage: Stage) {
        tracing::info!(meeting_id, ?stage, "meeting pipeline");
        self.state.lock().unwrap().0 = Some(Processing { meeting_id, stage, label: stage.label() });
    }

    fn finished(&self, meeting_id: i64, failure: Option<String>) {
        let mut state = self.state.lock().unwrap();
        state.0 = None;
        state.1 = failure.map(|message| PipelineFailure { meeting_id, message });
    }

    /// Runs the pipeline for a finished recording on its own thread.
    pub fn run_in_background(self: &Arc<Self>, meeting_id: i64, files: RecordingFiles, transcribed: super::live::Accumulated) {
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("whimbrel-meeting-pipeline".into())
            .spawn(move || me.run(meeting_id, files, transcribed));
        if let Err(e) = spawned {
            tracing::error!(meeting_id, error = %e, "could not start the meeting pipeline");
        }
    }

    /// Re-runs the pipeline for meetings a previous run left without a transcript.
    pub fn repair_at_launch(self: &Arc<Self>, own_device_id: &str) {
        let device_id = own_device_id.to_string();
        let candidates = self
            .store
            .call_blocking(move |s| {
                let meetings = s.recent_meetings(REPAIR_WINDOW).unwrap_or_default();
                let mut due: Vec<(i64, Option<String>)> = needs_pipeline(&meetings, &device_id)
                    .into_iter()
                    .filter_map(|id| meetings.iter().find(|m| m.id == id).map(|m| (id, m.audio_path.clone())))
                    .collect();
                due.extend(later_parts_needing_pipeline(s, &meetings, &device_id).into_iter().map(|(id, audio)| (id, Some(audio))));
                due
            })
            .unwrap_or_default();
        for (meeting_id, audio_path) in candidates {
            let Some(audio_path) = audio_path else { continue };
            let Some(stamp) = stamp_of(Path::new(&audio_path)) else {
                tracing::info!(meeting_id, audio_path, "launch repair: the recording's file name has no timestamp; not transcribing");
                continue;
            };
            let files = RecordingFiles::stored(&self.paths.recordings, &stamp);
            tracing::info!(meeting_id, stamp, "re-running the pipeline for a meeting left without a transcript");
            // Nothing was transcribed during that meeting -- whatever the worker had died
            // with the process -- so this transcribes the recordings whole.
            self.run_in_background(meeting_id, files, Default::default());
        }
    }

    /// Transcribes a finished meeting again from its audio, then re-summarizes it (the Mac's
    /// `transcribeAgain`), in its stored `spoken_language` or, with none, detecting again. The
    /// per-meeting "Transcript language" choice runs this after storing the language.
    pub fn transcribe_again(self: &Arc<Self>, meeting_id: i64) -> Result<(), CommandError> {
        if self.processing().is_some() {
            return Err(CommandError::invalid_input(crate::l10n::tr(
                "Whimbrel is still working on a meeting. Try again when it's done.",
                &[],
            )));
        }
        let meeting = self
            .store
            .call_blocking(move |s| s.get_meeting(meeting_id).map_err(|e| e.to_string()))?
            .map_err(CommandError::store)?
            .ok_or_else(|| CommandError::invalid_input(crate::l10n::tr("That meeting is gone.", &[])))?;
        // A later part is being recorded: its own run is still to come.
        if meeting.status == MeetingStatus::Recording {
            return Err(CommandError::invalid_input(crate::l10n::tr(
                "Whimbrel is still working on a meeting. Try again when it's done.",
                &[],
            )));
        }
        let recordings = self.paths.recordings.clone();
        let mut files = self
            .store
            .call_blocking(move |s| stored_recordings(s, &meeting, &recordings))?
            .map_err(CommandError::store)?;
        if files.is_empty() {
            return Err(CommandError::invalid_input(crate::l10n::tr("This meeting's audio is no longer on this PC.", &[])));
        }
        tracing::info!(meeting_id, recordings = files.len(), "transcribing the meeting again");
        for audio in files.iter().filter_map(RecordingFiles::audio_path) {
            clear_markers(audio);
        }
        if files.len() == 1 {
            self.run_in_background(meeting_id, files.remove(0), Default::default());
        } else {
            self.run_parts_in_background(meeting_id, files);
        }
        Ok(())
    }

    /// [`run_in_background`](Self::run_in_background) for several recordings of one meeting:
    /// one thread, in part order (part 1 may detect the language the others read), with one
    /// summary at the end.
    fn run_parts_in_background(self: &Arc<Self>, meeting_id: i64, files: Vec<RecordingFiles>) {
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("whimbrel-meeting-pipeline".into())
            .spawn(move || me.run_parts(meeting_id, files));
        if let Err(e) = spawned {
            tracing::error!(meeting_id, error = %e, "could not start the meeting pipeline");
        }
    }

    fn run_parts(&self, meeting_id: i64, files: Vec<RecordingFiles>) {
        let _work = self.work.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        api::local_model::stop();
        let mut failure = None;
        let mut transcribed_any = false;
        for part in &files {
            match self.transcribe_and_summarize(meeting_id, part, Default::default(), true) {
                Ok(_) => {
                    transcribed_any = true;
                    if let Some(audio) = part.audio_path() {
                        clear_markers(audio);
                    }
                }
                // The other recordings are still transcribed.
                Err(e) => {
                    tracing::error!(meeting_id, error = %e, "meeting pipeline failed on one recording");
                    self.mark_failed(meeting_id, part.audio_path(), &e);
                    failure.get_or_insert(e);
                }
            }
        }
        if transcribed_any {
            // A failed summary is left as its own notice, not as a transcription failure.
            if let Err(e) = self.summarize_whole(meeting_id) {
                failure.get_or_insert(e);
            }
        }
        self.finished(meeting_id, failure);
    }

    /// Summarizes a meeting of several recordings once, from every part's stored lines. The
    /// outer `Err` is a store failure; the inner one is the summary's.
    fn summarize_whole(&self, meeting_id: i64) -> Result<Result<(), String>, String> {
        let (meeting, notes, whole) = self
            .store
            .call_blocking(move |s| -> Result<_, String> {
                let meeting = s.get_meeting(meeting_id).map_err(|e| e.to_string())?;
                let notes = s.get_meeting_note_draft(meeting_id).ok().flatten().and_then(|d| d.personal_notes);
                let whole = s.meeting_transcript_text(meeting_id).map_err(|e| e.to_string())?;
                Ok((meeting, notes.unwrap_or_default(), whole))
            })
            .map_err(|e| e.to_string())??;
        let meeting = meeting.ok_or_else(|| tr("That meeting is gone.", &[]))?;
        // While a later part records, its own run summarizes the lot.
        let recording = meeting.status == MeetingStatus::Recording;
        // Taken whether or not the summary succeeds: a later run must not replace anything.
        let replace = !recording && self.replace_edits.lock().unwrap().remove(&meeting_id);
        let summary = if recording || (whole.trim().is_empty() && notes.trim().is_empty()) {
            Ok(())
        } else {
            self.set_stage(meeting_id, Stage::Summarizing);
            let summary = self.summarize(meeting_id, &whole, &notes);
            // The note may already hold the earlier summary's items.
            if summary.is_ok() {
                let now = now_ms();
                let applied = self.store.call_blocking(move |s| {
                    if replace {
                        replace_note_with_summary(s, meeting_id, now)
                    } else {
                        apply_generated_action_items(s, meeting_id, now)
                    }
                });
                if let Err(e) | Ok(Err(e)) = applied.map_err(|e| e.to_string()) {
                    tracing::warn!(meeting_id, error = %e, "could not apply the summary's action items");
                }
            }
            summary
        };
        // The meeting's summary notices sit beside its first recording.
        if !recording {
            record_summary(meeting_id, meeting.audio_path.as_deref().map(Path::new), &summary);
        }
        if let Err(e) = &summary {
            tracing::warn!(meeting_id, error = %e, "the meeting summary failed");
        }
        Ok(summary)
    }

    /// Summarizes an existing transcript again (the workspace's Regenerate). `keep_edits`
    /// decides what happens to the user's overrides: keep them and mark this generation
    /// seen, or drop them and take the new summary's text and action items.
    pub fn regenerate(&self, meeting_id: i64, keep_edits: bool) -> Result<(), CommandError> {
        self.regenerate_with(meeting_id, keep_edits, false)
    }

    /// [`regenerate`](Self::regenerate) through Whimbrel AI alone (#805's "Re-summarize with
    /// Whimbrel"): no fallback, and a failure says why in one sentence.
    pub fn resummarize_with_whimbrel(&self, meeting_id: i64, keep_edits: bool) -> Result<(), CommandError> {
        self.regenerate_with(meeting_id, keep_edits, true)
    }

    fn regenerate_with(&self, meeting_id: i64, keep_edits: bool, whimbrel_only: bool) -> Result<(), CommandError> {
        let Ok(_work) = self.work.try_lock() else {
            return Err(CommandError::invalid_input(tr("Whimbrel is still working on a meeting. Try again when it's done.", &[])));
        };
        let meeting = self
            .store
            .call_blocking(move |s| s.get_meeting(meeting_id).map_err(|e| e.to_string()))?
            .map_err(CommandError::store)?
            .ok_or_else(|| CommandError::invalid_input(tr("That meeting is gone.", &[])))?;
        let transcript = self.stored_transcript(&meeting)?;

        self.set_stage(meeting_id, Stage::Summarizing);
        let outcome = self.summarize_with(meeting_id, &transcript, meeting.notes.as_deref().unwrap_or_default(), whimbrel_only);
        if whimbrel_only && outcome.is_err() {
            // The summary on screen stays as it was; only say why.
            self.finished(meeting_id, None);
            return outcome.map_err(CommandError::invalid_input);
        }
        record_summary(meeting_id, meeting.audio_path.as_deref().map(Path::new), &outcome);
        let now = now_ms();
        let applied = self.store.call_blocking(move |s| -> Result<(), String> {
            if !keep_edits {
                s.reset_meeting_note_draft(meeting_id, now).map_err(|e| e.to_string())?;
                let generated = s.get_meeting(meeting_id).map_err(|e| e.to_string())?.map(|m| m.summary_action_items).unwrap_or_default();
                s.replace_meeting_action_items_from_generated(meeting_id, &generated, now).map_err(|e| e.to_string())?;
            }
            // Either way this generation has been reconciled: the next Regenerate only
            // prompts if the user edits again.
            s.mark_meeting_regeneration_seen(meeting_id, now).map_err(|e| e.to_string())
        });
        self.finished(meeting_id, outcome.as_ref().err().cloned());
        applied?.map_err(CommandError::store)?;
        outcome.map_err(CommandError::invalid_input)
    }

    /// The meeting's transcript: its file if this PC has one, else the stored segments.
    fn stored_transcript(&self, meeting: &Meeting) -> Result<String, CommandError> {
        let (id, start) = (meeting.id, meeting.start_unix_ms);
        if let Some(whole) = self.store.call_blocking(move |s| continued_transcript(s, id))?.map_err(CommandError::store)? {
            return Ok(whole);
        }
        let unopened = match meeting.transcript_path.as_ref().map(std::fs::read_to_string) {
            Some(Ok(text)) => return Ok(text),
            Some(Err(e)) => Some(e),
            None => None,
        };
        let segments = self
            .store
            .call_blocking(move |s| s.get_transcript_segments_page(id, 0, ALL_SEGMENTS).map(|(segments, _)| segments).map_err(|e| e.to_string()))?
            .map_err(CommandError::store)?;
        lines_or_error(&segments, start, unopened)
    }

    /// Summarizes newly imported meetings, newest first and at most [`IMPORT_SUMMARY_LIMIT`],
    /// one at a time on their own thread. Each waits while a recording is processed.
    pub fn summarize_imported(self: &Arc<Self>, meeting_ids: Vec<i64>) {
        if meeting_ids.is_empty() {
            return;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("whimbrel-import-summaries".into()).spawn(move || {
            for meeting_id in meeting_ids.into_iter().take(IMPORT_SUMMARY_LIMIT) {
                let _work = me.work.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let meeting = match me.store.call_blocking(move |s| s.get_meeting(meeting_id).map_err(|e| e.to_string())) {
                    Ok(Ok(Some(meeting))) => meeting,
                    _ => continue,
                };
                let transcript = match me.stored_transcript(&meeting) {
                    Ok(transcript) => transcript,
                    Err(e) => {
                        tracing::warn!(meeting_id, error = %e, "an imported meeting has no transcript to summarize");
                        continue;
                    }
                };
                me.set_stage(meeting_id, Stage::Summarizing);
                let outcome = me.summarize(meeting_id, &transcript, meeting.notes.as_deref().unwrap_or_default());
                if let Err(e) = &outcome {
                    tracing::warn!(meeting_id, error = %e, "summarizing an imported meeting failed");
                }
                me.finished(meeting_id, outcome.err());
            }
        });
        if let Err(e) = spawned {
            tracing::error!(error = %e, "could not start the import summaries");
        }
    }

    /// One summarization on the slow lane. `Err` carries what to show the user.
    fn summarize(&self, meeting_id: i64, transcript: &str, notes: &str) -> Result<(), String> {
        self.summarize_with(meeting_id, transcript, notes, false)
    }

    /// `whimbrel_only`: Whimbrel AI with the user's Whimbrel model and no fallback
    /// (`api::summary::summarize_meeting_preferred`); a failure is one sentence from its reason.
    fn summarize_with(&self, meeting_id: i64, transcript: &str, notes: &str, whimbrel_only: bool) -> Result<(), String> {
        let (routing, ollama_model, instructions) = {
            let settings = self.settings.lock().unwrap();
            let mut routing = settings.routing();
            if whimbrel_only {
                routing.preferred_provider = crate::settings::Provider::Whimbrel;
            }
            let instructions = settings.instructions(PromptSurface::MeetingSummary);
            (routing.clone(), routing.ollama_model.clone(), instructions)
        };
        let keys = ApiKeys::load(&*self.secrets).map_err(|e| summary_failure_unreadable(&e.to_string()))?;
        let config = routing.routing_config(&keys, &instructions);
        let custom = instructions.custom.clone();
        let (transcript, notes) = (transcript.to_string(), notes.to_string());
        // A summary the user asked for: background model requests hold back until it is made (PR 874).
        let _gate = crate::user_model_gate::enter();
        self.slow_store
            .call_blocking(move |s| {
                let transcript = with_names(s, meeting_id, &transcript);
                // The model is also asked where each line came from.
                api::summary::summarize_meeting_options(s, meeting_id, &notes, &transcript, &slides_text(s, meeting_id), &ollama_model, &config, &custom, whimbrel_only, api::summary::SourceMode::Validate)
                    .map(|_| ())
                    .map_err(|e| {
                        if !whimbrel_only {
                            return summary_failure_message(&crate::error::CommandError::from(e));
                        }
                        // Thread-local: read on the store thread that just failed.
                        match api::summary::take_last_summary_failure_reason() {
                            Some((reason, _status)) => resummarize_failure(reason),
                            None => summary_failure_message(&crate::error::CommandError::from(e)),
                        }
                    })
            })
            .map_err(|e| summary_failure_unreadable(&e.to_string()))?
    }

    /// Runs `f` while no meeting is being transcribed, and keeps one from starting until it
    /// returns (Free up space compresses one meeting at a time this way).
    pub fn while_idle<T>(&self, f: impl FnOnce() -> T) -> T {
        let _work = self.work.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        f()
    }

    fn run(&self, meeting_id: i64, files: RecordingFiles, transcribed: super::live::Accumulated) {
        let _work = self.work.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // Transcription gets the memory the local model holds; its next call starts it again.
        api::local_model::stop();
        let started = Instant::now();
        match self.transcribe_and_summarize(meeting_id, &files, transcribed, false) {
            Ok(seconds) => {
                tracing::info!(meeting_id, audio_s = seconds, total_ms = started.elapsed().as_millis() as u64, "meeting pipeline finished");
                if let Some(audio) = files.audio_path() {
                    clear_markers(audio);
                }
                self.finished(meeting_id, None);
            }
            Err(e) => {
                tracing::error!(meeting_id, error = %e, "meeting pipeline failed");
                self.mark_failed(meeting_id, files.audio_path(), &e);
                self.finished(meeting_id, Some(e));
            }
        }
    }

    /// Leaves a [`failure_marker`] for a run that ended without a transcript, so the meeting
    /// says so and offers Transcribe again. Not for a silent recording (its own marker says
    /// that), and not when the failure came after the transcript was saved (the speaker
    /// labels, say): that meeting has its transcript.
    fn mark_failed(&self, meeting_id: i64, audio: Option<&Path>, message: &str) {
        let Some(audio) = audio else { return };
        if no_speech_marker(audio).is_some_and(|m| m.is_file()) {
            return;
        }
        let path = audio.to_path_buf();
        let has_transcript = matches!(
            self.store.call_blocking(move |s| {
                let part = part_of(s, meeting_id, &path)?;
                let parts = s.meeting_parts(meeting_id).map_err(|e| e.to_string())?;
                Ok::<_, String>(parts.iter().any(|p| p.part_index == part.index && p.transcribed))
            }),
            Ok(Ok(true))
        );
        if has_transcript {
            return;
        }
        if let Some(marker) = failure_marker(audio) {
            if let Err(e) = std::fs::write(&marker, message) {
                tracing::warn!(meeting_id, error = %e, "could not mark the recording's transcription as failed");
            }
        }
    }

    /// `summary_later`: the caller summarizes the meeting once it has run all its parts.
    fn transcribe_and_summarize(&self, meeting_id: i64, files: &RecordingFiles, transcribed: super::live::Accumulated, summary_later: bool) -> Result<f64, String> {
        let Some(audio) = files.audio_path() else {
            return Err(tr("This meeting has no audio to transcribe.", &[]));
        };
        let stamp = stamp_of(audio).ok_or_else(|| tr("The recording's file name has no timestamp.", &[]))?;
        // The meeting's language (W7): its stored one, else what transcription during the
        // meeting locked, else detect in multilingual mode. English mode is today's path.
        let setting_on = self.settings.lock().unwrap().multilingual();
        let multilingual_mode = setting_on && self.paths.whisper_multilingual_model().is_file();
        let stored = match self.store.call_blocking(move |s| s.meeting_spoken_language(meeting_id).map_err(|e| e.to_string())).map_err(|e| e.to_string()) {
            Ok(Ok(stored)) => stored,
            Ok(Err(e)) | Err(e) => {
                tracing::warn!(meeting_id, error = %e, "could not read the meeting's language; detecting it");
                None
            }
        };
        let plan = Plan::choose(setting_on, multilingual_mode, stored.as_deref().or(transcribed.language.as_deref()));
        // Better transcripts (W-1.2): core's chooser can move it onto base or large-v3-turbo.
        let engine = super::quality::choice(&self.settings.lock().unwrap(), &self.paths, plan.language.is_none()).batch;
        let mut plan = plan.with_engine(engine);
        let whisper_model = plan.model(&self.paths);
        tracing::info!(meeting_id, model = %whisper_model.display(), "transcribing with");
        let transcribed = super::quality::reuse_live(transcribed, &whisper_model);
        if !whisper_model.is_file() {
            return Err(tr("The transcription model isn't installed. Settings → Meeting models.", &[]));
        }

        self.set_stage(meeting_id, Stage::Transcribing);
        let meeting = self
            .store
            .call_blocking(move |s| s.get_meeting(meeting_id).map_err(|e| e.to_string()))
            .map_err(|e| e.to_string())??
            .ok_or_else(|| tr("That meeting is gone.", &[]))?;
        let speakers = expected_speakers(&meeting);
        let part_audio = audio.to_path_buf();
        let part = self.store.call_blocking(move |s| part_of(s, meeting_id, &part_audio)).map_err(|e| e.to_string())??;

        let _full_speed = FullSpeed::acquire();
        let threads = pipeline_threads();
        let transcribing = Instant::now();
        let transcriber = transcribe::Transcriber::load(&whisper_model).map_err(|e| tr("The transcription model didn't load: {error}", &[("error", &e.to_string())]))?;
        // Not the live worker's folder: it may still be deleting it (`Paths::pipeline_slices`).
        let slices = self.paths.pipeline_slices();
        // A compressed recording (Free up space) is read through temporary WAVs; the markers
        // and transcript still go beside the recording itself.
        let readable = super::compress::readable(&super::compress::MediaFoundation, files)
            .map_err(|e| tr("The compressed recording didn't open: {error}", &[("error", &e)]))?;
        // System first: when it has speech it locks the language, and the mic is forced to it
        // (the Mac's `transcribeSession`).
        let system_segments = finish_channel(
            &transcriber,
            readable.files.system.as_deref(),
            transcribed.system,
            transcribed.system_cursor,
            &slices,
            threads,
            &mut plan,
        )?;
        let mic_segments = finish_channel(
            &transcriber,
            readable.files.mic.as_deref(),
            transcribed.mic,
            transcribed.mic_cursor,
            &slices,
            threads,
            &mut plan,
        )?;
        let _ = std::fs::remove_dir_all(&slices);
        drop(transcriber);
        // The silence written for a recording pause is read like any other; whatever the model heard in it goes.
        let paused = paused_spans(audio);
        let (system_segments, mic_segments) = (without_paused(system_segments, &paused), without_paused(mic_segments, &paused));
        let transcribe_ms = transcribing.elapsed().as_millis() as u64;
        let audio_seconds = [&system_segments, &mic_segments]
            .iter()
            .filter_map(|segments| segments.last().map(|s: &transcribe::TranscriptSegment| s.end_cs as f64 / 100.0))
            .fold(0.0, f64::max);
        if let Some(language) = spoken::language_to_store(multilingual_mode, stored.as_deref(), plan.language.as_deref()) {
            tracing::info!(meeting_id, language, "the meeting's language");
            let saved = self
                .store
                .call_blocking(move |s| s.set_meeting_spoken_language(meeting_id, Some(&language)).map_err(|e| e.to_string()))
                .map_err(|e| e.to_string());
            if let Err(e) | Ok(Err(e)) = saved {
                tracing::warn!(meeting_id, error = %e, "could not store the meeting's language");
            }
        }
        // A silent part of a longer meeting goes on: the others still want their summary.
        if system_segments.is_empty() && mic_segments.is_empty() && !part.continued {
            // Remember it, so the launch repair doesn't transcribe this silence again.
            if let Some(marker) = no_speech_marker(audio) {
                if let Err(io) = std::fs::write(&marker, b"") {
                    tracing::warn!(meeting_id, error = %io, "could not mark the recording as silent");
                }
            }
            return Err(tr("Nothing was said in this recording.", &[]));
        }

        // "Still in a meeting?" stopped it: trim to 30 s after the last words now, before the
        // summary, diarization and the stored segments read anything (spec: after the full
        // transcription, before anything reads the transcript).
        // Trim only handles a single recording (#1438, decision 2).
        let (system_segments, mic_segments) = if self.trim_after.lock().unwrap().remove(&meeting_id) && !part.continued {
            self.auto_trim(meeting_id, system_segments, mic_segments)
        } else {
            (system_segments, mic_segments)
        };

        let mic_lines = lines_from(&mic_segments, |_| ME.to_string());
        let system_lines = lines_from(&system_segments, |_| OTHERS.to_string());
        let (lines, _) = transcribe::postprocess::postprocess(&mic_lines, &system_lines);
        let started = started_at(&stamp).unwrap_or_else(chrono::Local::now);
        let path = transcript_path(&self.paths.recordings, &stamp);
        std::fs::write(&path, transcript_text(&lines, started)).map_err(|e| tr("The transcript didn't save: {error}", &[("error", &e.to_string())]))?;

        let notes = self
            .store
            .call_blocking(move |s| s.get_meeting_note_draft(meeting_id).ok().flatten().and_then(|d| d.personal_notes))
            .map_err(|e| e.to_string())?;
        let transcript_file = path.to_string_lossy().into_owned();
        let saved_notes = notes.clone();
        self.store
            .call_blocking(move |s| store_transcript_file(s, meeting_id, part, &transcript_file, saved_notes.as_deref()))
            .map_err(|e| e.to_string())??;

        // The summary reads the transcript as text, so it doesn't wait for speaker labels.
        self.set_stage(meeting_id, Stage::Summarizing);
        let summarizing = Instant::now();
        let transcript = transcript_text(&lines, started);
        let summary_notes = notes.unwrap_or_default();
        let named_notes = summary_notes.clone();
        let early = if part.continued {
            None
        } else {
            let summary_notes = named_notes.clone();
            let (routing, ollama_model, instructions) = {
                let settings = self.settings.lock().unwrap();
                let routing = settings.routing();
                let instructions = settings.instructions(PromptSurface::MeetingSummary);
                (routing.clone(), routing.ollama_model.clone(), instructions)
            };
            let keys = ApiKeys::load(&*self.secrets).map_err(|e| e.to_string())?;
            let config = routing.routing_config(&keys, &instructions);
            let custom = instructions.custom.clone();
            // The meeting just ended and its summary is awaited: background model requests hold back (PR 874).
            let _gate = crate::user_model_gate::enter();
            Some(self
                .slow_store
                .call_blocking(move |s| {
                    let transcript = with_names(s, meeting_id, &transcript);
                    // The model is also asked where each line came from. The stored rows are written after this (or are the
                    // previous pass's, about to be replaced), so the sources are checked against this transcript alone;
                    // writing the rows prunes the ones they do not fit.
                    api::summary::summarize_meeting_options(s, meeting_id, &summary_notes, &transcript, &slides_text(s, meeting_id), &ollama_model, &config, &custom, false, api::summary::SourceMode::RowsPending)
                        .map(|_| ())
                        .map_err(|e| summary_failure_message(&crate::error::CommandError::from(e)))
                })
                .map_err(|e| summary_failure_unreadable(&e.to_string()))?)
        };
        let mut summary_ms = summarizing.elapsed().as_millis() as u64;
        if let Some(summary) = &early {
            record_summary(meeting_id, Some(audio), summary);
            // A failed summary leaves the transcript in place; the workspace offers Regenerate.
            if let Err(e) = summary {
                tracing::warn!(meeting_id, error = %e, "the meeting summary failed");
            }
        }

        // Speaker labels last: they cost more than everything above put together.
        self.set_stage(meeting_id, Stage::IdentifyingSpeakers);
        let diarizing = Instant::now();
        let (labelled, voices) = self.label_system_channel(&system_segments, readable.files.system.as_deref(), speakers);
        let (final_lines, _) = transcribe::postprocess::postprocess(&mic_lines, &labelled);
        std::fs::write(&path, transcript_text(&final_lines, started)).map_err(|e| tr("The transcript didn't save: {error}", &[("error", &e.to_string())]))?;
        let count = final_lines.len();
        let rows = final_lines.clone();
        self.store
            .call_blocking(move |s| store_lines(s, meeting_id, part, &rows))
            .map_err(|e| e.to_string())??;
        // Before the whole-meeting summary, which puts the names in.
        if part.continued {
            let remember = self.settings.lock().unwrap().remember_voices();
            let heard = voices.clone();
            let checked = self.store.call_blocking(move |s| recheck_part_names(s, meeting_id, part, &heard, remember));
            if let Err(e) | Ok(Err(e)) = checked.map_err(|e| e.to_string()) {
                tracing::warn!(meeting_id, error = %e, "could not check the speaker names against the new voices");
            }
        }

        // A longer meeting is summarized once, from every part's stored lines.
        let summary = match early {
            Some(summary) => summary,
            None if summary_later => Ok(()),
            None => {
                let summarizing = Instant::now();
                let summary = self.summarize_whole(meeting_id)?;
                summary_ms = summarizing.elapsed().as_millis() as u64;
                summary
            }
        };

        // A calendar recording where nothing came from the call (only this PC's own
        // microphone) is room audio, not the event: say so rather than file it under the
        // event's name (the Mac's #203).
        let labels: Vec<&str> = final_lines.iter().map(|line| line.speaker_label.as_str()).collect();
        let is_calendar = matches!(meeting.trigger, memory::MeetingTrigger::Calendar);
        if let Some(title) = api::meetings::in_call::room_audio_title(is_calendar, &meeting.title, &labels, ME).filter(|_| part.index == 1) {
            let renamed = self
                .store
                .call_blocking(move |s| s.set_meeting_title(meeting_id, &title).map_err(|e| e.to_string()))
                .map_err(|e| e.to_string());
            if let Err(e) | Ok(Err(e)) = renamed {
                tracing::warn!(meeting_id, error = %e, "could not retitle the room-audio recording");
            }
        }

        // Speaker names after the summary, then that summary once more with them (Mike,
        // 2026-11-05: the summary keeps M3.3's speed; names cost one more summary call).
        let mut resummarized = None;
        if self.name_speakers(meeting_id, &voices) {
            self.set_stage(meeting_id, Stage::Summarizing);
            let raw = transcript_text(&final_lines, started);
            let outcome = self.summarize(meeting_id, &raw, &named_notes);
            // A failure here leaves the first summary standing, so it doesn't mark the
            // meeting's summary failed; it does replace the first run's failure message.
            if outcome.is_ok() || summary.is_err() {
                record_summary(meeting_id, Some(audio), &outcome);
            }
            if outcome.is_ok() {
                // What Regenerate gives: with no edits, the new summary's action items replace
                // the first one's (seeded if the meeting was opened meanwhile); edits are kept.
                let now = now_ms();
                let applied = self.store.call_blocking(move |s| apply_generated_action_items(s, meeting_id, now));
                if let Err(e) | Ok(Err(e)) = applied.map_err(|e| e.to_string()) {
                    tracing::warn!(meeting_id, error = %e, "could not apply the named summary's action items");
                }
            }
            if let Err(e) = &outcome {
                tracing::warn!(meeting_id, error = %e, "the summary with speaker names failed; the first one stays");
            }
            resummarized = Some(outcome.is_ok());
        }

        tracing::info!(
            meeting_id,
            audio_s = audio_seconds,
            threads,
            transcribe_ms,
            summary_ms,
            diarize_ms = diarizing.elapsed().as_millis() as u64,
            segments = count,
            summarized = summary.is_ok(),
            voices = voices.len(),
            resummarized = ?resummarized,
            "meeting pipeline timings"
        );
        Ok(audio_seconds)
    }

    /// Trims a meeting "Still in a meeting?" stopped to 30 s after its last words and drops the
    /// segments past the cut (starting at or after it, as core cuts). Nothing said, or nothing to
    /// cut: unchanged. A failed trim keeps the whole recording.
    fn auto_trim(
        &self,
        meeting_id: i64,
        system: Vec<transcribe::TranscriptSegment>,
        mic: Vec<transcribe::TranscriptSegment>,
    ) -> (Vec<transcribe::TranscriptSegment>, Vec<transcribe::TranscriptSegment>) {
        let all: Vec<Line> = lines_from(&system, |_| String::new()).into_iter().chain(lines_from(&mic, |_| String::new())).collect();
        let Some(keep_ms) = super::trim::auto_keep_ms(&all) else {
            tracing::info!(meeting_id, "nothing was said, so the quiet recording isn't trimmed");
            return (system, mic);
        };
        let recordings = self.paths.recordings.clone();
        let cut = self.store.call_blocking(move |s| super::trim::cut(s, &recordings, meeting_id, keep_ms));
        match cut.map_err(|e| e.to_string()) {
            Ok(Ok(Some(_))) => {
                tracing::info!(meeting_id, keep_ms, "trimmed the quiet end of the recording");
                let keep = |s: &transcribe::TranscriptSegment| s.start_cs * 10 < keep_ms;
                (system.into_iter().filter(keep).collect(), mic.into_iter().filter(keep).collect())
            }
            Ok(Ok(None)) => (system, mic),
            Ok(Err(e)) | Err(e) => {
                tracing::warn!(meeting_id, error = %e, "could not trim the quiet end; keeping the whole recording");
                (system, mic)
            }
        }
    }

    /// Names the meeting's diarized speakers (speaker names spec): a known voice is confirmed,
    /// the rest guessed from the invitees, on the slow lane with the summary's model and
    /// routing. True when some speaker has a name to put in the summary. Never fails the
    /// meeting: any error leaves "Speaker N". A meeting of several parts isn't named, since
    /// speaker ids restart in each part (`recheck_part_names` checks its earlier ones).
    fn name_speakers(&self, meeting_id: i64, voices: &[(i32, Vec<f32>)]) -> bool {
        if voices.is_empty() {
            return false;
        }
        let (routing, ollama_model, instructions, remember) = {
            let settings = self.settings.lock().unwrap();
            let routing = settings.routing();
            (routing.clone(), routing.ollama_model.clone(), settings.instructions(PromptSurface::MeetingSummary), settings.remember_voices())
        };
        let keys = match ApiKeys::load(&*self.secrets) {
            Ok(keys) => keys,
            Err(e) => {
                tracing::warn!(meeting_id, error = %e, "speaker names: the API keys didn't load; naming from voices and invitees only");
                ApiKeys::default()
            }
        };
        let config = routing.routing_config(&keys, &instructions);
        let voices = voices.to_vec();
        // Part of the post-meeting summary the user is waiting for (PR 874).
        let _gate = crate::user_model_gate::enter();
        let named = self.slow_store.call_blocking(move |s| -> Result<Option<usize>, String> {
            if s.meeting_parts(meeting_id).map_err(|e| e.to_string())?.len() > 1 {
                return Ok(None);
            }
            let speakers = api::speaker_names::assign_meeting_speakers(s, meeting_id, &voices, &ollama_model, &config, remember).map_err(|e| e.to_string())?;
            Ok(Some(speakers.iter().filter(|sp| sp.name.is_some()).count()))
        });
        match named.map_err(|e| e.to_string()) {
            Ok(Ok(Some(count))) => {
                tracing::info!(meeting_id, named = count, remember, "named the meeting's speakers");
                count > 0
            }
            Ok(Ok(None)) => {
                tracing::info!(meeting_id, "a meeting of several parts keeps \"Speaker N\"");
                false
            }
            Ok(Err(e)) | Err(e) => {
                tracing::warn!(meeting_id, error = %e, "naming the speakers failed; they stay \"Speaker N\"");
                false
            }
        }
    }

    /// Diarizes the system channel and relabels its segments "Speaker N", with each
    /// speaker's voice for naming. Any failure keeps "Others" and no voices: a missing
    /// model, an unreadable WAV, or no speech at all.
    fn label_system_channel(
        &self,
        segments: &[transcribe::TranscriptSegment],
        wav: Option<&Path>,
        speakers: Option<i32>,
    ) -> (Vec<Line>, Vec<(i32, Vec<f32>)>) {
        let keep_others = || (lines_from(segments, |_| OTHERS.to_string()), Vec::new());
        let (Some(wav), false) = (wav, segments.is_empty()) else { return keep_others() };
        #[cfg(not(target_arch = "x86_64"))]
        {
            // The Arm64 build has no diarization yet (Cargo.toml).
            let _ = (wav, speakers);
            tracing::info!("this build doesn't split speakers; the system channel stays \"Others\"");
            keep_others()
        }
        #[cfg(target_arch = "x86_64")]
        self.diarize_system_channel(segments, wav, speakers, keep_others)
    }

    #[cfg(target_arch = "x86_64")]
    fn diarize_system_channel(
        &self,
        segments: &[transcribe::TranscriptSegment],
        wav: &Path,
        speakers: Option<i32>,
        keep_others: impl Fn() -> (Vec<Line>, Vec<(i32, Vec<f32>)>),
    ) -> (Vec<Line>, Vec<(i32, Vec<f32>)>) {
        let models = diarize::DiarizationModelPaths {
            segmentation_model_path: self.paths.segmentation_model(),
            embedding_model_path: self.paths.speaker_embedding_model(),
        };
        if !models.segmentation_model_path.is_file() || !models.embedding_model_path.is_file() {
            tracing::info!("no diarization models installed; the system channel stays \"Others\"");
            return keep_others();
        }
        match diarize::diarize_with_voices(wav, &models, speakers, Some(pipeline_threads())) {
            Ok(diarization) => {
                let speaker_segments = diarization.segments;
                let labelled = diarize::label_speakers(segments, &speaker_segments);
                let speakers_found: std::collections::HashSet<i32> = speaker_segments.iter().map(|s| s.speaker_id).collect();
                tracing::info!(speakers = speakers_found.len(), voices = diarization.voices.len(), turns = speaker_segments.len(), "diarized the system channel");
                let lines = labelled
                    .iter()
                    .map(|l| Line {
                        speaker_label: l.speaker_id.map_or_else(|| OTHERS.to_string(), speaker_label),
                        start_cs: l.start_cs,
                        end_cs: l.end_cs,
                        text: l.text.clone(),
                    })
                    .collect();
                (lines, diarization.voices.into_iter().map(|v| (v.speaker_id, v.embedding)).collect())
            }
            Err(e) => {
                tracing::warn!(error = %e, "diarization failed; the system channel stays \"Others\"");
                keep_others()
            }
        }
    }
}

/// What a failed "Re-summarize with Whimbrel" says, from core's `fallback_reason` code (the
/// Mac's `SummaryFallbackNotice.failureMessage`; one whole sentence per cause).
pub fn resummarize_failure(reason: &str) -> String {
    match reason {
        "not_signed_in" | "no_device_key" | "unauthorized" => tr("Couldn't re-summarize because you are not signed in to Whimbrel.", &[]),
        "budget" | "credit_exhausted" => tr("Couldn't re-summarize because your Whimbrel AI credit or budget ran out.", &[]),
        "model_unavailable" => tr("Couldn't re-summarize because Whimbrel does not offer the chosen model.", &[]),
        "local_only" => tr("Couldn't re-summarize because local-only mode is on.", &[]),
        _ => tr("Couldn't re-summarize because Whimbrel was not available.", &[]),
    }
}

/// The sentence the summary-failure marker holds for a failed summary, in the UI language: the sentences `ui/src/errors.ts`
/// shows for the same failures (the Mac's `userFacingMessage`), so "What went wrong" never shows a code, a Debug name or an
/// error from below. Only the provider's own reason, worded for the user, gets through; anything else is a log line, and the
/// page says it did not work.
pub fn summary_failure_message(err: &CommandError) -> String {
    match err {
        CommandError::SpendCap { scope, spent_cents, cap_cents } => {
            let (spent, cap) = (spent_cents.to_string(), cap_cents.to_string());
            let params = [("spent", spent.as_str()), ("cap", cap.as_str())];
            match scope {
                crate::error::SpendScope::User => tr("You've reached today's spend cap ({spent}¢ of {cap}¢). It resets at midnight UTC, or raise it in Settings.", &params),
                _ => tr("Whimbrel's app-wide spend limit for today is reached ({spent}¢ of {cap}¢). Try again tomorrow.", &params),
            }
        }
        CommandError::BudgetSpent { provider, spent_cents, budget_cents } => {
            let label = match provider.as_str() {
                "anthropic" => "Anthropic",
                "openai" => "OpenAI",
                "google" => "Google",
                "openrouter" => "OpenRouter",
                "whimbrel" => "Whimbrel AI",
                _ => "AI",
            };
            let dollars = |cents: &i64| format!("${:.2}", *cents as f64 / 100.0);
            let (spent, budget) = (dollars(spent_cents), dollars(budget_cents));
            tr("Your {provider} budget for this month is spent ({spent} of {budget}). Raise it in Settings → AI.", &[("provider", label), ("spent", &spent), ("budget", &budget)])
        }
        CommandError::ProviderFailure { reason } => match reason.as_ref().map(|r| (r, r.message())) {
            Some((_, Some(message))) => message,
            Some((crate::error::ProviderFailureReason::LocalModelMissing, None)) => tr("No local model is installed.", &[]),
            _ => tr("No model provider could answer. Check that Ollama is running or that a hosted provider has a key in Settings.", &[]),
        },
        other => {
            tracing::warn!(error = %other, "the summary failed for a reason that is not the user's to read");
            tr("That did not work. Try again.", &[])
        }
    }
}

/// Same for an error that is not a `CommandError` (a store or key-reading failure on the way): its text goes to the log only.
fn summary_failure_unreadable(raw: &str) -> String {
    tracing::warn!(error = %raw, "the summary failed for a reason that is not the user's to read");
    tr("That did not work. Try again.", &[])
}

/// The Mac's label for a diarized speaker: 0-based ids become "Speaker 1", "Speaker 2".
pub fn speaker_label(speaker_id: i32) -> String {
    format!("Speaker {}", speaker_id + 1)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn lines_from(segments: &[transcribe::TranscriptSegment], label: impl Fn(&transcribe::TranscriptSegment) -> String) -> Vec<Line> {
    segments
        .iter()
        // core's `Transcriber` drops whisper's non-speech markers itself (#167).
        .filter(|s| !s.text.trim().is_empty())
        .map(|s| Line { speaker_label: label(s), start_cs: s.start_cs, end_cs: s.end_cs, text: s.text.clone() })
        .collect()
}

/// What the pipeline still owes a channel once the meeting has stopped. Pure, so the
/// decision can be tested without a model.
#[derive(Debug, PartialEq, Eq)]
pub enum Remaining<'a> {
    /// The stream never recorded anything.
    Nothing,
    /// Transcription during the meeting got nowhere — no model, a failure, or a meeting
    /// shorter than one slice — so the pipeline does all of it, exactly as M3.3 shipped.
    Whole(&'a Path),
    /// Only what was recorded after this byte.
    Tail(&'a Path, u64),
}

pub fn remaining(path: Option<&Path>, cursor: u64) -> Remaining<'_> {
    match (path, cursor) {
        (None, _) => Remaining::Nothing,
        (Some(path), 0) => Remaining::Whole(path),
        (Some(path), cursor) => Remaining::Tail(path, cursor),
    }
}

/// One channel's segments: what transcription during the meeting already has, plus
/// whatever came after its cursor.
fn finish_channel(
    speech: &dyn Speech,
    path: Option<&Path>,
    mut done: Vec<transcribe::TranscriptSegment>,
    cursor: u64,
    slices: &Path,
    threads: i32,
    plan: &mut Plan,
) -> Result<Vec<transcribe::TranscriptSegment>, String> {
    // Before either way of transcribing: speaker labels and compression read the header too (issue 1564).
    if let Some(Err(e)) = path.map(repair_wav_header) {
        tracing::warn!(path = ?path, error = %e, "could not check the WAV header");
    }
    match remaining(path, cursor) {
        Remaining::Nothing => Ok(Vec::new()),
        Remaining::Whole(path) => transcribe_channel(speech, path, threads, plan),
        Remaining::Tail(path, cursor) => {
            super::live::finish_tail(speech, path, cursor, &mut done, slices, threads, plan)?;
            Ok(done)
        }
    }
}

fn transcribe_channel(
    speech: &dyn Speech,
    path: &Path,
    threads: i32,
    plan: &mut Plan,
) -> Result<Vec<transcribe::TranscriptSegment>, String> {
    let transcribed = speech.run(path, threads, plan).map_err(|e| format!("{} didn't transcribe: {e}", path.display()))?;
    plan.observe(&transcribed);
    Ok(transcribed.segments)
}

/// The stored lines of a meeting with no transcript file that opens here. A library restored from another computer keeps
/// the path of a file that was only there, so a file that didn't open is an error only when there are no lines either.
fn lines_or_error(segments: &[memory::MeetingTranscriptSegment], start: i64, unopened: Option<std::io::Error>) -> Result<String, CommandError> {
    if !segments.is_empty() {
        return Ok(segments_text(segments, start));
    }
    Err(CommandError::invalid_input(match unopened {
        Some(e) => tr("Its transcript didn't open: {error}", &[("error", &e.to_string())]),
        None => tr("This meeting has no transcript to summarize.", &[]),
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_missing_transcript_file_falls_back_to_the_stored_lines() {
        let line = memory::MeetingTranscriptSegment {
            id: 0,
            meeting_id: 1,
            meeting_title: String::new(),
            start_cs: 0,
            speaker_label: "Ana".into(),
            text: "Morning.".into(),
        };
        let gone = || Some(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(super::lines_or_error(&[line], 0, gone()).unwrap().ends_with("Ana: Morning."));
        assert!(super::lines_or_error(&[], 0, gone()).is_err());
        assert!(super::lines_or_error(&[], 0, None).is_err());
    }

    #[test]
    fn stored_segments_read_as_the_summary_transcript_timed_from_the_start() {
        let segment = |start_cs, speaker: &str, text: &str| memory::MeetingTranscriptSegment {
            id: 0,
            meeting_id: 1,
            meeting_title: String::new(),
            start_cs,
            speaker_label: speaker.to_string(),
            text: text.to_string(),
        };
        let start = chrono::TimeZone::with_ymd_and_hms(&chrono::Local, 2026, 11, 1, 9, 30, 0).unwrap().timestamp_millis();
        let text = super::segments_text(&[segment(0, "Ana", "Morning."), segment(6_150, "Speaker", "Hi.")], start);
        assert_eq!(text, "[09:30:00] Ana: Morning.\n[09:31:01] Speaker: Hi.");
        assert_eq!(super::segments_text(&[], start), "");
    }

    #[test]
    fn the_summary_transcript_names_speakers_and_lists_the_invitees() {
        use memory::speaker_names::{Attendee, MeetingSpeaker, NameStatus};
        let named = |id, name: &str, status| MeetingSpeaker { speaker_id: id, person_key: Some(name.to_lowercase()), name: Some(name.into()), status: Some(status) };
        let speakers = [named(0, "Sam", NameStatus::Confirmed), named(1, "Ana", NameStatus::Guess)];
        let invitees = [Attendee { name: "Sam".into(), email: None }, Attendee { name: "Ana".into(), email: Some("ana@x.test".into()) }];
        let raw = "[10:00:01] Me: Hi.\n[10:00:03] Speaker 1: Hello: all.\n[10:00:05] Speaker 2: Hey.\n[10:00:07] Speaker 3: Late.";
        assert_eq!(
            super::named_transcript(raw, &speakers, &invitees),
            "Invitees: Sam, Ana\n[10:00:01] Me: Hi.\n[10:00:03] Sam: Hello: all.\n[10:00:05] Ana (unconfirmed): Hey.\n[10:00:07] Speaker 3: Late."
        );
        assert_eq!(super::named_transcript(raw, &[], &[]), raw, "no names and no invitees: as written");
        let headed = "Invitees: Sam\n[10:00:01] Me: Hi.";
        assert_eq!(super::named_transcript(headed, &speakers, &invitees), headed, "one header, not two");
        assert_eq!(super::named_transcript("", &speakers, &invitees), "", "an empty transcript gets no header");
    }

    use super::*;

    /// A finished two-recording meeting: part 2 starts 60 s after part 1.
    fn continued_meeting(s: &memory::Store, audio: [&str; 2]) -> i64 {
        let id = s
            .insert_meeting(&memory::NewMeeting {
                device_id: "this-pc".into(),
                start_unix_ms: 1_000,
                end_unix_ms: None,
                title: "M".into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: Some(audio[0].into()),
                status: MeetingStatus::Recording,
            })
            .unwrap();
        for (start, path) in [(1_000, audio[0]), (61_000, audio[1])] {
            s.begin_meeting_part(id, start, None).unwrap();
            s.end_open_meeting_part(id, start + 30_000, Some(path)).unwrap();
        }
        s.complete_meeting(id, 91_000, Some(audio[1])).unwrap();
        id
    }

    fn line(speaker: &str, text: &str) -> Line {
        Line { speaker_label: speaker.into(), start_cs: 100, end_cs: 200, text: text.into() }
    }

    #[test]
    fn an_earlier_part_landing_late_keeps_the_later_parts_live_lines() {
        let s = memory::Store::open_in_memory().unwrap();
        let id = continued_meeting(&s, ["system-audio-A.wav", "system-audio-B.wav"]);
        let row = memory::live::NewLiveSegment { meeting_id: id, channel: "mic".into(), chunk_index: 0, speaker_label: ME.into(), start_cs: 100, end_cs: 190, text: "now".into() };
        s.insert_live_segments(&[row]).unwrap();

        store_lines(&s, id, Part { index: 1, continued: true }, &[line(ME, "first")]).unwrap();
        assert_eq!(s.list_live_segments(id).unwrap().len(), 1, "part 2 has no transcript yet");

        store_lines(&s, id, Part { index: 2, continued: true }, &[line(ME, "second")]).unwrap();
        assert!(s.list_live_segments(id).unwrap().is_empty());
    }

    #[test]
    fn a_run_is_for_the_part_that_recorded_its_file() {
        let s = memory::Store::open_in_memory().unwrap();
        let id = continued_meeting(&s, [r"C:\rec\system-audio-A.wav", r"C:\rec\system-audio-B.wav"]);
        // Either channel's file, compressed or not.
        for (file, index) in [(r"C:\rec\mic-audio-A.wav", 1), (r"C:\rec\system-audio-B.m4a", 2)] {
            assert_eq!(part_of(&s, id, Path::new(file)).unwrap(), Part { index, continued: true });
        }
        assert!(part_of(&s, id, Path::new(r"C:\rec\system-audio-C.wav")).is_err(), "no part recorded it");
    }

    #[test]
    fn a_later_part_lands_after_the_first_with_its_own_speaker_numbers() {
        let s = memory::Store::open_in_memory().unwrap();
        let id = continued_meeting(&s, [r"C:\rec\system-audio-A.wav", r"C:\rec\system-audio-B.wav"]);
        let (one, two) = (Part { index: 1, continued: true }, Part { index: 2, continued: true });
        store_transcript_file(&s, id, one, "a.txt", None).unwrap();
        store_lines(&s, id, one, &[line("Speaker 1", "first")]).unwrap();
        store_transcript_file(&s, id, two, "b.txt", Some("typed")).unwrap();
        for _ in 0..2 {
            store_lines(&s, id, two, &[line("Speaker 1", "second"), line(ME, "mine")]).unwrap();
        }

        let rows = s.get_transcript_segments_page(id, 0, 10).unwrap().0;
        let got: Vec<_> = rows.iter().map(|r| (r.start_cs, r.speaker_label.as_str(), r.text.as_str())).collect();
        assert_eq!(got, [(100, "Speaker 1", "first"), (6_100, "Speaker 101", "second"), (6_100, ME, "mine")]);
        let meeting = s.get_meeting(id).unwrap().unwrap();
        assert_eq!((meeting.transcript_path.as_deref(), meeting.notes.as_deref()), (Some("a.txt"), Some("typed")));
        assert!(s.meeting_parts(id).unwrap().iter().all(|p| p.transcribed));
    }

    #[test]
    fn the_launch_repair_finds_a_later_part_with_no_transcript() {
        let dir = std::env::temp_dir().join(format!("whimbrel-later-part-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = ["A", "B"].map(|stamp| dir.join(format!("system-audio-{stamp}.wav")).to_string_lossy().into_owned());
        for path in &audio {
            std::fs::write(path, b"x").unwrap();
        }
        let s = memory::Store::open_in_memory().unwrap();
        let id = continued_meeting(&s, [&audio[0], &audio[1]]);
        let recent = s.recent_meetings(10).unwrap();
        assert_eq!(later_parts_needing_pipeline(&s, &recent, "this-pc"), [(id, audio[1].clone())]);
        assert!(later_parts_needing_pipeline(&s, &recent, "a-mac").is_empty());
        s.set_meeting_part_transcript(id, 2, "b.txt").unwrap();
        assert!(later_parts_needing_pipeline(&s, &recent, "this-pc").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An empty folder of this test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whimbrel-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Three recordings, A, B and C, a minute apart, with A and C's audio in `dir`.
    fn three_recordings(s: &memory::Store, dir: &Path) -> i64 {
        let audio = ["A", "B", "C"].map(|stamp| dir.join(format!("system-audio-{stamp}.wav")).to_string_lossy().into_owned());
        for path in [&audio[0], &audio[2]] {
            std::fs::write(path, b"x").unwrap();
        }
        let id = continued_meeting(s, [&audio[0], &audio[1]]);
        s.begin_meeting_part(id, 121_000, None).unwrap();
        s.end_open_meeting_part(id, 151_000, Some(&audio[2])).unwrap();
        id
    }

    fn stamps(files: &[RecordingFiles]) -> Vec<String> {
        files.iter().filter_map(|f| f.audio_path().and_then(stamp_of)).collect()
    }

    #[test]
    fn transcribe_again_takes_every_recording_still_on_this_pc() {
        let dir = scratch("again-three");
        let s = memory::Store::open_in_memory().unwrap();
        let id = three_recordings(&s, &dir);
        let found = |s: &memory::Store| stamps(&stored_recordings(s, &s.get_meeting(id).unwrap().unwrap(), &dir).unwrap());
        assert_eq!(found(&s), ["A", "C"], "B's audio is gone");
        // A compressed microphone track is enough.
        std::fs::write(dir.join("mic-audio-B.m4a"), b"x").unwrap();
        assert_eq!(found(&s), ["A", "B", "C"]);
        // A part still being recorded is left alone.
        std::fs::write(dir.join("system-audio-D.wav"), b"x").unwrap();
        let open = s.begin_meeting_part(id, 181_000, None).unwrap();
        s.set_meeting_part_audio(id, open, &dir.join("system-audio-D.wav").to_string_lossy()).unwrap();
        assert_eq!(found(&s), ["A", "B", "C"]);
    }

    #[test]
    fn a_meeting_without_part_rows_is_its_row_s_recording() {
        let dir = scratch("again-one");
        let audio = dir.join("system-audio-A.wav");
        std::fs::write(&audio, b"x").unwrap();
        let s = memory::Store::open_in_memory().unwrap();
        let id = s
            .insert_meeting(&memory::NewMeeting {
                device_id: "this-pc".into(),
                start_unix_ms: 1_000,
                end_unix_ms: Some(2_000),
                title: "M".into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: Some(audio.to_string_lossy().into_owned()),
                status: MeetingStatus::Completed,
            })
            .unwrap();
        let meeting = s.get_meeting(id).unwrap().unwrap();
        assert_eq!(stamps(&stored_recordings(&s, &meeting, &dir).unwrap()), ["A"]);
        std::fs::remove_file(&audio).unwrap();
        assert!(stored_recordings(&s, &meeting, &dir).unwrap().is_empty());
    }

    #[test]
    fn a_continued_meeting_s_transcript_is_every_part_s_lines() {
        let s = memory::Store::open_in_memory().unwrap();
        let id = continued_meeting(&s, [r"C:\rec\system-audio-A.wav", r"C:\rec\system-audio-B.wav"]);
        for (index, text) in [(1, "first"), (2, "second")] {
            store_lines(&s, id, Part { index, continued: true }, &[line(ME, text)]).unwrap();
        }
        let whole = continued_transcript(&s, id).unwrap().expect("two recordings");
        assert!(whole.contains("first") && whole.contains("second"), "{whole}");

        let one = s
            .insert_meeting(&memory::NewMeeting {
                device_id: "this-pc".into(),
                start_unix_ms: 1_000,
                end_unix_ms: Some(2_000),
                title: "M".into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: MeetingStatus::Completed,
            })
            .unwrap();
        assert_eq!(continued_transcript(&s, one).unwrap(), None, "one recording reads its own file");
    }

    #[test]
    fn a_continued_meeting_says_when_any_recording_failed_or_all_were_silent() {
        let dir = scratch("part-notices");
        let audio = ["A", "B"].map(|stamp| dir.join(format!("system-audio-{stamp}.wav")).to_string_lossy().into_owned());
        let s = memory::Store::open_in_memory().unwrap();
        let id = continued_meeting(&s, [&audio[0], &audio[1]]);
        let notice = |has_transcript| meeting_notice(&s, &s.get_meeting(id).unwrap().unwrap(), has_transcript).unwrap();
        assert_eq!(notice(false), None, "not run yet");

        std::fs::write(dir.join("transcription-failed-B.marker"), "It broke.").unwrap();
        let failed = Some(TranscriptionNotice::Failed { message: "It broke.".into() });
        assert_eq!(notice(true), failed, "part 1's transcript doesn't hide part 2's failure");
        std::fs::remove_file(dir.join("transcription-failed-B.marker")).unwrap();

        for index in [1, 2] {
            s.set_meeting_part_transcript(id, index, "t.txt").unwrap();
        }
        assert_eq!(notice(true), Some(TranscriptionNotice::NoSpeech), "both run, no lines");
        store_lines(&s, id, Part { index: 2, continued: true }, &[line(ME, "hello")]).unwrap();
        assert_eq!(notice(true), None, "one silent part is nothing to report");

        // Part 1 found silent before the resume: a marker, and never marked transcribed.
        let resumed = continued_meeting(&s, [&audio[0], &audio[1]]);
        std::fs::write(dir.join("no-speech-A.marker"), b"").unwrap();
        s.set_meeting_part_transcript(resumed, 2, "t.txt").unwrap();
        let after = meeting_notice(&s, &s.get_meeting(resumed).unwrap().unwrap(), false).unwrap();
        assert_eq!(after, Some(TranscriptionNotice::NoSpeech));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_summary_s_action_items_reach_an_unedited_note() {
        let s = memory::Store::open_in_memory().unwrap();
        let id = continued_meeting(&s, [r"C:\rec\system-audio-A.wav", r"C:\rec\system-audio-B.wav"]);
        let summarized = |item: &str| {
            s.update_meeting_summary(id, "t", &[], &[item.to_string()], &[], "p", "m").unwrap();
        };
        let items = || s.list_meeting_action_items(id).unwrap().into_iter().map(|a| a.text).collect::<Vec<_>>();
        summarized("from part 1");
        s.seed_meeting_action_items_from_generated(id, &["from part 1".into()], 10).unwrap();
        summarized("from both");
        apply_generated_action_items(&s, id, 20).unwrap();
        assert_eq!(items(), ["from both"]);

        // An item the user touched keeps the note as it is.
        let first = s.list_meeting_action_items(id).unwrap().remove(0);
        s.set_meeting_action_item_completed(first.id, true, 30).unwrap();
        summarized("later");
        apply_generated_action_items(&s, id, 40).unwrap();
        assert_eq!(items(), ["from both"]);

        // Unless the user chose the new summary over their edits.
        replace_note_with_summary(&s, id, 50).unwrap();
        assert_eq!(items(), ["later"]);
    }

    #[test]
    fn a_part_transcribed_again_drops_the_names_whose_voice_changed() {
        use memory::speaker_names::NameStatus;
        let s = memory::Store::open_in_memory().unwrap();
        let id = continued_meeting(&s, [r"C:\rec\system-audio-A.wav", r"C:\rec\system-audio-B.wav"]);
        let (one, other) = (vec![1.0_f32, 0.0], vec![0.0_f32, 1.0]);
        // Speakers 1 and 2 of part 1, and speaker 1 of part 2.
        s.save_meeting_voices(id, &[(0, one.clone()), (1, other.clone()), (100, one.clone())], true).unwrap();
        for speaker in [0, 1, 100] {
            s.set_meeting_speaker(id, speaker, Some("someone"), Some(NameStatus::Confirmed)).unwrap();
        }
        let named = || {
            let mut ids: Vec<i32> = s.meeting_speakers(id).unwrap().into_iter().filter(|p| p.person_key.is_some()).map(|p| p.speaker_id).collect();
            ids.sort_unstable();
            ids
        };
        // Part 2 again, its first speaker now the other voice. Part 1's names are not its business.
        recheck_part_names(&s, id, Part { index: 2, continued: true }, &[(0, other.clone()), (1, one.clone())], true).unwrap();
        assert_eq!(named(), [0, 1]);
        assert_eq!(s.meeting_speakers(id).unwrap().len(), 3, "no new speaker rows");
        // Part 1 again, its voices unchanged.
        recheck_part_names(&s, id, Part { index: 1, continued: true }, &[(0, one), (1, other)], true).unwrap();
        assert_eq!(named(), [0, 1]);
    }

    fn meeting(attendees: &[&str], estimated: Option<i32>) -> Meeting {
        Meeting {
            id: 1,
            device_id: "this-pc".into(),
            start_unix_ms: 0,
            end_unix_ms: None,
            title: "M".into(),
            attendees: attendees.iter().map(|a| a.to_string()).collect(),
            trigger: memory::MeetingTrigger::Manual,
            audio_path: None,
            status: MeetingStatus::Completed,
            transcript_path: None,
            notes: None,
            summary_tldr: None,
            summary_decisions: Vec::new(),
            summary_action_items: Vec::new(),
            summary_open_questions: Vec::new(),
            summary_provider: None,
            summary_model: None,
            local_seq: None,
            estimated_speaker_count: estimated.map(i64::from),
            away_outcome: None,
            away_outcome_at_unix_ms: None,
            keep_media: false,
        }
    }

    #[test]
    fn the_summary_gets_each_slides_text_in_capture_order() {
        let store = memory::Store::open_in_memory().unwrap();
        let id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: "this-pc".into(),
                start_unix_ms: 0,
                end_unix_ms: Some(1),
                title: "M".into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: MeetingStatus::Completed,
            })
            .unwrap();
        assert_eq!(slides_text(&store, id), "", "no slides, no slide input");
        for (at, text) in [(30, "Roadmap\nQ2"), (10, "Agenda"), (20, "  ")] {
            let snap = memory::NewMeetingSnapshot {
                meeting_id: id,
                captured_unix_ms: at,
                file_path: format!(r"C:\snaps\{at}.png"),
                width: 1,
                height: 1,
                ocr_text: text.into(),
            };
            store.insert_meeting_snapshot(&snap).unwrap();
        }
        assert_eq!(slides_text(&store, id), "Agenda\n\nRoadmap\nQ2", "capture order, blank slides left out");
    }

    #[test]
    fn the_stamp_comes_from_either_channels_file_name() {
        assert_eq!(stamp_of(Path::new(r"C:\rec\system-audio-2026-09-17T10-42-25.531Z.wav")).as_deref(), Some("2026-09-17T10-42-25.531Z"));
        assert_eq!(stamp_of(Path::new(r"C:\rec\mic-audio-S.wav")).as_deref(), Some("S"));
        assert_eq!(stamp_of(Path::new(r"C:\rec\notes.txt")), None);
    }

    #[test]
    fn a_stamp_parses_back_into_the_moment_it_was_made() {
        let started = started_at("2026-09-17T10-42-25.531Z").expect("parses");
        assert_eq!(started.to_utc().format("%Y-%m-%d %H:%M:%S%.3f").to_string(), "2026-09-17 10:42:25.531");
        assert_eq!(started_at("not-a-stamp"), None);
    }

    #[test]
    fn transcript_lines_carry_local_wall_clock_time() {
        let started = started_at("2026-09-17T10-42-25.000Z").unwrap();
        let lines = vec![
            Line { speaker_label: ME.into(), start_cs: 0, end_cs: 0, text: "morning".into() },
            Line { speaker_label: "Speaker 1".into(), start_cs: 9_050, end_cs: 9_050, text: "morning to you".into() },
        ];
        let text = transcript_text(&lines, started);
        let (first, second) = text.split_once('\n').unwrap();
        assert!(first.ends_with("] Me: morning"), "{first}");
        assert!(second.ends_with("] Speaker 1: morning to you"), "{second}");
        // 90.5 s apart, whatever the machine's time zone.
        let at = |line: &str| chrono::NaiveTime::parse_from_str(&line[1..9], "%H:%M:%S").unwrap();
        assert_eq!((at(second) - at(first)).num_seconds(), 90);
    }

    #[test]
    fn the_expected_speaker_count_prefers_attendees() {
        assert_eq!(expected_speakers(&meeting(&["a@x", "b@x"], Some(9))), Some(2));
        assert_eq!(expected_speakers(&meeting(&[], Some(3))), Some(3));
        assert_eq!(expected_speakers(&meeting(&[], None)), None);
    }

    #[test]
    fn a_failed_resummary_says_why_in_one_sentence_per_cause() {
        for r in ["not_signed_in", "no_device_key", "unauthorized"] {
            assert!(resummarize_failure(r).contains("not signed in"), "{r}");
        }
        assert!(resummarize_failure("budget").contains("credit or budget"));
        assert!(resummarize_failure("credit_exhausted").contains("credit or budget"));
        assert!(resummarize_failure("model_unavailable").contains("chosen model"));
        assert!(resummarize_failure("local_only").contains("local-only mode"));
        for r in ["timeout", "network", "rate_limited", "unavailable", "something_new"] {
            assert_eq!(resummarize_failure(r), "Couldn't re-summarize because Whimbrel was not available.");
        }
    }

    #[test]
    fn diarized_speakers_are_numbered_from_one() {
        assert_eq!(speaker_label(0), "Speaker 1");
        assert_eq!(speaker_label(4), "Speaker 5");
    }

    #[test]
    fn the_launch_repair_picks_only_this_devices_finished_meetings_whose_audio_is_still_there() {
        let dir = std::env::temp_dir().join(format!("whimbrel-repair-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("system-audio-S.wav");
        std::fs::write(&wav, b"x").unwrap();
        let with = |id: i64, device: &str, status, audio: Option<&Path>, transcript: Option<&str>| Meeting {
            id,
            device_id: device.into(),
            status,
            audio_path: audio.map(|p| p.to_string_lossy().into_owned()),
            transcript_path: transcript.map(str::to_string),
            ..meeting(&[], None)
        };
        let silent = dir.join("system-audio-Q.wav");
        std::fs::write(&silent, b"x").unwrap();
        std::fs::write(dir.join("no-speech-Q.marker"), b"").unwrap();
        let meetings = vec![
            with(1, "this-pc", MeetingStatus::Completed, Some(&wav), None),
            with(7, "this-pc", MeetingStatus::Completed, Some(&silent), None), // already found silent
            with(2, "this-pc", MeetingStatus::Completed, Some(&wav), Some("t.txt")),
            with(3, "a-mac", MeetingStatus::Completed, Some(&wav), None),
            with(4, "this-pc", MeetingStatus::Recording, Some(&wav), None),
            with(5, "this-pc", MeetingStatus::Completed, Some(Path::new(r"C:\gone\system-audio-X.wav")), None),
            with(6, "this-pc", MeetingStatus::Completed, None, None),
        ];
        assert_eq!(needs_pipeline(&meetings, "this-pc"), vec![1], "a recording marked silent is not retried");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_launch_repair_leaves_a_failed_meeting_for_transcribe_again_but_repairs_an_interrupted_one() {
        let dir = batch_dir("repair-failed");
        let interrupted = dir.join("system-audio-I.wav");
        let failed = dir.join("system-audio-F.wav");
        std::fs::write(&interrupted, b"x").unwrap();
        std::fs::write(&failed, b"x").unwrap();
        std::fs::write(dir.join("transcription-failed-F.marker"), "The transcription model didn't load").unwrap();
        let with = |id: i64, audio: &Path| Meeting {
            id,
            device_id: "this-pc".into(),
            status: MeetingStatus::Completed,
            audio_path: Some(audio.to_string_lossy().into_owned()),
            transcript_path: None,
            ..meeting(&[], None)
        };
        let meetings = vec![with(1, &interrupted), with(2, &failed)];
        assert_eq!(needs_pipeline(&meetings, "this-pc"), vec![1], "only the interrupted run is retried at launch");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_failure_marker_sits_next_to_the_audio_and_is_named_by_its_stamp() {
        assert_eq!(
            failure_marker(Path::new(r"C:\rec\mic-audio-2026-09-17T10-42-25.531Z.wav")),
            Some(PathBuf::from(r"C:\rec\transcription-failed-2026-09-17T10-42-25.531Z.marker"))
        );
        assert_eq!(failure_marker(Path::new(r"C:\rec\other.wav")), None);
    }

    #[test]
    fn the_notice_reads_the_markers_and_a_failure_wins_over_silence() {
        let dir = batch_dir("notice");
        let audio = dir.join("system-audio-N.wav");
        std::fs::write(&audio, b"x").unwrap();
        assert_eq!(transcription_notice(&audio), None, "no marker: never run, or interrupted");
        std::fs::write(no_speech_marker(&audio).unwrap(), b"").unwrap();
        assert_eq!(transcription_notice(&audio), Some(TranscriptionNotice::NoSpeech));
        std::fs::write(failure_marker(&audio).unwrap(), "  It broke.\n").unwrap();
        assert_eq!(transcription_notice(&audio), Some(TranscriptionNotice::Failed { message: "It broke.".into() }));
        clear_markers(&audio);
        assert_eq!(transcription_notice(&audio), None, "a new run starts with neither");
        clear_markers(&audio); // and clearing nothing is fine
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_silence_marker_sits_next_to_the_audio_and_is_named_by_its_stamp() {
        let marker = |p: &str| no_speech_marker(Path::new(p));
        assert_eq!(
            marker(r"C:\rec\system-audio-2026-09-17T10-42-25.531Z.wav"),
            Some(PathBuf::from(r"C:\rec\no-speech-2026-09-17T10-42-25.531Z.marker"))
        );
        assert_eq!(
            marker(r"C:\rec\mic-audio-2026-09-17T10-42-25.531Z.wav"),
            Some(PathBuf::from(r"C:\rec\no-speech-2026-09-17T10-42-25.531Z.marker")),
            "a microphone-only recording shares the stamp"
        );
        assert_eq!(marker(r"C:\rec\other.wav"), None, "not one of Whimbrel's recordings");
    }

    #[test]
    fn a_channel_transcribed_during_the_meeting_leaves_only_its_tail() {
        let path = Path::new("system-audio-S.wav");
        assert_eq!(remaining(Some(path), 1_920_044), Remaining::Tail(path, 1_920_044), "a minute in");
        assert_eq!(
            remaining(Some(path), 0),
            Remaining::Whole(path),
            "no model, a failed slice or a meeting shorter than one slice: the pipeline does all of it"
        );
        assert_eq!(remaining(None, 0), Remaining::Nothing, "this stream recorded nothing");
        assert_eq!(remaining(None, 999), Remaining::Nothing, "and a cursor without a file means nothing either");
    }

    /// A finished recording: a canonical header and `seconds` of silence.
    fn wav(path: &Path, seconds: u32) {
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for _ in 0..seconds * 16_000 {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
    }

    fn batch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whimbrel-batch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn batch_forces_stored_language() {
        use crate::meetings::spoken::tests::{chunk, FakeSpeech};
        let dir = batch_dir("stored");
        let (system, mic) = (dir.join("system-audio-S.wav"), dir.join("mic-audio-S.wav"));
        wav(&system, 2);
        wav(&mic, 2);
        let speech = FakeSpeech::new(vec![chunk(2, Some("es")), chunk(1, Some("es"))]);
        let mut plan = Plan::choose(true, true, Some("es"));
        finish_channel(&speech, Some(&system), Vec::new(), 0, &dir, 1, &mut plan).unwrap();
        finish_channel(&speech, Some(&mic), Vec::new(), 0, &dir, 1, &mut plan).unwrap();
        let asked: Vec<_> = speech.asked().into_iter().map(|p| (p.multilingual(), p.language)).collect();
        let es = (true, Some("es".to_string()));
        assert_eq!(asked, [es.clone(), es], "both channels forced, nothing detected");
        assert_eq!(spoken::language_to_store(true, Some("es"), plan.language.as_deref()), None, "already stored");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn batch_detects_on_the_system_channel_and_forces_the_mic() {
        use crate::meetings::spoken::tests::{chunk, FakeSpeech};
        let dir = batch_dir("detect");
        let (system, mic) = (dir.join("system-audio-S.wav"), dir.join("mic-audio-S.wav"));
        wav(&system, 2);
        wav(&mic, 2);
        let speech = FakeSpeech::new(vec![chunk(3, Some("fr")), chunk(1, Some("en"))]);
        let mut plan = Plan::choose(true, true, None);
        finish_channel(&speech, Some(&system), Vec::new(), 0, &dir, 1, &mut plan).unwrap();
        finish_channel(&speech, Some(&mic), Vec::new(), 0, &dir, 1, &mut plan).unwrap();
        let asked: Vec<_> = speech.asked().into_iter().map(|p| p.language).collect();
        assert_eq!(asked, [None, Some("fr".to_string())]);
        assert_eq!(spoken::language_to_store(true, None, plan.language.as_deref()), Some("fr".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn english_mode_unchanged() {
        use crate::meetings::spoken::tests::{chunk, FakeSpeech};
        let dir = batch_dir("english");
        let mic = dir.join("mic-audio-S.wav");
        wav(&mic, 2);
        let speech = FakeSpeech::new(vec![chunk(2, Some("en"))]);
        // Off: whatever is stored, and whether or not the multilingual model is there.
        for (model_present, stored) in [(false, None), (true, None), (true, Some("es"))] {
            let mut plan = Plan::choose(false, model_present, stored);
            assert_eq!(plan, Plan::english());
            finish_channel(&speech, Some(&mic), Vec::new(), 0, &dir, 1, &mut plan).unwrap();
            assert_eq!(plan, Plan::english(), "nothing locks");
            assert_eq!(spoken::language_to_store(false, stored, plan.language.as_deref()), None, "nothing is written");
        }
        assert!(speech.asked().iter().all(|p| *p == Plan::english()), "the English model, forced to English, every time");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Most of the meeting was transcribed while it was recorded, then the recording didn't stop cleanly (issue 1564).
    #[test]
    fn a_header_is_repaired_when_only_the_tail_is_left_to_transcribe() {
        use crate::meetings::spoken::tests::FakeSpeech;
        let dir = std::env::temp_dir().join(format!("whimbrel-tail-header-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("system-audio-S.wav");
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        (0..32_000).for_each(|_| w.write_sample(5i16).unwrap());
        w.finalize().unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[4..8].fill(0);
        bytes[40..44].fill(0);
        std::fs::write(&path, &bytes).unwrap();

        finish_channel(&FakeSpeech::new(Vec::new()), Some(&path), Vec::new(), 44 + 32_000, &dir, 1, &mut Plan::english()).unwrap();
        assert_eq!(hound::WavReader::open(&path).unwrap().duration(), 32_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unfinalized_wav_header_is_repaired_from_the_file_length() {
        let dir = std::env::temp_dir().join(format!("whimbrel-wav-header-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("system-audio-S.wav");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&0u32.to_le_bytes()); // unfinalized
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&[0u8; 20]);
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&0u32.to_le_bytes()); // unfinalized
        bytes.extend_from_slice(&[7u8; 100]);
        std::fs::write(&path, &bytes).unwrap();

        assert!(repair_wav_header(&path).unwrap());
        let patched = std::fs::read(&path).unwrap();
        assert_eq!(u32::from_le_bytes(patched[4..8].try_into().unwrap()), 136);
        assert_eq!(u32::from_le_bytes(patched[40..44].try_into().unwrap()), 100);
        assert!(!repair_wav_header(&path).unwrap(), "a finalized header is left alone");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod paused_tests {
    use super::*;

    fn seg(start_cs: i64, end_cs: i64, text: &str) -> transcribe::TranscriptSegment {
        transcribe::TranscriptSegment { start_cs, end_cs, text: text.into() }
    }

    #[test]
    fn what_the_model_hears_in_the_silence_of_a_pause_is_dropped() {
        let mut spans = super::super::pause_clock::PausedSpans::default();
        spans.open(6_000);
        spans.close(12_000);
        let kept = without_paused(vec![seg(100, 400, "hello"), seg(7_000, 7_200, "Thanks for watching."), seg(12_500, 12_800, "back")], &spans);
        assert_eq!(kept.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["hello", "back"]);
    }

    #[test]
    fn the_first_sentence_after_resume_survives_when_whisper_times_it_from_inside_the_pause() {
        // The real-PC run: paused 0:36 to 1:09, and whisper started the sentence spoken right after Resume at 0:42.
        let mut spans = super::super::pause_clock::PausedSpans::default();
        spans.open(3_600);
        spans.close(6_900);
        let kept = without_paused(
            vec![seg(3_000, 3_550, "We will buy the shingles."), seg(4_200, 7_400, "Banana. The first word after resuming was banana."), seg(5_000, 5_300, "Thank you.")],
            &spans,
        );
        let shape: Vec<(i64, i64, &str)> = kept.iter().map(|s| (s.start_cs, s.end_cs, s.text.as_str())).collect();
        assert_eq!(shape, [(3_000, 3_550, "We will buy the shingles."), (6_900, 7_400, "Banana. The first word after resuming was banana.")]);
    }

    #[test]
    fn markers_of_deleted_recordings_are_removed_and_the_rest_kept() {
        let dir = std::env::temp_dir().join(format!("whimbrel-stray-spans-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (kept, gone, compressed) = ("2026-11-18T10-00-00.000Z", "2026-11-18T11-00-00.000Z", "2026-11-18T12-00-00.000Z");
        std::fs::write(dir.join(format!("mic-audio-{kept}.wav")), b"x").unwrap();
        std::fs::write(dir.join(format!("system-audio-{compressed}.m4a")), b"x").unwrap();
        for stamp in [kept, gone, compressed] {
            std::fs::write(paused_spans_marker_in(&dir, stamp), "1 2\n").unwrap();
        }
        assert_eq!(remove_stray_paused_spans(&dir, std::time::Duration::from_secs(3_600)), 0, "too new to judge");
        assert_eq!(remove_stray_paused_spans(&dir, std::time::Duration::ZERO), 1);
        assert!(paused_spans_marker_in(&dir, kept).is_file() && paused_spans_marker_in(&dir, compressed).is_file());
        assert!(!paused_spans_marker_in(&dir, gone).exists());
        // A forgotten meeting's marker goes by its audio path.
        remove_paused_spans_for(&[dir.join(format!("mic-audio-{kept}.wav")).to_string_lossy().into_owned()], &dir);
        assert!(!paused_spans_marker_in(&dir, kept).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_recording_with_no_pauses_is_left_as_it_is() {
        let spans = super::super::pause_clock::PausedSpans::default();
        assert_eq!(without_paused(vec![seg(0, 100, "a")], &spans).len(), 1);
    }

    #[test]
    fn the_marker_sits_beside_the_recording_under_its_stamp_and_is_read_back() {
        let dir = std::env::temp_dir().join(format!("whimbrel-paused-spans-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("system-audio-2026-11-18T10-00-00.000Z.wav");
        assert!(paused_spans(&audio).is_empty(), "no marker: nothing paused");
        std::fs::write(paused_spans_marker_in(&dir, "2026-11-18T10-00-00.000Z"), "100 500\n900 -\n").unwrap();
        let spans = paused_spans(&audio);
        assert!(spans.covers(200, 300) && spans.covers(950, 1_000) && !spans.covers(600, 700));
        // The compressed copy (Free up space) shares the stamp, so it finds the same marker.
        assert!(paused_spans(&dir.join("system-audio-2026-11-18T10-00-00.000Z.m4a")).covers(200, 300));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // What "What went wrong" may say: the user's sentences, never an error from below.
    #[test]
    fn a_failed_summary_says_the_users_sentence_for_a_cap_a_budget_or_a_provider() {
        use crate::error::{ProviderFailureReason, SpendScope};
        let cap = |scope| CommandError::SpendCap { scope, spent_cents: 205, cap_cents: 200 };
        assert_eq!(
            summary_failure_message(&cap(SpendScope::User)),
            "You've reached today's spend cap (205¢ of 200¢). It resets at midnight UTC, or raise it in Settings."
        );
        assert_eq!(
            summary_failure_message(&cap(SpendScope::Global)),
            "Whimbrel's app-wide spend limit for today is reached (205¢ of 200¢). Try again tomorrow."
        );
        assert_eq!(
            summary_failure_message(&CommandError::BudgetSpent { provider: "openai".into(), spent_cents: 2512, budget_cents: 2500 }),
            "Your OpenAI budget for this month is spent ($25.12 of $25.00). Raise it in Settings \u{2192} AI."
        );
        let key = CommandError::ProviderFailure { reason: Some(ProviderFailureReason::Unauthorized { provider: "anthropic".into() }) };
        assert_eq!(summary_failure_message(&key), "Anthropic rejected the API key. Check it in Settings \u{2192} AI.");
        let general = "No model provider could answer. Check that Ollama is running or that a hosted provider has a key in Settings.";
        assert_eq!(summary_failure_message(&CommandError::provider_failure()), general);
        // An HTTP status from a hosted provider never shows: only the general line.
        let http = CommandError::ProviderFailure { reason: Some(ProviderFailureReason::Other { provider: "openai".into(), status: Some(500) }) };
        assert_eq!(summary_failure_message(&http), general);
        let net = CommandError::ProviderFailure { reason: Some(ProviderFailureReason::Network { provider: "google".into() }) };
        assert_eq!(summary_failure_message(&net), general);
        let local = CommandError::ProviderFailure { reason: Some(ProviderFailureReason::LocalModelMissing) };
        assert_eq!(summary_failure_message(&local), "No local model is installed.");
    }

    #[test]
    fn a_failed_summary_keeps_raw_error_text_out_of_the_marker() {
        let raw = r#"HTTP 429: {"error":{"type":"rate_limit_error","message":"too many"}} at store.rs:42"#;
        let plain = "That did not work. Try again.";
        for err in [CommandError::store(raw), CommandError::secrets(raw), CommandError::network(raw), CommandError::not_configured(raw), CommandError::invalid_input(raw)] {
            let said = summary_failure_message(&err);
            assert_eq!(said, plain);
            assert!(!said.contains("HTTP") && !said.contains('{'), "{said}");
        }
        assert_eq!(summary_failure_unreadable(raw), plain);
    }

    #[test]
    fn the_marker_holds_the_plain_sentence_and_the_page_reads_it_back() {
        let dir = std::env::temp_dir().join(format!("whimbrel-summary-failure-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("system-audio-2026-11-18T10-00-00.000Z.wav");
        let failed: Result<(), String> = Err(summary_failure_message(&CommandError::store(r#"{"error":"boom"}"#)));
        record_summary(1, Some(&audio), &failed);
        assert_eq!(summary_failure(&audio).as_deref(), Some("That did not work. Try again."));
        record_summary(1, Some(&audio), &Ok::<(), String>(()));
        assert_eq!(summary_failure(&audio), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
