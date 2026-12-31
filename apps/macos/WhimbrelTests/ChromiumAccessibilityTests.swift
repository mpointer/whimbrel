import XCTest
@testable import Whimbrel

@MainActor
final class ChromiumAccessibilityTests: XCTestCase {
    private func changes(_ enabled: Set<pid_t> = [], candidate: pid_t? = nil, tracked: pid_t? = nil, mic: Bool = false) -> (enable: Set<pid_t>, disable: Set<pid_t>) {
        ChromiumAccessibility.changes(enabled: enabled, candidate: candidate, tracked: tracked, micInUse: mic)
    }

    func testOrdinaryBrowsingIsNeverTouched() {
        let c = changes(candidate: 7, mic: false)
        XCTAssertEqual(c.enable, [])
        XCTAssertEqual(c.disable, [])
    }

    func testAFrontmostBrowserWithTheMicInUseTurnsOn() {
        XCTAssertEqual(changes(candidate: 7, mic: true).enable, [7])
    }

    func testItStaysOnWhileTheMicIsInUseAfterSwitchingApps() {
        let c = changes([7], candidate: nil, mic: true)
        XCTAssertEqual(c.enable, [])
        XCTAssertEqual(c.disable, [])
    }

    func testItTurnsOffWhenTheMicStops() {
        XCTAssertEqual(changes([7], candidate: 7, mic: false).disable, [7])
    }

    func testATrackedMeetingKeepsItOnWithoutTheMic() {
        XCTAssertEqual(changes([7], tracked: 7, mic: false).disable, [])
    }

    func testTwoBrowsersAreHandledSeparately() {
        let c = changes([7], candidate: 8, tracked: 7, mic: false)
        XCTAssertEqual(c.enable, [])
        XCTAssertEqual(c.disable, [])
        XCTAssertEqual(changes([7], candidate: 8, mic: true).enable, [8])
    }

    func testScreenMemoryLeavesPageContentAloneWhileTheTreeIsOn() {
        XCTAssertTrue(AXTextWalker.skips(role: "AXWebArea", subrole: nil, skipWebAreas: true))
        XCTAssertFalse(AXTextWalker.skips(role: "AXWebArea", subrole: nil, skipWebAreas: false))
        XCTAssertFalse(AXTextWalker.skips(role: "AXStaticText", subrole: nil, skipWebAreas: true))
    }

    func testPasswordFieldsAreAlwaysSkipped() {
        XCTAssertTrue(AXTextWalker.skips(role: "AXTextField", subrole: "AXSecureTextField", skipWebAreas: false))
    }

    private func isPassword(_ role: String, _ names: String..., subrole: String? = nil) -> Bool {
        AXTextWalker.isPasswordField(role: role, subrole: subrole) { names }
    }

    func testAHiddenPasswordFieldNeedsNoLabel() {
        XCTAssertTrue(isPassword("AXTextField", subrole: "AXSecureTextField"))
    }

    func testAShownPasswordFieldIsKnownByItsLabelOrIdentifier() {
        for name in ["Password", "newPassword2", "user_passwd", "login-pwd", "txtPwd", "novaSenha", "Passcode", "Passwort", "Passwörter",
                     "Neues Kennwort", "Contraseña", "Mot de passe", "Senha atual", "Palavra-passe", "pass", "user_pass"] {
            XCTAssertTrue(isPassword("AXTextField", "field", name), name)
        }
    }

    func testOrdinaryFieldsAndTextAboutPasswordsAreStillRead() {
        for name in ["Email", "Search", "Desenhar", "Palabras clave", "Passenger name", "Compass", "Passport number", ""] {
            XCTAssertFalse(isPassword("AXTextField", name), name)
        }
        for role in ["AXLink", "AXButton", "AXStaticText", "AXHeading"] {
            XCTAssertFalse(isPassword(role, "Forgot password?"), role)
        }
    }

    private func isClear(_ tree: [Int: [Int]], password: Int? = nil, maxNodes: Int = 10, maxDepth: Int = 10) -> Bool {
        AXTextWalker.isClear(0, maxNodes: maxNodes, maxDepth: maxDepth,
                             isPassword: { $0 == password }, children: { tree[$0] ?? [] })
    }

    func testAPictureIsReadOnlyWhenTheWholeWindowWasCheckedAndHasNoPasswordField() {
        let tree = [0: [1, 2], 2: [3]]
        XCTAssertTrue(isClear(tree))
        XCTAssertTrue(isClear(tree, maxNodes: 4, maxDepth: 3))
        XCTAssertFalse(isClear(tree, password: 3))
        XCTAssertFalse(isClear(tree, maxNodes: 3), "stopped at the node limit")
        XCTAssertFalse(isClear(tree, maxDepth: 2), "stopped at the depth limit")
        XCTAssertFalse(AXTextWalker.isClear(0, maxNodes: 10, maxDepth: 10, isPassword: { _ in false },
                                            children: { $0 == 0 ? [1] : nil }), "a part that did not answer")
    }

    func testAnAttributeThatWasNotReadIsNotTakenForAMissingOne() {
        for error in [AXError.success, .noValue, .attributeUnsupported, .notImplemented] {
            XCTAssertTrue(AXTextWalker.answered(error), "\(error.rawValue)")
        }
        for error in [AXError.cannotComplete, .invalidUIElement, .failure, .apiDisabled, .illegalArgument] {
            XCTAssertFalse(AXTextWalker.answered(error), "\(error.rawValue)")
        }
    }

    func testAFieldThatCouldNotBeCheckedIsNotTakenForAnOrdinaryOne() {
        func isPassword(_ values: [String: String], failing: String? = nil) -> Bool? {
            AXTextWalker.checkPasswordField("field") { _, name in
                name == failing ? (nil, .cannotComplete) : values[name].map { ($0 as CFString, .success) } ?? (nil, .noValue)
            }
        }
        let field = ["AXRole": "AXTextField", "AXTitle": "Email"]
        XCTAssertEqual(isPassword(field), false)
        XCTAssertEqual(isPassword(["AXRole": "AXTextField", "AXTitle": "Password"], failing: "AXDOMIdentifier"), true)
        for name in ["AXRole", "AXSubrole", "AXTitle", "AXDOMIdentifier", "AXTitleUIElement"] {
            XCTAssertNil(isPassword(field, failing: name), name)
        }
        XCTAssertEqual(isPassword(["AXRole": "AXStaticText"], failing: "AXTitle"), false, "only a field's label is asked about")
    }

    func testABrowserPageWithoutAReadableAddressMayBeAnExcludedSite() {
        let unread = AXTextWalker.Extraction(text: "", url: nil, incomplete: true)
        XCTAssertTrue(unread.mayBeExcludedSite(in: "com.apple.Safari"))
        XCTAssertTrue(unread.mayBeExcludedSite(in: "com.google.Chrome"))
        XCTAssertFalse(unread.mayBeExcludedSite(in: "com.apple.Notes"), "not a browser")
        XCTAssertTrue(AXTextWalker.Extraction(text: "", url: "https://frame.example", pageAddressUnread: true)
            .mayBeExcludedSite(in: "com.apple.Safari"), "the address of a frame inside the page")
        XCTAssertFalse(AXTextWalker.Extraction(text: "", url: nil).mayBeExcludedSite(in: "com.apple.Safari"), "everything was read")
        XCTAssertFalse(AXTextWalker.Extraction(text: "", url: "https://x.org", incomplete: true).mayBeExcludedSite(in: "com.apple.Safari"))
        XCTAssertFalse(AXTextWalker.Extraction(text: "", url: nil, exclusionURL: "https://x.org", incomplete: true).mayBeExcludedSite(in: "com.google.Chrome"))
    }

    func testEveryChromiumBrowserIsChecked() {
        XCTAssertTrue(ChromiumAccessibility.bundleIDs.isSubset(of: BrowserMeetingCheck.knownBrowserBundleIDs))
    }

    func testAddressBarTextBecomesAURLForTheExclusionCheck() {
        XCTAssertEqual(AXTextWalker.addressBarURL(description: "Address and search bar", value: "mail.google.com/mail/u/0"),
                       "https://mail.google.com/mail/u/0")
        XCTAssertEqual(CaptureExclusions.host(of: AXTextWalker.addressBarURL(description: "Address and search bar", value: "bank.example.com")!),
                       "bank.example.com")
        XCTAssertEqual(AXTextWalker.addressBarURL(description: "Address and search bar", value: "https://x.org/a"), "https://x.org/a")
    }

    func testOtherTextFieldsAndSearchTextAreIgnored() {
        XCTAssertNil(AXTextWalker.addressBarURL(description: "Search", value: "example.com"))
        XCTAssertNil(AXTextWalker.addressBarURL(description: "Address and search bar", value: "how to bake bread"))
        XCTAssertNil(AXTextWalker.addressBarURL(description: "Address and search bar", value: ""))
    }
}
