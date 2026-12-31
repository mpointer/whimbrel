import Testing
@testable import WhimbrelUI

/// The status colors (danger, warning, waiting, success): what a palette without the two new ones gets, and the
/// contrast check that falls back one color at a time. The same rules as core/skins `StatusColour`.
@Suite struct StatusColorTests {
    /// A person's own palette: its red is not Default's, and its amber and green are too faint on white.
    private let old: [String: UInt32] = [
        "backgroundPage": 0xFAFAFA, "backgroundCard": 0xFFFFFF, "textPrimary": 0x111111,
        "error": 0x8A0F5C, "warning": 0xFFB300, "success": 0x66BB6A,
    ]

    @Test func dangerIsThePalettesOwnRedWhenItSetsNone() {
        let theme = WTheme(palette: old, variant: .light)
        #expect(theme.statusHex(.danger) == 0x8A0F5C)
        #expect(theme.statusHex(.waiting) == WThreadPalette.light["waiting"])
    }

    @Test func aFailingColorFallsBackAloneAndThePaletteKeepsIt() {
        let theme = WTheme(palette: old, variant: .light)
        #expect(theme.statusHex(.warning) == 0x111111)
        #expect(theme.statusHex(.success) == 0x111111)
        #expect(theme.palette["warning"] == 0xFFB300)
        #expect(theme.palette["success"] == 0x66BB6A)
    }

    @Test func aMarkNeedsOnlyThreeToOne() {
        var palette = old
        palette["warning"] = 0x808080
        let theme = WTheme(palette: palette, variant: .light)
        #expect(theme.statusHex(.warning) == 0x111111)
        #expect(theme.statusHex(.warning, mark: true) == 0x808080)
    }

    @Test func highContrastDrawsSystemColors() {
        #expect(!WTheme(palette: old, variant: .light).drawsSystemStatusColors)
        #expect(WTheme(palette: old, variant: .light, systemStatusColors: true).drawsSystemStatusColors)
        #expect(WTheme.thread(variant: .highContrastDark).drawsSystemStatusColors)
    }

    @Test func threadNeedsNoFallbackInAnyVariant() {
        for variant in WVariant.allCases {
            let theme = WTheme.thread(variant: variant)
            for status in WStatus.allCases {
                #expect(theme.statusHex(status) == variant.threadPalette[status.rawValue], "\(variant) \(status)")
            }
        }
    }
}
