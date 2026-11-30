import Foundation
import OSLog

/// FR-MTG-4: turns captured meeting audio into a transcript — the first thing to
/// actually call core/transcribe's whisper.cpp integration from the app. Transcribes
/// the most recent system-audio/mic-audio `.caf` pair (see AudioCaptureService) one
/// channel at a time. The mic channel is always labeled "Me"; the system-audio channel
/// gets real per-speaker labels ("Speaker 1", "Speaker 2", ...) when diarization models
/// are configured, falling back to a blanket "Others" label otherwise (see
/// `transcribeSystemAudioWithDiarization`). Merges the two channels' transcripts in
/// timestamp order, and writes the result to
/// a text file next to the audio. Spike-level output (a flat text file), like the rest
/// of apps/macos's file-based spike storage — production storage goes through
/// core/memory per docs/04-architecture.md.
enum TranscriptionService {
    private static let log = Logger(subsystem: "com.mpointer.kestrel", category: "transcription")

    enum Speaker: String {
        case me = "Me"
        case others = "Others"
    }

    /// JSON shape matches core/transcribe's `postprocess::Line` (the bridge encodes
    /// these for `CoreMemoryStore.postprocessTranscript`).
    struct Line: Equatable, Codable {
        let speakerLabel: String
        let startCs: Int64
        var endCs: Int64 = 0
        let text: String

        enum CodingKeys: String, CodingKey {
            case speakerLabel = "speaker_label"
            case startCs = "start_cs"
            case endCs = "end_cs"
            case text
        }
    }

    enum TranscriptionError: Error, CustomStringConvertible {
        case noRecordingFound
        case modelMissing(URL)
        case conversionFailed(String)
        case transcriptionFailed(String)

        var description: String {
            switch self {
            case .noRecordingFound:
                return String(localized: "No captured audio found in the spike folder — run a capture session first.")
            case .modelMissing(let url):
                return String(localized: "Whisper model not found at \(url.path) — use the first-run \"Set Up Models\" prompt to fetch it automatically, or see core/transcribe/README.md to fetch one manually.")
            case .conversionFailed(let msg):
                return String(localized: "Audio conversion failed: \(msg)")
            case .transcriptionFailed(let file):
                return String(localized: "Transcription failed for \(file) (bad model, bad audio, or a whisper.cpp error).")
            }
        }
    }

    private static let modelPathDefaultsKey = "com.mpointer.kestrel.transcriptionModelPath"
    private static let legacyModelPathDefaultsKey = "littlebird.transcriptionModelPath"

    /// Same model file core/transcribe/README.md documents fetching — not bundled with
    /// the app, must be present on disk under the spike folder. Overridable from
    /// Settings > Transcription (e.g. to point at a larger/more accurate GGML model).
    /// The multilingual model (`ggml-base.bin`), downloaded only when multilingual transcription is on.
    static var multilingualModelPath: URL { SpikePaths.root.appendingPathComponent("models/ggml-base.bin") }

    /// large-v3-turbo, downloaded only when asked for.
    static var turboModelPath: URL { SpikePaths.root.appendingPathComponent("models/ggml-large-v3-turbo-q5_0.bin") }
    private static var defaultModelPath: URL { SpikePaths.root.appendingPathComponent("models/ggml-tiny.en.bin") }
    /// A model file chosen in Settings wins over every other engine choice.
    static var usesCustomModel: Bool { modelPath.standardizedFileURL != defaultModelPath.standardizedFileURL }

    static var modelPath: URL {
        get {
            ModelPathDefaultsMigration.resolve(
                newKey: modelPathDefaultsKey,
                legacyKey: legacyModelPathDefaultsKey,
                defaultPath: defaultModelPath
            )
        }
        set {
            UserDefaults.standard.set(newValue.path, forKey: modelPathDefaultsKey)
        }
    }

    /// FR-MTG-5: transcribes a specific meeting's recorded audio, given the path
    /// `AppState` stored on that meeting's row (`meeting.audioPath` — either the
    /// system-audio or mic-audio file, whichever `AppState.stopCapture()` preferred).
    /// Derives the shared session timestamp from that one filename, rather than
    /// scanning the directory for "the newest" recording — by the time a background
    /// transcription runs, a *newer* session may already be in progress, so "latest"
    /// would silently transcribe the wrong meeting.
    /// `language`: "en" is today's path (the English model); any other code is forced with the
    /// multilingual model, and nil detects on the system track (then forces it on the mic).
    /// Returns the language used, and the system track's voices (empty when it wasn't diarized).
    static func transcribe(meetingAudioPath: String, expectedSpeakerCount: Int?, language: String?) throws -> (url: URL, lines: [Line], language: String?, voices: [CoreVoice]) {
        guard let tracks = trackURLs(forAudioPath: meetingAudioPath) else {
            throw TranscriptionError.noRecordingFound
        }
        let url = URL(fileURLWithPath: meetingAudioPath)
        let prefix = url.lastPathComponent.hasPrefix("system-audio-") ? "system-audio-" : "mic-audio-"
        let stamp = timestamp(from: url, prefix: prefix)
        return try transcribeSession(system: tracks.system, mic: tracks.mic, stamp: stamp, expectedSpeakerCount: expectedSpeakerCount, language: language)
    }

    /// The chosen engine on one converted WAV. An engine that can't detect a language gets
    /// it from `base` first.
    private static func runEngine(_ wav: URL, audio: CoreAudio?, language: String?, cache: BatchModelCache) -> (segments: [CoreTranscriptSegment], language: String?)? {
        let engine = TranscriptionEngines.batch(language: language, cache: cache)
        var language = language
        if language == nil, engine.needsLanguage { language = LanguageDetection.language(of: wav, cache: cache) }
        return engine.transcribe(wav: wav, audio: audio, language: language)
    }

    /// Mirrors core `sibling_audio_paths`: the track pair lives beside the stored path,
    /// with the stored path's own extension (.caf, or .m4a once compressed). Nil when the
    /// file name carries neither track prefix.
    static func trackURLs(forAudioPath path: String) -> (system: URL, mic: URL)? {
        let url = URL(fileURLWithPath: path)
        let name = url.lastPathComponent
        let stem: String
        if name.hasPrefix("system-audio-") { stem = String(name.dropFirst("system-audio-".count)) }
        else if name.hasPrefix("mic-audio-") { stem = String(name.dropFirst("mic-audio-".count)) }
        else { return nil }
        let dir = url.deletingLastPathComponent()
        return (dir.appendingPathComponent("system-audio-" + stem), dir.appendingPathComponent("mic-audio-" + stem))
    }

    private static func transcribeSession(system systemURL: URL, mic micURL: URL, stamp: String, expectedSpeakerCount: Int?, language: String?) throws -> (url: URL, lines: [Line], language: String?, voices: [CoreVoice]) {
        guard TranscriptionEngines.batch(language: language).isReady else {
            throw TranscriptionError.modelMissing(language == "en" ? modelPath : multilingualModelPath)
        }

        let hasSystemAudio = FileManager.default.fileExists(atPath: systemURL.path) && AudioConversion.hasAudioContent(systemURL)
        let hasMicAudio = FileManager.default.fileExists(atPath: micURL.path)
        guard hasSystemAudio || hasMicAudio else {
            throw TranscriptionError.noRecordingFound
        }

        // One whisper load per model for the whole meeting, shared by both tracks and the language check.
        let models = BatchModelCache.forMeeting()
        var language = language
        var systemLines: [Line] = []
        var voices: [CoreVoice] = []
        if hasSystemAudio {
            let system = try transcribeSystemAudioWithDiarization(systemURL, expectedSpeakerCount: expectedSpeakerCount, language: language, models: models)
            systemLines = system.lines
            voices = system.voices
            if language == nil, !systemLines.isEmpty { language = system.language }
        }
        var micLines: [Line] = []
        if hasMicAudio {
            let mic = try transcribeFile(micURL, speaker: .me, language: language, models: models)
            micLines = mic.lines
            if language == nil, !micLines.isEmpty { language = mic.language }
        }
        // Bleed filter + chronological interleave + same-speaker merge live in
        // core/transcribe::postprocess (M3.0 Task 1); with no system audio this is
        // exactly the same-speaker merge of the mic channel.
        guard let (lines, micLinesKept) = CoreMemoryStore.postprocessTranscript(micLines: micLines, systemLines: systemLines) else {
            throw TranscriptionError.transcriptionFailed("postprocess")
        }
        if hasSystemAudio, hasMicAudio {
            log.info("filterBleedThrough: \(micLines.count) mic lines before, \(micLinesKept) after")
        }
        // A recording that was paused has silence where nothing was captured; a transcriber can invent
        // words there. The paused stretches are stored beside the audio; text inside one is dropped.
        let spans = RecordingPausedSpans.read(forAudioPath: systemURL.path)
        let kept = RecordingPausedSpans.dropping(lines, spans: spans.isEmpty ? RecordingPausedSpans.read(forAudioPath: micURL.path) : spans)
        return (url: try writeTranscript(kept, stamp: stamp), lines: kept, language: language, voices: voices)
    }

    private static func timestamp(from url: URL, prefix: String) -> String {
        url.deletingPathExtension().lastPathComponent.replacingOccurrences(of: prefix, with: "")
    }

    /// One track ready for the engines: the file to read and its samples decoded once.
    private struct PreparedTrack {
        let url: URL
        /// Decoded once and shared by whisper and diarization. Nil if core could not decode `url`;
        /// the engines then read it themselves, as before.
        let audio: CoreAudio?
        /// A temp WAV made for this track, removed by `cleanUp`. Nil when the recording was read as is.
        let tempWAV: URL?

        func cleanUp() { if let tempWAV { try? FileManager.default.removeItem(at: tempWAV) } }
    }

    /// The recording is read directly when core can decode it (the app's own 16 kHz mono CAF), so no
    /// temp WAV is written. Older or odd recordings are converted to a temp WAV first.
    private static func prepareTrack(_ source: URL) throws -> PreparedTrack {
        if AudioConversion.isDirectlyReadable(source), let audio = CoreAudio(path: source) {
            return PreparedTrack(url: source, audio: audio, tempWAV: nil)
        }
        let wavURL = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".wav")
        do {
            try AudioConversion.convertTo16kHzMonoWAV(source: source, destination: wavURL)
        } catch {
            try? FileManager.default.removeItem(at: wavURL)
            throw TranscriptionError.conversionFailed(String(describing: error))
        }
        return PreparedTrack(url: wavURL, audio: CoreAudio(path: wavURL), tempWAV: wavURL)
    }

    /// FR-MTG-4 follow-on: like `transcribeFile`, but for the system-audio channel
    /// specifically — runs whisper transcription and speaker diarization concurrently
    /// on the same converted WAV (not sequentially — every second matters against the
    /// existing post-meeting summary deadline), then merges them into per-speaker
    /// labeled lines. Falls back to the plain "Others" label — exactly today's
    /// pre-diarization behavior — if diarization models aren't configured, diarization
    /// fails for any reason, or the merge step fails; never throws over a diarization
    /// problem specifically, only over a transcription failure (matching
    /// `transcribeFile`'s existing contract). Voices come back only with labeled lines.
    private static func transcribeSystemAudioWithDiarization(_ source: URL, expectedSpeakerCount: Int?, language: String?, models: BatchModelCache) throws -> (lines: [Line], language: String?, voices: [CoreVoice]) {
        let track = try prepareTrack(source)
        defer { track.cleanUp() }
        let wavURL = track.url

        var transcriptSegments: [CoreTranscriptSegment]?
        var detected: String?
        var diarization: CoreDiarization?
        let group = DispatchGroup()

        let qos = PowerIdleGate.batchTranscriptionQoS()
        group.enter()
        DispatchQueue.global(qos: qos).async {
            let result = runEngine(wavURL, audio: track.audio, language: language, cache: models)
            transcriptSegments = result?.segments
            detected = result?.language
            group.leave()
        }

        group.enter()
        DispatchQueue.global(qos: qos).async {
            if DiarizationService.modelsAvailable {
                if let audio = track.audio {
                    diarization = CoreMemoryStore.diarizeAudioVoices(
                        segmentationModelPath: DiarizationService.segmentationModelPath,
                        embeddingModelPath: DiarizationService.embeddingModelPath,
                        audio: audio,
                        expectedSpeakerCount: expectedSpeakerCount
                    )
                } else {
                    diarization = CoreMemoryStore.diarizeWavVoices(
                        segmentationModelPath: DiarizationService.segmentationModelPath,
                        embeddingModelPath: DiarizationService.embeddingModelPath,
                        wavPath: wavURL,
                        expectedSpeakerCount: expectedSpeakerCount
                    )
                }
            }
            group.leave()
        }

        group.wait()

        guard let transcriptSegments else {
            throw TranscriptionError.transcriptionFailed(source.lastPathComponent)
        }

        guard let diarization,
              let transcriptData = try? JSONEncoder().encode(transcriptSegments),
              let transcriptJSON = String(data: transcriptData, encoding: .utf8),
              let speakerData = try? JSONEncoder().encode(diarization.segments),
              let speakerJSON = String(data: speakerData, encoding: .utf8),
              let labeled = CoreMemoryStore.labelSpeakers(transcriptSegmentsJSON: transcriptJSON, speakerSegmentsJSON: speakerJSON)
        else {
            // Diarization unavailable, failed, or the merge failed — degrade to
            // exactly today's pre-diarization behavior. Not an error: this function
            // only throws over a transcription failure (checked above).
            if DiarizationService.modelsAvailable {
                log.info("Diarization failed for this session — system-audio channel labeled 'Others'.")
            } else {
                log.info("Diarization models not configured — system-audio channel labeled 'Others'.")
            }
            return (transcriptSegments.map { Line(speakerLabel: Speaker.others.rawValue, startCs: $0.startCs, endCs: $0.endCs, text: $0.text) }, detected, [])
        }

        return (labeled.map { segment in
            let label = segment.speakerId.map { "Speaker \($0 + 1)" } ?? Speaker.others.rawValue
            return Line(speakerLabel: label, startCs: segment.startCs, endCs: segment.endCs, text: segment.text)
        }, detected, diarization.voices)
    }

    private static func transcribeFile(_ source: URL, speaker: Speaker, language: String?, models: BatchModelCache) throws -> (lines: [Line], language: String?) {
        let track = try prepareTrack(source)
        defer { track.cleanUp() }
        let wavURL = track.url

        // At the pass's priority (utility on battery), like the system-audio channel.
        var engineResult: (segments: [CoreTranscriptSegment], language: String?)?
        let group = DispatchGroup()
        group.enter()
        DispatchQueue.global(qos: PowerIdleGate.batchTranscriptionQoS()).async {
            engineResult = runEngine(wavURL, audio: track.audio, language: language, cache: models)
            group.leave()
        }
        group.wait()
        guard let result = engineResult else {
            throw TranscriptionError.transcriptionFailed(source.lastPathComponent)
        }
        return (result.segments.map { Line(speakerLabel: speaker.rawValue, startCs: $0.startCs, endCs: $0.endCs, text: $0.text) }, result.language)
    }

    /// Fixed 24-hour format regardless of the user's locale — a transcript is a
    /// technical artifact meant to be read unambiguously, not a locale-formatted date.
    /// `.current` timeZone is the point of this change: real local wall-clock time
    /// instead of the elapsed-seconds-since-start the transcript previously showed.
    private static func timeLabelFormatter() -> DateFormatter {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = .current
        formatter.dateFormat = "HH:mm:ss"
        return formatter
    }

    private static func writeTranscript(_ lines: [Line], stamp: String) throws -> URL {
        let body = transcriptText(lines, stamp: stamp)
        let url = SpikePaths.root.appendingPathComponent("transcript-\(stamp).txt")
        try body.write(to: url, atomically: true, encoding: .utf8)
        log.notice("Wrote transcript to \(url.path, privacy: .public) (\(lines.count) segments)")
        return url
    }

    /// A transcript file's text: one line per segment, timed from the session `stamp`.
    static func transcriptText(_ lines: [Line], stamp: String) -> String {
        let sessionStart = SpikePaths.sessionStartDate(from: stamp)
        let timeFormatter = timeLabelFormatter()
        return lines.map { line -> String in
            let label = timeLabel(for: line.startCs, sessionStart: sessionStart, formatter: timeFormatter)
            return "[\(label)] \(line.speakerLabel): \(line.text)"
        }.joined(separator: "\n")
    }

    /// `sessionStart` is nil only if `stamp` fails to parse (shouldn't happen — it's
    /// generated by `SpikePaths.sessionTimestamp()` in the first place) — falls back to
    /// the previous elapsed-seconds format rather than losing the timestamp entirely.
    private static func timeLabel(for startCs: Int64, sessionStart: Date?, formatter: DateFormatter) -> String {
        guard let sessionStart else {
            let seconds = Double(startCs) / 100.0
            return String(format: "%7.1fs", seconds)
        }
        let lineDate = sessionStart.addingTimeInterval(Double(startCs) / 100.0)
        return formatter.string(from: lineDate)
    }
}
