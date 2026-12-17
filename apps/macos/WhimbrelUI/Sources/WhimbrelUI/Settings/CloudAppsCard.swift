import Foundation
import SwiftUI

// Settings > Connectors > MCP Clients: "Use from claude.ai and other cloud apps (Plus)" (MCP relay, task 11). A pure view over
// `CloudAppsCardModel`: the app's `McpRelayController` fills the model and runs the actions. A client's name is drawn as
// plain text (a `String`, never a `LocalizedStringKey`), so markdown or a link in it shows as typed.

/// Where the relay stands, as the card says it. The app maps the Worker's error codes and the server's relay state onto it.
public enum CloudRelayStatus: Equatable, Sendable {
    case off, connecting, connected, offline, certificateProblem, plusLapsed

    /// A `{"error": code}` from the relay calls (`whimbrel_mcp_relay_*`). `not_signed_in` and `bad_request` read as
    /// Offline: the card has no words of its own for them yet.
    public static func from(errorCode: String) -> CloudRelayStatus {
        switch errorCode {
        case "plus_required": return .plusLapsed
        case "acme_failed", "dns_timeout": return .certificateProblem
        default: return .offline
        }
    }

    /// `state` of `GET /admin/relay`'s status. A ticket that ran out without a Plus refusal reads as Offline (the next
    /// renewal says which it is).
    public static func from(adminState: String) -> CloudRelayStatus {
        switch adminState {
        case "off": return .off
        case "connecting": return .connecting
        case "connected": return .connected
        case "certificate_problem": return .certificateProblem
        default: return .offline
        }
    }
}

public struct CloudAppsStatusLine: Equatable, Sendable {
    public var text: String
    public var tone: WStatusTone
    public init(text: String, tone: WStatusTone) {
        self.text = text
        self.tone = tone
    }
}

/// One approved cloud app. `addedText` is the approval date, already formatted.
public struct CloudAppClientRow: Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var addedText: String
    public init(id: String, name: String, addedText: String) {
        self.id = id
        self.name = name
        self.addedText = addedText
    }
}

/// One recent request: when, which app, which tool. Never what was asked.
public struct CloudAppCallRow: Identifiable, Equatable, Sendable {
    public var id: String
    public var timeText: String
    public var client: String
    public var tool: String
    public init(id: String, timeText: String, client: String, tool: String) {
        self.id = id
        self.timeText = timeText
        self.client = client
        self.tool = tool
    }
}

public struct CloudAppsCardModel {
    /// Every paid plan can use cloud apps, existing Cloud plans included: the same check the Worker makes before it issues
    /// a ticket (`paidTier`, cloud or plus). A Plus account's plan is also "cloud".
    public static func planAllowsCloudApps(plan: String?) -> Bool { plan == "cloud" }

    /// The switch. Off by default.
    public var enabled: Bool
    /// The account is on Plus (or Practice). Off: the switch cannot be turned on.
    public var onPlus: Bool
    public var status: CloudRelayStatus
    /// `https://<label>.mcp.whimbrelapp.com/mcp`, once the relay has a label.
    public var address: String?
    /// Seconds left in the open pairing window; nil when none is open.
    public var pairingSecondsLeft: Int?
    public var clients: [CloudAppClientRow]
    public var calls: [CloudAppCallRow]
    public var labels: CloudAppsLabels
    /// The search anchor on the card (empty: none).
    public var anchor: String

    public init(
        enabled: Bool = false, onPlus: Bool, status: CloudRelayStatus, address: String?, pairingSecondsLeft: Int?, clients: [CloudAppClientRow],
        calls: [CloudAppCallRow], labels: CloudAppsLabels = CloudAppsLabels(), anchor: String = ""
    ) {
        self.enabled = enabled
        self.onPlus = onPlus
        self.status = status
        self.address = address
        self.pairingSecondsLeft = pairingSecondsLeft
        self.clients = clients
        self.calls = calls
        self.labels = labels
        self.anchor = anchor
    }

    /// Off and not on Plus: it cannot be turned on. Once on, it can always be turned off, a lapsed plan included.
    public var switchIsEnabled: Bool { onPlus || enabled }
    /// Why the switch is off, with See plans under it.
    public var plusNote: String? { onPlus ? nil : labels.needsPlus }
    /// The address, status, apps and requests show only while the switch is on.
    public var showsDetails: Bool { enabled }

    public var statusLine: CloudAppsStatusLine? {
        guard enabled else { return nil }
        switch status {
        case .off: return nil
        case .connecting: return CloudAppsStatusLine(text: labels.connecting, tone: .neutral)
        case .connected: return CloudAppsStatusLine(text: labels.connected, tone: .good)
        case .offline: return CloudAppsStatusLine(text: labels.offline, tone: .warning)
        case .certificateProblem: return CloudAppsStatusLine(text: labels.certificateProblem, tone: .problem)
        case .plusLapsed: return CloudAppsStatusLine(text: labels.plusLapsed, tone: .warning)
        }
    }

    public var addressHelp: String { labels.addressHelp }

    /// "Add a cloud app" shows while the switch is on, the plan allows it, and no window is open.
    public var showsAddButton: Bool { enabled && status != .plusLapsed && pairingSecondsLeft == nil }

    public var pairingLine: String? {
        guard enabled, let seconds = pairingSecondsLeft else { return nil }
        return labels.pairingWaiting(labels.timeLeft(seconds))
    }

    public var clientLines: [String] { clients.map { labels.clientRow($0.name, $0.addedText) } }

    public var callLines: [String] { calls.map { labels.callRow($0.timeText, $0.client, $0.tool) } }

    /// The card at once after a Revoke, before the list is read again.
    public func removingClient(_ id: String) -> CloudAppsCardModel {
        var copy = self
        copy.clients.removeAll { $0.id == id }
        return copy
    }

    /// The "What leaves this Mac" row for the relay.
    public static func outboundRow(isOn: Bool, labels l: CloudAppsLabels = CloudAppsLabels()) -> WOutboundRow {
        WOutboundRow(id: "cloudApps", title: l.leavesTitle, state: isOn ? l.leavesOn : l.leavesOff, when: "", sees: l.leavesSees, active: isOn)
    }
}

public struct CloudAppsActions {
    public var setEnabled: (Bool) -> Void
    public var copyAddress: (String) -> Bool
    public var addCloudApp: () -> Void
    public var cancelPairing: () -> Void
    public var revoke: (String) -> Void
    public var openPlans: () -> Void

    public init(
        setEnabled: @escaping (Bool) -> Void = { _ in }, copyAddress: @escaping (String) -> Bool = { _ in true }, addCloudApp: @escaping () -> Void = {},
        cancelPairing: @escaping () -> Void = {}, revoke: @escaping (String) -> Void = { _ in }, openPlans: @escaping () -> Void = {}
    ) {
        self.setEnabled = setEnabled
        self.copyAddress = copyAddress
        self.addCloudApp = addCloudApp
        self.cancelPairing = cancelPairing
        self.revoke = revoke
        self.openPlans = openPlans
    }
}

public struct CloudAppsCard: View {
    @Environment(\.wTheme) private var theme
    let model: CloudAppsCardModel
    let actions: CloudAppsActions
    let highlighted: String?

    public init(model: CloudAppsCardModel, actions: CloudAppsActions, highlighted: String? = nil) {
        self.model = model
        self.actions = actions
        self.highlighted = highlighted
    }

    public var body: some View {
        let l = model.labels
        WSettingsCard(heading: l.title, description: l.intro) {
            WSettingsRow(label: l.switchLabel, isEnabled: model.switchIsEnabled, disabledReason: model.plusNote) {
                WSettingsToggleControl(label: l.switchLabel, isOn: model.enabled, onChange: actions.setEnabled)
            }
            .wAnchor(model.anchor)
            if model.plusNote != nil {
                WSettingsLinkRow(label: l.seePlans, kind: .section, action: actions.openPlans)
            }
            if model.showsDetails { details }
            wNote(l.asleepNote)
        }
        .wSettingsAnchored(model.anchor.isEmpty ? nil : model.anchor, highlighted: highlighted)
    }

    @ViewBuilder
    private var details: some View {
        let l = model.labels
        if let line = model.statusLine { CloudStatusRow(line: line) }
        if let address = model.address {
            WSettingsValueList(items: [WSettingsValueItem(id: "address", label: l.addressLabel, value: address, copyable: true, monospaced: true)], onCopy: actions.copyAddress)
            wNote(model.addressHelp)
        }
        if let pairing = model.pairingLine {
            wBoxRow(theme) {
                VStack(alignment: .leading, spacing: theme.space(8)) {
                    HStack(spacing: theme.space(8)) {
                        ProgressView().controlSize(.small)
                        Text(verbatim: pairing).wFont(.body).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
                    }
                    WButton(l.cancel, kind: .secondary, action: actions.cancelPairing)
                }
            }
        } else if model.showsAddButton {
            wBoxRow(theme) { WButton(l.addApp, kind: .primary, action: actions.addCloudApp) }
        }
        WSettingsList(label: l.clientsHeader, items: zip(model.clients, model.clientLines).map { client, line in
            WSettingsListItem(id: client.id, title: line, actions: [
                WSettingsListAction(l.revoke, spokenTitle: l.revokeNamed(client.name), kind: .destructiveText) { actions.revoke(client.id) },
            ])
        }, emptyText: l.clientsEmpty)
        if !model.calls.isEmpty {
            wSubheading(theme, l.callsHeader)
            ForEach(Array(zip(model.calls, model.callLines)), id: \.0.id) { _, line in
                WSettingsRowFrame(label: line, detail: nil, controlSpeaksLabel: false) { EmptyView() }
            }
            wNote(l.callsNote)
        }
    }
}

/// The relay's state as a line with its glyph; the words carry it, the colour adds to them.
private struct CloudStatusRow: View {
    @Environment(\.wTheme) private var theme
    let line: CloudAppsStatusLine

    var body: some View {
        wBoxRow(theme) {
            HStack(alignment: .firstTextBaseline, spacing: theme.space(6)) {
                if let glyph = WStatusChip.defaultGlyph(line.tone) { WGlyph(name: glyph, size: 12, weight: .semibold) }
                Text(verbatim: line.text).wFont(.body).fixedSize(horizontal: false, vertical: true)
            }
            .foregroundStyle(color)
            .accessibilityElement(children: .combine)
        }
    }

    private var color: Color {
        switch line.tone {
        case .neutral: return theme.textSecondary
        case .good: return theme.success
        case .warning: return theme.isDark ? theme.warning : theme.textPrimary
        case .problem: return theme.error
        }
    }
}
