//! Import Recordings (spec 2026-12-12-windows-audio-import-design.md): an audio file from
//! somewhere else (a phone's voice memo, a handheld recorder) becomes a finished meeting that
//! the normal pipeline transcribes, summarizes and labels.
//!
//! The pipeline finds a recording by its stamp: `system-audio-<stamp>.wav|m4a` in the
//! recordings folder. So this file only puts the audio there, as the *system* track (the one
//! speaker labelling runs on), and says how long it is. Transcription takes only 16 kHz mono
//! audio, so everything else is converted to that once; a WAV already in that form is copied.

use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};

use super::compress::Codec;
use super::recorder::{session_stamp, RecordingFiles};

/// What the picker offers. Other extensions are not offered but, picked another way, still tried.
pub const PICKER_EXTENSIONS: [&str; 8] = ["m4a", "mp3", "wav", "aac", "wma", "mp4", "mov", "3gp"];

/// Left free on the recordings drive after an import.
const RESERVE_BYTES: i64 = 256 * 1024 * 1024;
/// The 16 kHz WAV is at most about this many times a compressed file's size (a 32 kbps voice
/// memo is 8). Over-asks on purpose: a full disk mid-decode is worse than a refusal.
const DECODE_GROWTH: i64 = 12;

/// An imported recording, in place under its stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub stamp: String,
    pub files: RecordingFiles,
    /// The file the meeting row stores.
    pub audio: PathBuf,
    /// The meeting's start: when the file was last saved, the nearest thing to when it was made.
    pub start_unix_ms: i64,
    pub duration_ms: i64,
}

/// `time` as a stamp no recording in `dir` already uses (two files saved in the same millisecond
/// get consecutive ones). The stamp is what finds the audio again, so it must be unique.
pub fn unique_stamp(dir: &Path, time: DateTime<Utc>) -> (String, DateTime<Utc>) {
    let mut time = time;
    loop {
        let stamp = session_stamp(time);
        let taken = ["system-audio", "mic-audio"]
            .iter()
            .any(|stem| ["wav", "m4a"].iter().any(|ext| dir.join(format!("{stem}-{stamp}.{ext}")).exists()));
        if !taken {
            return (stamp, time);
        }
        time += chrono::Duration::milliseconds(1);
    }
}

/// When the file was last saved, else `now`.
pub fn modified_at(path: &Path, now: DateTime<Utc>) -> DateTime<Utc> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .map(DateTime::<Utc>::from)
        .and_then(|t| Utc.timestamp_millis_opt(t.timestamp_millis()).single())
        .unwrap_or(now)
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// The length in ms of a WAV that is already what transcription takes (16 kHz, mono, 16-bit
/// PCM), or `None` for any other file, which is converted.
fn ready_wav_ms(path: &Path) -> Option<i64> {
    let reader = hound::WavReader::open(path).ok()?;
    let spec = reader.spec();
    let rate = crate::capture::audio::SAMPLE_RATE;
    if spec.channels != 1 || spec.bits_per_sample != 16 || spec.sample_format != hound::SampleFormat::Int || spec.sample_rate != rate {
        return None;
    }
    Some(reader.duration() as i64 * 1000 / rate as i64)
}

fn decoded_ms(frames: u64, rate: u32) -> i64 {
    if rate == 0 {
        0
    } else {
        (frames * 1000 / rate as u64) as i64
    }
}

fn enough_room(free: Option<i64>, need: i64) -> Result<(), String> {
    match free {
        Some(free) if free < need.saturating_add(RESERVE_BYTES) => Err("not enough room on this PC for that recording".into()),
        _ => Ok(()),
    }
}

/// Puts `src` in `dir` as the system track of a new recording. `free` is the free bytes on
/// `dir`'s drive (`None` when Windows can't say, which does not stop an import). Nothing is
/// left behind on an error.
pub fn place(codec: &dyn Codec, src: &Path, dir: &Path, now: DateTime<Utc>, free: Option<i64>) -> Result<Placed, String> {
    let meta = std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(format!("{} is not an audio file", src.display()));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let size = meta.len() as i64;
    let (stamp, start) = unique_stamp(dir, modified_at(src, now));
    let temp = dir.join(format!(".importing-{stamp}.tmp"));
    let cleanup = |temp: &Path| {
        let _ = std::fs::remove_file(temp);
    };

    // The audio as a 16 kHz mono WAV, and how long it is.
    let ready = if extension(src) == "wav" { ready_wav_ms(src) } else { None };
    let duration_ms = match ready {
        Some(ms) => {
            enough_room(free, size)?;
            if let Err(e) = std::fs::copy(src, &temp) {
                cleanup(&temp);
                return Err(format!("copying {}: {e}", src.display()));
            }
            ms
        }
        None => {
            enough_room(free, size.saturating_mul(DECODE_GROWTH))?;
            match codec.decode_for_transcription(src, &temp) {
                Ok((frames, rate)) => decoded_ms(frames, rate),
                Err(e) => {
                    cleanup(&temp);
                    return Err(e);
                }
            }
        }
    };
    if duration_ms <= 0 {
        cleanup(&temp);
        return Err(format!("{} holds no audio", src.display()));
    }
    let audio = dir.join(format!("system-audio-{stamp}.wav"));
    if let Err(e) = std::fs::rename(&temp, &audio) {
        cleanup(&temp);
        return Err(format!("{}: {e}", audio.display()));
    }
    Ok(Placed {
        stamp,
        files: RecordingFiles { system: Some(audio.clone()), mic: None, degraded: None },
        audio,
        start_unix_ms: start.timestamp_millis(),
        duration_ms,
    })
}

/// The meeting's title: the file's name without its extension.
pub fn title_of(src: &Path) -> String {
    src.file_stem().and_then(|s| s.to_str()).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Recording").to_string()
}

/// The imported recording's meeting row. Inserted, then completed, so it becomes eligible to
/// sync like any finished recording. `Manual`: older peers decode the trigger strictly, so
/// there is no new one.
pub fn record_meeting(store: &memory::Store, device_id: &str, src: &Path, placed: &Placed) -> Result<i64, String> {
    let row = memory::NewMeeting {
        device_id: device_id.to_string(),
        start_unix_ms: placed.start_unix_ms,
        end_unix_ms: None,
        title: title_of(src),
        attendees: Vec::new(),
        trigger: memory::MeetingTrigger::Manual,
        audio_path: None,
        status: memory::MeetingStatus::Recording,
    };
    let id = store.insert_meeting(&row).map_err(|e| e.to_string())?;
    store
        .complete_meeting(id, placed.start_unix_ms + placed.duration_ms, Some(&placed.audio.to_string_lossy()))
        .map_err(|e| e.to_string())?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::compress::TempDir;

    /// Decodes to a one-second 8 kHz WAV, or fails when the source file starts with "bad".
    struct FakeCodec;

    impl Codec for FakeCodec {
        fn encode(&self, _: &Path, _: &Path) -> Result<(), String> {
            Err("not used".into())
        }
        fn decode(&self, src: &Path, wav: &Path) -> Result<(u64, u32), String> {
            if std::fs::read(src).map_err(|e| e.to_string())?.starts_with(b"bad") {
                return Err("not audio".into());
            }
            write_wav(wav, 1, 8_000, 8_000);
            Ok((8_000, 8_000))
        }
    }

    fn write_wav(path: &Path, channels: u16, rate: u32, frames: u32) {
        let spec = hound::WavSpec { channels, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for _ in 0..frames * channels as u32 {
            w.write_sample(100i16).unwrap();
        }
        w.finalize().unwrap();
    }

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 12, 10, 0, 0).unwrap()
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn two_files_in_one_millisecond_get_two_stamps() {
        let dir = TempDir::new().unwrap();
        let (first, t) = unique_stamp(dir.path(), at());
        std::fs::write(dir.path().join(format!("system-audio-{first}.wav")), b"x").unwrap();
        let (second, later) = unique_stamp(dir.path(), at());
        assert_ne!(first, second);
        assert_eq!(later - t, chrono::Duration::milliseconds(1));
    }

    #[test]
    fn a_16khz_mono_wav_is_copied_as_it_is() {
        let (src_dir, dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let src = src_dir.path().join("memo.wav");
        write_wav(&src, 1, 16_000, 32_000);
        let placed = place(&FakeCodec, &src, dir.path(), at(), None).unwrap();
        assert_eq!(placed.duration_ms, 2_000);
        assert_eq!(placed.audio, dir.path().join(format!("system-audio-{}.wav", placed.stamp)));
        assert_eq!(std::fs::read(&placed.audio).unwrap(), std::fs::read(&src).unwrap(), "not converted");
        assert_eq!(placed.files.mic, None);
        assert_eq!(entries(dir.path()).len(), 1, "no temp file left");
    }

    #[test]
    fn a_stereo_wav_is_converted() {
        let (src_dir, dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let src = src_dir.path().join("stereo.wav");
        write_wav(&src, 2, 16_000, 16_000);
        let placed = place(&FakeCodec, &src, dir.path(), at(), None).unwrap();
        assert_eq!(placed.duration_ms, 1_000, "the fake codec's one second");
        assert_eq!(hound::WavReader::open(&placed.audio).unwrap().spec().channels, 1);
    }

    #[test]
    fn phone_and_other_formats_become_a_wav_the_pipeline_finds() {
        let src_dir = TempDir::new().unwrap();
        for name in ["Voice memo.M4A", "call.mp3", "cd-rate.wav"] {
            let dir = TempDir::new().unwrap();
            let src = src_dir.path().join(name);
            if name.ends_with(".wav") {
                write_wav(&src, 1, 44_100, 44_100);
            } else {
                std::fs::write(&src, b"compressed bytes").unwrap();
            }
            let placed = place(&FakeCodec, &src, dir.path(), at(), None).unwrap();
            assert_eq!(placed.audio, dir.path().join(format!("system-audio-{}.wav", placed.stamp)), "{name}");
            assert_eq!(placed.duration_ms, 1_000, "{name}: converted, the fake codec's one second");
            assert_eq!(entries(dir.path()).len(), 1, "{name}: no temp file left");
            assert_eq!(super::super::pipeline::stamp_of(&placed.audio).as_deref(), Some(placed.stamp.as_str()));
            assert_eq!(RecordingFiles::stored(dir.path(), &placed.stamp).audio_path(), Some(placed.audio.as_path()), "{name}");
        }
    }

    #[test]
    fn a_file_that_will_not_open_leaves_nothing_behind() {
        let (src_dir, dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        for name in ["broken.mp3", "broken.m4a"] {
            let src = src_dir.path().join(name);
            std::fs::write(&src, b"bad data").unwrap();
            assert!(place(&FakeCodec, &src, dir.path(), at(), None).is_err(), "{name}");
        }
        let empty = src_dir.path().join("empty.wav");
        std::fs::write(&empty, b"").unwrap();
        assert!(place(&FakeCodec, &empty, dir.path(), at(), None).is_err());
        assert!(place(&FakeCodec, &src_dir.path().join("missing.m4a"), dir.path(), at(), None).is_err());
        assert!(entries(dir.path()).is_empty(), "{:?}", entries(dir.path()));
    }

    #[test]
    fn a_full_drive_refuses_before_writing() {
        let (src_dir, dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let src = src_dir.path().join("memo.mp3");
        std::fs::write(&src, vec![1u8; 1000]).unwrap();
        assert!(place(&FakeCodec, &src, dir.path(), at(), Some(1_000)).is_err());
        assert!(entries(dir.path()).is_empty());
        assert!(place(&FakeCodec, &src, dir.path(), at(), Some(RESERVE_BYTES + 100_000)).is_ok());
        assert!(place(&FakeCodec, &src, TempDir::new().unwrap().path(), at(), None).is_ok(), "an unknown free size does not stop it");
    }

    /// Real Media Foundation on real files: `WHIMBREL_IMPORT_AUDIO_DIR` holds stereo.wav,
    /// stereo.m4a, mono.m4a and call.mp3 of the same recording. Run by hand with `--ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs sample files in WHIMBREL_IMPORT_AUDIO_DIR"]
    fn media_foundation_places_each_format() {
        let samples = PathBuf::from(std::env::var("WHIMBREL_IMPORT_AUDIO_DIR").expect("WHIMBREL_IMPORT_AUDIO_DIR"));
        let mut lengths = Vec::new();
        for name in ["stereo.wav", "stereo.m4a", "mono.m4a", "call.mp3"] {
            let dir = TempDir::new().unwrap();
            let placed = place(&super::super::compress::MediaFoundation, &samples.join(name), dir.path(), at(), None).unwrap_or_else(|e| panic!("{name}: {e}"));
            println!("{name}: {} ms -> {}", placed.duration_ms, placed.audio.file_name().unwrap().to_string_lossy());
            let spec = hound::WavReader::open(&placed.audio).unwrap().spec();
            assert_eq!((spec.channels, spec.bits_per_sample, spec.sample_rate), (1, 16, 16_000), "{name}");
            lengths.push(placed.duration_ms);
        }
        let (min, max) = (*lengths.iter().min().unwrap(), *lengths.iter().max().unwrap());
        assert!(min > 5_000 && max - min < 600, "all four are the same recording: {lengths:?}");
    }

    #[test]
    fn the_meeting_is_a_finished_manual_one_named_after_the_file() {
        let (src_dir, dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let src = src_dir.path().join("Hallway talk.wav");
        write_wav(&src, 1, 16_000, 16_000);
        let placed = place(&FakeCodec, &src, dir.path(), at(), None).unwrap();
        let store = memory::Store::open_in_memory().unwrap();
        let id = record_meeting(&store, "this-pc", &src, &placed).unwrap();
        let m = store.get_meeting(id).unwrap().unwrap();
        assert_eq!((m.title.as_str(), m.status, m.trigger), ("Hallway talk", memory::MeetingStatus::Completed, memory::MeetingTrigger::Manual));
        assert_eq!(m.end_unix_ms, Some(m.start_unix_ms + 1_000));
        assert_eq!(m.audio_path.as_deref(), Some(placed.audio.to_string_lossy().as_ref()));
    }

    /// The whole path on real files with the real models, against a throwaway folder, an
    /// in-memory store and an empty key store: nothing syncs and no hosted model is called.
    /// `WHIMBREL_IMPORT_AUDIO_DIR` holds the samples, `WHIMBREL_IMPORT_MODELS_DIR` the
    /// models. Run by hand with `--ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs sample audio and the transcription models"]
    fn an_import_goes_through_the_real_pipeline() {
        use std::sync::{Arc, Mutex};
        let samples = PathBuf::from(std::env::var("WHIMBREL_IMPORT_AUDIO_DIR").expect("WHIMBREL_IMPORT_AUDIO_DIR"));
        let models = PathBuf::from(std::env::var("WHIMBREL_IMPORT_MODELS_DIR").expect("WHIMBREL_IMPORT_MODELS_DIR"));
        let root = TempDir::new().unwrap();
        let paths = crate::paths::Paths::under(root.path().to_path_buf());
        std::fs::create_dir_all(&paths.models).unwrap();
        for name in ["ggml-tiny.en.bin", "pyannote-segmentation-3-0.onnx", "wespeaker_en_voxceleb_resnet34_LM.onnx"] {
            std::fs::copy(models.join(name), paths.models.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let store = crate::store_actor::StoreHandle::spawn(|| memory::Store::open_in_memory().map_err(|e| e.to_string())).unwrap();
        let pipeline = Arc::new(super::super::pipeline::Pipeline::new(
            store.clone(),
            store.clone(),
            Arc::new(Mutex::new(crate::settings::SettingsFile::load(&paths.settings))),
            Arc::new(crate::secrets::MemorySecrets::default()),
            paths.clone(),
        ));
        for name in ["mono.m4a", "stereo.wav", "call.mp3", "twovoice.m4a", "broken.mp3"] {
            let src = samples.join(name);
            let placed = match place(&super::super::compress::MediaFoundation, &src, &paths.recordings, Utc::now(), None) {
                Ok(placed) => placed,
                Err(e) => {
                    println!("== {name}: refused: {e}");
                    assert_eq!(name, "broken.mp3");
                    continue;
                }
            };
            let (from, what) = (src.clone(), placed.clone());
            let id = store.call_blocking(move |s| record_meeting(s, "this-pc", &from, &what)).unwrap().unwrap();
            let started = std::time::Instant::now();
            pipeline.run_in_background(id, placed.files.clone(), Default::default());
            let meeting = loop {
                std::thread::sleep(std::time::Duration::from_millis(500));
                let meeting = store.call_blocking(move |s| s.get_meeting(id)).unwrap().unwrap().unwrap();
                let failed = pipeline.failure().filter(|f| f.meeting_id == id);
                // Speaker labels come after the transcript; wait for the whole run.
                if pipeline.processing().is_none() && (meeting.transcript_path.is_some() || failed.is_some()) {
                    break meeting;
                }
                assert!(started.elapsed().as_secs() < 600, "{name}: no result after ten minutes");
            };
            println!("== {name}: \"{}\", {} ms, took {} s", meeting.title, placed.duration_ms, started.elapsed().as_secs());
            let transcript = meeting.transcript_path.as_deref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            println!("{transcript}");
            println!("   speakers: {:?}, summary: {}", meeting.estimated_speaker_count, meeting.summary_tldr.is_some());
            if let Some(f) = pipeline.failure().filter(|f| f.meeting_id == id) {
                println!("   note: {}", f.message);
            }
            assert!(!transcript.trim().is_empty(), "{name}: no transcript");
        }
    }

    #[test]
    fn the_title_is_the_file_name() {
        assert_eq!(title_of(Path::new("C:/x/Smith settlement call.m4a")), "Smith settlement call");
        assert_eq!(title_of(Path::new("C:/x/.m4a")), ".m4a");
    }
}
