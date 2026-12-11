import XCTest
@testable import Whimbrel

final class InstallCountsTests: XCTestCase {
    private func freshDefaults() -> UserDefaults {
        let name = "InstallCountsTests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        addTeardownBlock { defaults.removePersistentDomain(forName: name) }
        return defaults
    }

    private func date(_ iso: String) -> Date { ISO8601DateFormatter().date(from: iso)! }

    func test_an_existing_install_never_sends() {
        let d = freshDefaults()
        InstallCounts.establish(d, existingInstall: true)
        InstallCounts.establish(d, existingInstall: false)
        InstallCounts.markNoticeSeen(d)
        XCTAssertEqual(InstallCounts.headers(d), [:])
    }

    func test_a_new_install_sends_only_after_the_notice_and_while_on() {
        let d = freshDefaults()
        let installed = date("2026-12-23T23:00:00Z")
        InstallCounts.establish(d, existingInstall: false, now: installed)
        XCTAssertEqual(InstallCounts.headers(d, now: installed), [:])
        InstallCounts.markNoticeSeen(d)
        XCTAssertEqual(InstallCounts.headers(d, now: installed),
                       ["X-Whimbrel-Install-Week": "2026-W52", "X-Whimbrel-Install-Age": "0-6", "X-Whimbrel-Recorded": "no"])
        InstallCounts.setEnabled(false, d)
        XCTAssertEqual(InstallCounts.headers(d, now: installed), [:])
    }

    func test_age_buckets_and_recorded() {
        let d = freshDefaults()
        InstallCounts.establish(d, existingInstall: false, now: date("2026-12-23T23:00:00Z"))
        InstallCounts.markNoticeSeen(d)
        InstallCounts.markRecorded(d)
        let age = { (iso: String) in InstallCounts.headers(d, now: self.date(iso))["X-Whimbrel-Install-Age"] }
        XCTAssertEqual(age("2026-12-29T23:59:00Z"), "0-6")
        XCTAssertEqual(age("2026-12-30T00:00:00Z"), "7-13")
        XCTAssertEqual(age("2027-01-06T00:00:00Z"), "14+")
        XCTAssertEqual(InstallCounts.headers(d)["X-Whimbrel-Recorded"], "yes")
    }
}
