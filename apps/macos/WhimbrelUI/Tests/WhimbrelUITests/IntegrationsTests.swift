import Foundation
import Testing
@testable import WhimbrelUI

/// The Integrations section (P2 item 7): every integration with its state, a search and filter chips.
@Suite struct IntegrationsTests {
    @MainActor private var model: WIntegrationsModel { WHomeGallery.integrationsModel }

    @MainActor @Test func gmailShowsAsConnectedInTheSample() {
        #expect(model.integrations.first { $0.id == "gmail" }?.isConnected == true)
    }

    @MainActor @Test func theChipsFilterByState() {
        #expect(model.shown(filter: .all, query: "").count == model.integrations.count)
        #expect(model.shown(filter: .connected, query: "").map(\.id) == ["gmail", "googleCalendar", "appleCalendar", "mcp"])
        #expect(model.shown(filter: .comingSoon, query: "").map(\.id) == ["slack", "notion", "zoom", "teams"])
        #expect(model.shown(filter: .available, query: "").allSatisfy { $0.state == .available })
    }

    @MainActor @Test func searchReadsTheNameAndTheLineUnderIt() {
        #expect(model.shown(filter: .all, query: "cal").map(\.id) == ["googleCalendar", "appleCalendar", "outlook"])
        #expect(model.shown(filter: .all, query: "OBSIDIAN").map(\.id) == ["obsidian"])
        #expect(model.shown(filter: .connected, query: "slack").isEmpty)
    }

    @Test func needingAttentionStillCountsAsConnected() {
        let item = WIntegration(id: "x", name: "X", detail: "", glyph: "x", state: .needsAttention("Sign in again"), connectTitle: "Connect")
        #expect(item.isConnected)
    }
}
