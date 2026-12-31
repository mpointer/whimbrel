import SwiftUI

/// The words of the banner after a restore on a computer that had a library (spec 9.3). Rows marked "Contract" are the approved
/// Communication Contract (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, section 2).
enum RestoredLibraryCopy {
    // Contract.
    static func banner(until date: String) -> String {
        String(localized: "Syncing is paused. Edits you make now stay on this computer and sync after you keep this library. Items you deleted before the restore stay deleted. Choose by \(date) or Whimbrel keeps this library.")
    }
    static let paused = String(localized: "Paused")
    static let keep = String(localized: "Keep this library")
    static let goBack = String(localized: "Go back to what I had")
    static let keepConfirm = String(localized: "Keep this library? You will not be able to go back to what you had.")
    static let keepButton = String(localized: "Keep")
    static func removed(on date: String) -> String { String(localized: "Your old library was removed on \(date).") }
}

/// What the banner shows and does. It reads core's swap marker, so what it says is what the next launch will do.
@MainActor
final class RestoredLibraryBannerModel: ObservableObject {
    enum Shown: Equatable {
        case none
        /// The restored library is in use and the person has not chosen. `until` is the day Whimbrel keeps it.
        case choose(until: Date)
        /// "Go back" was chosen: the next launch puts the old library back.
        case restartToGoBack
        /// Day 30 passed and the restored library was kept.
        case removed(on: Date)
        /// A switch failed and everything was put back.
        case failed
    }

    @Published private(set) var shown: Shown = .none
    @Published var confirmingKeep = false
    /// Start fresh with this library (c6): asked, running, and what went wrong last. Nil steps hide the button.
    @Published var confirmingStartFresh = false
    @Published private(set) var startingFresh = false
    @Published private(set) var startFreshMessage: String?
    var startFreshSteps: (() -> StartFreshSteps?)?

    private let engine: RestoreSwapEngine
    private let root: URL
    private let keys: DbKeyStore
    private let now: () -> Date
    private let restart: () -> Void
    /// False while a meeting is recording: the restart waits (the button is off; no words are approved for it yet).
    var canRestart: () -> Bool
    /// The old computer identity is dropped from the Keychain once the way back is closed (Keep, or day 30 read).
    private let forgetOldIdentity: () -> Void
    /// Keep was confirmed: the id this Mac had before the restore goes on core's list, before sync starts (#1409).
    private let listOldId: () -> Void

    init(engine: RestoreSwapEngine, root: URL, keys: DbKeyStore = DbKeyStore(), now: @escaping () -> Date = Date.init, canRestart: @escaping () -> Bool = { true },
         forgetOldIdentity: @escaping () -> Void = {}, listOldId: @escaping () -> Void = {}, restart: @escaping () -> Void) {
        self.canRestart = canRestart
        self.forgetOldIdentity = forgetOldIdentity
        self.listOldId = listOldId
        self.engine = engine
        self.root = root
        self.keys = keys
        self.now = now
        self.restart = restart
        refresh()
    }

    func refresh() {
        guard let state = engine.status(root: root), state.kind == .goBack else { shown = .none; return }
        let ends = Date(timeIntervalSince1970: Double(state.windowEndsMs) / 1000)
        switch state.phase {
        case .active: shown = .choose(until: ends)
        case .goingBack: shown = .restartToGoBack
        case .kept where now() >= ends: shown = .removed(on: ends)
        case .failed: shown = .failed
        default: shown = .none
        }
    }

    /// "Keep this library" was confirmed: sync may start, and the restored library's key becomes `db-key` (the old key is
    /// copied aside first). Nothing is deleted. `startedFresh`: Start fresh closes the banner this way too, and then the
    /// old id is never listed (nobody knows how far its numbers went).
    func keep(startedFresh: Bool = false) {
        confirmingKeep = false
        _ = engine.act(root: root, now: now(), .keep)
        // Only once the marker says kept, and before anything else runs on the main actor, where sync rounds start.
        if !startedFresh, RestoreSwapAfterLaunch.keptOverOwnLibrary(engine.status(root: root)) { listOldId() }
        forgetOldIdentity()
        let engine = engine, root = root, keys = keys
        Task.detached { RestoreSwapLaunch.promoteIfKept(root: root, engine: engine, keys: keys) }
        refresh()
    }

    /// "Start fresh with this library" was confirmed. On success the banner closes like Keep; on a failure it says what
    /// happened and the person may try again (the same request id is reused).
    func startFresh() async {
        confirmingStartFresh = false
        guard !startingFresh, let steps = startFreshSteps?() else { return }
        startingFresh = true
        startFreshMessage = nil
        let outcome = await runStartFresh(steps)
        startingFresh = false
        startFreshMessage = StartFreshCopy.message(for: outcome)
        refresh()
    }

    /// "Go back to what I had": the next launch puts the old library back.
    func goBack() {
        _ = engine.act(root: root, now: now(), .goBack)
        refresh()
    }

    func restartNow() { restart() }

    /// Reads the failure or day-30 line once.
    func dismiss() {
        if case .removed = shown { forgetOldIdentity() }
        _ = engine.act(root: root, now: now(), .clearReady)
        refresh()
    }

    func date(_ d: Date) -> String { d.formatted(.dateTime.day().month(.abbreviated)) }
}

struct RestoredLibraryBannerView: View {
    @ObservedObject var model: RestoredLibraryBannerModel

    var body: some View {
        switch model.shown {
        case .none:
            EmptyView()
        case let .choose(until):
            card {
                Label(RestoredLibraryCopy.paused, systemImage: "pause.circle.fill").font(.callout.bold()).foregroundStyle(.orange)
                Text(RestoredLibraryCopy.banner(until: model.date(until))).fixedSize(horizontal: false, vertical: true)
                HStack {
                    Spacer()
                    if model.startingFresh { Text(StartFreshCopy.working).foregroundStyle(.secondary) }
                    if model.startFreshSteps != nil {
                        Button(StartFreshCopy.button) { model.confirmingStartFresh = true }.disabled(model.startingFresh)
                    }
                    Button(RestoredLibraryCopy.goBack) { model.goBack() }.disabled(model.startingFresh)
                    Button(RestoredLibraryCopy.keep) { model.confirmingKeep = true }.keyboardShortcut(.defaultAction).disabled(model.startingFresh)
                }
                if let message = model.startFreshMessage { Text(message).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
            }
            .alert(RestoredLibraryCopy.keepConfirm, isPresented: $model.confirmingKeep) {
                Button(LibraryRestoreCopy.cancel, role: .cancel) {}
                Button(RestoredLibraryCopy.keepButton) { model.keep() }
            }
            .alert(StartFreshCopy.confirm, isPresented: $model.confirmingStartFresh) {
                Button(LibraryRestoreCopy.cancel, role: .cancel) {}
                Button(StartFreshCopy.confirmButton) { Task { await model.startFresh() } }
            }
        case .restartToGoBack:
            card {
                Text(LibraryRestoreCopy.goBackReady).fixedSize(horizontal: false, vertical: true)
                HStack {
                    Spacer()
                    Button(LibraryRestoreCopy.restartNow) { model.restartNow() }.keyboardShortcut(.defaultAction).disabled(!model.canRestart())
                }
                if !model.canRestart() { Text(LibraryRestoreCopy.recordingBlocksRestart).foregroundStyle(.secondary) }
            }
        case let .removed(on):
            card {
                Text(RestoredLibraryCopy.removed(on: model.date(on))).foregroundStyle(.secondary)
                HStack { Spacer(); Button(LibraryRestoreCopy.continue) { model.dismiss() } }
            }
        case .failed:
            card {
                Text(LibraryRestoreCopy.restartFailed).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                HStack { Spacer(); Button(LibraryRestoreCopy.continue) { model.dismiss() } }
            }
        }
    }

    private func card<C: View>(@ViewBuilder _ content: () -> C) -> some View {
        VStack(alignment: .leading, spacing: 8, content: content)
            .padding(10)
            .background(Color.whimbrelAccentPrimary.opacity(0.12))
            .cornerRadius(8)
            .padding(.horizontal, Spacing.md)
            .padding(.top, Spacing.sm)
    }
}
