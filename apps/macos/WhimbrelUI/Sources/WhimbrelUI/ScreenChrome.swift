import CoreGraphics

/// What a skin may draw above a top-level screen. A working screen (a note, a list, a chat) gets the window back:
/// the skin's header image is drawn only on Home, and the header band is the whole of the skin's mark above the others, so
/// the two together never take more than `maxLeadHeight`. The Memory on control, the recording state, the recording notice
/// and the exclusion settings are not skin decoration and are never counted against, hidden by or shrunk by this.
public enum WScreenChrome {
    public enum Screen: CaseIterable, Sendable { case home, meetings, library, topics, conversations, automations, integrations, settings }

    /// The most that a skin's image and band may add above a working screen, in points.
    public static let maxLeadHeight: CGFloat = 56
    /// The tallest band any skin draws (the `block` band).
    public static let maxBandHeight: CGFloat = 12
    /// The header image's height where it is drawn.
    public static let headerImageHeight: CGFloat = 120

    /// Whether the skin's header image is drawn on `screen`. Home only: it scrolls with Home's own content.
    public static func drawsHeaderImage(on screen: Screen) -> Bool { screen == .home }

    /// The band's height on `screen`, from the height the skin asks for.
    public static func bandHeight(requested: CGFloat) -> CGFloat { min(max(requested, 0), maxBandHeight) }

    /// The height the skin adds above a working screen: no image, and the band, capped. Home is not a working screen
    /// in this sense (its image scrolls with the page), so it is not counted here.
    public static func leadHeight(on screen: Screen, bandRequested: CGFloat) -> CGFloat {
        let image = drawsHeaderImage(on: screen) ? headerImageHeight : 0
        let lead = image + bandHeight(requested: bandRequested)
        return screen == .home ? lead : min(lead, maxLeadHeight)
    }

    /// The share of the window's height that the note's text area gets, from the fixed rows around it (all in points).
    public static func noteTextShare(window: CGFloat, titleBar: CGFloat, shellHeaderRow: CGFloat, lead: CGFloat, noteHeaderRow: CGFloat, askBar: CGFloat) -> CGFloat {
        guard window > 0 else { return 0 }
        return max(0, window - titleBar - shellHeaderRow - lead - noteHeaderRow - askBar) / window
    }
}
