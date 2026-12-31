import AppKit
import Combine
import SwiftUI

/// One question and its answer in the per-visit Ask panel.
struct MeetingAskExchange: Identifiable {
    let id = UUID()
    let question: String
    /// What the model was asked, when it isn't `question` (a preset shows its label).
    var prompt: String?
    var answer: String = ""
    var citedSegmentIds: [Int64] = []
    /// Every citation core returned, in the answer's `[n]` order (kept for Continue as a conversation).
    var citations: [CoreContextItemRef] = []
    /// The model that answered; nil when the governed chain answered (it does not say which).
    var model: String?
    /// The provider id the answer streamed from; nil when the governed chain answered (it does not say which).
    var provider: String?
    /// The answer and its citations are in (set once core returned them, after the text finished streaming).
    var finished = false
    /// Continue as a conversation was pressed for this answer: never a second conversation from it.
    var continued = false
    var narrowed = false
    var errorText: String?
    /// The error's fix is in Settings → AI Providers (a spent monthly budget).
    var opensAIProvidersSettings = false
    /// Output received before a provider failure. Shown above the error, never part of history.
    var partial: String = ""
}

/// A meeting Ask's exchanges and its in-flight run. An object, not `MeetingAskBar` state, so the
/// owner decides how long it lives: the live meeting's (`LiveTranscriptionService.askSession`)
/// outlives `ThemedRoot` rebuilding the window on a skin switch, so a streaming answer keeps
/// streaming into the rebuilt bar. Phase handling is here, not in the view, so a run that ends
/// while no bar is on screen still finalizes. Main thread only.
@MainActor
final class MeetingAskSession: ObservableObject {
    let streaming = StreamingAskViewModel()
    @Published var exchanges: [MeetingAskExchange] = []
    @Published var pending: (prepareId: String, index: Int, model: String, provider: InferenceStreamClient.Provider)?
    @Published var isPreparing = false
    /// The Whimbrel AI token is being refreshed before a send; busy, so a second send is ignored.
    @Published var isRefreshingCredentials = false
    /// Identifies the in-flight prepare. Cleared by Stop or teardown, so a late prepare
    /// completion discards its result instead of streaming the transcript.
    private var prepareToken: UUID?
    private var store: CoreMemoryStore?
    /// The provider the current answer streams from; a Whimbrel AI 402 shows the credit message.
    private var streamProvider: InferenceStreamClient.Provider = .ollama
    /// What the running stream needs to be answered again on this Mac if the exclusion gate holds it back.
    private var localRetry: (meetingId: Int64, query: String, history: [CoreChatTurn], routing: CoreRoutingConfig,
                             fallback: (slowStore: CoreMemoryStore, ollamaModel: String))?
    private var subscriptions: [AnyCancellable] = []

    var isBusy: Bool { isPreparing || isRefreshingCredentials || pending != nil }

    init() {
        // Republish the stream's text so the bar redraws, and handle each phase as it is set.
        streaming.objectWillChange.sink { [weak self] in self?.objectWillChange.send() }.store(in: &subscriptions)
        streaming.$phase.dropFirst().sink { [weak self] in self?.handle($0) }.store(in: &subscriptions)
    }

    private func history() -> [CoreChatTurn] {
        exchanges.flatMap { e -> [CoreChatTurn] in
            guard e.errorText == nil, !e.answer.isEmpty else { return [] }
            return [CoreChatTurn(role: .user, text: e.prompt ?? e.question), CoreChatTurn(role: .assistant, text: e.answer)]
        }
    }

    /// Removes a failed exchange and returns its question to ask again.
    func takeForRetry(_ index: Int) -> String? {
        guard !isBusy, exchanges.indices.contains(index) else { return nil }
        return exchanges.remove(at: index).question
    }

    /// `route` nil means no provider can stream; the exchange shows `noRouteMessage`.
    /// `fallback` answers through the governed chain when the streamed provider's budget is spent.
    func submit(
        _ text: String, prompt: String? = nil, meetingId: Int64, store: CoreMemoryStore, routing: CoreRoutingConfig, model: String,
        route: (provider: InferenceStreamClient.Provider, apiKey: String?, baseURLOverride: String?)?, noRouteMessage: String,
        fallback: (slowStore: CoreMemoryStore, ollamaModel: String)? = nil
    ) {
        guard !isBusy else { return }
        self.store = store
        let past = history()
        exchanges.append(MeetingAskExchange(question: text, prompt: prompt))
        let index = exchanges.count - 1
        guard let route else {
            exchanges[index].errorText = noRouteMessage
            return
        }
        isPreparing = true
        let token = UUID()
        prepareToken = token
        CoreMemoryStore.accessQueue.async {
            let prepared = store.prepareMeetingAsk(meetingId: meetingId, query: prompt ?? text, history: past, routing: routing)
            DispatchQueue.main.async { [weak self] in
                guard let self, self.prepareToken == token else {
                    // Stopped (or torn down) while preparing: never stream, release the prepare.
                    if case .some(.success(let data)) = prepared { Self.discard(data.prepareId, store: store) }
                    return
                }
                self.isPreparing = false
                self.prepareToken = nil
                switch prepared {
                case .none:
                    self.exchanges[index].errorText = String(localized: "Couldn't prepare the question. Try again.")
                case .some(.failure(let error)):
                    // A question carrying an excluded client: core's blocking meeting answer keeps it on this Mac,
                    // or refuses when there is no local model.
                    if let fallback, error == .providerFailureBecause(.excludedClient) || error.fallsBackToGovernedAsk(alreadyFellBack: false) {
                        self.answerGoverned(index: index, meetingId: meetingId, query: prompt ?? text, history: past, routing: routing, fallback: fallback)
                    } else {
                        self.show(error, at: index)
                    }
                case .some(.success(let data)):
                    self.exchanges[index].narrowed = data.narrowed
                    self.pending = (data.prepareId, index, model, route.provider)
                    self.localRetry = fallback.map { (meetingId, prompt ?? text, past, routing, $0) }
                    self.streamProvider = route.provider
                    self.streaming.start(prompt: data.prompt, model: model, provider: route.provider, apiKey: route.apiKey, baseURLOverride: route.baseURLOverride)
                }
            }
        }
    }

    private func show(_ error: CoreLLMError, at index: Int) {
        exchanges[index].errorText = error.userFacingMessage
        exchanges[index].opensAIProvidersSettings = error.opensAIProvidersSettings
    }

    /// The streamed provider's budget is spent: answer once through the governed chain, which
    /// skips it. Busy as while preparing, so Stop and teardown make a late answer inert.
    private func answerGoverned(
        index: Int, meetingId: Int64, query: String, history: [CoreChatTurn], routing: CoreRoutingConfig,
        fallback: (slowStore: CoreMemoryStore, ollamaModel: String)
    ) {
        isPreparing = true
        let token = UUID()
        prepareToken = token
        UserModelGate.runOnSlowLane {
            let answered = fallback.slowStore.answerMeetingQuestion(
                meetingId: meetingId, query: query, model: fallback.ollamaModel, history: history, routing: routing)
            DispatchQueue.main.async { [weak self] in
                guard let self, self.prepareToken == token, self.exchanges.indices.contains(index) else { return }
                self.isPreparing = false
                self.prepareToken = nil
                switch answered {
                case .none:
                    self.exchanges[index].errorText = String(localized: "Couldn't prepare the question. Try again.")
                case .some(.failure(let error)):
                    self.show(error, at: index)
                case .some(.success(let answer)):
                    self.exchanges[index].narrowed = answer.narrowed
                    self.exchanges[index].answer = answer.text
                    self.exchanges[index].citations = answer.citations
                    self.exchanges[index].citedSegmentIds = TranscriptCitations.segmentIds(from: answer.citations)
                    self.exchanges[index].finished = true
                }
            }
        }
    }

    nonisolated private static func discard(_ prepareId: String, store: CoreMemoryStore?) {
        CoreMemoryStore.accessQueue.async { store?.discardAsk(prepareId: prepareId) }
    }

    /// Stop. Returns the question to put back in the field when nothing was streaming yet.
    func cancel() -> String? {
        if isPreparing, prepareToken != nil {
            // Nothing is streaming yet: invalidate the prepare and put the question back.
            prepareToken = nil
            isPreparing = false
            if let last = exchanges.last, last.errorText == nil {
                exchanges.removeLast()
                return last.question
            }
        } else {
            streaming.cancel()
        }
        return nil
    }

    /// The owner is done (page closed, live meeting ended): stop the stream, release the
    /// prepare, make a late prepare completion inert, and forget the exchanges.
    func teardown() {
        prepareToken = nil
        isPreparing = false
        streaming.cancel()
        if let pending {
            Self.discard(pending.prepareId, store: store)
            self.pending = nil
        }
        exchanges = []
    }

    /// The answer as a conversation's first exchange, exactly as shown (the question as asked, the answer, its
    /// citations and model); nil unless it is finished with its citations, has an answer, did not fail and was not
    /// continued already, and nil while it cites a provisional live line (a negative id, replaced by the final
    /// transcript), since a saved pointer to one would never resolve. Pure.
    nonisolated static func continuable(_ exchange: MeetingAskExchange) -> AskExchange? {
        guard exchange.finished, !exchange.continued, exchange.errorText == nil, !exchange.answer.isEmpty,
              !exchange.citations.contains(where: { $0.kind == .transcript && $0.id < 0 }) else { return nil }
        return AskExchange(query: exchange.question, answer: exchange.answer, citations: exchange.citations,
                           model: exchange.model, answeredLocally: false, provider: exchange.provider,
                           madeOnThisComputer: AskRunner.madeOnThisComputer(provider: exchange.provider, model: exchange.model, keptLocal: false))
    }

    /// Spec part 4: answer `index` becomes a conversation asking about `meetingId` (no second model call) and
    /// opens, as Today's Continue does. Once per answer; pressed again only when nothing was stored.
    func continueAsConversation(_ index: Int, meetingId: Int64, appState: AppState) {
        guard exchanges.indices.contains(index),
              let exchange = Self.continuable(exchanges[index]) else { return }
        let key = exchanges[index].id
        exchanges[index].continued = true
        AskConversationStore.store(exchange, scope: .meeting(meetingId), appState: appState) { [weak self] id in
            guard let id else {
                // Nothing was stored: Continue can be pressed again (if the answer is still here).
                if let self, let at = self.exchanges.firstIndex(where: { $0.id == key }) { self.exchanges[at].continued = false }
                return
            }
            appState.openConversation(id: id)
        }
    }

    /// Called as `phase` is set (willSet), so the new phase is the argument, not `streaming.phase`.
    func handle(_ phase: StreamingAskViewModel.Phase) {
        guard let pending else { return }
        let store = store
        switch phase {
        case .completed:
            let text = streaming.streamedText
            exchanges[pending.index].answer = text
            let usage = streaming.usage
            let index = pending.index
            // Logged under the model that answered; core notes a substitution for Settings.
            // Hosted providers only: the local helper's stream names "local", not its model.
            let hosted = HostedModelDefaults.hostedProviders.contains(pending.provider.rawValue)
            let answered = hosted ? (streaming.answeredModel ?? pending.model) : pending.model
            exchanges[pending.index].model = answered
            exchanges[pending.index].provider = pending.provider.rawValue
            self.pending = nil
            CoreMemoryStore.accessQueue.async {
                if hosted {
                    store?.noteModelAnswer(provider: pending.provider.rawValue, requested: pending.model, answered: answered)
                }
                let refs = store?.finalizeAsk(
                    prepareId: pending.prepareId, finalText: text, model: answered,
                    inputTokens: Int64(usage.inputTokens ?? -1), outputTokens: Int64(usage.outputTokens ?? -1)) ?? []
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.exchanges.indices.contains(index) else { return }
                    self.exchanges[index].citations = refs
                    self.exchanges[index].citedSegmentIds = TranscriptCitations.segmentIds(from: refs)
                    self.exchanges[index].finished = true
                }
            }
        case .cancelled:
            Self.discard(pending.prepareId, store: store)
            exchanges.remove(at: pending.index)
            self.pending = nil
        case .failed(let message):
            Self.discard(pending.prepareId, store: store)
            exchanges[pending.index].partial = streaming.streamedText
            let retry = localRetry
            localRetry = nil
            if streamProvider == .whimbrel, message.hasPrefix("HTTP 402") {
                // A 402 from Whimbrel's server: the Whimbrel AI credit is used up.
                show(.providerFailureBecause(.creditExhausted), at: pending.index)
            } else if streaming.exclusionRefusal == .excludedClient, streaming.streamedText.isEmpty, let retry {
                // Held back by the exclusion gate, nothing sent: answer it on this Mac instead.
                self.pending = nil
                exchanges[pending.index].partial = ""
                answerGoverned(index: pending.index, meetingId: retry.meetingId, query: retry.query, history: retry.history,
                               routing: retry.routing, fallback: retry.fallback)
                return
            } else if streaming.exclusionRefusal == .excludedClient {
                show(.providerFailureBecause(.excludedClient), at: pending.index)
            } else if streaming.exclusionRefusal == .unreadable {
                show(.providerFailureBecause(.exclusionUnreadable), at: pending.index)
            } else {
                exchanges[pending.index].errorText = String(localized: "Couldn't reach the AI provider. Try again.")
            }
            self.pending = nil
        default:
            break
        }
    }
}

/// The Ask bar pinned to the bottom of a meeting page. Answers come from this meeting's
/// transcript only (`whimbrel_llm_prepare_meeting_ask`), or from its summary, decisions, action
/// items and notes when it has no transcript; each `[n]` becomes a chip that
/// calls `onCite` with the transcript segment id. Not saved: `session` lives as long as its
/// owner (the page visit, or the live meeting), which tears it down.
struct MeetingAskBar: View {
    @EnvironmentObject var appState: AppState
    @ObservedObject var session: MeetingAskSession
    let meeting: CoreMeeting
    let segmentCount: Int
    /// The meeting has a summary, decisions, action items or notes to answer from when it has no transcript.
    var hasWrittenNotes: Bool = false
    /// True during a live meeting: answers come from the transcript so far, and say so.
    var liveContext: Bool = false
    let onCite: (Int64) -> Void

    @State private var question = ""

    private var disabledReason: String? {
        MeetingAskAvailability.disabledReason(
            status: meeting.status, isProcessing: appState.processingMeetingId == meeting.id, segmentCount: segmentCount,
            hasWrittenNotes: hasWrittenNotes)
    }

    private var isBusy: Bool { session.isBusy }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if !session.exchanges.isEmpty { answerPanel }
            if disabledReason == nil {
                HStack(spacing: Spacing.xs) {
                    ForEach(AskPreset.allCases) { preset in
                        Button(preset.label) { submit(preset.label) }
                            .buttonStyle(.whimbrelSecondary).controlSize(.small).disabled(isBusy)
                    }
                }
            }
            HStack(spacing: Spacing.sm) {
                TextField(disabledReason ?? String(localized: "Ask about this meeting"), text: $question)
                    .textFieldStyle(.plain)
                    .disabled(disabledReason != nil || isBusy)
                    .onSubmit(send)
                    .accessibilityIdentifier("meeting-ask-field")
                if isBusy {
                    Button { if let q = session.cancel() { question = q } } label: { Image(systemName: "stop.circle") }.buttonStyle(.plain).help("Stop")
                } else {
                    Button(action: send) { Image(skinRole: .ask) }
                        .buttonStyle(.plain)
                        .foregroundStyle(Color.whimbrelAccentPrimary)
                        .disabled(disabledReason != nil || question.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .padding(Spacing.md)
            .background(Color.whimbrelBackgroundCard)
            .clipShape(RoundedRectangle(cornerRadius: Radius.card))
            .overlay(RoundedRectangle(cornerRadius: Radius.card).stroke(Color.whimbrelBorder))
        }
        .padding(Spacing.md)
        .frame(maxWidth: 760)
        // A question typed in the in-meeting window: the answer shows here, in the main window.
        .onReceive(appState.$liveAskHandoff) { _ in takeHeldQuestion() }
        .onAppear { takeHeldQuestion() }
        .onChange(of: disabledReason) { _, _ in takeHeldQuestion() }
    }

    /// Takes a question held by `AppState` (once), as soon as this bar can send it.
    private func takeHeldQuestion() {
        guard liveContext, disabledReason == nil, let text = appState.takeLiveAsk() else { return }
        submit(text)
    }

    private var answerPanel: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Spacing.md) {
                if liveContext {
                    Text("Based on the transcript so far")
                        .font(.whimbrelBody(.caption))
                        .foregroundStyle(Color.whimbrelTextSecondary)
                }
                ForEach(Array(session.exchanges.enumerated()), id: \.element.id) { index, exchange in
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(exchange.question).font(.whimbrelBody(.callout).bold()).foregroundStyle(Color.whimbrelTextPrimary)
                        if let error = exchange.errorText {
                            if !exchange.partial.isEmpty { AskAnswerText(markdown: exchange.partial) }
                            Text(error).font(.whimbrelBody(.callout)).foregroundStyle(Color.whimbrelError)
                            HStack(spacing: Spacing.xs) {
                                Button("Retry") { retry(index) }
                                    .buttonStyle(.whimbrelSecondary).controlSize(.small).disabled(isBusy)
                                if exchange.opensAIProvidersSettings { OpenAIProvidersSettingsButton() }
                            }
                        } else {
                            AskAnswerText(markdown: session.pending?.index == index ? session.streaming.streamedText : exchange.answer)
                            if session.pending?.index != index, !exchange.answer.isEmpty {
                                HStack(spacing: Spacing.xs) {
                                    Button("Copy") { Self.copy(exchange.answer) }
                                        .help("Copy the answer as Markdown")
                                    Button("Copy as plain text") { Self.copy(AskMarkdown.plainText(exchange.answer)) }
                                    // Not during a live meeting (it would leave the live screen).
                                    if !liveContext {
                                        Button(String(localized: "Continue as a conversation", comment: "Button under an answer in a meeting's Ask: keeps the question and answer as a conversation and opens it.")) {
                                            session.continueAsConversation(index, meetingId: meeting.id, appState: appState)
                                        }
                                        .disabled(MeetingAskSession.continuable(exchange) == nil)
                                    }
                                }
                                .buttonStyle(.whimbrelSecondary).controlSize(.small)
                            }
                        }
                        if exchange.narrowed {
                            Text("Answered from the most relevant parts of a long transcript.")
                                .font(.whimbrelBody(.caption)).foregroundStyle(Color.whimbrelTextSecondary)
                        }
                        if !exchange.citedSegmentIds.isEmpty {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: Spacing.xs) {
                                    ForEach(Array(exchange.citedSegmentIds.enumerated()), id: \.offset) { n, id in
                                        Button { onCite(id) } label: { Text("Transcript \(n + 1)") }
                                            .buttonStyle(.whimbrelSecondary).controlSize(.small)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        .frame(maxHeight: 280)
        .padding(Spacing.md)
        .background(Color.whimbrelBackgroundCard)
        .clipShape(RoundedRectangle(cornerRadius: Radius.card))
        .overlay(RoundedRectangle(cornerRadius: Radius.card).stroke(Color.whimbrelBorder))
    }

    private static func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    private func send() {
        let text = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !isBusy, disabledReason == nil else { return }
        question = ""
        submit(text)
    }

    private func retry(_ index: Int) {
        guard disabledReason == nil, let text = session.takeForRetry(index) else { return }
        submit(text)
    }

    private func submit(_ text: String) {
        // Whimbrel AI needs a live sync ID token: refresh it first when 5 minutes or less are
        // left. The session is busy meanwhile, so a second send is ignored.
        let syncState = appState.syncState
        if appState.routing.preferredProvider == .whimbrel, syncState.whimbrelCredentialsNeedRefresh {
            guard !session.isBusy else { return }
            session.isRefreshingCredentials = true
            Task { @MainActor in
                await syncState.refreshWhimbrelCredentials()
                session.isRefreshingCredentials = false
                submitNow(text)
            }
            return
        }
        submitNow(text)
    }

    private func submitNow(_ text: String) {
        guard let store = appState.coreStore else { return }
        let defaults = appState.routing.defaultSelection()
        // The user's own server answers only when it is set up, and on this Mac in Local-only mode; else Ollama does.
        let provider: RoutingSettings.Provider = defaults.provider == .custom && !appState.routing.customAnswers ? .ollama : defaults.provider
        let model = provider == .ollama ? defaults.ollamaModel : defaults.hostedModel
        let routing = appState.routing.routingConfig(
            preferredProvider: provider, preferredModel: model,
            customInstructions: appState.promptLibrary.instructions[.ask] ?? "")
        // Local-only mode never streams to a hosted provider; a hosted route with no key
        // cannot stream either, so it reports an error rather than silently going local.
        let route: (provider: InferenceStreamClient.Provider, apiKey: String?, baseURLOverride: String?)? = {
            let hosted = { (p: InferenceStreamClient.Provider, k: KeychainService.Provider) -> (InferenceStreamClient.Provider, String?, String?)? in
                guard !appState.routing.localOnlyMode, let key = KeychainService.load(for: k), !key.isEmpty else { return nil }
                return (p, key, nil)
            }
            switch provider {
            case .ollama: return (LocalModel.replacesOllama(appState.routing) ? .local : .ollama, nil, nil)
            case .custom:
                let key = KeychainService.load(for: .customServer).flatMap { $0.isEmpty ? nil : $0 }
                return (appState.routing.customIsLocal ? .customLocal : .custom, key, appState.routing.customBaseUrl.trimmingCharacters(in: .whitespaces))
            // The ID token rides `apiKey` and the device key `baseURLOverride`.
            case .whimbrel:
                guard !appState.routing.localOnlyMode, let credentials = appState.syncState.whimbrelCredentials else { return nil }
                return (.whimbrel, credentials.idToken, credentials.deviceKey)
            case .google: return hosted(.google, .google)
            case .anthropic: return hosted(.anthropic, .anthropic)
            case .openai: return hosted(.openai, .openai)
            case .openrouter: return model.isEmpty ? nil : hosted(.openrouter, .openrouter)
            }
        }()
        let noRouteMessage = appState.routing.localOnlyMode
            ? String(localized: "Local-only mode is on, so Ask can't use a hosted model. Choose a local model in Settings.")
            : provider == .whimbrel
            ? String(localized: "Sign in to sync to use Whimbrel AI")
            : String(localized: "No API key is set for the selected provider. Choose a local model or add a key in Settings.")
        let preset = AskPreset.matching(text)
        session.submit(preset?.label ?? text, prompt: preset?.prompt, meetingId: meeting.id, store: store, routing: routing, model: model, route: route, noRouteMessage: noRouteMessage,
            fallback: appState.slowStore.map { ($0, defaults.ollamaModel) })
    }
}
