import XCTest
@testable import Whimbrel

@MainActor
final class CrashReportTests: XCTestCase {
    /// A trimmed `.ips` with fake personal data planted where the real ones could appear: a user
    /// name in paths, an email and a meeting title in the exception detail and a symbol, and
    /// application-specific info that quotes content (which must never reach the report).
    static let fixture: String = """
    {"app_name":"Whimbrel","timestamp":"2026-12-06 10:11:12.00 -0500","app_version":"0.9.93","bundleID":"com.mpointer.Whimbrel","os_version":"macOS 15.1 (24B83)","incident_id":"ABC"}
    {"captureTime":"2026-12-06 10:11:11.4321 -0500","modelCode":"Mac14,2","procPath":"/Users/jane doe/Library/Developer/Whimbrel.app/Contents/MacOS/Whimbrel",
    "bundleInfo":{"CFBundleShortVersionString":"0.9.93","CFBundleVersion":"930"},
    "osVersion":{"train":"macOS 15.1","build":"24B83"},
    "exception":{"codes":"0x0000000000000001, 0x0000000000000000","type":"EXC_BAD_ACCESS","signal":"SIGSEGV","subtype":"KERN_INVALID_ADDRESS at 0x0000000000000000 by jane@example.com in /Users/jane/x"},
    "asi":{"libswiftCore.dylib":["Fatal error: meeting title=\\"Layoffs with Bob\\" notes"]},
    "faultingThread":1,
    "usedImages":[{"name":"Whimbrel","path":"/Users/jane doe/Library/Developer/Whimbrel.app/Contents/MacOS/Whimbrel"},{"name":"libsystem_kernel.dylib","path":"/usr/lib/system/libsystem_kernel.dylib"}],
    "threads":[
      {"id":1,"frames":[{"imageOffset":1,"imageIndex":1,"symbol":"mach_msg2_trap","symbolLocation":8}]},
      {"id":2,"triggered":true,"name":"com.apple.main-thread","frames":[
        {"imageOffset":4096,"imageIndex":0,"symbol":"closure #1 in Foo<A, B>.load(+jane@example.com)","symbolLocation":120},
        {"imageOffset":255,"imageIndex":1},
        {"imageOffset":9,"imageIndex":7,"symbol":"outOfRange","symbolLocation":1}
      ]}
    ],
    "lastExceptionBacktrace":[{"imageOffset":16,"imageIndex":0,"symbol":"__exceptionPreprocess","symbolLocation":2}]}
    """

    private func parsed() throws -> CrashReport {
        try XCTUnwrap(CrashReportParser.parse(Data(Self.fixture.utf8)))
    }

    // MARK: parsing

    func test_the_parser_keeps_the_exception_the_versions_and_the_crashing_thread() throws {
        let r = try parsed()
        XCTAssertEqual(r.appVersion, "0.9.93")
        XCTAssertEqual(r.macOS, "macOS 15.1 (24B83)")
        XCTAssertEqual(r.model, "Mac14,2")
        XCTAssertEqual(r.exceptionType, "EXC_BAD_ACCESS")
        XCTAssertEqual(r.signal, "SIGSEGV")
        XCTAssertEqual(r.crashedThreadName, "com.apple.main-thread")
        // The thread marked triggered, not thread 1 that faultingThread points at.
        XCTAssertEqual(r.crashedThread.count, 3)
        XCTAssertEqual(r.crashedThread[0].image, "Whimbrel")
        XCTAssertEqual(r.crashedThread[1].image, "libsystem_kernel.dylib")
        XCTAssertNil(r.crashedThread[1].symbol)
        XCTAssertEqual(r.crashedThread[2].image, "?", "an image index outside the list names no image")
        XCTAssertEqual(r.exceptionBacktrace.count, 1)
    }

    func test_the_parser_falls_back_to_the_faulting_thread_index() throws {
        let json = #"{"faultingThread":0,"threads":[{"frames":[{"imageOffset":5,"imageIndex":0}]}],"usedImages":[{"name":"Whimbrel"}]}"#
        let r = try XCTUnwrap(CrashReportParser.parse(Data(json.utf8)))
        XCTAssertEqual(r.crashedThread.count, 1)
        XCTAssertEqual(r.appVersion, "unknown")
    }

    func test_garbage_is_not_a_report() {
        XCTAssertNil(CrashReportParser.parse(Data("not json at all".utf8)))
        XCTAssertNil(CrashReportParser.parse(Data()))
    }

    func test_frames_are_capped() throws {
        let frames = (0..<100).map { #"{"imageOffset":\#($0),"imageIndex":0}"# }.joined(separator: ",")
        let json = #"{"threads":[{"triggered":true,"frames":[\#(frames)]}],"usedImages":[{"name":"Whimbrel"}]}"#
        let r = try XCTUnwrap(CrashReportParser.parse(Data(json.utf8)))
        XCTAssertEqual(r.crashedThread.count, CrashReportParser.maxFrames)
    }

    // MARK: redaction

    func test_emails_come_out_but_a_closing_full_stop_stays() {
        XCTAssertEqual(CrashReportRedactor.redactEmails("sent to jane.doe+x@mail.example.co.uk."), "sent to <email>.")
        XCTAssertEqual(CrashReportRedactor.redactEmails("a @ b and @handle"), "a @ b and @handle")
    }

    func test_user_names_in_paths_come_out_including_a_name_with_spaces() {
        XCTAssertEqual(CrashReportRedactor.redactUserPaths("/Users/jane/Library/x", userName: "jane"), "/Users/<user>/Library/x")
        XCTAssertEqual(CrashReportRedactor.redactUserPaths("at /Users/jane doe/Library/x", userName: "jane doe"), "at /Users/<user>/Library/x")
        XCTAssertEqual(CrashReportRedactor.redactUserPaths("\"/Users/Bob\" and /users/al", userName: nil), "\"/Users/<user>\" and /Users/<user>")
        XCTAssertEqual(CrashReportRedactor.redactUserPaths("/usr/lib/system", userName: "jane"), "/usr/lib/system")
    }

    func test_meeting_titles_come_out_quoted_or_not() {
        XCTAssertEqual(CrashReportRedactor.redactTitles(#"meeting id=3 title="Weekly \"sync\"" at=5"#), "meeting id=3 title=<title> at=5")
        XCTAssertEqual(CrashReportRedactor.redactTitles("meeting title=Weekly sync with Bob at=5"), "meeting title=<title> at=5")
        XCTAssertEqual(CrashReportRedactor.redactTitles("subtitle=kept"), "subtitle=kept")
    }

    // MARK: the text

    func test_the_text_has_the_facts_and_none_of_the_planted_private_data() throws {
        let text = CrashReportText.text(try parsed(), userName: "jane doe")
        XCTAssertTrue(text.hasPrefix("Whimbrel 0.9.93 · macOS 15.1 (24B83) · Mac14,2"))
        XCTAssertTrue(text.contains("Exception: EXC_BAD_ACCESS (SIGSEGV)"))
        XCTAssertTrue(text.contains("Crashing thread (com.apple.main-thread):"))
        XCTAssertTrue(text.contains("0  Whimbrel  closure #1 in Foo<A, B>.load(<email>) + 120"))
        XCTAssertTrue(text.contains("1  libsystem_kernel.dylib  +0xff"))
        XCTAssertTrue(text.contains("Exception backtrace:"))
        for secret in ["jane", "example.com", "Layoffs", "Bob", "Fatal error", "/Users/jane", "procPath"] {
            XCTAssertFalse(text.contains(secret), "the report must not contain \(secret)")
        }
    }

    // MARK: the email

    func test_the_email_goes_to_the_feedback_address_with_the_report_in_the_body() throws {
        let url = CrashReportText.mailURL(try parsed(), userName: "jane doe")
        let parts = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: false))
        XCTAssertEqual(parts.scheme, "mailto")
        XCTAssertEqual(parts.path, WhimbrelApp.feedbackAddress)
        XCTAssertEqual(WhimbrelApp.feedbackAddress, "hello@whimbrelapp.com")
        let items = Dictionary(uniqueKeysWithValues: (parts.queryItems ?? []).map { ($0.name, $0.value ?? "") })
        XCTAssertEqual(items["subject"], "Whimbrel crash report (Mac 0.9.93)")
        let body = try XCTUnwrap(items["body"])
        XCTAssertTrue(body.contains("EXC_BAD_ACCESS"))
        XCTAssertTrue(body.contains("Foo<A, B>"), "the symbol survives the round trip")
        // A + or & in a symbol must be encoded, or the mail app would read it as a space or a new field.
        let encoded = url.absoluteString
        XCTAssertFalse(encoded.dropFirst("mailto:".count).contains("+"))
        XCTAssertEqual(encoded.filter { $0 == "&" }.count, 1, "only the one between subject and body")
    }

    // MARK: finding the file, the watermark and the opt-out

    private func makeFinder(now: Date = Date()) throws -> (CrashReportFinder, URL, UserDefaults) {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("crash-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let suite = "crash-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        addTeardownBlock { defaults.removePersistentDomain(forName: suite) }
        return (CrashReportFinder(directory: dir, defaults: defaults, now: { now }), dir, defaults)
    }

    @discardableResult
    private func write(_ name: String, in dir: URL, modified: Date, content: String = CrashReportTests.fixture) throws -> URL {
        let url = dir.appendingPathComponent(name)
        try Data(content.utf8).write(to: url)
        try FileManager.default.setAttributes([.modificationDate: modified], ofItemAtPath: url.path)
        return url
    }

    func test_a_new_whimbrel_crash_is_found_once() throws {
        let now = Date()
        let (finder, dir, _) = try makeFinder(now: now)
        try write("Whimbrel-2026-12-06-101112.ips", in: dir, modified: now.addingTimeInterval(-60))
        XCTAssertEqual(finder.load()?.exceptionType, "EXC_BAD_ACCESS")
        XCTAssertNil(finder.load(), "the watermark moved: the same crash is not offered again")
        try write("Whimbrel-2026-12-06-111213.ips", in: dir, modified: now.addingTimeInterval(-30))
        XCTAssertNotNil(finder.load(), "a newer crash is offered")
    }

    func test_other_apps_and_other_files_are_ignored() throws {
        let now = Date()
        let (finder, dir, _) = try makeFinder(now: now)
        try write("Safari-2026-12-06-101112.ips", in: dir, modified: now)
        try write("Whimbrel-2026-12-06-101112.crash", in: dir, modified: now)
        try write("Whimbrel_notes.ips", in: dir, modified: now)
        XCTAssertNil(finder.load())
    }

    func test_an_old_crash_is_not_offered_but_still_moves_the_watermark() throws {
        let now = Date()
        let (finder, dir, defaults) = try makeFinder(now: now)
        let old = now.addingTimeInterval(-CrashReportFinder.maxAge - 3600)
        try write("Whimbrel-2026-11-01-101112.ips", in: dir, modified: old)
        XCTAssertNil(finder.load())
        XCTAssertEqual(defaults.double(forKey: CrashReportFinder.watermarkKey), old.timeIntervalSince1970, accuracy: 1)
    }

    func test_an_unreadable_crash_file_offers_nothing() throws {
        let now = Date()
        let (finder, dir, _) = try makeFinder(now: now)
        try write("Whimbrel-2026-12-06-101112.ips", in: dir, modified: now, content: "garbage")
        XCTAssertNil(finder.load())
    }

    func test_dont_ask_again_stops_the_search_and_a_missing_folder_is_fine() throws {
        let now = Date()
        let (finder, dir, defaults) = try makeFinder(now: now)
        try write("Whimbrel-2026-12-06-101112.ips", in: dir, modified: now)
        defaults.set(true, forKey: CrashReportFinder.optOutKey)
        XCTAssertNil(finder.load())
        XCTAssertNil(defaults.object(forKey: CrashReportFinder.watermarkKey), "an opted-out run reads and records nothing")
        var missing = finder
        missing.directory = dir.appendingPathComponent("nope")
        defaults.set(false, forKey: CrashReportFinder.optOutKey)
        XCTAssertNil(missing.load())
    }

    // MARK: the offer

    func test_send_opens_the_email_once_and_the_other_answers_open_nothing() async throws {
        let now = Date()
        let (finder, dir, defaults) = try makeFinder(now: now)
        try write("Whimbrel-2026-12-06-101112.ips", in: dir, modified: now)
        var opened: [URL] = []
        let offer = CrashReportOffer(finder: finder, open: { opened.append($0) })
        offer.check()
        for _ in 0..<100 where offer.report == nil { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertNotNil(offer.report)
        XCTAssertTrue(opened.isEmpty, "nothing opens until the person presses Send")
        offer.send()
        XCTAssertEqual(opened.count, 1)
        XCTAssertEqual(opened.first?.scheme, "mailto")
        XCTAssertNil(offer.report)
        offer.send()
        XCTAssertEqual(opened.count, 1)

        offer.dontAskAgain()
        XCTAssertTrue(defaults.bool(forKey: CrashReportFinder.optOutKey))
    }

    func test_not_now_clears_the_banner_without_opening_anything() async throws {
        let now = Date()
        let (finder, dir, _) = try makeFinder(now: now)
        try write("Whimbrel-2026-12-06-101112.ips", in: dir, modified: now)
        var opened = 0
        let offer = CrashReportOffer(finder: finder, open: { _ in opened += 1 })
        offer.check()
        for _ in 0..<100 where offer.report == nil { try await Task.sleep(for: .milliseconds(20)) }
        offer.notNow()
        XCTAssertNil(offer.report)
        XCTAssertEqual(opened, 0)
    }
}
