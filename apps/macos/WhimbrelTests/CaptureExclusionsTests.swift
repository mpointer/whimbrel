import XCTest
@testable import Whimbrel

@MainActor
final class CaptureExclusionsTests: XCTestCase {
    func test_lock_screen_bundle_ids_are_always_excluded_even_without_user_opt_in() {
        XCTAssertTrue(CaptureExclusions.shared.isExcluded("com.apple.loginwindow"))
        XCTAssertTrue(CaptureExclusions.shared.isExcluded("com.apple.ScreenSaver.Engine"))
    }

    func test_lock_screen_bundle_ids_cannot_be_removed_from_exclusion() {
        CaptureExclusions.shared.setExcluded(false, for: "com.apple.loginwindow")
        XCTAssertTrue(CaptureExclusions.shared.isExcluded("com.apple.loginwindow"))
    }

    func test_whimbrel_never_captures_its_own_windows() {
        XCTAssertTrue(CaptureExclusions.shared.isExcluded("com.mpointer.kestrel"))
        CaptureExclusions.shared.setExcluded(false, for: "com.mpointer.kestrel")
        XCTAssertTrue(CaptureExclusions.shared.isExcluded("com.mpointer.kestrel"))
    }

    /// #1560: password managers are excluded with no list entry, and stay excluded, as on Windows.
    func test_password_managers_are_always_excluded() {
        for id in ["com.1password.1password", "com.agilebits.onepassword7", "com.bitwarden.desktop",
                   "com.dashlane.dashlanephonefinal", "in.sinew.Enpass-Desktop", "org.keepassxc.keepassxc",
                   "com.apple.Passwords", "com.apple.keychainaccess", "com.lastpass.lastpassmacdesktop", "me.proton.pass.electron",
                   "com.sibersystems.roboform"] {
            CaptureExclusions.shared.setExcluded(false, for: id)
            XCTAssertTrue(CaptureExclusions.shared.isExcluded(id), id)
            XCTAssertTrue(CaptureExclusions.shared.isAlwaysExcluded(id), id)
        }
    }

    func test_ordinary_apps_are_not_excluded_by_default() {
        XCTAssertFalse(CaptureExclusions.shared.isExcluded("com.example.SomeOrdinaryApp"))
        CaptureExclusions.shared.setExcluded(true, for: "com.example.SomeOrdinaryApp")
        defer { CaptureExclusions.shared.setExcluded(false, for: "com.example.SomeOrdinaryApp") }
        XCTAssertFalse(CaptureExclusions.shared.isAlwaysExcluded("com.example.SomeOrdinaryApp"), "the user can turn this one off again")
    }
}
