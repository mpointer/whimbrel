//! Real per-speaker diarization for the system-audio channel (FR-MTG-4 follow-on) —
//! see docs/superpowers/specs/2026-07-28-speaker-diarization-design.md. Wraps
//! sherpa-onnx's offline speaker diarization pipeline (pyannote segmentation +
//! speaker-embedding extraction + clustering). Kept as its own crate rather than
//! folded into `transcribe` — this is a new dependency (ONNX Runtime, via
//! sherpa-onnx-sys) with its own build/link surface, and a failure in one shouldn't
//! risk breaking the other. `transcribe` itself stays completely unaware this exists.

use std::path::{Path, PathBuf};

use sherpa_onnx::{
    FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineSpeakerSegmentationModelConfig, OfflineSpeakerSegmentationPyannoteModelConfig,
    SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig,
};

#[derive(Debug)]
pub enum DiarizeError {
    Io(String),
    Model(String),
    Audio(String),
}

impl std::fmt::Display for DiarizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DiarizeError::Io(m) => write!(f, "io error: {m}"),
            DiarizeError::Model(m) => write!(f, "model error: {m}"),
            DiarizeError::Audio(m) => write!(f, "audio error: {m}"),
        }
    }
}

impl std::error::Error for DiarizeError {}

/// Paths to the two ONNX models `diarize` needs — see `README.md` for exactly what to
/// download and where. Not checked into git, matching `transcribe`'s GGML model
/// precedent.
pub struct DiarizationModelPaths {
    pub segmentation_model_path: PathBuf,
    pub embedding_model_path: PathBuf,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SpeakerSegment {
    /// Start/end in centiseconds, matching `transcribe::TranscriptSegment`'s exact
    /// convention so the two outputs line up without unit conversion at the merge step.
    pub start_cs: i64,
    pub end_cs: i64,
    pub speaker_id: i32,
}

/// One speaker's voice: an L2-normalised embedding of their longest speech, plus how
/// much they spoke in total.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SpeakerVoice {
    pub speaker_id: i32,
    pub embedding: Vec<f32>,
    pub speech_cs: i64,
}

#[derive(Debug, Clone)]
pub struct Diarization {
    pub segments: Vec<SpeakerSegment>,
    pub voices: Vec<SpeakerVoice>,
}

/// Seconds of speech (in centiseconds) fed to the extractor per speaker.
const VOICE_MAX_CS: i64 = 3000;

/// That speaker's longest segments, longest first, as `(start_cs, end_cs)`, stopping
/// once the running total reaches `max_cs`.
pub(crate) fn voice_spans(
    segments: &[SpeakerSegment],
    speaker_id: i32,
    max_cs: i64,
) -> Vec<(i64, i64)> {
    let mut spans: Vec<(i64, i64)> = segments
        .iter()
        .filter(|s| s.speaker_id == speaker_id)
        .map(|s| (s.start_cs, s.end_cs))
        .collect();
    spans.sort_by_key(|(a, b)| std::cmp::Reverse(b - a));
    let mut total = 0;
    let mut out = Vec::new();
    for (a, b) in spans {
        if total >= max_cs {
            break;
        }
        total += b - a;
        out.push((a, b));
    }
    out
}

/// Average cosine similarity (between clusters' member voices) at or above which two
/// clusters count as one speaker. Measured on real WeSpeaker embeddings from Mike's
/// library: near-duplicate clusters of one voice sit at 0.85+ to their nearest neighbour,
/// and 0.8 takes a 242-invitee all-hands from 107 clusters to 23. 0.7 would collapse a real
/// 7-person call to 2 speakers, so the merge only runs when the hint was capped or absent
/// (see [`merge_when_hint_unreliable`]).
pub const MERGE_SIMILARITY: f32 = 0.8;

/// The most speakers a calendar invitee count may ask the clusterer for. A 240-person
/// webinar does not have 240 speakers; forcing that many splits a handful of voices into
/// over a hundred fragments.
pub const MAX_HINTED_SPEAKERS: i32 = 12;

/// The cluster count to force for an invitee-count hint, or `None` to auto-cluster.
pub fn hinted_clusters(expected: Option<i32>) -> Option<i32> {
    expected
        .filter(|&n| n > 0)
        .map(|n| n.min(MAX_HINTED_SPEAKERS))
}

/// Merges speakers whose voices are the same person (average-linkage cosine >= `threshold`),
/// relabelling `segments` to the lowest speaker id of each group and replacing the group's
/// voices with one speech-weighted embedding.
/// Merges near-duplicate voices only when the invitee hint cannot be believed: absent, or
/// over [`MAX_HINTED_SPEAKERS`] (so it was capped). A hint in range keeps the clusterer's
/// answer, which is already near the real count.
pub fn merge_when_hint_unreliable(
    segments: &mut [SpeakerSegment],
    voices: &mut Vec<SpeakerVoice>,
    expected: Option<i32>,
) {
    if expected.is_none_or(|n| n <= 0 || n > MAX_HINTED_SPEAKERS) {
        merge_similar_voices(segments, voices, MERGE_SIMILARITY);
    }
}

pub fn merge_similar_voices(
    segments: &mut [SpeakerSegment],
    voices: &mut Vec<SpeakerVoice>,
    threshold: f32,
) {
    let cos = |a: &[f32], b: &[f32]| -> f32 { a.iter().zip(b).map(|(x, y)| x * y).sum() };
    let mut groups: Vec<Vec<usize>> = (0..voices.len()).map(|i| vec![i]).collect();
    loop {
        let mut best: Option<(f32, usize, usize)> = None;
        for i in 0..groups.len() {
            for j in i + 1..groups.len() {
                let mut sum = 0.0;
                for &a in &groups[i] {
                    for &b in &groups[j] {
                        sum += cos(&voices[a].embedding, &voices[b].embedding);
                    }
                }
                let avg = sum / (groups[i].len() * groups[j].len()) as f32;
                if avg >= threshold && best.is_none_or(|(b, _, _)| avg > b) {
                    best = Some((avg, i, j));
                }
            }
        }
        let Some((_, i, j)) = best else { break };
        let moved = groups.remove(j);
        groups[i].extend(moved);
    }
    if groups.len() == voices.len() {
        return;
    }
    let mut merged: Vec<SpeakerVoice> = Vec::new();
    for group in &groups {
        let id = group
            .iter()
            .map(|&i| voices[i].speaker_id)
            .min()
            .unwrap_or_default();
        let dim = voices[group[0]].embedding.len();
        let mut sum = vec![0.0f32; dim];
        let mut speech_cs = 0;
        for &i in group {
            let w = voices[i].speech_cs.max(1) as f32;
            speech_cs += voices[i].speech_cs;
            for (s, x) in sum.iter_mut().zip(&voices[i].embedding) {
                *s += x * w;
            }
        }
        let norm = sum.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            sum.iter_mut().for_each(|x| *x /= norm);
        }
        for &i in group {
            let from = voices[i].speaker_id;
            for seg in segments.iter_mut().filter(|s| s.speaker_id == from) {
                seg.speaker_id = id;
            }
        }
        merged.push(SpeakerVoice {
            speaker_id: id,
            embedding: sum,
            speech_cs,
        });
    }
    merged.sort_by_key(|v| v.speaker_id);
    *voices = merged;
}

/// Threshold used when no exact speaker count is known (`expected_speaker_count` is
/// `None`) — matches sherpa-onnx's own official example for exactly this "speaker
/// count unknown" scenario (`--clustering.cluster-threshold=0.90` in the upstream
/// project's CLI docs). This is a *distance* cutoff, not a similarity score: a
/// *larger* value merges more aggressively (fewer, larger clusters), a smaller value
/// splits more aggressively (more clusters) — confirmed via the upstream project's own
/// `cutree_cdist` implementation and documentation. Whimbrel's prior default of 0.5 (the
/// vendored crate's own `FastClusteringConfig::default()`) produced severe
/// over-segmentation on real multi-speaker audio (12 detected speakers from a real
/// ~5-6 person meeting) — raising it here is the fix.
///
/// Known trade-off, deliberately not re-tuned (see
/// docs/superpowers/specs/2026-07-31-diarization-quality-design.md and
/// docs/06-risks-open-questions.md): this same 0.9 value under-splits on a real
/// many-speaker meeting with no `expected_speaker_count` hint (302 of 308 real
/// system-audio segments collapsed into one cluster in a real Zoom recording).
/// Lowering it to fix that risks reintroducing the original over-segmentation
/// regression for meetings that don't have this problem. The correct fix isn't a
/// different constant — it's giving heuristically-detected meetings (no calendar
/// match) a real `expected_speaker_count` hint the way calendar meetings already get
/// one, which `expected_speaker_count` already fully solves when available. Tracked as
/// a separate, out-of-scope feature, not worked around here.
const DEFAULT_CLUSTERING_THRESHOLD: f32 = 0.9;

/// Runs sherpa-onnx's offline speaker diarization on a WAV file. The file must already
/// be at whatever sample rate the loaded models expect (checked at runtime via
/// `sd.sample_rate()` — this crate does not resample; in practice this is the same
/// already-16kHz-mono-converted WAV `transcribe::Transcriber::transcribe_wav` is also
/// called on for the same session, so no extra conversion step is needed by callers
/// that already produce that file for transcription).
///
/// `expected_speaker_count`, when `Some(n)` with `n > 0`, forces clustering to produce
/// exactly `n` speakers (overriding the threshold-based auto-clustering entirely) —
/// pass this when a real, known count is available (e.g. a calendar meeting's invited
/// attendee count). When `None` (or a non-positive value), falls back to
/// threshold-based auto-clustering via [`DEFAULT_CLUSTERING_THRESHOLD`].
pub fn diarize(
    wav_path: &Path,
    models: &DiarizationModelPaths,
    expected_speaker_count: Option<i32>,
) -> Result<Vec<SpeakerSegment>, DiarizeError> {
    diarize_with_threads(wav_path, models, expected_speaker_count, None)
}

/// [`diarize`] with an explicit ONNX Runtime thread count for both models. `None` (or
/// a non-positive count) keeps sherpa-onnx's default of one thread, which is what
/// `diarize` uses. Measured on the Windows M3.1 laptop (capture-spike report §7): 1
/// thread 47 s, 4 threads 20.6 s, 8 threads 15.3 s for the same 57 s recording.
pub fn diarize_with_threads(
    wav_path: &Path,
    models: &DiarizationModelPaths,
    expected_speaker_count: Option<i32>,
    threads: Option<i32>,
) -> Result<Vec<SpeakerSegment>, DiarizeError> {
    Ok(diarize_with_voices(wav_path, models, expected_speaker_count, threads)?.segments)
}

/// [`diarize_with_threads`] plus one voice embedding per speaker. A speaker whose
/// embedding cannot be computed is left out of `voices`.
pub fn diarize_with_voices(
    wav_path: &Path,
    models: &DiarizationModelPaths,
    expected_speaker_count: Option<i32>,
    threads: Option<i32>,
) -> Result<Diarization, DiarizeError> {
    let (sd, embedding_config) = build_pipeline(models, expected_speaker_count, threads)?;
    let expected_rate = sd.sample_rate();
    let audio = transcribe::audio::read_audio(wav_path).map_err(|e| match e {
        transcribe::TranscribeError::Io(m) => DiarizeError::Io(m),
        other => DiarizeError::Audio(other.to_string()),
    })?;
    if audio.sample_rate as i32 != expected_rate {
        return Err(DiarizeError::Audio(format!(
            "expected {expected_rate}Hz audio for this diarization model, got {}Hz — resample before calling diarize",
            audio.sample_rate
        )));
    }
    diarize_samples_core(
        &sd,
        &audio.samples,
        expected_rate,
        &embedding_config,
        expected_speaker_count,
    )
}

fn build_pipeline(
    models: &DiarizationModelPaths,
    expected_speaker_count: Option<i32>,
    threads: Option<i32>,
) -> Result<(OfflineSpeakerDiarization, SpeakerEmbeddingExtractorConfig), DiarizeError> {
    let seg_path = models.segmentation_model_path.to_str().ok_or_else(|| {
        DiarizeError::Model("segmentation model path is not valid UTF-8".to_string())
    })?;
    let emb_path = models.embedding_model_path.to_str().ok_or_else(|| {
        DiarizeError::Model("embedding model path is not valid UTF-8".to_string())
    })?;

    let clustering = match hinted_clusters(expected_speaker_count) {
        Some(n) => FastClusteringConfig {
            num_clusters: n,
            threshold: DEFAULT_CLUSTERING_THRESHOLD,
        },
        _ => FastClusteringConfig {
            num_clusters: -1,
            threshold: DEFAULT_CLUSTERING_THRESHOLD,
        },
    };

    let mut segmentation = OfflineSpeakerSegmentationModelConfig {
        pyannote: OfflineSpeakerSegmentationPyannoteModelConfig {
            model: Some(seg_path.to_string()),
        },
        ..Default::default()
    };
    let mut embedding = SpeakerEmbeddingExtractorConfig {
        model: Some(emb_path.to_string()),
        ..Default::default()
    };
    if let Some(n) = threads.filter(|&n| n > 0) {
        segmentation.num_threads = n;
        embedding.num_threads = n;
    }

    let embedding_config = embedding.clone();
    let config = OfflineSpeakerDiarizationConfig {
        segmentation,
        embedding,
        clustering,
        ..Default::default()
    };

    let sd = OfflineSpeakerDiarization::create(&config).ok_or_else(|| {
        DiarizeError::Model(
            "failed to initialize speaker diarization pipeline — check model paths".to_string(),
        )
    })?;
    Ok((sd, embedding_config))
}

/// [`diarize_with_voices`] on samples already decoded (16 kHz mono f32, the rate the
/// segmentation model wants), so the caller can share one decoded buffer with whisper.
pub fn diarize_samples_with_voices(
    samples: &[f32],
    sample_rate: u32,
    models: &DiarizationModelPaths,
    expected_speaker_count: Option<i32>,
    threads: Option<i32>,
) -> Result<Diarization, DiarizeError> {
    let (sd, embedding_config) = build_pipeline(models, expected_speaker_count, threads)?;
    let expected_rate = sd.sample_rate();
    if sample_rate as i32 != expected_rate {
        return Err(DiarizeError::Audio(format!(
            "expected {expected_rate}Hz audio for this diarization model, got {sample_rate}Hz — resample before calling diarize"
        )));
    }
    diarize_samples_core(
        &sd,
        samples,
        expected_rate,
        &embedding_config,
        expected_speaker_count,
    )
}

fn diarize_samples_core(
    sd: &OfflineSpeakerDiarization,
    float_samples: &[f32],
    expected_rate: i32,
    embedding_config: &SpeakerEmbeddingExtractorConfig,
    expected_speaker_count: Option<i32>,
) -> Result<Diarization, DiarizeError> {
    let result = sd
        .process(float_samples)
        .ok_or_else(|| DiarizeError::Audio("diarization processing failed".to_string()))?;

    let mut segments: Vec<SpeakerSegment> = result
        .sort_by_start_time()
        .into_iter()
        .map(|s| SpeakerSegment {
            start_cs: (s.start as f64 * 100.0).round() as i64,
            end_cs: (s.end as f64 * 100.0).round() as i64,
            speaker_id: s.speaker,
        })
        .collect();

    let mut voices = speaker_voices(&segments, float_samples, expected_rate, embedding_config);
    merge_when_hint_unreliable(&mut segments, &mut voices, expected_speaker_count);
    Ok(Diarization { segments, voices })
}

fn speaker_voices(
    segments: &[SpeakerSegment],
    samples: &[f32],
    sample_rate: i32,
    config: &SpeakerEmbeddingExtractorConfig,
) -> Vec<SpeakerVoice> {
    let Some(extractor) = SpeakerEmbeddingExtractor::create(config) else {
        return Vec::new();
    };
    let mut ids: Vec<i32> = segments.iter().map(|s| s.speaker_id).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .filter_map(|speaker_id| {
            let stream = extractor.create_stream()?;
            for (a, b) in voice_spans(segments, speaker_id, VOICE_MAX_CS) {
                let from = ((a * sample_rate as i64 / 100) as usize).min(samples.len());
                let to = ((b * sample_rate as i64 / 100) as usize).min(samples.len());
                stream.accept_waveform(sample_rate, &samples[from..to]);
            }
            stream.input_finished();
            if !extractor.is_ready(&stream) {
                return None;
            }
            let mut embedding = extractor.compute(&stream)?;
            let norm = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm == 0.0 {
                return None;
            }
            embedding.iter_mut().for_each(|x| *x /= norm);
            let speech_cs = segments
                .iter()
                .filter(|s| s.speaker_id == speaker_id)
                .map(|s| s.end_cs - s.start_cs)
                .sum();
            Some(SpeakerVoice {
                speaker_id,
                embedding,
                speech_cs,
            })
        })
        .collect()
}

/// One transcript segment enriched with a speaker label, or `None` if diarization
/// found no speaker segment overlapping this transcript segment's midpoint — callers
/// treat `None` as "keep the pre-diarization label" (e.g. plain `"Others"`), never as
/// an error.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LabeledSegment {
    pub start_cs: i64,
    pub end_cs: i64,
    pub text: String,
    pub speaker_id: Option<i32>,
}

/// Minor boundary misalignment between whisper's transcript segmentation and the
/// diarization model's speaker segmentation shouldn't force an otherwise-confident
/// transcript segment into the generic "Others" fallback. Validated against real
/// meeting data (see docs/superpowers/specs/2026-07-31-diarization-quality-design.md):
/// one real meeting had roughly half its system-audio segments fall back to "Others"
/// despite a real second speaker cluster present in the same meeting.
const LABEL_MATCH_TOLERANCE_CS: i64 = 40;

/// Distance (centiseconds) from `point` to `seg`'s nearest edge — 0 if `point` falls
/// inside `seg`.
fn distance_to_segment(point: i64, seg: &SpeakerSegment) -> i64 {
    if point < seg.start_cs {
        seg.start_cs - point
    } else if point >= seg.end_cs {
        point - seg.end_cs + 1
    } else {
        0
    }
}

/// Assigns each transcript segment a speaker id by finding which diarization speaker
/// segment covers its **midpoint** timestamp — a simple, deterministic tie-break for
/// the overlapping-speech case (the dominant real-world diarization error). When no
/// segment contains the midpoint exactly, falls back to the nearest speaker segment if
/// it's within `LABEL_MATCH_TOLERANCE_CS` — still `None` beyond that. Pure,
/// deterministic, no I/O — fully unit-testable with synthetic segment lists.
pub fn label_speakers(
    transcript_segments: &[transcribe::TranscriptSegment],
    speaker_segments: &[SpeakerSegment],
) -> Vec<LabeledSegment> {
    transcript_segments
        .iter()
        .map(|seg| {
            let midpoint = (seg.start_cs + seg.end_cs) / 2;
            let speaker_id = speaker_segments
                .iter()
                .find(|sp| midpoint >= sp.start_cs && midpoint < sp.end_cs)
                .map(|sp| sp.speaker_id)
                .or_else(|| {
                    speaker_segments
                        .iter()
                        .map(|sp| (sp.speaker_id, distance_to_segment(midpoint, sp)))
                        .filter(|(_, dist)| *dist <= LABEL_MATCH_TOLERANCE_CS)
                        .min_by_key(|(_, dist)| *dist)
                        .map(|(id, _)| id)
                });
            LabeledSegment {
                start_cs: seg.start_cs,
                end_cs: seg.end_cs,
                text: seg.text.clone(),
                speaker_id,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {

    /// Five clusters at about 0.85 to each other: a believable 7-invitee hint keeps them.
    fn five_close_voices() -> (Vec<SpeakerSegment>, Vec<SpeakerVoice>) {
        let v = (0..5)
            .map(|i| {
                let mut e = [0.0f32; 6];
                e[0] = 0.85f32.sqrt();
                e[1 + i] = 0.15f32.sqrt();
                voice6(i as i32, e, 100)
            })
            .collect();
        ((0..5).map(|i| seg(i, i as i64 * 100)).collect(), v)
    }

    fn voice6(id: i32, e: [f32; 6], speech_cs: i64) -> SpeakerVoice {
        SpeakerVoice {
            speaker_id: id,
            embedding: e.to_vec(),
            speech_cs,
        }
    }

    #[test]
    fn a_believable_small_hint_is_not_merged() {
        let (mut segs, mut voices) = five_close_voices();
        merge_when_hint_unreliable(&mut segs, &mut voices, Some(7));
        assert_eq!(voices.len(), 5);
    }

    #[test]
    fn a_capped_or_missing_hint_is_merged() {
        for hint in [Some(241), Some(MAX_HINTED_SPEAKERS + 1), None, Some(0)] {
            let (mut segs, mut voices) = five_close_voices();
            merge_when_hint_unreliable(&mut segs, &mut voices, hint);
            assert_eq!(voices.len(), 1, "hint {hint:?}");
        }
        let (mut segs, mut voices) = five_close_voices();
        merge_when_hint_unreliable(&mut segs, &mut voices, Some(MAX_HINTED_SPEAKERS));
        assert_eq!(voices.len(), 5, "a hint exactly at the cap was not capped");
    }

    fn voice(id: i32, e: [f32; 3], speech_cs: i64) -> SpeakerVoice {
        let n = e.iter().map(|x| x * x).sum::<f32>().sqrt();
        SpeakerVoice {
            speaker_id: id,
            embedding: e.iter().map(|x| x / n).collect(),
            speech_cs,
        }
    }

    fn seg(id: i32, at: i64) -> SpeakerSegment {
        SpeakerSegment {
            start_cs: at,
            end_cs: at + 100,
            speaker_id: id,
        }
    }

    #[test]
    fn merge_collapses_fragments_of_one_voice_and_keeps_distinct_voices() {
        // 0, 3 and 5 are one voice split three ways; 1 and 4 are another; 2 is alone.
        let mut voices = vec![
            voice(0, [1.0, 0.05, 0.0], 500),
            voice(1, [0.0, 1.0, 0.05], 300),
            voice(2, [0.0, 0.0, 1.0], 200),
            voice(3, [0.98, 0.0, 0.1], 100),
            voice(4, [0.05, 0.97, 0.0], 100),
            voice(5, [0.97, 0.1, 0.0], 50),
        ];
        let mut segs: Vec<_> = (0..6).map(|i| seg(i, i as i64 * 100)).collect();
        merge_similar_voices(&mut segs, &mut voices, MERGE_SIMILARITY);
        let ids: Vec<i32> = voices.iter().map(|v| v.speaker_id).collect();
        assert_eq!(ids, vec![0, 1, 2]);
        assert_eq!(voices[0].speech_cs, 650);
        assert_eq!(voices[1].speech_cs, 400);
        let labels: Vec<i32> = segs.iter().map(|s| s.speaker_id).collect();
        assert_eq!(labels, vec![0, 1, 2, 0, 1, 0]);
        let norm = voices[0]
            .embedding
            .iter()
            .map(|x| x * x)
            .sum::<f32>()
            .sqrt();
        assert!((norm - 1.0).abs() < 1e-4, "merged embedding is unit length");
    }

    #[test]
    fn merge_leaves_distinct_speakers_alone() {
        let mut voices = vec![voice(0, [1.0, 0.0, 0.0], 10), voice(1, [0.0, 1.0, 0.0], 10)];
        let mut segs = vec![seg(0, 0), seg(1, 100)];
        merge_similar_voices(&mut segs, &mut voices, MERGE_SIMILARITY);
        assert_eq!(voices.len(), 2);
        assert_eq!(segs[1].speaker_id, 1);
    }

    #[test]
    fn hinted_speaker_count_is_capped() {
        assert_eq!(hinted_clusters(Some(241)), Some(MAX_HINTED_SPEAKERS));
        assert_eq!(hinted_clusters(Some(5)), Some(5));
        assert_eq!(hinted_clusters(Some(0)), None);
        assert_eq!(hinted_clusters(None), None);
    }

    use super::*;
    use transcribe::TranscriptSegment;

    fn transcript(start_cs: i64, end_cs: i64, text: &str) -> TranscriptSegment {
        TranscriptSegment {
            start_cs,
            end_cs,
            text: text.to_string(),
        }
    }

    fn speaker(start_cs: i64, end_cs: i64, speaker_id: i32) -> SpeakerSegment {
        SpeakerSegment {
            start_cs,
            end_cs,
            speaker_id,
        }
    }

    #[test]
    fn label_speakers_assigns_speaker_by_midpoint() {
        let transcripts = vec![
            transcript(0, 200, "hello there"),
            transcript(300, 500, "how are you"),
        ];
        let speakers = vec![speaker(0, 250, 0), speaker(250, 600, 1)];
        let labeled = label_speakers(&transcripts, &speakers);
        assert_eq!(labeled.len(), 2);
        assert_eq!(labeled[0].speaker_id, Some(0));
        assert_eq!(labeled[0].text, "hello there");
        assert_eq!(labeled[1].speaker_id, Some(1));
    }

    #[test]
    fn label_speakers_returns_none_when_no_speaker_segment_overlaps() {
        let transcripts = vec![transcript(1000, 1200, "unmatched")];
        let speakers = vec![speaker(0, 200, 0)];
        let labeled = label_speakers(&transcripts, &speakers);
        assert_eq!(labeled.len(), 1);
        assert_eq!(labeled[0].speaker_id, None);
    }

    #[test]
    fn label_speakers_handles_empty_speaker_segments() {
        let transcripts = vec![transcript(0, 100, "hi")];
        let labeled = label_speakers(&transcripts, &[]);
        assert_eq!(labeled.len(), 1);
        assert_eq!(labeled[0].speaker_id, None);
    }

    #[test]
    fn label_speakers_falls_back_to_nearest_within_tolerance() {
        // Midpoint of (1000, 1200) is 1100. No speaker segment contains it, but one
        // ends at 1070 — 31cs short, well inside the tolerance.
        let transcripts = vec![transcript(1000, 1200, "close miss")];
        let speakers = vec![speaker(800, 1070, 2)];
        let labeled = label_speakers(&transcripts, &speakers);
        assert_eq!(labeled[0].speaker_id, Some(2));
    }

    #[test]
    fn label_speakers_prefers_containing_segment_over_a_nearer_gap() {
        // Midpoint 1100 is exactly contained by the second speaker segment — the
        // existing exact-match rule must still win even though a different speaker
        // segment's edge is technically closer in raw distance terms is not possible
        // here (containment implies distance 0), but this pins the containment path
        // stays intact for a segment that does overlap.
        let transcripts = vec![transcript(1000, 1200, "contained")];
        let speakers = vec![speaker(0, 500, 0), speaker(1050, 1400, 3)];
        let labeled = label_speakers(&transcripts, &speakers);
        assert_eq!(labeled[0].speaker_id, Some(3));
    }

    #[test]
    fn label_speakers_still_falls_back_to_others_beyond_tolerance() {
        // Midpoint 1100, nearest speaker segment ends at 300 — 800cs away, well
        // outside any reasonable tolerance.
        let transcripts = vec![transcript(1000, 1200, "too far")];
        let speakers = vec![speaker(0, 300, 0)];
        let labeled = label_speakers(&transcripts, &speakers);
        assert_eq!(labeled[0].speaker_id, None);
    }

    #[test]
    fn label_speakers_picks_the_nearer_of_two_out_of_range_candidates() {
        let transcripts = vec![transcript(1000, 1200, "middle")];
        // Midpoint 1100. Segment A ends at 1065 (36cs away), segment B starts at 1130
        // (30cs away) — B is nearer. Both within tolerance; min_by_key picks B.
        let speakers = vec![speaker(500, 1065, 0), speaker(1130, 1500, 1)];
        let labeled = label_speakers(&transcripts, &speakers);
        assert_eq!(labeled[0].speaker_id, Some(1));
    }

    #[test]
    fn voice_spans_takes_longest_first_up_to_cap() {
        let s = vec![
            speaker(0, 500, 0),
            speaker(1000, 4000, 0),
            speaker(5000, 6200, 0),
            speaker(7000, 16000, 1),
        ];
        assert_eq!(voice_spans(&s, 0, 4000), vec![(1000, 4000), (5000, 6200)]);
    }

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    /// Needs the README's models and `two-speakers.wav`.
    #[test]
    #[ignore]
    fn diarize_with_voices_two_speakers() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("models");
        let models = DiarizationModelPaths {
            segmentation_model_path: dir.join("sherpa-onnx-pyannote-segmentation-3-0/model.onnx"),
            embedding_model_path: dir.join("wespeaker_en_voxceleb_resnet34_LM.onnx"),
        };
        let wav_path = dir.join("test-fixtures/two-speakers.wav");
        let d = diarize_with_voices(&wav_path, &models, Some(2), None).expect("diarization failed");
        assert_eq!(d.voices.len(), 2);
        let dim = SpeakerEmbeddingExtractor::create(&SpeakerEmbeddingExtractorConfig {
            model: Some(models.embedding_model_path.to_str().unwrap().to_string()),
            ..Default::default()
        })
        .unwrap()
        .dim() as usize;
        for v in &d.voices {
            assert_eq!(v.embedding.len(), dim);
            assert!(v.speech_cs > 0);
        }
        let (v0, v1) = (&d.voices[0].embedding, &d.voices[1].embedding);
        assert!(cosine(v0, v0) > cosine(v0, v1));
    }

    /// Requires the two ONNX models to be present (see README.md) and a real
    /// multi-speaker WAV fixture. Not part of the default test run — run with
    /// `cargo test -- --ignored` once models are fetched, matching
    /// `transcribe`'s own precedent for model-dependent tests.
    #[test]
    #[ignore]
    fn diarizes_a_real_multi_speaker_recording() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("models");
        let models = DiarizationModelPaths {
            segmentation_model_path: dir.join("sherpa-onnx-pyannote-segmentation-3-0/model.onnx"),
            embedding_model_path: dir.join("wespeaker_en_voxceleb_resnet34_LM.onnx"),
        };
        assert!(
            models.segmentation_model_path.exists(),
            "segmentation model not found — see README.md"
        );
        assert!(
            models.embedding_model_path.exists(),
            "embedding model not found — see README.md"
        );

        let wav_path = dir.join("test-fixtures/two-speakers.wav");
        assert!(
            wav_path.exists(),
            "test fixture not found at {:?} — see README.md for a sample multi-speaker WAV",
            wav_path
        );

        let segments = diarize(&wav_path, &models, None).expect("diarization failed");
        assert!(
            !segments.is_empty(),
            "expected at least one speaker segment"
        );
        let distinct_speakers: std::collections::HashSet<i32> =
            segments.iter().map(|s| s.speaker_id).collect();
        assert!(
            distinct_speakers.len() >= 2,
            "expected at least 2 distinct speakers in the test fixture, got {distinct_speakers:?}"
        );
    }

    /// Same fixture, four ONNX threads: thread count changes speed, not the answer.
    #[test]
    #[ignore]
    fn diarize_with_threads_matches_the_single_threaded_result() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("models");
        let models = DiarizationModelPaths {
            segmentation_model_path: dir.join("sherpa-onnx-pyannote-segmentation-3-0/model.onnx"),
            embedding_model_path: dir.join("wespeaker_en_voxceleb_resnet34_LM.onnx"),
        };
        let wav_path = dir.join("test-fixtures/two-speakers.wav");
        assert!(wav_path.exists(), "test fixture not found — see README.md");

        let single = diarize(&wav_path, &models, Some(2)).expect("diarization failed");
        let threaded =
            diarize_with_threads(&wav_path, &models, Some(2), Some(4)).expect("diarization failed");
        let speakers = |segs: &[SpeakerSegment]| {
            segs.iter()
                .map(|s| s.speaker_id)
                .collect::<std::collections::HashSet<_>>()
                .len()
        };
        assert_eq!(speakers(&single), speakers(&threaded));
        assert_eq!(single.len(), threaded.len());
    }

    /// Same real fixture as `diarizes_a_real_multi_speaker_recording`, but exercising
    /// the exact-count override path — the fixture has 2 real speakers, so passing
    /// `Some(2)` should produce exactly 2 distinct speaker ids, not however many
    /// threshold-based auto-clustering happens to find.
    #[test]
    #[ignore]
    fn diarizes_with_an_exact_expected_speaker_count() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("models");
        let models = DiarizationModelPaths {
            segmentation_model_path: dir.join("sherpa-onnx-pyannote-segmentation-3-0/model.onnx"),
            embedding_model_path: dir.join("wespeaker_en_voxceleb_resnet34_LM.onnx"),
        };
        let wav_path = dir.join("test-fixtures/two-speakers.wav");
        assert!(
            wav_path.exists(),
            "test fixture not found at {:?} — see README.md",
            wav_path
        );

        let segments = diarize(&wav_path, &models, Some(2)).expect("diarization failed");
        assert!(
            !segments.is_empty(),
            "expected at least one speaker segment"
        );
        let distinct_speakers: std::collections::HashSet<i32> =
            segments.iter().map(|s| s.speaker_id).collect();
        assert_eq!(
            distinct_speakers.len(),
            2,
            "expected exactly 2 speakers when Some(2) is passed, got {distinct_speakers:?}"
        );
    }
}
