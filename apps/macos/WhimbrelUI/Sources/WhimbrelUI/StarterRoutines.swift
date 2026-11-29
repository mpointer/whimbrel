import SwiftUI

// Starter routines on the Automations section (P2 item 8): the built-in routines that are off, each with one Turn on, and a way to
// every routine's settings. Every word comes from the app in the model, already in the person's language.

public struct WStarterRoutine: Identifiable, Equatable, Sendable {
    public let id: String
    public var name: String
    /// "Every day at 5:30 PM" or "Before each calendar meeting".
    public var when: String
    /// What it does, and, where it calls a model, that a hosted model sees it unless Local-only is on.
    public var detail: String

    public init(id: String, name: String, when: String, detail: String) {
        self.id = id
        self.name = name
        self.when = when
        self.detail = detail
    }
}

public struct WStarterRoutinesModel: Equatable, Sendable {
    public var title: String
    public var intro: String
    public var turnOnTitle: String
    /// The spoken name of a routine's Turn on: "Turn on Daily Brief".
    public var turnOnName: @Sendable (String) -> String
    public var manageTitle: String
    public var routines: [WStarterRoutine]

    public init(
        title: String, intro: String, turnOnTitle: String, turnOnName: @escaping @Sendable (String) -> String, manageTitle: String,
        routines: [WStarterRoutine]
    ) {
        self.title = title
        self.intro = intro
        self.turnOnTitle = turnOnTitle
        self.turnOnName = turnOnName
        self.manageTitle = manageTitle
        self.routines = routines
    }

    public static func == (a: Self, b: Self) -> Bool {
        a.title == b.title && a.intro == b.intro && a.turnOnTitle == b.turnOnTitle && a.manageTitle == b.manageTitle && a.routines == b.routines
    }
}

public struct WStarterRoutines: View {
    @Environment(\.wTheme) private var theme
    let model: WStarterRoutinesModel
    let turnOn: (String) -> Void
    let manage: () -> Void

    public init(model: WStarterRoutinesModel, turnOn: @escaping (String) -> Void, manage: @escaping () -> Void) {
        self.model = model
        self.turnOn = turnOn
        self.manage = manage
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: theme.space(10)) {
            WSectionLabel(model.title)
            Text(model.intro).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: theme.space(12)) {
                ForEach(model.routines) { routine in
                    HStack(alignment: .firstTextBaseline, spacing: theme.space(12)) {
                        VStack(alignment: .leading, spacing: theme.space(2)) {
                            Text(routine.name).wFont(.bodyStrong).foregroundStyle(theme.textPrimary)
                            Text(routine.when).wFont(.secondary).foregroundStyle(theme.textSecondary)
                            Text(routine.detail).wFont(.secondary).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: theme.space(8))
                        WButton(model.turnOnTitle, glyph: "power", kind: .secondary) { turnOn(routine.id) }
                            .fixedSize()
                            .accessibilityLabel(model.turnOnName(routine.name))
                    }
                    .accessibilityElement(children: .contain)
                }
            }
            .padding(theme.space(14))
            .frame(maxWidth: .infinity, alignment: .leading)
            .wCard()
            WButton(model.manageTitle, glyph: "gearshape", kind: .quiet, action: manage).fixedSize()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
