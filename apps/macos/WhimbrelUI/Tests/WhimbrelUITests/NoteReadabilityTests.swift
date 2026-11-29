import Foundation
import SwiftUI
import Testing
@testable import WhimbrelUI

/// The note is read in long runs: its text is the sans body face in the text colour, at least 4.5 to 1 on the page, and what marks
/// Whimbrel's lines is not tinted body text. The skins and palettes the app bundles are checked in core/skins (`contrast.rs`,
/// `body_text_reads_on_every_bundled_palette_and_the_skin_maker_path`); this covers what the package draws with.
@Suite struct NoteReadabilityTests {
    @Test func bodyTextReadsOnThePageTheCardAndASelectedLineInEveryThreadVariant() {
        for variant in WVariant.allCases {
            let p = variant.threadPalette
            for surface in ["backgroundPage", "backgroundCard", "selection"] {
                let ratio = WControlEdge.contrast(p["textPrimary"]!, p[surface]!)
                #expect(ratio >= 4.5, "\(variant) textPrimary on \(surface) is \(ratio)")
            }
        }
    }

    @Test func aSkinThatNamesAnyBodyFaceStillGetsASansNoteFace() {
        for family in [WFontFamily.system, .rounded, .serif, .monospaced, .named("Georgia")] {
            let style = WTypeStyle(bodyFamily: family)
            let spec = WTextRole.noteBodySpec(style: style)
            #expect(spec.family == .system || spec.family == .rounded, "\(family)")
            #expect(spec.weight == .regular)
            #expect(spec.size >= 15 && spec.size <= 16)
            #expect(!spec.italic)
        }
        #expect(WTextRole.noteHeadingSpec().weight == .semibold)
        #expect(WTextRole.noteHeadingSpec().size > WTextRole.noteBodySpec().size)
    }

    @Test func theNoteBodyIsNotTheReadingSerif() {
        #expect(WTextRole.noteBodySpec(style: .thread).family != WTextRole.reading.family(in: .thread))
    }

    @Test func markdownInASummaryIsDrawnAsStructure() {
        let text = "## Pricing\nWe agreed on two years.\n\n- Seats grow to 55\n- Price holds\n1. Send the quote"
        #expect(WNoteMarkdown.looksLikeMarkdown(text))
        #expect(WNoteMarkdown.blocks(text) == [
            .heading(level: 2, text: "Pricing"), .paragraph("We agreed on two years."),
            .bullet("Seats grow to 55"), .bullet("Price holds"), .numbered(1, "Send the quote"),
        ])
    }

    @Test func aHeadedBulletedSummaryKeepsItsNesting() {
        let text = "## Pricing\n- Seats grow to **55**\n  - From March\n    - Not before the audit\n- Price holds\n\n### Hiring\n- Two engineers"
        #expect(WNoteMarkdown.blocks(text) == [
            .heading(level: 2, text: "Pricing"), .bullet("Seats grow to **55**"), .bullet("From March", depth: 1),
            .bullet("Not before the audit", depth: 2), .bullet("Price holds"), .heading(level: 3, text: "Hiring"), .bullet("Two engineers"),
        ])
    }

    @Test func plainTextReadsWellWhereMarkdownCannotBeDrawn() {
        let text = "## Pricing\n- Seats grow to **55**\n  - From March\n\n### Hiring\n- Two engineers"
        #expect(WNoteMarkdown.plainText(text) == "Pricing\n\u{2022} Seats grow to 55\n  \u{2022} From March\n\nHiring\n\u{2022} Two engineers")
        #expect(WNoteMarkdown.firstLine(text) == "Pricing")
        // A summary written before headings and bullets is returned as it is, and its gist is its first line.
        let old = "Northwind will renew.\nThe questionnaire is the open risk."
        #expect(WNoteMarkdown.plainText(old) == old)
        #expect(WNoteMarkdown.firstLine(old) == "Northwind will renew.")
        #expect(WNoteMarkdown.firstLine("") == "")
    }

    @Test func aPlainSummaryIsNotTreatedAsMarkdown() {
        let plain = "Northwind will renew for two years if the price stays the same. The questionnaire is the open risk."
        #expect(!WNoteMarkdown.looksLikeMarkdown(plain))
        #expect(!WNoteMarkdown.looksLikeMarkdown("A dash - in a sentence, and 3. not a list"))
        #expect(WNoteMarkdown.blocks(plain) == [.paragraph(plain)])
    }

    @Test func theSourcesLineIsOnlyAButtonThatCanRegenerate() {
        var model = WNoteModel(title: "t", canRegenerate: true, decisions: [WNoteLine(id: "d", text: "x")])
        #expect(model.showsSourcesHint)
        #expect(model.showsSourcesAction)
        model.canRegenerate = false
        #expect(model.showsSourcesHint)
        #expect(!model.showsSourcesAction, "no transcript to regenerate from: the line is not drawn")
        model.canRegenerate = true
        model.isEditing = true
        #expect(!model.showsSourcesAction)
    }
}

/// What a skin may draw above a screen (the rule the app's `SkinHeaderArea` follows).
@Suite struct ScreenChromeTests {
    @Test func onlyHomeDrawsTheHeaderImage() {
        for screen in WScreenChrome.Screen.allCases {
            #expect(WScreenChrome.drawsHeaderImage(on: screen) == (screen == .home), "\(screen)")
        }
    }

    @Test func aWorkingScreenGetsAtMostTheBandAndNeverMoreThanTheCap() {
        for screen in WScreenChrome.Screen.allCases where screen != .home {
            for band in [CGFloat(0), 2, 8, 12, 400] {
                let lead = WScreenChrome.leadHeight(on: screen, bandRequested: band)
                #expect(lead <= WScreenChrome.maxLeadHeight, "\(screen) band \(band)")
                #expect(lead == min(band, WScreenChrome.maxBandHeight), "\(screen) band \(band): no image, band capped")
            }
        }
        #expect(WScreenChrome.maxLeadHeight == 56)
        #expect(WScreenChrome.maxBandHeight <= WScreenChrome.maxLeadHeight)
    }

    @Test func theNoteKeepsAtLeastSixtyPercentOfAWindowForItsText() {
        // 900 x 652: the title bar, the shell's header row (the ask field and its padding), the skin's band, the note's own header
        // row with its divider, and the ask bar at the foot.
        let field = WTokens.Size.target
        let share = WScreenChrome.noteTextShare(
            window: 652, titleBar: 28, shellHeaderRow: field + 24, lead: WScreenChrome.leadHeight(on: .meetings, bandRequested: 12),
            noteHeaderRow: field + 16 + 1, askBar: field + 24)
        #expect(share >= 0.6, "\(share)")
        // The same window with the skin's 120 pt header image above the band, as it was, falls short.
        let before = WScreenChrome.noteTextShare(
            window: 652, titleBar: 28, shellHeaderRow: field + 24, lead: 120 + 12, noteHeaderRow: field + 16 + 1, askBar: field + 24)
        #expect(before < 0.6, "\(before)")
    }
}
