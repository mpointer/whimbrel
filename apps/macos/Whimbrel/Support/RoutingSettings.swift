import Foundation

/// Sub-project 2: default LLM provider/model, spend caps, and local-only mode —
/// persisted in `UserDefaults` (matching `RetentionSettings`'s pattern). API keys
/// themselves live in the Keychain via `KeychainService`, never here — this class only
/// tracks whether a key is present, not its value.
@MainActor
final class RoutingSettings: ObservableObject {
    enum Provider: String, CaseIterable, Identifiable {
        case ollama
        case anthropic
        case openai
        case google
        /// One key, any model on OpenRouter's catalogue (free ones included).
        case openrouter
        /// Whimbrel AI: Anthropic models through Whimbrel's server, paid from prepaid
        /// credit. Signs in with the sync account, so it has no key of its own.
        case whimbrel
        /// The user's own OpenAI-compatible server (issue 1480). A choice of this Mac only: it is never synced.
        case custom
        var id: String { rawValue }

        /// The providers a per-conversation picker and the classic settings offer. The custom server has no model list
        /// to pick from there; it is chosen in Settings, AI, Providers.
        static var pickable: [Provider] { allCases.filter { $0 != .custom } }

        var displayName: String {
            switch self {
            case .ollama: return "Ollama"
            case .anthropic: return "Anthropic"
            case .openai: return "OpenAI"
            case .google: return "Google"
            case .openrouter: return "OpenRouter"
            case .whimbrel: return "Whimbrel AI"
            case .custom: return String(localized: "Custom server")
            }
        }

        /// The Keychain item for a hosted provider's key; nil for Ollama.
        var keychain: KeychainService.Provider? {
            switch self {
            case .ollama: return nil
            case .anthropic: return .anthropic
            case .openai: return .openai
            case .google: return .google
            case .openrouter: return .openrouter
            case .whimbrel: return nil
            // Its key is its own Keychain item, saved from its card.
            case .custom: return nil
            }
        }
    }

    /// Mirrors `core/llm::DEFAULT_USER_DAILY_CAP_CENTS` (core/llm/src/ledger.rs) — kept
    /// here since Swift has no visibility into that Rust constant across the FFI
    /// boundary. Used by the Ask-chat usage-today line (LB0-5) to show the effective
    /// cap when `userDailyCapCents` is unset (`nil`); must be updated if the Rust
    /// default ever changes.
    static let defaultUserDailyCapCents: Int64 = 200

    private static let preferredProviderKey = "com.mpointer.kestrel.routingPreferredProvider"
    private static let ollamaDefaultModelKey = "com.mpointer.kestrel.routingOllamaDefaultModel"
    private static let anthropicDefaultModelKey = "com.mpointer.kestrel.routingAnthropicDefaultModel"
    private static let openaiDefaultModelKey = "com.mpointer.kestrel.routingOpenAIDefaultModel"
    private static let googleDefaultModelKey = "com.mpointer.kestrel.routingGoogleDefaultModel"
    private static let openrouterDefaultModelKey = "com.mpointer.kestrel.routingOpenRouterDefaultModel"
    private static let whimbrelDefaultModelKey = "com.mpointer.kestrel.routingWhimbrelDefaultModel"
    private static let openrouterPricesKey = "com.mpointer.kestrel.routingOpenRouterPrices"
    private static let userDailyCapCentsKey = "com.mpointer.kestrel.routingUserDailyCapCents"
    private static let globalDailyCapCentsKey = "com.mpointer.kestrel.routingGlobalDailyCapCents"
    private static let localOnlyModeKey = "com.mpointer.kestrel.routingLocalOnlyMode"
    private static let cheapFirstKey = "com.mpointer.kestrel.routingCheapFirst"
    private static let useLocalModelKey = "com.mpointer.kestrel.routingUseLocalModel"
    private static let googleAiBillingConfirmedKey = "com.mpointer.kestrel.routingGoogleAiBillingConfirmed"
    private static let remoteOllamaGoogleDataKey = "com.mpointer.kestrel.routingRemoteOllamaGoogleData"
    private static let lanServerIsLocalKey = "routingLanServerIsLocal"
    private static let customPromptInstructionsKey = "com.mpointer.kestrel.summaryCustomPromptInstructions"
    private static let monthlyBudgetCentsKey = "com.mpointer.kestrel.routingMonthlyBudgetCents"

    /// The providers a monthly budget applies to (core's paid `Provider::as_str` ids).
    nonisolated static let budgetProviders = ["anthropic", "openai", "google", "openrouter"]
    nonisolated static func budgetFieldKey(_ provider: String) -> String { "budget.monthlyCents.\(provider)" }

    /// The provider requests go to first. `.custom` is this Mac's own choice: it is kept in its own switch
    /// (`routing.customPreferred` on Windows), and the stored, synced provider keeps the one picked before, so the
    /// other devices keep theirs.
    @Published var preferredProvider: Provider {
        didSet {
            UserDefaults.standard.set(preferredProvider == .custom, forKey: Self.customPreferredKey)
            guard preferredProvider != .custom else { return }
            UserDefaults.standard.set(preferredProvider.rawValue, forKey: Self.preferredProviderKey)
            SettingsFieldTimestamps.touch("routing.preferredProvider")
        }
    }

    /// The provider requests really go to first: Ollama while the custom server is chosen but not set up.
    var effectiveProvider: Provider { preferredProvider == .custom && !customSetUp ? .ollama : preferredProvider }

    /// Whether a routine that runs now may use the model on this Mac, which serves one request at a time: Ollama is
    /// what really answers (also while a custom server is chosen but not set up), or Local-only mode is on.
    var routinesMayUseLocalModel: Bool { effectiveProvider == .ollama || localOnlyMode }

    /// The provider that syncs: the stored one, never `.custom`.
    var sharedProvider: Provider { Self.storedSharedProvider() }

    nonisolated static func storedSharedProvider(_ defaults: UserDefaults = .standard) -> Provider {
        defaults.string(forKey: preferredProviderKey).flatMap(Provider.init(rawValue:)).flatMap { $0 == .custom ? nil : $0 } ?? .ollama
    }

    /// A provider pulled from another device. "custom" from there means nothing here. While this Mac prefers its own
    /// server, the pulled provider is stored for later and the server stays preferred. False when nothing was taken.
    @discardableResult
    func applyShared(provider: Provider) -> Bool {
        guard provider != .custom else { return false }
        if preferredProvider == .custom {
            UserDefaults.standard.set(provider.rawValue, forKey: Self.preferredProviderKey)
        } else {
            preferredProvider = provider
        }
        return true
    }

    // MARK: The user's own server (issue 1480). Address, model, context window and key stay on this Mac.

    private static let customPreferredKey = "com.mpointer.kestrel.routingCustomPreferred"
    private static let customBaseUrlKey = "com.mpointer.kestrel.routingCustomBaseUrl"
    private static let customModelKey = "com.mpointer.kestrel.routingCustomModel"
    private static let customContextTokensKey = "com.mpointer.kestrel.routingCustomContextTokens"

    @Published var customBaseUrl: String {
        didSet { UserDefaults.standard.set(customBaseUrl.isEmpty ? nil : customBaseUrl, forKey: Self.customBaseUrlKey) }
    }
    @Published var customModel: String {
        didSet { UserDefaults.standard.set(customModel.isEmpty ? nil : customModel, forKey: Self.customModelKey) }
    }
    /// The context window the user typed, in tokens; nil for none (the server's own figure is used then).
    @Published var customContextTokens: Int? {
        didSet { UserDefaults.standard.set(customContextTokens.flatMap { $0 > 0 ? $0 : nil }, forKey: Self.customContextTokensKey) }
    }
    /// Counts key saves and removals, so a screen that shows "saved" draws again.
    @Published private(set) var customServerKeyChanges = 0

    var hasCustomServerKey: Bool { KeychainService.exists(for: .customServer) }

    func saveCustomServerKey(_ key: String) -> Bool {
        let trimmed = Self.trimmed(key)
        guard !trimmed.isEmpty, KeychainService.save(trimmed, for: .customServer) else { return false }
        customServerKeyChanges += 1
        return true
    }

    func clearCustomServerKey() {
        KeychainService.delete(for: .customServer)
        customServerKeyChanges += 1
    }

    /// What core says about the address and model as they are now. Never blocks: a name is looked up off the main
    /// thread, and the views are told when the answer arrives.
    var customPlace: CoreCustomServerPlace {
        let (address, model) = (customBaseUrl, customModel)
        lookUpCustomServer(address: address, model: model)
        return CoreCustomServerPlace.of(address: address, model: model)
    }
    private var customLookup: (key: String, at: Date)?
    private func lookUpCustomServer(address: String, model: String) {
        let key = "\(address)\n\(model)\n\(lanServerIsLocal)"
        if let last = customLookup, last.key == key, Date().timeIntervalSince(last.at) < 60 { return }
        guard CoreCustomServerPlace.needsLookUp(address: address, model: model) else { return }
        customLookup = (key, Date())
        Task.detached { [weak self] in
            // The field stores each keystroke: look up only the address the person stopped on.
            try? await Task.sleep(for: .milliseconds(600))
            guard await self?.customLookup?.key == key else { return }
            let before = CoreCustomServerPlace.of(address: address, model: model)
            guard CoreCustomServerPlace.lookUp(address: address, model: model) != before else { return }
            await MainActor.run { self?.objectWillChange.send() }
        }
    }
    /// An address core accepts and a model: without both, requests go to Ollama.
    var customSetUp: Bool { !customModel.trimmingCharacters(in: .whitespaces).isEmpty && customPlace.usable }
    /// Set up and counted as local: what Local-only mode and excluded clients allow.
    var customIsLocal: Bool { !customModel.trimmingCharacters(in: .whitespaces).isEmpty && customPlace.local }
    /// Local, and on this Mac itself: what a screen may call "on this Mac".
    var customOnThisMac: Bool { customIsLocal && customPlace.thisComputer }
    /// Local, but on another computer on the person's network or Tailscale.
    var customOnOwnNetwork: Bool { customIsLocal && !customPlace.thisComputer }
    /// The custom server is the chosen provider, set up, and not on this Mac: text leaves this Mac for it.
    var customServerElsewhereInUse: Bool { preferredProvider == .custom && customSetUp && !customOnThisMac }

    /// Whether a request goes to the custom server right now: it is the choice, it is set up, and it counts as local
    /// when Local-only mode is on. Otherwise Ollama answers.
    var customAnswers: Bool { preferredProvider == .custom && customSetUp && (!localOnlyMode || customIsLocal) }

    /// The context window box: a whole number of tokens is a setting, empty or zero is none (`.some(nil)`), and anything
    /// else is not stored (`nil`). Core keeps it in a u32.
    nonisolated static func contextTokens(from text: String) -> Int?? {
        let v = text.trimmingCharacters(in: .whitespaces)
        if v.isEmpty || v.allSatisfy({ $0 == "0" }) { return .some(nil) }
        guard v.allSatisfy({ $0.isASCII && $0.isNumber }), let n = Int(v), n <= 4_294_967_295 else { return nil }
        return .some(n)
    }
    /// Each provider gets its own persisted default model — a single shared field would
    /// mean picking a default Anthropic model overwrites the remembered Ollama default
    /// (and vice versa) the moment the default provider switches.
    /// The Ollama model as stored (else the built-in default): what syncs, never the stand-in.
    @Published var storedOllamaModel: String {
        didSet {
            UserDefaults.standard.set(storedOllamaModel, forKey: Self.ollamaDefaultModelKey)
            SettingsFieldTimestamps.touch("routing.ollamaDefaultModel")
        }
    }
    static let builtInOllamaModel = "gemma4:12b"
    /// The Ollama model every call uses: the stored one when it's installed (or the list
    /// can't be read), else the first installed model (core's `installed_ollama_choice`,
    /// Windows' first support case). Unlike Windows, a model the user chose gives way too
    /// (Mike, PR #581), with a warning in Settings (`ollamaMissingChoice`), so `userChose` is
    /// always false here. The stand-in lives in memory only: the stored model syncs, and
    /// another Mac may have other models. Setting it is the user's pick, and is saved.
    var ollamaDefaultModel: String {
        get {
            let stored = storedOllamaModel.trimmingCharacters(in: .whitespacesAndNewlines)
            return CoreMemoryStore.installedOllamaChoice(configured: stored, userChose: false, installed: ollamaModels) ?? storedOllamaModel
        }
        set { storedOllamaModel = newValue }
    }

    /// The model the user chose and the installed one used meanwhile, when the chosen one
    /// isn't installed. Nil for the built-in default (nobody chose it) or when nothing
    /// stands in.
    var ollamaMissingChoice: (chosen: String, using: String)? {
        let stored = storedOllamaModel.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !stored.isEmpty, stored != Self.builtInOllamaModel else { return nil }
        let using = ollamaDefaultModel
        return using == storedOllamaModel ? nil : (stored, using)
    }
    @Published var anthropicDefaultModel: String {
        didSet {
            guard !isResolvingDefaults else { return }
            if anthropicDefaultModel != oldValue { hostedModelChosen?("anthropic") }
            UserDefaults.standard.set(anthropicDefaultModel, forKey: Self.anthropicDefaultModelKey)
            SettingsFieldTimestamps.touch("routing.anthropicDefaultModel")
        }
    }
    @Published var openaiDefaultModel: String {
        didSet {
            guard !isResolvingDefaults else { return }
            if openaiDefaultModel != oldValue { hostedModelChosen?("openai") }
            UserDefaults.standard.set(openaiDefaultModel, forKey: Self.openaiDefaultModelKey)
            SettingsFieldTimestamps.touch("routing.openaiDefaultModel")
        }
    }
    @Published var googleDefaultModel: String {
        didSet {
            guard !isResolvingDefaults else { return }
            if googleDefaultModel != oldValue { hostedModelChosen?("google") }
            UserDefaults.standard.set(googleDefaultModel, forKey: Self.googleDefaultModelKey)
            SettingsFieldTimestamps.touch("routing.googleDefaultModel")
        }
    }
    /// True while `resolveHostedDefaults()` writes the three hosted models, so their
    /// didSets neither store nor sync a default the user never chose.
    private var isResolvingDefaults = false
    /// Called with a core provider id when the user (or a synced setting) changes that
    /// provider's model; AppState drops core's "isn't available" note for it.
    var hostedModelChosen: ((String) -> Void)?
    /// Chosen hosted models their provider said it doesn't have (core's notes), for the
    /// "isn't available" line in Settings → AI Providers.
    @Published var modelUnavailableNotes: [ModelUnavailableNote] = []

    /// Core's note for `provider` while its chosen model is still the missing one.
    func unavailableNote(for provider: Provider) -> ModelUnavailableNote? {
        let model: String
        switch provider {
        case .anthropic: model = anthropicDefaultModel
        case .openai: model = openaiDefaultModel
        case .google: model = googleDefaultModel
        default: return nil
        }
        return modelUnavailableNotes.first { $0.provider == provider.rawValue && $0.model == model }
    }

    /// The provider's model from the stored value: the stored one when the user chose it,
    /// else core's current default (`api::model_defaults`; an earlier default counts as
    /// never chosen).
    nonisolated static func resolvedModel(_ provider: String, defaultsKey: String) -> String {
        HostedModelDefaults.resolve(provider: provider, stored: UserDefaults.standard.string(forKey: defaultsKey))
    }

    /// Re-reads the three hosted models against the defaults now in force, without storing
    /// or syncing them. AppState calls it once the store has loaded the cached defaults
    /// file, and after each daily refresh.
    func resolveHostedDefaults() {
        isResolvingDefaults = true
        defer { isResolvingDefaults = false }
        let anthropic = Self.resolvedModel("anthropic", defaultsKey: Self.anthropicDefaultModelKey)
        let openai = Self.resolvedModel("openai", defaultsKey: Self.openaiDefaultModelKey)
        let google = Self.resolvedModel("google", defaultsKey: Self.googleDefaultModelKey)
        if anthropicDefaultModel != anthropic { anthropicDefaultModel = anthropic }
        if openaiDefaultModel != openai { openaiDefaultModel = openai }
        if googleDefaultModel != google { googleDefaultModel = google }
    }

    /// `models` with `current` first when the provider's list doesn't name it (aliases
    /// such as `gemini-flash-latest` may be missing), so a picker never swaps the
    /// default for another model.
    nonisolated static func including(_ current: String, in models: [String]) -> [String] {
        guard !models.isEmpty, !current.isEmpty, !models.contains(current) else { return models }
        return [current] + models
    }

    /// The user's OpenRouter pick, also the model light tasks use there. Empty until
    /// picked: core then leaves OpenRouter out of every chain, because their catalogue
    /// changes weekly and there is no fallback model to substitute.
    @Published var openrouterDefaultModel: String {
        didSet {
            UserDefaults.standard.set(openrouterDefaultModel, forKey: Self.openrouterDefaultModelKey)
            SettingsFieldTimestamps.touch("routing.openrouterDefaultModel")
        }
    }
    /// The Whimbrel AI pick, from Anthropic's model list. Device-local (not synced).
    @Published var whimbrelDefaultModel: String {
        didSet { UserDefaults.standard.set(whimbrelDefaultModel, forKey: Self.whimbrelDefaultModelKey) }
    }
    /// Models Whimbrel AI offers when the server's list (`POST /v1/ai/models`) can't be
    /// read: offline, signed out, or a server that predates it. Only ids Whimbrel's server
    /// prices; it answers any other id with 400 unknown_model, so Anthropic's live list is
    /// never used here. Keep in step with `AI_PRICES` in server/src/aiProxy.ts.
    nonisolated static let whimbrelModels = [
        "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-fable-5-2",
        "claude-haiku-4-5", "claude-haiku-4-5-20251001", "claude-sonnet-4-6", "claude-sonnet-5",
        "claude-opus-4-6", "claude-opus-4-7", "claude-opus-4-8", "claude-opus-5",
        "claude-fable-5", "claude-fable-5-1",
    ]
    /// The Whimbrel AI model used until the user picks one.
    nonisolated static let whimbrelDefault = "claude-sonnet-5-5"
    /// The model a Whimbrel AI pick snaps to when it isn't in `options`: the default when
    /// offered, else the first option.
    nonisolated static func whimbrelFallback(in options: [String]) -> String {
        options.contains(whimbrelDefault) ? whimbrelDefault : options.first ?? whimbrelDefault
    }
    /// The server's list of Whimbrel AI models (`SyncState.fetchAIModels`), wired by `AppState`.
    var whimbrelModelsFetcher: (() async throws -> [String])?
    /// What the Whimbrel AI pickers offer: the server's list once read, else the built-in one.
    var whimbrelModelOptions: [String] {
        fetchedWhimbrelModels.isEmpty ? Self.whimbrelModels : fetchedWhimbrelModels
    }
    /// The sync account's ID token and this device's key (`SyncState.whimbrelCredentials`),
    /// wired by `AppState`. Read synchronously by `routingConfig`; nil when not signed in.
    var whimbrelCredentialsProvider: () -> (idToken: String, deviceKey: String)? = { nil }
    /// Cents per 1K input and output tokens per OpenRouter model id, cached from the
    /// catalogue when the key was last checked; core prices calls from it.
    @Published var openrouterPrices: [String: CoreRoutingConfig.Price] {
        didSet {
            let data = try? JSONEncoder().encode(openrouterPrices)
            UserDefaults.standard.set(data, forKey: Self.openrouterPricesKey)
        }
    }
    /// The current default provider's own model string — convenience read-only
    /// accessor; set the provider-specific `xDefaultModel` property directly to change it.
    var preferredModel: String {
        switch preferredProvider {
        case .ollama: return ollamaDefaultModel
        case .anthropic: return anthropicDefaultModel
        case .openai: return openaiDefaultModel
        case .google: return googleDefaultModel
        case .openrouter: return openrouterDefaultModel
        case .whimbrel: return whimbrelDefaultModel
        // Not set up: Ollama answers, with its model.
        case .custom: return customSetUp ? customModel.trimmingCharacters(in: .whitespaces) : ollamaDefaultModel
        }
    }
    /// `nil` means "never set — use the conservative built-in default"
    /// (`core/llm::SpendCapConfig`'s existing `Option<i64>` semantics); `Some(0)` is the
    /// distinct, meaningful "explicit opt-out" value. `UserDefaults.object(forKey:)`
    /// returns nil when the key was never set, unlike `integer(forKey:)`'s
    /// type-coercing 0 default — matching `RetentionSettings`'s own nil-vs-zero note,
    /// but as an actual `Int?` here (rather than a separate boolean flag), since 0
    /// itself is a meaningful cap value, not just a placeholder for "forever."
    @Published var userDailyCapCents: Int? {
        didSet {
            if let userDailyCapCents {
                UserDefaults.standard.set(userDailyCapCents, forKey: Self.userDailyCapCentsKey)
            } else {
                UserDefaults.standard.removeObject(forKey: Self.userDailyCapCentsKey)
            }
            SettingsFieldTimestamps.touch("routing.userDailyCapCents")
        }
    }
    /// Monthly budget in cents per paid provider, only those that have one
    /// (docs/superpowers/specs/2026-11-05-provider-budgets-design.md). Synced per provider as
    /// `budget.monthlyCents.<provider>`; every change reaches core through `onBudgetsChanged`.
    @Published private(set) var monthlyBudgetCents: [String: Int] {
        didSet {
            guard monthlyBudgetCents != oldValue else { return }
            UserDefaults.standard.set(monthlyBudgetCents, forKey: Self.monthlyBudgetCentsKey)
            // Only the changed keys: a pulled value must not re-stamp the others as local edits.
            for provider in Self.budgetProviders where monthlyBudgetCents[provider] != oldValue[provider] {
                SettingsFieldTimestamps.touch(Self.budgetFieldKey(provider))
            }
            onBudgetsChanged?(allBudgets)
        }
    }
    /// $1,000,000, the most a budget can be (core clamps to the same).
    nonisolated static let maxBudgetCents = 100_000_000
    /// Sets one provider's budget, at most `maxBudgetCents`; nil or 0 removes it.
    func setBudget(_ provider: String, cents: Int?) {
        monthlyBudgetCents[provider] = cents.flatMap { $0 > 0 ? min($0, Self.maxBudgetCents) : nil }
    }
    /// The budget field's dollars as cents: nil for none, zero or less, or not a number;
    /// at most `maxBudgetCents`. Never traps on a huge or infinite entry.
    nonisolated static func budgetCents(dollars: Double?) -> Int? {
        guard let dollars, dollars.isFinite, dollars > 0 else { return nil }
        return Int((min(dollars, Double(maxBudgetCents) / 100) * 100).rounded())
    }
    /// Pushes the budgets to core; set by `AppState`, which also calls it at launch.
    var onBudgetsChanged: (([String: Int]) -> Void)?
    /// Every paid provider's budget, 0 for none: what core's `set_provider_budgets` replaces.
    var allBudgets: [String: Int] {
        Dictionary(uniqueKeysWithValues: Self.budgetProviders.map { ($0, monthlyBudgetCents[$0] ?? 0) })
    }

    /// The budget fields settings sync pushes: cents, or "" for none.
    func budgetSyncValues() -> [(key: String, value: String)] {
        Self.budgetProviders.map { (Self.budgetFieldKey($0), monthlyBudgetCents[$0].map(String.init) ?? "") }
    }

    /// Applies one pulled budget field; false for another key or a value that does not parse.
    func applyBudget(fieldKey: String, value: String) -> Bool {
        guard let provider = Self.budgetProviders.first(where: { Self.budgetFieldKey($0) == fieldKey }) else { return false }
        if value.isEmpty {
            setBudget(provider, cents: nil)
        } else {
            guard let cents = Int(value), cents >= 0 else { return false }
            setBudget(provider, cents: cents)
        }
        return true
    }

    @Published var globalDailyCapCents: Int? {
        didSet {
            if let globalDailyCapCents {
                UserDefaults.standard.set(globalDailyCapCents, forKey: Self.globalDailyCapCentsKey)
            } else {
                UserDefaults.standard.removeObject(forKey: Self.globalDailyCapCentsKey)
            }
            SettingsFieldTimestamps.touch("routing.globalDailyCapCents")
        }
    }
    @Published var localOnlyMode: Bool {
        didSet {
            UserDefaults.standard.set(localOnlyMode, forKey: Self.localOnlyModeKey)
            SettingsFieldTimestamps.touch("routing.localOnlyMode")
        }
    }
    /// Light tasks (titles, topic names, profile suggestions) use the cheapest model the
    /// user has. On by default, matching core
    /// (docs/superpowers/specs/2026-10-29-cheap-first-routing-and-key-on-ramp-design.md).
    @Published var cheapFirst: Bool {
        didSet {
            UserDefaults.standard.set(cheapFirst, forKey: Self.cheapFirstKey)
            SettingsFieldTimestamps.touch("routing.cheapFirst")
        }
    }
    /// Whether a background job that only ever calls Ollama (thread and episode summaries) may
    /// run: "Use local model" on, or Local-only mode (which always uses the local model). Off,
    /// the job waits; it never falls back to a hosted model. Same rule as Windows.
    nonisolated static func localSummariesAllowed(useLocalModel: Bool, localOnlyMode: Bool) -> Bool {
        useLocalModel || localOnlyMode
    }

    /// Whether Ollama is a link in the chain at all. Off saves a refused connection on
    /// every call for a Mac without Ollama; ignored in local-only mode. On by default.
    @Published var useLocalModel: Bool {
        didSet {
            UserDefaults.standard.set(useLocalModel, forKey: Self.useLocalModelKey)
            SettingsFieldTimestamps.touch("routing.useLocalModel")
        }
    }
    /// Google "Limited Use" (core/api routing::LimitedUseSettings): the user says their
    /// Google AI Studio key's project has billing on, so Gemini may receive Gmail and
    /// Calendar text (Google may train on the free tier). Off by default; this Mac only.
    @Published var googleAiBillingConfirmed: Bool {
        didSet {
            UserDefaults.standard.set(googleAiBillingConfirmed, forKey: Self.googleAiBillingConfirmedKey)
        }
    }
    /// Google "Limited Use": a cloud Ollama model or an Ollama on another computer may
    /// receive Gmail and Calendar text. Off by default; this Mac only.
    @Published var remoteOllamaGoogleData: Bool {
        didSet {
            UserDefaults.standard.set(remoteOllamaGoogleData, forKey: Self.remoteOllamaGoogleDataKey)
        }
    }
    /// A model server on the person's own network or Tailscale counts as local, so Local-only mode and excluded
    /// clients allow it. On until turned off; this Mac only.
    @Published var lanServerIsLocal: Bool {
        didSet {
            UserDefaults.standard.set(lanServerIsLocal, forKey: Self.lanServerIsLocalKey)
            whimbrel_set_lan_server_is_local(lanServerIsLocal)
        }
    }
    /// FR-NOTES-1: a global standing-rules text folded into every chat, daily-digest,
    /// and meeting-summary prompt (core/llm's answer_with_citations,
    /// generate_daily_digest/generate_daily_digest_from_context, and
    /// summarize_whole_transcript/summarize_chunk/reduce_chunk_summaries) — see
    /// docs/superpowers/specs/2026-08-17-custom-instructions-everywhere-design.md.
    /// Originally scoped to meeting summaries only (see
    /// docs/superpowers/specs/2026-08-06-custom-meeting-summary-prompt-design.md);
    /// widened to apply everywhere as of that later spec. Empty string (the default)
    /// is a no-op on the Rust side — the built prompt is byte-identical to before this
    /// setting existed. Existing users who had set meeting-specific instructions will
    /// now see the same text also shape chat answers and daily digests.
    @Published var customPromptInstructions: String {
        didSet {
            UserDefaults.standard.set(customPromptInstructions, forKey: Self.customPromptInstructionsKey)
            SettingsFieldTimestamps.touch("summary.customPromptInstructions")
        }
    }

    private static let anthropicKeySyncEnabledKey = "com.mpointer.kestrel.apiKeyAnthropicSyncEnabled"
    private static let openaiKeySyncEnabledKey = "com.mpointer.kestrel.apiKeyOpenAISyncEnabled"
    private static let googleKeySyncEnabledKey = "com.mpointer.kestrel.apiKeyGoogleSyncEnabled"
    private static let openrouterKeySyncEnabledKey = "com.mpointer.kestrel.apiKeyOpenRouterSyncEnabled"

    /// Off by default (docs/superpowers/specs/2026-07-30-sync-data-layer-design.md):
    /// the Anthropic key value only ever crosses sync while this is true.
    /// Turning it off pushes a tombstone that deletes any previously-synced
    /// value from every other device.
    @Published var anthropicKeySyncEnabled: Bool {
        didSet {
            UserDefaults.standard.set(anthropicKeySyncEnabled, forKey: Self.anthropicKeySyncEnabledKey)
            SettingsFieldTimestamps.touch("apiKey.anthropic.syncEnabled")
        }
    }
    @Published var openaiKeySyncEnabled: Bool {
        didSet {
            UserDefaults.standard.set(openaiKeySyncEnabled, forKey: Self.openaiKeySyncEnabledKey)
            SettingsFieldTimestamps.touch("apiKey.openai.syncEnabled")
        }
    }
    @Published var googleKeySyncEnabled: Bool {
        didSet {
            UserDefaults.standard.set(googleKeySyncEnabled, forKey: Self.googleKeySyncEnabledKey)
            SettingsFieldTimestamps.touch("apiKey.google.syncEnabled")
        }
    }
    @Published var openrouterKeySyncEnabled: Bool {
        didSet {
            UserDefaults.standard.set(openrouterKeySyncEnabled, forKey: Self.openrouterKeySyncEnabledKey)
            SettingsFieldTimestamps.touch("apiKey.openrouter.syncEnabled")
        }
    }

    /// Live-fetched from Anthropic's/OpenAI's own model-listing APIs, and from Ollama's
    /// local `/api/tags` (`HostedModelsService`) rather than hardcoded — model lineups
    /// change too often to pin in source. Empty until a successful fetch; not persisted,
    /// since a stale cached list would defeat the point of fetching live in the first
    /// place. Ollama needs no API key (it's a local, unauthenticated server), so its
    /// list is fetched unconditionally rather than gated on a saved key.
    @Published var ollamaModels: [String] = []
    @Published var anthropicModels: [String] = []
    @Published var openaiModels: [String] = []
    @Published var googleModels: [String] = []
    @Published var openrouterModels: [String] = []
    @Published var isLoadingOllamaModels = false
    @Published var isLoadingAnthropicModels = false
    @Published var isLoadingOpenAIModels = false
    @Published var isLoadingGoogleModels = false
    @Published var isLoadingOpenRouterModels = false
    @Published var ollamaModelsError: String?
    @Published var anthropicModelsError: String?
    @Published var openaiModelsError: String?
    @Published var googleModelsError: String?
    @Published var openrouterModelsError: String?
    /// Whimbrel AI's list from its server; empty until read, and then `whimbrelModelOptions`
    /// falls back to the built-in `whimbrelModels`.
    @Published var fetchedWhimbrelModels: [String] = []
    @Published var isLoadingWhimbrelModels = false
    @Published var whimbrelModelsError: String?

    init() {
        let defaults = UserDefaults.standard
        preferredProvider = defaults.bool(forKey: Self.customPreferredKey) ? .custom : Self.storedSharedProvider(defaults)
        customBaseUrl = defaults.string(forKey: Self.customBaseUrlKey) ?? ""
        customModel = defaults.string(forKey: Self.customModelKey) ?? ""
        customContextTokens = (defaults.object(forKey: Self.customContextTokensKey) as? Int).flatMap { $0 > 0 ? $0 : nil }
        storedOllamaModel = defaults.string(forKey: Self.ollamaDefaultModelKey) ?? Self.builtInOllamaModel
        // Never empty (an empty model is a 400) and never a literal: core resolves the
        // stored value against its defaults (built-in until the store opens; AppState
        // then calls resolveHostedDefaults()). A stored old default reads as never chosen.
        anthropicDefaultModel = Self.resolvedModel("anthropic", defaultsKey: Self.anthropicDefaultModelKey)
        openaiDefaultModel = Self.resolvedModel("openai", defaultsKey: Self.openaiDefaultModelKey)
        googleDefaultModel = Self.resolvedModel("google", defaultsKey: Self.googleDefaultModelKey)
        openrouterDefaultModel = defaults.string(forKey: Self.openrouterDefaultModelKey) ?? ""
        whimbrelDefaultModel = defaults.string(forKey: Self.whimbrelDefaultModelKey) ?? Self.whimbrelDefault
        openrouterPrices = defaults.data(forKey: Self.openrouterPricesKey)
            .flatMap { try? JSONDecoder().decode([String: CoreRoutingConfig.Price].self, from: $0) } ?? [:]
        userDailyCapCents = defaults.object(forKey: Self.userDailyCapCentsKey) as? Int
        globalDailyCapCents = defaults.object(forKey: Self.globalDailyCapCentsKey) as? Int
        monthlyBudgetCents = defaults.dictionary(forKey: Self.monthlyBudgetCentsKey) as? [String: Int] ?? [:]
        localOnlyMode = defaults.bool(forKey: Self.localOnlyModeKey)
        // `bool(forKey:)` reads an unset key as false; these two default to true.
        cheapFirst = defaults.object(forKey: Self.cheapFirstKey) as? Bool ?? true
        useLocalModel = defaults.object(forKey: Self.useLocalModelKey) as? Bool ?? true
        googleAiBillingConfirmed = defaults.bool(forKey: Self.googleAiBillingConfirmedKey)
        remoteOllamaGoogleData = defaults.bool(forKey: Self.remoteOllamaGoogleDataKey)
        let lanIsLocal = defaults.object(forKey: Self.lanServerIsLocalKey) as? Bool ?? true
        lanServerIsLocal = lanIsLocal
        // Before anything asks core where a server is: `didSet` does not run here.
        whimbrel_set_lan_server_is_local(lanIsLocal)
        customPromptInstructions = defaults.string(forKey: Self.customPromptInstructionsKey) ?? ""
        anthropicKeySyncEnabled = defaults.bool(forKey: Self.anthropicKeySyncEnabledKey)
        openaiKeySyncEnabled = defaults.bool(forKey: Self.openaiKeySyncEnabledKey)
        googleKeySyncEnabled = defaults.bool(forKey: Self.googleKeySyncEnabledKey)
        openrouterKeySyncEnabled = defaults.bool(forKey: Self.openrouterKeySyncEnabledKey)
    }

    var hasAnthropicKey: Bool { KeychainService.exists(for: .anthropic) }
    var hasOpenAIKey: Bool { KeychainService.exists(for: .openai) }
    var hasGoogleKey: Bool { KeychainService.exists(for: .google) }
    var hasOpenRouterKey: Bool { KeychainService.exists(for: .openrouter) }
    /// Whether any hosted provider has a key: with none and no local model, the AI
    /// screen shows the on-ramp instead of silently falling back.
    /// Whimbrel AI counts when it is the preferred provider and sync credentials are cached.
    var hasAnyHostedKey: Bool {
        hasAnthropicKey || hasOpenAIKey || hasGoogleKey || hasOpenRouterKey
            || (preferredProvider == .whimbrel && hasKey(for: .whimbrel))
            || (preferredProvider == .custom && customSetUp)
    }

    /// Whether `provider` can be called right now: Ollama always, a hosted provider
    /// with its key saved, OpenRouter only once a model is picked too.
    func hasKey(for provider: Provider) -> Bool {
        switch provider {
        case .ollama: return true
        case .anthropic: return hasAnthropicKey
        case .openai: return hasOpenAIKey
        case .google: return hasGoogleKey
        case .openrouter: return hasOpenRouterKey
        case .whimbrel: return whimbrelCredentialsProvider() != nil
        case .custom: return customSetUp
        }
    }

    /// Keys are trimmed before they are saved: a pasted key often carries a trailing
    /// newline, which every provider then rejects.
    nonisolated static func trimmed(_ key: String) -> String {
        key.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    @discardableResult
    func saveAnthropicKey(_ key: String) -> Bool {
        let saved = KeychainService.save(Self.trimmed(key), for: .anthropic)
        if saved {
            SettingsFieldTimestamps.touch("apiKey.anthropic")
            objectWillChange.send()
            Task { await refreshAnthropicModels() }
        }
        return saved
    }

    @discardableResult
    func saveGoogleKey(_ key: String) -> Bool {
        let saved = KeychainService.save(Self.trimmed(key), for: .google)
        if saved {
            SettingsFieldTimestamps.touch("apiKey.google")
            objectWillChange.send()
            Task { await refreshGoogleModels() }
        }
        return saved
    }

    @discardableResult
    func saveOpenAIKey(_ key: String) -> Bool {
        let saved = KeychainService.save(Self.trimmed(key), for: .openai)
        if saved {
            SettingsFieldTimestamps.touch("apiKey.openai")
            objectWillChange.send()
            Task { await refreshOpenAIModels() }
        }
        return saved
    }

    @discardableResult
    func saveOpenRouterKey(_ key: String) -> Bool {
        let saved = KeychainService.save(Self.trimmed(key), for: .openrouter)
        if saved {
            SettingsFieldTimestamps.touch("apiKey.openrouter")
            objectWillChange.send()
            Task { await refreshOpenRouterModels() }
        }
        return saved
    }

    func clearOpenRouterKey() {
        KeychainService.delete(for: .openrouter)
        SettingsFieldTimestamps.touch("apiKey.openrouter")
        openrouterModels = []
        openrouterModelsError = nil
        objectWillChange.send()
    }

    /// Fetches OpenRouter's catalogue via `HostedModelsService`, using the Keychain-stored
    /// key. No-op (clears the list) if no key is saved. Prices are cached by
    /// `checkSavedKey`, which is what a save runs.
    func refreshOpenRouterModels() async {
        guard let key = KeychainService.load(for: .openrouter) else {
            openrouterModels = []
            openrouterModelsError = nil
            return
        }
        isLoadingOpenRouterModels = true
        openrouterModelsError = nil
        defer { isLoadingOpenRouterModels = false }
        do {
            openrouterModels = try await HostedModelsService.fetchOpenRouterModels(apiKey: key)
        } catch {
            openrouterModelsError = error.localizedDescription
        }
    }

    /// Checks the saved key for `provider` against its model list, off the main actor,
    /// and fills that provider's model list on success (and, for OpenRouter, the price
    /// cache). Nil when no key is saved.
    func checkSavedKey(_ provider: Provider) async -> CoreKeyCheck? {
        guard let keychain = provider.keychain, let key = KeychainService.load(for: keychain) else { return nil }
        let check = await Task.detached(priority: .userInitiated) {
            CoreMemoryStore.keyCheck(provider: provider.rawValue, apiKey: key)
        }.value
        if case let .valid(models, prices)? = check {
            switch provider {
            case .anthropic: anthropicModels = models; anthropicModelsError = nil
            case .openai: openaiModels = models; openaiModelsError = nil
            case .google: googleModels = models; googleModelsError = nil
            case .openrouter:
                openrouterModels = models
                openrouterModelsError = nil
                if !prices.isEmpty {
                    openrouterPrices = Dictionary(uniqueKeysWithValues: prices.map { ($0.id, CoreRoutingConfig.Price(in: $0.inCentsPer1k, out: $0.outCentsPer1k)) })
                }
            case .ollama, .whimbrel, .custom: break
            }
        }
        return check
    }

    func clearAnthropicKey() {
        KeychainService.delete(for: .anthropic)
        SettingsFieldTimestamps.touch("apiKey.anthropic")
        anthropicModels = []
        anthropicModelsError = nil
        objectWillChange.send()
    }

    func clearOpenAIKey() {
        KeychainService.delete(for: .openai)
        SettingsFieldTimestamps.touch("apiKey.openai")
        openaiModels = []
        openaiModelsError = nil
        objectWillChange.send()
    }

    func clearGoogleKey() {
        KeychainService.delete(for: .google)
        SettingsFieldTimestamps.touch("apiKey.google")
        googleModels = []
        googleModelsError = nil
        objectWillChange.send()
    }

    /// Fetches Ollama's locally-installed model list via `HostedModelsService`. No key
    /// needed; fails gracefully (leaving `ollamaModels` empty, setting
    /// `ollamaModelsError`) if Ollama isn't running — callers should fall back to
    /// free-text model entry in that case.
    /// `showsLoading` false (the background check) leaves the spinner alone. Each published
    /// value is assigned only when it changes, so an unchanged list republishes nothing.
    func refreshOllamaModels(showsLoading: Bool = true) async {
        if showsLoading { isLoadingOllamaModels = true }
        defer { if showsLoading { isLoadingOllamaModels = false } }
        do {
            let models = try await HostedModelsService.fetchOllamaModels()
            if ollamaModels != models { ollamaModels = models }
            if ollamaModelsError != nil { ollamaModelsError = nil }
        } catch {
            let message = error.localizedDescription
            if ollamaModelsError != message { ollamaModelsError = message }
        }
    }

    /// Reads Whimbrel AI's model list from Whimbrel's server. Needs sync sign-in. A server
    /// that predates the route (404) or a failed read leaves the last list, or the built-in
    /// one, in place; only a failure other than the old-server 404 is shown.
    func refreshWhimbrelModels() async {
        guard let fetch = whimbrelModelsFetcher, hasKey(for: .whimbrel) else {
            whimbrelModelsError = nil
            return
        }
        isLoadingWhimbrelModels = true
        whimbrelModelsError = nil
        defer { isLoadingWhimbrelModels = false }
        do {
            let models = try await fetch()
            if !models.isEmpty { fetchedWhimbrelModels = models }
        } catch SyncAPIError.httpError(404, _) {
            // An older server: the built-in list stands in.
        } catch {
            whimbrelModelsError = error.localizedDescription
        }
    }

    /// Fetches Anthropic's current model list via `HostedModelsService`, using the
    /// Keychain-stored key. No-op (clears the list) if no key is saved.
    func refreshAnthropicModels() async {
        guard let key = KeychainService.load(for: .anthropic) else {
            anthropicModels = []
            anthropicModelsError = nil
            return
        }
        isLoadingAnthropicModels = true
        anthropicModelsError = nil
        defer { isLoadingAnthropicModels = false }
        do {
            anthropicModels = Self.including(anthropicDefaultModel, in: try await HostedModelsService.fetchAnthropicModels(apiKey: key))
        } catch {
            anthropicModelsError = error.localizedDescription
        }
    }

    /// Fetches OpenAI's current model list via `HostedModelsService`, using the
    /// Keychain-stored key. No-op (clears the list) if no key is saved.
    func refreshOpenAIModels() async {
        guard let key = KeychainService.load(for: .openai) else {
            openaiModels = []
            openaiModelsError = nil
            return
        }
        isLoadingOpenAIModels = true
        openaiModelsError = nil
        defer { isLoadingOpenAIModels = false }
        do {
            openaiModels = Self.including(openaiDefaultModel, in: try await HostedModelsService.fetchOpenAIModels(apiKey: key))
        } catch {
            openaiModelsError = error.localizedDescription
        }
    }

    /// Fetches Google's current model list via `HostedModelsService`, using the
    /// Keychain-stored key. No-op (clears the list) if no key is saved.
    func refreshGoogleModels() async {
        guard let key = KeychainService.load(for: .google) else {
            googleModels = []
            googleModelsError = nil
            return
        }
        isLoadingGoogleModels = true
        googleModelsError = nil
        defer { isLoadingGoogleModels = false }
        do {
            googleModels = Self.including(googleDefaultModel, in: try await HostedModelsService.fetchGoogleModels(apiKey: key))
        } catch {
            googleModelsError = error.localizedDescription
        }
    }

    /// Builds the `CoreRoutingConfig` sent with one `askQuestion`/`dailyDigest` call.
    /// Key/cap/sensitive fields come from these persisted settings; `preferredProvider`/
    /// `preferredModel` are passed in since Timeline's per-conversation picker (an
    /// explicit per-conversation pick becomes the chain's first link) can differ from
    /// these settings' own "default provider/model" fields. Reads keys fresh from
    /// Keychain on every call rather than caching them in a `@Published` property, so a
    /// saved secret doesn't linger in memory longer than a single call needs it.
    /// Resolves the provider/model defaults a picker should seed its `@State` from on
    /// appear — pulled out of `TimelineView`'s and `MeetingDetailView`'s near-identical
    /// `.onAppear` blocks so the two screens don't each hardcode the same
    /// provider-to-default-model switch. `hostedModel` is only meaningful when
    /// `provider` isn't `.ollama`; when it is, callers ignore `hostedModel` and use
    /// `ollamaModel` instead (there's no single "hosted default" when Ollama is the
    /// preferred provider, so this just falls back to `ollamaDefaultModel` — a value
    /// callers won't actually display in that case).
    func defaultSelection() -> (provider: Provider, ollamaModel: String, hostedModel: String) {
        let hostedModel: String
        switch preferredProvider {
        case .anthropic: hostedModel = anthropicDefaultModel
        case .openai: hostedModel = openaiDefaultModel
        case .google: hostedModel = googleDefaultModel
        case .openrouter: hostedModel = openrouterDefaultModel
        case .whimbrel: hostedModel = whimbrelDefaultModel
        case .custom: hostedModel = preferredModel
        case .ollama: hostedModel = ollamaDefaultModel // arbitrary fallback, never actually shown for .ollama
        }
        return (preferredProvider, ollamaDefaultModel, hostedModel)
    }

    /// The user's Profile text, filled by `AppState` from `ProfileSettings` (empty when off).
    var profileProvider: () -> String = { "" }

    /// The output-language tag for each request (Settings → General).
    var outputLanguageProvider: () -> String = { AppLanguage.currentOutputTag() }

    /// The provider keys a call carries, read from the Keychain. A call that must not wait on the Keychain on the main thread reads them
    /// somewhere else and passes them to `routingConfig(keys:)`. Nothing here keeps them, and a caller holds them for the one call.
    struct ProviderKeys: Equatable {
        var anthropic: String?
        var openai: String?
        var google: String?
        var openrouter: String?
        /// The key of the user's own server; sent to core only with a call that names that server.
        var customServer: String?

        /// Five Keychain reads: call off the main thread.
        nonisolated static func load() -> ProviderKeys {
            ProviderKeys(
                anthropic: KeychainService.load(for: .anthropic), openai: KeychainService.load(for: .openai),
                google: KeychainService.load(for: .google), openrouter: KeychainService.load(for: .openrouter),
                customServer: KeychainService.load(for: .customServer))
        }

        /// The key for a provider a stream route asks about; none for the ones the Ask call has no use for.
        func key(for provider: KeychainService.Provider) -> String? {
            switch provider {
            case .anthropic: return anthropic
            case .openai: return openai
            case .google: return google
            case .openrouter: return openrouter
            default: return nil
            }
        }
    }

    func routingConfig(
        preferredProvider: Provider,
        preferredModel: String,
        customInstructions: String = "",
        dailyDigestInstructions: String = "",
        weeklyDigestInstructions: String = "",
        typesafeKey: String? = nil
    ) -> CoreRoutingConfig {
        routingConfig(
            preferredProvider: preferredProvider, preferredModel: preferredModel, customInstructions: customInstructions,
            dailyDigestInstructions: dailyDigestInstructions, weeklyDigestInstructions: weeklyDigestInstructions, typesafeKey: typesafeKey,
            keys: ProviderKeys.load())
    }

    /// The same config with the provider keys given, so the caller chooses where the Keychain is read.
    func routingConfig(
        preferredProvider: Provider,
        preferredModel: String,
        customInstructions: String = "",
        dailyDigestInstructions: String = "",
        weeklyDigestInstructions: String = "",
        typesafeKey: String? = nil,
        keys: ProviderKeys,
        whimbrelCredentials: Bool = true
    ) -> CoreRoutingConfig {
        // A call kept on this computer passes false: the Whimbrel sign-in is not even read.
        let whimbrel = whimbrelCredentials ? whimbrelCredentialsProvider() : nil
        // The custom server without an address core accepts and a model is not named to core at all: Ollama answers.
        // (Core would otherwise take this call's model as the server's.)
        let customReady = preferredProvider == .custom && customSetUp
        let preferredModel = preferredProvider == .custom && !customReady ? ollamaDefaultModel : preferredModel
        let preferredProvider = preferredProvider == .custom && !customReady ? Provider.ollama : preferredProvider
        let streamedModel = Self.streamedOllamaModel(
            preferredProvider: preferredProvider, preferredModel: preferredModel, ollamaDefaultModel: ollamaDefaultModel
        )
        return CoreRoutingConfig(
            anthropicKey: keys.anthropic,
            openaiKey: keys.openai,
            googleKey: keys.google,
            typesafeKey: typesafeKey,
            userDailyCapCents: userDailyCapCents,
            globalDailyCapCents: globalDailyCapCents,
            sensitive: localOnlyMode,
            preferredProvider: preferredProvider.rawValue,
            preferredModel: preferredModel,
            customInstructions: customInstructions,
            dailyDigestInstructions: dailyDigestInstructions,
            weeklyDigestInstructions: weeklyDigestInstructions,
            profile: profileProvider(),
            cheapFirst: cheapFirst,
            useLocalModel: useLocalModel,
            openrouterKey: keys.openrouter,
            openrouterModel: openrouterDefaultModel,
            openrouterPrices: openrouterPrices,
            outputLanguage: outputLanguageProvider(),
            whimbrelIdToken: whimbrel?.idToken,
            whimbrelDeviceKey: whimbrel?.deviceKey,
            // One streamed Ollama model for both gates: client exclusion (`ollama_model`: cloud is
            // hosted) and Limited Use (`streamed_ollama_model`).
            ollamaModel: streamedModel,
            googleAiBillingConfirmed: googleAiBillingConfirmed,
            remoteOllamaGoogleData: remoteOllamaGoogleData,
            streamedOllamaModel: streamedModel,
            streamedOllamaBaseUrl: Self.streamedOllamaBaseUrl,
            // Core reads these only while the provider is "custom"; a call for another provider carries none of them.
            customBaseUrl: preferredProvider == .custom ? customBaseUrl.trimmingCharacters(in: .whitespaces) : "",
            customModel: preferredProvider == .custom ? customModel.trimmingCharacters(in: .whitespaces) : "",
            customApiKey: preferredProvider == .custom ? keys.customServer : nil,
            customContextTokens: preferredProvider == .custom ? customContextTokens.flatMap { $0 > 0 ? $0 : nil } : nil
        )
    }

    /// The Ollama base URL Ask streams to. The Mac has no Ollama host setting: Ask streams
    /// with no base-URL override (`InferenceStreamClient.start`), so core's own default,
    /// localhost, is used, and "" says exactly that.
    static let streamedOllamaBaseUrl = ""

    /// The Ollama model this call's prompt streams against: the call's own model when it
    /// is on Ollama (Ask and window Ask build each prepare's routing from the model they
    /// then stream with), else the default Ollama model. Core reads it per call.
    nonisolated static func streamedOllamaModel(preferredProvider: Provider, preferredModel: String, ollamaDefaultModel: String) -> String {
        let model = preferredModel.trimmingCharacters(in: .whitespaces)
        return preferredProvider == .ollama && !model.isEmpty ? model : ollamaDefaultModel
    }
}
