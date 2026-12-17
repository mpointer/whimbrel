import SwiftUI

// Long Settings sections split into pages, as in macOS System Settings (#1338). The section opens on its first page: the
// cards that must never be one click away (the recording notice, Local-only mode, Memory and what is never captured),
// then a list of the other pages. Each page opens with a back link to the section.

/// One page of a section: its name, a line saying what is on it, and the search anchors of the rows it draws. The id is
/// unique across Settings ("meetings.page.recording") and is an anchor too: on the page's title, so the window can open a
/// page and scroll to its top the way it opens a search hit.
public struct WSettingsSubpage: Identifiable, Equatable, Sendable {
    public let id: String
    public var title: String
    public var summary: String
    public var anchors: [String]
    /// The summary is a problem the page holds (a failing backup): drawn as an error line, not grey (issue 1392).
    public var summaryIsProblem: Bool

    public init(id: String, title: String, summary: String, anchors: [String], summaryIsProblem: Bool = false) {
        self.id = id
        self.title = title
        self.summary = summary
        self.anchors = anchors
        self.summaryIsProblem = summaryIsProblem
    }

    /// The page that draws `anchor`. Nil for a row on the section's first page, an unknown id, or no anchor.
    public static func page(for anchor: String?, in pages: [WSettingsSubpage]) -> String? {
        guard let anchor else { return nil }
        return pages.first { $0.id == anchor || $0.anchors.contains(anchor) }?.id
    }
}

/// Scrolls the settings detail column to its top. The window provides it; a page change uses it so a page never opens
/// scrolled past its back link.
struct WSettingsScrollToTopKey: EnvironmentKey { static let defaultValue: (@MainActor () -> Void)? = nil }
extension EnvironmentValues {
    var wSettingsScrollToTop: (@MainActor () -> Void)? {
        get { self[WSettingsScrollToTopKey.self] }
        set { self[WSettingsScrollToTopKey.self] = newValue }
    }
}

/// The first page (`top`, then the list of pages) or the open page with its back link.
struct WSettingsSubpageStack<Top: View, Page: View>: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wStrings) private var strings
    @Environment(\.wSettingsScrollToTop) private var scrollToTop
    /// The section's name, the back link's text.
    let sectionTitle: String
    let pages: [WSettingsSubpage]
    @Binding var open: String?
    let top: Top
    let page: (String) -> Page

    init(sectionTitle: String, pages: [WSettingsSubpage], open: Binding<String?>, @ViewBuilder top: () -> Top, @ViewBuilder page: @escaping (String) -> Page) {
        self.sectionTitle = sectionTitle
        self.pages = pages
        _open = open
        self.top = top()
        self.page = page
    }

    var body: some View {
        content
            .onChange(of: open) { _, _ in scrollToTop?() }
            // A page can go away while it is open (Backups after sign-out): go back to the first page rather than keep a
            // page that would reopen by itself when it returns.
            .onChange(of: pages.map(\.id)) { _, ids in if let id = open, !ids.contains(id) { open = nil } }
    }

    @ViewBuilder
    private var content: some View {
        if let id = open, let current = pages.first(where: { $0.id == id }) {
            VStack(alignment: .leading, spacing: theme.space(16)) {
                VStack(alignment: .leading, spacing: theme.space(6)) {
                    Button { open = nil } label: {
                        HStack(spacing: theme.space(4)) {
                            WGlyph(name: "chevron.left", size: 12, weight: .semibold)
                            Text(sectionTitle).wFont(.body)
                        }
                        .foregroundStyle(theme.link)
                        .frame(minHeight: WTokens.Size.target, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .wFocusRing(radius: theme.shape.controlRadius)
                    // Command-[ goes back, as in System Settings.
                    .keyboardShortcut("[", modifiers: .command)
                    .accessibilityLabel(strings.settings.backTo(sectionTitle))
                    Text(current.title).wFont(.title).foregroundStyle(theme.textPrimary)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                        .wAnchor(current.id)
                }
                page(current.id)
            }
        } else {
            VStack(alignment: .leading, spacing: theme.space(16)) {
                top
                WSettingsCard {
                    ForEach(pages) { p in
                        WSettingsLinkRow(
                            label: p.title, description: p.summaryIsProblem ? nil : p.summary, kind: .section,
                            errorText: p.summaryIsProblem ? p.summary : nil
                        ) { open = p.id }
                    }
                }
            }
        }
    }
}
