import SwiftUI

// The Backups card in Sync & Devices (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, the contract's
// section 2). Pure drawing: the app turns the server's status and the scheduler's state into a
// `WBackupsCardModel` and handles the buttons by id. A colour never stands alone: the status chip carries a word
// and a glyph.

public struct WBackupButton: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var isPrimary: Bool
    public var isEnabled: Bool
    /// The line under the buttons when this one is disabled ("A backup is already running.").
    public var reason: String?

    public init(id: String, label: String, isPrimary: Bool = false, isEnabled: Bool = true, reason: String? = nil) {
        self.id = id
        self.label = label
        self.isPrimary = isPrimary
        self.isEnabled = isEnabled
        self.reason = reason
    }
}

public struct WBackupsCardModel: Equatable, Sendable {
    public var heading: String
    /// The word beside the colour: "Up to date", "Behind", "Needs attention".
    /// Nil while a backup runs: the progress bar and its words are the state.
    public var statusText: String?
    public var tone: WStatusTone
    /// The status line: the one sentence of the state.
    public var line: String
    /// Red states: the line is an error line and is announced once.
    public var lineIsError: Bool
    /// 0 to 1 while a backup runs with a known size, else nil.
    public var progress: Double?
    public var buttons: [WBackupButton]
    /// After a restore: how far the "search by meaning" index is rebuilt. Nil when nothing is being built.
    public var indexingLine: String?

    public init(
        heading: String, statusText: String?, tone: WStatusTone, line: String, lineIsError: Bool = false, progress: Double? = nil,
        buttons: [WBackupButton] = [], indexingLine: String? = nil
    ) {
        self.heading = heading
        self.statusText = statusText
        self.tone = tone
        self.line = line
        self.lineIsError = lineIsError
        self.progress = progress
        self.buttons = buttons
        self.indexingLine = indexingLine
    }
}

public struct WBackupsCard: View {
    @Environment(\.wTheme) private var theme
    let model: WBackupsCardModel
    let action: (String) -> Void

    public init(model: WBackupsCardModel, action: @escaping (String) -> Void) {
        self.model = model
        self.action = action
    }

    public var body: some View {
        WSettingsCard(heading: model.heading, statusText: model.statusText, statusTone: model.tone) {
            if model.lineIsError {
                wBoxRow(theme) { WErrorLine(text: model.line) }
            } else {
                wBoxRow(theme) {
                    Text(model.line).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.updatesFrequently)
                }
            }
            if let indexing = model.indexingLine {
                wBoxRow(theme) {
                    Text(indexing).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.updatesFrequently)
                }
            }
            if let progress = model.progress {
                wBoxRow(theme) {
                    ProgressView(value: progress)
                        .accessibilityLabel(model.line)
                        .accessibilityValue(progress.formatted(.percent.precision(.fractionLength(0))))
                }
            }
            if !model.buttons.isEmpty {
                wBoxRow(theme) {
                    WFlowLayout(spacing: theme.space(10), lineSpacing: theme.space(8)) {
                        ForEach(model.buttons) { button in
                            WButton(button.label, kind: button.isPrimary ? .primary : .secondary) { action(button.id) }
                                .disabled(!button.isEnabled)
                        }
                    }
                }
                ForEach(model.buttons.filter { !$0.isEnabled && $0.reason != nil }) { button in
                    wBoxRow(theme) {
                        Text(button.reason ?? "").wFont(.secondary).foregroundStyle(theme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
    }
}
