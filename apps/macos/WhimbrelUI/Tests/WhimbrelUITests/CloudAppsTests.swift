import AppKit
import SwiftUI
import Testing
@testable import WhimbrelUI

/// Settings > Connectors > MCP Clients: "Use from claude.ai and other cloud apps (Plus)" and the Allow prompt (MCP relay,
/// task 11). The card and the prompt are pure views over a model; these drive the models and draw the views once.
@MainActor
@Suite struct CloudAppsTests {
    private func card(
        enabled: Bool = false, onPlus: Bool = true, status: CloudRelayStatus = .off, address: String? = nil,
        pairingSecondsLeft: Int? = nil, clients: [CloudAppClientRow] = [], calls: [CloudAppCallRow] = []
    ) -> CloudAppsCardModel {
        CloudAppsCardModel(
            enabled: enabled, onPlus: onPlus, status: status, address: address, pairingSecondsLeft: pairingSecondsLeft,
            clients: clients, calls: calls)
    }

    private func renders(_ view: some View) -> Bool {
        let host = NSHostingView(rootView: view.frame(width: 640).environment(\.wStrings, .english))
        host.layout()
        return host.fittingSize.height > 0
    }

    private let claude = CloudAppClientRow(id: "7", name: "Claude", addedText: "Dec 16, 2026")

    @Test func testCardIsOffByDefault() {
        let m = card()
        #expect(!m.enabled)
        #expect(m.switchIsEnabled)
        #expect(!m.showsDetails)
        #expect(m.statusLine == nil)
        #expect(m.labels.title == "Use from claude.ai and other cloud apps (Plus)")
        #expect(m.labels.switchLabel == "Allow cloud apps to connect")
        // The sleep note is always there, on or off.
        #expect(m.labels.asleepNote == "When your computer is asleep or Whimbrel is closed, cloud apps can't reach it.")
        #expect(renders(CloudAppsCard(model: m, actions: CloudAppsActions())))
    }

    @Test func testAddACloudAppShowsTheCountdown() throws {
        let idle = card(enabled: true, status: .connected, address: "https://abc.mcp.whimbrelapp.com/mcp")
        #expect(idle.showsAddButton)
        #expect(idle.pairingLine == nil)
        let open = card(enabled: true, status: .connected, address: "https://abc.mcp.whimbrelapp.com/mcp", pairingSecondsLeft: 9 * 60 + 41)
        #expect(!open.showsAddButton)
        let line = try #require(open.pairingLine)
        #expect(line.hasPrefix("Waiting for a cloud app. Add your address in the app in the next "))
        #expect(line.contains("10"), "rounds up to the next minute: \(line)")
        let lastSeconds = card(enabled: true, status: .connected, pairingSecondsLeft: 45)
        #expect(lastSeconds.pairingLine?.contains("45") == true)
        #expect(open.labels.cancel == "Cancel")
        #expect(open.addressHelp == "Paste this into claude.ai under Settings > Connectors > Add custom connector.")
        var cancelled = false
        let actions = CloudAppsActions(cancelPairing: { cancelled = true })
        actions.cancelPairing()
        #expect(cancelled)
        #expect(renders(CloudAppsCard(model: open, actions: actions)))
    }

    @Test func testUnknownHostShowsTheWarning() {
        let known = CloudAppApprovalModel(
            id: "1", clientName: "Claude", redirectHost: "claude.ai", knownHost: true, othersPending: false)
        #expect(known.unknownHostWarning == nil)
        #expect(known.hostLine == "Request from: claude.ai")
        let unknown = CloudAppApprovalModel(
            id: "2", clientName: "Claude", redirectHost: "evil.example", knownHost: false, othersPending: true)
        #expect(unknown.unknownHostWarning == "Whimbrel doesn't recognize evil.example. Only allow this if you just added Whimbrel in a cloud app yourself.")
        #expect(unknown.othersPendingWarning == "Another app is also waiting. Type the code from your own browser.")
        #expect(known.othersPendingWarning == nil)
        // Read only: the prompt names what it reads and never offers more.
        #expect(unknown.body == "It's asking to read your memory, meetings and transcripts. It can't change anything.")
        #expect(!unknown.body.lowercased().contains("write"))
        #expect(renders(CloudAppApprovalView(model: unknown, onDecide: { _ in })))
    }

    @Test func testEscapeAndDenyDeny() {
        let m = CloudAppApprovalModel(
            id: "1", clientName: "**Claude** [open](https://evil.example)", redirectHost: "claude.ai", knownHost: true,
            othersPending: false)
        #expect(m.cancelDecision == .deny)
        #expect(m.labels.deny == "Deny" && m.labels.allow == "Allow")
        // The name is shown as it came, as plain text: no markdown, no link.
        #expect(m.title == "Allow **Claude** [open](https://evil.example) to read Whimbrel?")
        var decided: [CloudAppDecision] = []
        let view = CloudAppApprovalView(model: m, onDecide: { decided.append($0) })
        view.onDecide(m.cancelDecision)
        #expect(decided == [.deny])
        #expect(renders(view))
    }

    @Test func testRevokeRemovesTheClient() {
        let other = CloudAppClientRow(id: "8", name: "Claude in Outlook", addedText: "Dec 15, 2026")
        var m = card(enabled: true, status: .connected, clients: [claude, other])
        #expect(m.clientLines == [
            "Claude · added Dec 16, 2026 · can read memory, meetings and transcripts",
            "Claude in Outlook · added Dec 15, 2026 · can read memory, meetings and transcripts",
        ])
        var revoked: [String] = []
        let actions = CloudAppsActions(revoke: { revoked.append($0) })
        actions.revoke(claude.id)
        #expect(revoked == ["7"])
        m = m.removingClient(claude.id)
        #expect(m.clients.map(\.id) == ["8"])
        m = m.removingClient(other.id)
        #expect(m.clientLines.isEmpty)
        #expect(m.labels.clientsEmpty == "No apps approved yet.")
        #expect(renders(CloudAppsCard(model: m, actions: actions)))
    }

    @Test func testNotOnPlusDisablesTheSwitch() {
        let m = card(onPlus: false)
        #expect(!m.switchIsEnabled)
        #expect(m.plusNote == "Needs Whimbrel Plus.")
        #expect(m.labels.seePlans == "See plans")
        var opened = false
        CloudAppsActions(openPlans: { opened = true }).openPlans()
        #expect(opened)
        // On Plus the note is gone.
        #expect(card(onPlus: true).plusNote == nil)
        #expect(renders(CloudAppsCard(model: m, actions: CloudAppsActions())))
    }

    @Test func testPlusLapseSaysWhyAndKeepsClients() {
        let m = card(enabled: true, onPlus: false, status: .plusLapsed, clients: [claude])
        #expect(m.statusLine?.text == "Plus needed. Your plan ended, so cloud apps can't connect. Your approved apps are kept and will work again if you renew.")
        #expect(m.statusLine?.tone == .warning)
        #expect(m.clients == [claude])
        #expect(m.showsDetails)
        // The switch can still be turned off after a lapse.
        #expect(m.switchIsEnabled)
        #expect(!m.showsAddButton, "no new apps while Plus is needed")
        #expect(CloudRelayStatus.from(errorCode: "plus_required") == .plusLapsed)
        #expect(renders(CloudAppsCard(model: m, actions: CloudAppsActions())))
    }

    @Test func testCertificateProblemIsShown() {
        let m = card(enabled: true, status: .certificateProblem)
        #expect(m.statusLine?.text == "Certificate problem. Whimbrel couldn't renew this Mac's certificate and will try again.")
        #expect(m.statusLine?.tone == .problem)
        #expect(CloudRelayStatus.from(errorCode: "acme_failed") == .certificateProblem)
        #expect(CloudRelayStatus.from(errorCode: "dns_timeout") == .certificateProblem)
        #expect(CloudRelayStatus.from(errorCode: "network") == .offline)
        #expect(CloudRelayStatus.from(adminState: "certificate_problem") == .certificateProblem)
        #expect(CloudRelayStatus.from(adminState: "connected") == .connected)
        #expect(CloudRelayStatus.from(adminState: "offline") == .offline)
        #expect(card(enabled: true, status: .offline).statusLine?.text == "Offline. Check your internet connection.")
        #expect(card(enabled: true, status: .connected).statusLine == CloudAppsStatusLine(text: "Connected", tone: .good))
        #expect(renders(CloudAppsCard(model: m, actions: CloudAppsActions())))
    }

    @Test func testWhatLeavesListsTheRelay() {
        let on = CloudAppsCardModel.outboundRow(isOn: true)
        #expect(on.id == "cloudApps")
        #expect(on.title == "Cloud apps you approved (when turned on)")
        #expect(on.sees == "What those apps ask for and Whimbrel's answers, encrypted between the app and this Mac. Whimbrel's relay sees your address and how much data passes.")
        #expect(on.active)
        #expect(!CloudAppsCardModel.outboundRow(isOn: false).active)
        // No claim of hiding anything.
        for text in [on.title, on.sees] {
            #expect(!text.contains("never leaves") && !text.contains("nothing leaves") && !text.contains("we never receive"))
            #expect(!text.contains("\u{2014}") && !text.contains("\u{2013}"))
        }
    }

    @Test func testSettingsSearchFindsCloudApps() {
        let anchors = WConnectorsAnchors(
            calendar: "c", gmail: "g", outlook: "o", ownClient: "w", mcp: "m", cloudApps: "connectors.cloudApps")
        #expect(anchors.all.contains("connectors.cloudApps"))
        let pages = WConnectorsSettingsView.pages(
            labels: WConnectorsLabels(), anchors: anchors,
            calendar: WConnectorModel(heading: "Google Calendar", accounts: [], addTitle: "Add", addState: .idle, anchor: "c"),
            gmail: WConnectorModel(heading: "Gmail", accounts: [], addTitle: "Add", addState: .idle, anchor: "g"),
            outlook: WConnectorModel(heading: "Outlook 365", accounts: [], addTitle: "Add", addState: .idle, anchor: "o"))
        // A search hit on the card opens the MCP page, where the card is.
        #expect(WSettingsSubpage.page(for: "connectors.cloudApps", in: pages) == "connectors.page.mcp")
        #expect(CloudAppsLabels().title.contains("claude.ai"))
    }
}
