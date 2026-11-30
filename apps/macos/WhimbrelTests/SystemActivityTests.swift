import AVFoundation
import XCTest
import AppKit
@testable import Whimbrel

final class SystemActivityStateTests: XCTestCase {
    func testStartsInUse() {
        XCTAssertFalse(SystemActivityState().isIdle)
    }

    func testEachSignalMakesTheMacIdleAndItsOppositeClearsIt() {
        let pairs: [(SystemActivityState.Event, SystemActivityState.Event)] = [
            (.willSleep, .didWake), (.screensSlept, .screensWoke),
            (.locked, .unlocked), (.screenSaverStarted, .screenSaverStopped),
        ]
        for (on, off) in pairs {
            var state = SystemActivityState()
            state.apply(on)
            XCTAssertTrue(state.isIdle, "\(on)")
            state.apply(off)
            XCTAssertFalse(state.isIdle, "\(off)")
        }
    }

    func testStaysIdleUntilEverySignalIsCleared() {
        var state = SystemActivityState()
        state.apply(.screenSaverStarted)
        state.apply(.locked)
        state.apply(.screenSaverStopped)
        XCTAssertTrue(state.isIdle, "still locked")
        state.apply(.unlocked)
        XCTAssertFalse(state.isIdle)
    }

    func testNeverPausesWhileRecording() {
        XCTAssertTrue(SystemPausePolicy.shouldPause(idle: true, recording: false))
        XCTAssertFalse(SystemPausePolicy.shouldPause(idle: true, recording: true))
        XCTAssertFalse(SystemPausePolicy.shouldPause(idle: false, recording: false))
        XCTAssertFalse(SystemPausePolicy.shouldPause(idle: false, recording: true))
    }

    func testJobLoopsParkOnlyForSleep() {
        var state = SystemActivityState()
        for event in [SystemActivityState.Event.locked, .screenSaverStarted, .screensSlept] {
            state.apply(event)
            XCTAssertFalse(SystemPausePolicy.shouldParkLoops(asleep: state.asleep, recording: false))
        }
        state.apply(.willSleep)
        XCTAssertTrue(SystemPausePolicy.shouldParkLoops(asleep: state.asleep, recording: false))
        XCTAssertFalse(SystemPausePolicy.shouldParkLoops(asleep: state.asleep, recording: true))
    }

    func testParkedWorkRunsOncePerNameAndIsThenEmpty() {
        var parked = ParkedWork()
        var calls: [String] = []
        parked.park("jobs") { calls.append("jobs-old") }
        parked.park("jobs") { calls.append("jobs") }
        parked.park("vault") { calls.append("vault") }
        for resume in parked.takeAll() { resume() }
        XCTAssertEqual(calls.sorted(), ["jobs", "vault"])
        XCTAssertTrue(parked.isEmpty)
        XCTAssertTrue(parked.takeAll().isEmpty)
    }
}

final class TimerToleranceTests: XCTestCase {
    func testToleranceIsAboutATenthWithAFloor() {
        XCTAssertEqual(Timer.tolerance(forInterval: 1), 0.1, accuracy: 1e-9)
        XCTAssertEqual(Timer.tolerance(forInterval: 0.125), 0.1, accuracy: 1e-9)
        XCTAssertEqual(Timer.tolerance(forInterval: 60), 6, accuracy: 1e-9)
        XCTAssertEqual(Timer.tolerance(forInterval: 300), 30, accuracy: 1e-9)
    }

    func testCoalescedTimersCarryTheTolerance() {
        let scheduled = Timer.scheduledCoalescedTimer(withTimeInterval: 30, repeats: true) { _ in }
        defer { scheduled.invalidate() }
        XCTAssertEqual(scheduled.tolerance, 3, accuracy: 1e-9)
        let plain = Timer.coalescedTimer(timeInterval: 5, repeats: true) { _ in }
        XCTAssertEqual(plain.tolerance, 0.5, accuracy: 1e-9)
        let explicit = Timer.coalescedTimer(timeInterval: 5, tolerance: 0.02, repeats: true) { _ in }
        XCTAssertEqual(explicit.tolerance, 0.02, accuracy: 1e-9)
    }
}

final class WhisperModelCacheTests: XCTestCase {
    private final class Model {}

    func testAModelLoadsOnceAcrossTracksAndLanguageCheck() {
        let cache = WhisperModelCache<Model> { _ in Model() }
        let base = URL(fileURLWithPath: "/models/ggml-base.bin")
        let first = cache.model(at: base)
        XCTAssertNotNil(first)
        XCTAssertTrue(cache.model(at: base) === first)
        XCTAssertTrue(cache.model(at: base) === first)
        XCTAssertEqual(cache.loadCount, 1)
    }

    func testEachModelFileLoadsOnce() {
        let cache = WhisperModelCache<Model> { _ in Model() }
        let a = cache.model(at: URL(fileURLWithPath: "/models/a.bin"))
        let b = cache.model(at: URL(fileURLWithPath: "/models/b.bin"))
        XCTAssertFalse(a === b)
        _ = cache.model(at: URL(fileURLWithPath: "/models/a.bin"))
        XCTAssertEqual(cache.loadCount, 2)
    }

    func testAFailedLoadIsNotRemembered() {
        var attempts = 0
        let cache = WhisperModelCache<Model> { _ in
            attempts += 1
            return attempts > 1 ? Model() : nil
        }
        let url = URL(fileURLWithPath: "/models/x.bin")
        XCTAssertNil(cache.model(at: url))
        XCTAssertNotNil(cache.model(at: url))
        XCTAssertEqual(attempts, 2)
        XCTAssertEqual(cache.loadCount, 1)
    }

    func testAMissingModelFileDoesNotLoad() {
        XCTAssertNil(BatchModelCache.forMeeting().model(at: URL(fileURLWithPath: "/nonexistent/ggml.bin")))
    }
}

final class TempWavSweepTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("sweep-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: dir)
    }

    private func make(_ name: String, age: TimeInterval) throws -> URL {
        let url = dir.appendingPathComponent(name)
        try Data([0, 1]).write(to: url)
        try FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(-age)], ofItemAtPath: url.path)
        return url
    }

    func testOnlyOldUUIDNamedWavsAreRemoved() throws {
        let old = try make(UUID().uuidString + ".wav", age: 7 * 3600)
        let fresh = try make(UUID().uuidString + ".wav", age: 60)
        let named = try make("recording.wav", age: 7 * 3600)
        let other = try make(UUID().uuidString + ".caf", age: 7 * 3600)
        XCTAssertEqual(AudioConversion.sweepOrphanedTempWAVs(in: dir), 1)
        let fm = FileManager.default
        XCTAssertFalse(fm.fileExists(atPath: old.path))
        XCTAssertTrue(fm.fileExists(atPath: fresh.path), "a job may still be using it")
        XCTAssertTrue(fm.fileExists(atPath: named.path))
        XCTAssertTrue(fm.fileExists(atPath: other.path))
    }

    func testNameCheck() {
        XCTAssertTrue(AudioConversion.isTempWAVName(UUID().uuidString + ".wav"))
        XCTAssertFalse(AudioConversion.isTempWAVName("x.wav"))
        XCTAssertFalse(AudioConversion.isTempWAVName(UUID().uuidString + ".wav.bak"))
    }
}

final class DirectAudioReadTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("direct-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: dir)
    }

    private func caf(_ name: String, rate: Double, channels: Int, float: Bool, frames: Int) throws -> URL {
        let url = dir.appendingPathComponent(name)
        let settings: [String: Any] = [
            AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: rate, AVNumberOfChannelsKey: channels,
            AVLinearPCMBitDepthKey: float ? 32 : 16, AVLinearPCMIsFloatKey: float, AVLinearPCMIsBigEndianKey: false,
        ]
        let file = try AVAudioFile(forWriting: url, settings: settings, commonFormat: .pcmFormatFloat32, interleaved: false)
        if frames > 0 {
            let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(frames))!
            buffer.frameLength = AVAudioFrameCount(frames)
            for c in 0..<channels { for i in 0..<frames { buffer.floatChannelData![c][i] = Float(i % 100) / 400 } }
            try file.write(from: buffer)
        }
        return url
    }

    func testTheAppsOwnRecordingFormatIsReadDirectly() throws {
        let url = try caf("a.caf", rate: 16_000, channels: 1, float: false, frames: 16_000)
        XCTAssertTrue(AudioConversion.isDirectlyReadable(url))
        let audio = try XCTUnwrap(CoreAudio(path: url), "core decodes the CAF itself")
        _ = audio
    }

    func testOtherFormatsStillGoThroughConversion() throws {
        XCTAssertFalse(AudioConversion.isDirectlyReadable(try caf("rate.caf", rate: 48_000, channels: 1, float: false, frames: 4800)))
        XCTAssertFalse(AudioConversion.isDirectlyReadable(try caf("stereo.caf", rate: 16_000, channels: 2, float: false, frames: 1600)))
        XCTAssertFalse(AudioConversion.isDirectlyReadable(try caf("float.caf", rate: 16_000, channels: 1, float: true, frames: 1600)))
        XCTAssertFalse(AudioConversion.isDirectlyReadable(try caf("empty.caf", rate: 16_000, channels: 1, float: false, frames: 0)),
                       "an empty recording must still fail in conversion, as before")
        XCTAssertFalse(AudioConversion.isDirectlyReadable(dir.appendingPathComponent("missing.caf")))
    }

    func testAnUnreadableFileIsNotLoaded() {
        XCTAssertNil(CoreAudio(path: dir.appendingPathComponent("missing.caf")))
    }
}

@MainActor
final class BoundedCachesTests: XCTestCase {
    func testThumbnailCacheIsBounded() {
        let cache = SnapshotThumbnails.makeCache()
        XCTAssertEqual(cache.countLimit, SnapshotThumbnails.cacheCountLimit)
        XCTAssertEqual(cache.totalCostLimit, SnapshotThumbnails.cacheCostLimit)
        XCTAssertGreaterThan(cache.countLimit, 0)
        XCTAssertGreaterThan(cache.totalCostLimit, 0)
        XCTAssertEqual(SnapshotThumbnails.cost(width: 480, height: 270), 480 * 270 * 4)
    }

    func testSkinImageCacheIsBounded() {
        let cache = SkinImageResolver.makeCache()
        XCTAssertEqual(cache.countLimit, SkinImageResolver.cacheCountLimit)
        XCTAssertEqual(cache.totalCostLimit, SkinImageResolver.cacheCostLimit)
        XCTAssertGreaterThan(cache.countLimit, 0)
        XCTAssertGreaterThan(cache.totalCostLimit, 0)
    }
}
