import SwiftUI

/// The Recovery screen and the three-word check (task c2), shown as a sheet from the Backups card's
/// "Save recovery key". Two named sections (decision 4): this computer's library key, and the account recovery key
/// with its words, QR, copy, file and print. The drawing only; `RecoveryKeyModel` holds the flow.
struct RecoveryKeySheet: View {
    @ObservedObject var model: RecoveryKeyModel
    @FocusState private var focused: Int?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(RecoveryKeyCopy.title).font(.title2.bold())
            switch model.step {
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

    private var wordsStep: some View {
        VStack(alignment: .leading, spacing: 12) {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                GroupBox {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(RecoveryKeyCopy.libraryKeyTitle).font(.headline)
                        Text(RecoveryKeyCopy.libraryKeyHelp).foregroundStyle(.secondary)
                        Button(RecoveryKeyCopy.openLibraryKey) { model.openLibraryKey() }.buttonStyle(.link)
                    }.frame(maxWidth: .infinity, alignment: .leading)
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
                        HStack {
                            Button(RecoveryKeyCopy.copyWords) { model.copyWords() }
                            Button(RecoveryKeyCopy.printQR) { model.printWords() }
                            if model.copiedAt != nil {
                                Text(RecoveryKeyCopy.copied).foregroundStyle(.secondary)
                                    .accessibilityAddTraits(.updatesFrequently)
                            }
                        }
                        fileSection
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                Text(RecoveryKeyCopy.warning).fixedSize(horizontal: false, vertical: true)
                if let failure = model.failure { Text(failure).foregroundStyle(.red) }
            }
        }
        .frame(maxHeight: 520)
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
            SecureField(RecoveryKeyCopy.filePassphrase, text: $model.filePassphrase)
            SecureField(EncryptionCopy.confirmField, text: $model.fileConfirmation)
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
