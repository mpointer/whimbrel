import SwiftUI

/// The Recovery screen and the three-word check (task c2), shown as a sheet from the Backups card's
/// "Save recovery key". Two named sections (decision 4): this computer's library key, and the account recovery key
/// with its words, QR, copy, file and print. The drawing only; `RecoveryKeyModel` holds the flow.
struct RecoveryKeySheet: View {
    @ObservedObject var model: RecoveryKeyModel
    @FocusState private var focused: Int?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(title).font(.title2.bold())
            switch model.step {
            case .enterKey:
                enterKeyStep
            case .alreadySaved:
                Text(RecoveryKeyCopy.alreadySaved).fixedSize(horizontal: false, vertical: true)
                HStack { Spacer(); Button(RecoveryKeyCopy.cancel) { model.cancel() }.keyboardShortcut(.cancelAction) }
            case .words:
                wordsStep
            case .check, .saving:
                checkStep
            case .done:
                EmptyView()
            }
        }
        .padding(24)
        .frame(width: 560)
        .onDisappear { model.clearSecrets() }
        // "Copy words" announces "Copied" (contract section 5).
        .onChange(of: model.copiedAt) { _, at in
            if at != nil { AccessibilityNotification.Announcement(RecoveryKeyCopy.copied).post() }
        }
    }

    private var title: String {
        switch model.purpose {
        case .save: return RecoveryKeyCopy.title
        case .confirm: return RecoveryKeyCopy.confirmKey
        case .replace: return RecoveryKeyCopy.replaceKey
        }
    }

    private var enterKeyStep: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(model.purpose == .replace ? RecoveryKeyCopy.replaceIntro : RecoveryKeyCopy.confirmIntro)
                .fixedSize(horizontal: false, vertical: true)
            if let name = model.currentFileName {
                Text(name).foregroundStyle(.secondary)
                SecureField(RecoveryKeyCopy.filePassphrase, text: $model.currentPassphrase)
                    .onSubmit { Task { await model.submitCurrent() } }
                    .disabled(model.proving)
            } else {
                TextEditor(text: $model.currentWordsText)
                    .font(.body.monospaced())
                    .autocorrectionDisabled()
                    .frame(height: 90)
                    .border(.separator)
                    .accessibilityLabel(RecoveryKeyCopy.currentWords)
                    .disabled(model.proving)
            }
            if let failure = model.failure { Text(failure).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
            HStack {
                if model.currentFileName != nil {
                    Button(LibraryRestoreCopy.typeWords) { model.typeCurrentWords() }.disabled(model.proving)
                } else {
                    Button(LibraryRestoreCopy.openFile) { model.chooseCurrentFile() }.disabled(model.proving)
                }
                if model.proving { ProgressView().controlSize(.small) }
                Spacer()
                Button(RecoveryKeyCopy.cancel) { model.cancel() }.keyboardShortcut(.cancelAction)
                Button(model.purpose == .replace ? LibraryRestoreCopy.continue : RecoveryKeyCopy.confirmKey) {
                    Task { await model.submitCurrent() }
                }
                .disabled(!model.canSubmitCurrent)
                .keyboardShortcut(.defaultAction)
            }
        }
    }

    private var wordsStep: some View {
        VStack(alignment: .leading, spacing: 12) {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                // Not while replacing: that is only about the account key, and the words need the room.
                if model.purpose != .replace {
                    GroupBox {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(RecoveryKeyCopy.libraryKeyTitle).font(.headline)
                            Text(RecoveryKeyCopy.libraryKeyHelp).foregroundStyle(.secondary)
                            Button(RecoveryKeyCopy.openLibraryKey) { model.openLibraryKey() }.buttonStyle(.link)
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                GroupBox {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(RecoveryKeyCopy.accountKeyTitle).font(.headline)
                        Text(RecoveryKeyCopy.accountKeyHelp).foregroundStyle(.secondary)
                        // Real, selectable text (contract section 5), not an image.
                        EncryptionWordGrid(words: model.words).textSelection(.enabled)
                        if let qr = model.qrImage {
                            Image(nsImage: qr).interpolation(.none).resizable().frame(width: 140, height: 140)
                                .accessibilityLabel(RecoveryKeyCopy.qrLabel)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                if model.purpose == .replace {
                    Text(RecoveryKeyCopy.replaceWarning).bold().fixedSize(horizontal: false, vertical: true)
                }
                Text(RecoveryKeyCopy.warning).fixedSize(horizontal: false, vertical: true)
                if let failure = model.failure { Text(failure).foregroundStyle(.red) }
            }
        }
        .frame(maxHeight: 380)
            // Outside the scrolling area, so the ways to keep the key are always on screen.
            Divider()
            HStack {
                Button(RecoveryKeyCopy.copyWords) { model.copyWords() }
                Button(RecoveryKeyCopy.printQR) { model.printWords() }
                if model.copiedAt != nil {
                    Text(RecoveryKeyCopy.copied).foregroundStyle(.secondary)
                        .accessibilityAddTraits(.updatesFrequently)
                }
            }
            fileSection
            Divider()
            HStack {
                Spacer()
                Button(RecoveryKeyCopy.cancel) { model.cancel() }.keyboardShortcut(.cancelAction)
                Button(RecoveryKeyCopy.next) { model.goToCheck() }.disabled(model.words.isEmpty)
            }
        }
    }

    private var fileSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(RecoveryKeyCopy.saveAsFile).font(.subheadline.bold())
            HStack {
                SecureField(RecoveryKeyCopy.filePassphrase, text: $model.filePassphrase)
                SecureField(EncryptionCopy.confirmField, text: $model.fileConfirmation)
            }
            Text(RecoveryKeyCopy.fileNote).font(.footnote).foregroundStyle(.secondary)
            if !model.fileConfirmation.isEmpty && model.fileConfirmation != model.filePassphrase {
                Text(EncryptionCopy.passphrasesDiffer).font(.footnote).foregroundStyle(.red)
            }
            HStack {
                Button(RecoveryKeyCopy.saveFileButton) { Task { await model.saveFile() } }.disabled(!model.canSaveFile)
                if model.fileSaved { Image(systemName: "checkmark").accessibilityHidden(true) }
            }
        }
    }

    private var checkStep: some View {
        VStack(alignment: .leading, spacing: 12) {
            if model.positions.count == 3 {
                Text(RecoveryKeyCopy.checkPrompt(model.positions))
                ForEach(0..<3, id: \.self) { i in
                    TextField(RecoveryKeyCopy.wordField(model.positions[i]), text: $model.typed[i])
                        .textFieldStyle(.roundedBorder)
                        .autocorrectionDisabled()
                        .focused($focused, equals: i)
                        .accessibilityLabel(RecoveryKeyCopy.wordField(model.positions[i]))
                        .onSubmit { Task { await model.check() } }
                }
            }
            if model.wrong { Text(RecoveryKeyCopy.wrongWords).foregroundStyle(.red) }
            if let failure = model.failure { Text(failure).foregroundStyle(.red) }
            HStack {
                Button(RecoveryKeyCopy.showWordsAgain) { model.showWordsAgain() }
                Spacer()
                Button(RecoveryKeyCopy.cancel) { model.cancel() }.keyboardShortcut(.cancelAction)
                Button(RecoveryKeyCopy.check) { Task { await model.check() } }
                    .disabled(!model.canCheck || model.step == .saving)
                    .keyboardShortcut(.defaultAction)
            }
            if model.step == .saving { ProgressView().controlSize(.small) }
        }
        .onAppear { focused = 0 }
    }
}
