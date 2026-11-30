#if DEBUG
import XCTest
@testable import Whimbrel

/// The Mac proof run's argument rules. The run itself needs a window server and a Mac nobody else uses, so
/// only the parsing is tested here; the internal runbook covers the rest.
final class ProofModeTests: XCTestCase {
    func testOffWithoutTheFlag() {
        XCTAssertEqual(ProofMode.parse(["Whimbrel", "-WhimbrelProofData", "/tmp/x"], isTestHost: false), .off)
    }

    func testOffInATestHostWhateverTheArguments() {
        XCTAssertEqual(ProofMode.parse(["Whimbrel", "-WhimbrelProof", "/tmp/out", "-WhimbrelProofData", "/tmp/data"], isTestHost: true), .off)
        XCTAssertFalse(ProofMode.isActive, "the test host never runs in proof mode")
        XCTAssertNil(ProofMode.dataDirectory)
    }

    func testTheFlagNeedsAFolderForTheData() {
        guard case .invalid = ProofMode.parse(["Whimbrel", "-WhimbrelProof", "/tmp/out"], isTestHost: false) else {
            return XCTFail("a proof run must never fall back to the real data folder")
        }
    }

    func testDefaults() {
        let parsed = ProofMode.parse(["Whimbrel", "-WhimbrelProof", "/tmp/out", "-WhimbrelProofData", "/tmp/data"], isTestHost: false)
        guard case let .on(options) = parsed else { return XCTFail("\(parsed)") }
        XCTAssertEqual(options.outDir.path, "/tmp/out")
        XCTAssertEqual(options.dataDir.path, "/tmp/data")
        XCTAssertEqual(options.appearance, "light")
        XCTAssertEqual(options.skin, "")
        XCTAssertEqual(options.minutes, 30)
        XCTAssertEqual(options.cycleSeconds, 90)
    }

    func testChoices() {
        let args = ["Whimbrel", "-WhimbrelProof", "/o", "-WhimbrelProofData", "/d", "-WhimbrelProofAppearance", "Dark",
                    "-WhimbrelProofSkin", "proof-test", "-WhimbrelProofMinutes", "5", "-WhimbrelProofCycleSeconds", "20"]
        guard case let .on(options) = ProofMode.parse(args, isTestHost: false) else { return XCTFail("not on") }
        XCTAssertEqual(options.appearance, "dark")
        XCTAssertEqual(options.skin, "proof-test")
        XCTAssertEqual(options.minutes, 5)
        XCTAssertEqual(options.cycleSeconds, 20)
    }

    func testBadValuesAreRefused() {
        let base = ["Whimbrel", "-WhimbrelProof", "/o", "-WhimbrelProofData", "/d"]
        for extra in [["-WhimbrelProofAppearance", "sepia"], ["-WhimbrelProofMinutes", "-1"], ["-WhimbrelProofMinutes", "9999"],
                      ["-WhimbrelProofCycleSeconds", "1"]] {
            guard case .invalid = ProofMode.parse(base + extra, isTestHost: false) else { return XCTFail("\(extra)") }
        }
    }
}
#endif
