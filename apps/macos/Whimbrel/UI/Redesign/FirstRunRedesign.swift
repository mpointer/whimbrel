import SwiftUI
import WhimbrelUI

/// `FirstRunView` in the redesign: the same two permissions, the same `permissions` calls, and Get started
/// calls the same `done`.
struct FirstRunRedesignView: View {
    @EnvironmentObject var permissions: PermissionsManager
    /// With client threads: the profile, for the word the person calls their work. Nil leaves the question out.
    var profile: ProfileSettings?
    /// With client threads: the Ask hotkey as written, such as "⌃⌥Space". Nil leaves the line out.
    var askHotkey: String?
    let done: () -> Void
    @State private var requested: Set<PermissionKind> = []

    var body: some View {
        WFirstRunView(model: model, extra: AnyView(extra))
            .redesignThemed()
            .frame(width: 680, height: 660)
    }

    /// Below the permissions: the word for the person's work and the Ask hotkey (each shown this once), then the counts switch.
    @ViewBuilder private var extra: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            if let profile { WorkWordQuestion(profile: profile) }
            if let askHotkey {
                Text(String(localized: "Ask about any window with \(askHotkey).", comment: "First run screen: the keys that open Ask about the window in front. The placeholder is the hotkey, such as Control Option Space."))
                    .font(.whimbrelBody(.callout))
                    .foregroundStyle(Color.whimbrelTextPrimary)
            }
            if InstallCounts.isCounted(.standard) { InstallCountsToggle() }
        }
    }

    private var model: WFirstRunModel {
        var m = WFirstRunModel()
        m.title = String(localized: "Welcome to Whimbrel")
        m.intro = String(localized: "Two permissions and you're ready for your first meeting. No bot joins the call, and your recordings stay on this Mac.")
        m.groups = [WPermissionGroup(
            id: "required", heading: PermissionRedesign.requiredHeading,
            rows: PermissionRedesign.rows(PermissionKind.firstRun, permissions: permissions, requested: requested) { requested.insert($0) })]
        m.finePrint = [
            String(localized: "You can change these later in Settings, General.", comment: "Fine print on the first run screen. Settings, General is the General pane of Whimbrel's Settings."),
            String(localized: "Some places require everyone's consent before a meeting is recorded. Check the rules where you and the other people are."),
            String(localized: "Anything else, Whimbrel asks for when you first use it. Its models are downloading in the background."),
        ]
        m.primaryTitle = String(localized: "Get started", comment: "Button that ends the first run screen.")
        m.onPrimary = done
        return m
    }
}

/// "What do you call the work you track?" on the first run screen: the same choice as in Settings, Topics.
private struct WorkWordQuestion: View {
    @ObservedObject var profile: ProfileSettings

    var body: some View {
        let model = TopicsAdapter.wordModel(word: profile.workWord, one: profile.workWordOne, many: profile.workWordMany)
        VStack(alignment: .leading, spacing: Spacing.sm) {
            Picker(selection: Binding(get: { model.selection }, set: { profile.workWord = $0 })) {
                ForEach(model.options, id: \.id) { Text(verbatim: $0.title).tag($0.id) }
            } label: {
                Text(verbatim: model.label).font(.whimbrelBody(.callout))
            }
            .fixedSize()
            if model.selection == model.ownOptionId {
                HStack(spacing: Spacing.sm) {
                    TextField(model.oneLabel, text: $profile.workWordOne).textFieldStyle(.roundedBorder).frame(width: 180)
                    TextField(model.manyLabel, text: $profile.workWordMany).textFieldStyle(.roundedBorder).frame(width: 180)
                }
            }
        }
    }
}
