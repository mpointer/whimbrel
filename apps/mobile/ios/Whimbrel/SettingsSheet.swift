import SwiftUI
import UIKit
import UserNotifications

/// This phone's name, the sync line with Sync now, and the theme choice (per device).
struct SettingsSheet: View {
    @ObservedObject var sync: SyncModel
    @ObservedObject var enrollment: EnrollmentModel
    @EnvironmentObject private var coordinator: ReminderCoordinator
    @ObservedObject private var themes = ThemeStore.shared
    @Environment(\.dismiss) private var dismiss
    @State private var approvals: DeviceApprovalModel?
    @State private var demoDevices: Bool = {
        #if DEBUG
        return ProcessInfo.processInfo.arguments.contains("-WhimbrelDemoDevices")
        #else
        return false
        #endif
    }()
    @AppStorage(AppLanguage.writeInKey) private var writeIn = ""
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase
    /// A copy of the phone-local reminder settings; every change is written to the store and rescheduled.
    @State private var reminders: ReminderSettings?
    @State private var notificationsDenied = false
    @State private var confirmingDelete = false

    var body: some View {
        NavigationStack {
            List {
                Section("This iPhone") {
                    Text(UIDevice.current.name).foregroundStyle(Color.theme(.textPrimary))
                        .listRowBackground(Color.theme(.backgroundCard))
                }
                if let approvals {
                    Section("Devices") {
                        NavigationLink {
                            DeviceApprovalView(model: approvals)
                        } label: {
                            HStack {
                                Text("Devices").foregroundStyle(Color.theme(.textPrimary))
                                Spacer()
                                if enrollment.pendingDeviceCount > 0 {
                                    Text("\(enrollment.pendingDeviceCount)")
                                        .font(.caption.bold())
                                        .foregroundStyle(Color.theme(.textOnAccent))
                                        .padding(.horizontal, 8).padding(.vertical, 2)
                                        .background(Capsule().fill(Color.theme(.accentPrimary)))
                                        .accessibilityLabel("\(enrollment.pendingDeviceCount) waiting for approval")
                                }
                            }
                        }
                        .listRowBackground(Color.theme(.backgroundCard))
                    }
                }
                Section("Language") {
                    Button("Language") {
                        if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                    }
                    .listRowBackground(Color.theme(.backgroundCard))
                    Picker("Write notes and summaries in", selection: $writeIn) {
                        Text("Same as app language").tag("")
                        ForEach(AppLanguage.writeInOptions, id: \.self) {
                            Text(verbatim: Locale.current.localizedString(forIdentifier: $0) ?? $0).tag($0)
                        }
                    }
                    .modifier(RoomyPicker())
                    .listRowBackground(Color.theme(.backgroundCard))
                }
                Section("Sync") {
                    TimelineView(.periodic(from: .now, by: 30)) { context in
                        Text(ReadLogic.syncLine(lastSyncedAt: sync.lastSyncedAt, now: context.date, isSyncing: sync.isSyncing, error: sync.lastError))
                            .foregroundStyle(Color.theme(.textSecondary))
                    }
                    .listRowBackground(Color.theme(.backgroundCard))
                    if sync.olderHistoryLoading {
                        Text("Older history is still loading.")
                            .foregroundStyle(Color.theme(.textSecondary))
                            .listRowBackground(Color.theme(.backgroundCard))
                    }
                    if sync.updateNeeded {
                        Text("Update needed on another of your devices before it applies deletes.")
                            .foregroundStyle(Color.theme(.textSecondary))
                            .listRowBackground(Color.theme(.backgroundCard))
                    }
                    Button("Sync now") { Task { await sync.syncNow(manual: true) } }
                        .disabled(sync.isSyncing)
                        .listRowBackground(Color.theme(.backgroundCard))
                }
                remindersSection
                if enrollment.status == .approved {
                    Section {
                        Button("Delete my sync account…", role: .destructive) { confirmingDelete = true }
                            .listRowBackground(Color.theme(.backgroundCard))
                            .alert("Delete your sync account?", isPresented: $confirmingDelete) {
                                Button("Delete", role: .destructive) { Task { await enrollment.deleteSyncAccount() } }
                                Button("Cancel", role: .cancel) {}
                            } message: {
                                Text("This deletes your sync account and the encrypted copy on the sync server, and removes your synced data from this iPhone. Nothing on your computers is deleted. A computer that is still signed in to sync can start a new sync account. A paid plan is cancelled, and unused AI credit is lost.")
                            }
                        if let error = enrollment.deleteError {
                            Text(error).foregroundStyle(Color.theme(.textSecondary))
                                .listRowBackground(Color.theme(.backgroundCard))
                        }
                    }
                }
                Section("Theme") {
                    ForEach(themes.themes) { theme in
                        Button {
                            themes.select(theme.id)
                        } label: {
                            HStack {
                                Text(theme.name).foregroundStyle(Color.theme(.textPrimary))
                                Spacer()
                                if theme.id == themes.selectedId {
                                    Image(systemName: "checkmark").foregroundStyle(Color.theme(.accentPrimary)).accessibilityHidden(true)
                                }
                            }
                        }
                        .listRowBackground(Color.theme(.backgroundCard))
                        // The check mark alone is silent to VoiceOver.
                        .accessibilityAddTraits(theme.id == themes.selectedId ? .isSelected : [])
                    }
                }
            }
            .onAppear {
                if approvals == nil { approvals = enrollment.makeApprovalModel() }
                if reminders == nil { reminders = coordinator.settings.settings }
            }
            .task { await refreshNotificationsDenied() }
            .onChange(of: scenePhase) { _, phase in
                if phase == .active { Task { await refreshNotificationsDenied() } }
            }
            .scrollContentBackground(.hidden)
            .background(Color.theme(.backgroundPage).ignoresSafeArea())
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            // Demo screenshots only (`-WhimbrelDemoDevices`): opens the Devices screen at launch.
            .navigationDestination(isPresented: $demoDevices) {
                if let approvals { DeviceApprovalView(model: approvals) }
            }
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .tint(Color.theme(.accentPrimary))
        .id(themes.revision)
    }
}

private extension SettingsSheet {
    func refreshNotificationsDenied() async {
        let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
        notificationsDenied = status == .denied
    }

    /// A binding into the settings copy that saves and reschedules on every change.
    func reminderBinding<Value>(_ keyPath: WritableKeyPath<ReminderSettings, Value>) -> Binding<Value> {
        Binding(
            get: { (reminders ?? coordinator.settings.settings)[keyPath: keyPath] },
            set: { value in
                var updated = reminders ?? coordinator.settings.settings
                updated[keyPath: keyPath] = value
                reminders = updated
                coordinator.settings.settings = updated
                Task { await coordinator.reschedule() }
            })
    }

    var digestTime: Binding<Date> {
        Binding(
            get: { ReminderSettingsRows.date(forMinuteOfDay: reminderBinding(\.digestMinuteOfDay).wrappedValue) },
            set: { reminderBinding(\.digestMinuteOfDay).wrappedValue = ReminderSettingsRows.minuteOfDay(of: $0) })
    }

    @ViewBuilder var remindersSection: some View {
        let current = reminders ?? coordinator.settings.settings
        let rows = ReminderSettingsRows.make(settings: current, denied: notificationsDenied)
        Section {
            if rows.showsMeetingToggle {
                Toggle("Meeting reminders", isOn: reminderBinding(\.meetingEnabled))
                    .listRowBackground(Color.theme(.backgroundCard))
            }
            if rows.showsLeadPicker {
                Picker("Remind me", selection: reminderBinding(\.leadMinutes)) {
                    ForEach([5, 10, 15], id: \.self) { Text(String(localized: "\($0) minutes before")).tag($0) }
                }
                .modifier(RoomyPicker())
                .listRowBackground(Color.theme(.backgroundCard))
            }
            if rows.showsDigestToggle {
                Toggle("Steps due today", isOn: reminderBinding(\.digestEnabled))
                    .listRowBackground(Color.theme(.backgroundCard))
            }
            if rows.showsDigestTime {
                DatePicker("At", selection: digestTime, displayedComponents: .hourAndMinute)
                    .listRowBackground(Color.theme(.backgroundCard))
            }
            if rows.showsDeniedNotice {
                Text("Notifications are off for Whimbrel. Turn them on in the Settings app.")
                    .foregroundStyle(Color.theme(.textSecondary))
                    .listRowBackground(Color.theme(.backgroundCard))
            }
        } header: {
            Text("Reminders")
        } footer: {
            if rows.showsFooter { Text("Reminders use your last sync.") }
        }
    }
}

/// At the accessibility text sizes a menu picker cuts its value off in the middle ("Same…guage").
/// There the choices open on their own screen, where the label and the value each get a full line.
private struct RoomyPicker: ViewModifier {
    @Environment(\.dynamicTypeSize) private var typeSize

    func body(content: Content) -> some View {
        if typeSize.isAccessibilitySize {
            content.pickerStyle(.navigationLink)
        } else {
            content
        }
    }
}
