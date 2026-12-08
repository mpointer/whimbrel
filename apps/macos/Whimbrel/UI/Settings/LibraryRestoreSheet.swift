import SwiftUI

/// Restore on a new computer (task c3): the drawing only; `LibraryRestoreModel` holds the flow.
struct LibraryRestoreSheet: View {
    @ObservedObject var model: LibraryRestoreModel
    @State private var showWarning = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(LibraryRestoreCopy.title).font(.title2.bold())
            content
        }
        .padding(24)
        .frame(width: 520)
        .task { await model.open() }
        .onDisappear { model.clearSecrets() }
    }

    @ViewBuilder private var content: some View {
        switch model.step {
        case .choose: choose
        case .words: words
        case .filePassphrase: filePassphrase
        case .signOutNotice: notice
        case .working:
            HStack { ProgressView().controlSize(.small); Text(LibraryRestoreCopy.working) }
        case .locked:
            Text(model.lockedLine ?? "").foregroundStyle(.red).accessibilityAddTraits(.updatesFrequently)
            buttons { Button(LibraryRestoreCopy.cancel) { model.close() }.keyboardShortcut(.cancelAction) }
        case .noKey:
            Text(LibraryRestoreCopy.lostKeyWarning).fixedSize(horizontal: false, vertical: true)
            buttons {
                Button(LibraryRestoreCopy.cancel) { model.close() }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.startNewLibrary) { model.confirmStartNewLibrary() }
            }
        case .confirmNewLibrary:
            Text(LibraryRestoreCopy.startNewLibraryConfirm).fixedSize(horizontal: false, vertical: true)
            buttons {
                Button(LibraryRestoreCopy.cancel) { model.close() }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.startNewLibrary) { Task { await model.startNewLibrary() } }
            }
        case .noBackups:
            Text(LibraryRestoreCopy.noBackups).fixedSize(horizontal: false, vertical: true)
            buttons { Button(LibraryRestoreCopy.continue) { Task { await model.continueWithoutRestore() } }.keyboardShortcut(.defaultAction) }
        case .picker: picker
        case .confirmGoBack:
            Text(LibraryRestoreCopy.confirmGoBack).fixedSize(horizontal: false, vertical: true)
            buttons {
                Button(LibraryRestoreCopy.cancel) { model.cancelGoBack() }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.restore) { Task { await model.confirmGoBack() } }.keyboardShortcut(.defaultAction)
            }
        case .checking:
            HStack { ProgressView().controlSize(.small); Text(LibraryRestoreCopy.checking) }
            buttons { Button(LibraryRestoreCopy.cancel) { model.stopRestore() } }
        case let .downloading(done, total):
            ProgressView(value: Double(done), total: Double(max(total, 1)))
                .accessibilityValue(LibraryRestoreCopy.downloading(done: done, total: total))
            Text(LibraryRestoreCopy.downloading(done: done, total: total)).accessibilityAddTraits(.updatesFrequently)
            buttons { Button(LibraryRestoreCopy.cancel) { model.stopRestore() } }
        case .ready:
            Text(LibraryRestoreCopy.ready)
            buttons {
                Button(LibraryRestoreCopy.later) { model.close() }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.restartNow) { model.restartNow() }.keyboardShortcut(.defaultAction).disabled(!model.canRestart)
            }
            if !model.canRestart { Text(LibraryRestoreCopy.recordingBlocksRestart).foregroundStyle(.secondary) }
        case let .failed(f): failure(f)
        }
    }

    private func buttons<B: View>(@ViewBuilder _ b: () -> B) -> some View { HStack { Spacer(); b() } }

    private var choose: some View {
        VStack(alignment: .leading, spacing: 10) {
            if model.otherComputers {
                Button(LibraryRestoreCopy.approveElsewhere) { model.approveOnAnotherComputer() }
                Text(LibraryRestoreCopy.useRecoveryKey).font(.headline)
            }
            Button(LibraryRestoreCopy.typeWords) { model.chooseWords() }
            Button(LibraryRestoreCopy.openFile) { model.chooseFile() }
            Button(LibraryRestoreCopy.noKey) { model.chooseNoKey() }.buttonStyle(.link)
            buttons { Button(LibraryRestoreCopy.cancel) { model.close() }.keyboardShortcut(.cancelAction) }
        }
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 10) {
            TextEditor(text: $model.wordsText).font(.body.monospaced()).frame(height: 110)
                .autocorrectionDisabled().accessibilityLabel(LibraryRestoreCopy.typeWords)
            problem
            buttons {
                Button(LibraryRestoreCopy.cancel) { model.close() }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.continue) { model.submitWords() }.disabled(!model.canSubmitWords).keyboardShortcut(.defaultAction)
            }
        }
    }

    private var filePassphrase: some View {
        VStack(alignment: .leading, spacing: 10) {
            SecureField(LibraryRestoreCopy.filePassphrase, text: $model.passphrase).onSubmit { model.submitFile() }
            problem
            buttons {
                Button(LibraryRestoreCopy.cancel) { model.close() }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.continue) { model.submitFile() }.disabled(!model.canSubmitFile).keyboardShortcut(.defaultAction)
            }
        }
    }

    @ViewBuilder private var problem: some View {
        if let p = model.problem { Text(p).foregroundStyle(.red).accessibilityAddTraits(.updatesFrequently) }
    }

    private var notice: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(LibraryRestoreCopy.signOutNotice)
            buttons {
                Button(LibraryRestoreCopy.cancel) { model.cancelNotice() }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.continue) { Task { await model.continueAfterNotice() } }
            }
        }
    }

    private var picker: some View {
        VStack(alignment: .leading, spacing: 10) {
            List(model.rows, selection: $model.selected) { row in
                Text(model.rowText(row)).tag(row.id as String?)
            }
            .frame(height: 180)
            if let n = model.pickerNotice { Text(n).foregroundStyle(.red).accessibilityAddTraits(.updatesFrequently) }
            buttons {
                Button(LibraryRestoreCopy.cancel) { Task { await model.continueWithoutRestore() } }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.restore) { Task { await model.restoreSelected() } }
                    .disabled(model.selected == nil).keyboardShortcut(.defaultAction)
            }
        }
    }

    private func failure(_ f: LibraryRestoreModel.Failure) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            switch f {
            case .interrupted: Text(LibraryRestoreCopy.interrupted).foregroundStyle(.red)
            case let .lowDisk(n): Text(LibraryRestoreCopy.lowDisk(needed: n)).foregroundStyle(.red)
            case .newer: Text(LibraryRestoreCopy.newer).foregroundStyle(.red)
            case .server: Text(LibraryRestoreCopy.serverUnreachable).foregroundStyle(.red)
            case .swapFailed: Text(LibraryRestoreCopy.swapFailed).foregroundStyle(.red)
            case .restartFailed: Text(LibraryRestoreCopy.restartFailed).foregroundStyle(.red)
            case .snapshotFailed: Text(LibraryRestoreCopy.snapshotFailed).foregroundStyle(.red)
            case let .other(text): Text(text).foregroundStyle(.red)
            }
            buttons {
                Button(LibraryRestoreCopy.cancel) { model.close() }.keyboardShortcut(.cancelAction)
                Button(LibraryRestoreCopy.tryAgain) { Task { await model.tryAgain() } }
            }
        }
    }
}
