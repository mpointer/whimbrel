import XCTest
@testable import Whimbrel

final class RoutingSettingsTests: XCTestCase {
    private let keys = [
        "com.mpointer.kestrel.summaryCustomPromptInstructions",
        "com.mpointer.kestrel.routingAnthropicDefaultModel",
        "com.mpointer.kestrel.routingOpenAIDefaultModel",
        "com.mpointer.kestrel.routingCheapFirst",
        "com.mpointer.kestrel.routingUseLocalModel",
        "com.mpointer.kestrel.routingOllamaDefaultModel",
        "com.mpointer.kestrel.routingPreferredProvider",
        "com.mpointer.kestrel.routingGoogleAiBillingConfirmed",
        "com.mpointer.kestrel.routingRemoteOllamaGoogleData",
        "com.mpointer.kestrel.routingCustomPreferred",
        "com.mpointer.kestrel.routingCustomBaseUrl",
        "com.mpointer.kestrel.routingCustomModel",
        "com.mpointer.kestrel.routingCustomContextTokens",
        "com.mpointer.kestrel.routingLocalOnlyMode",
    ]

    override func setUp() {
        super.setUp()
        for key in keys { UserDefaults.standard.removeObject(forKey: key) }
    }

    override func tearDown() {
        for key in keys { UserDefaults.standard.removeObject(forKey: key) }
        super.tearDown()
    }

    func testOllamaOnlyBackgroundSummariesFollowUseLocalModelAndLocalOnly() {
        XCTAssertTrue(RoutingSettings.localSummariesAllowed(useLocalModel: true, localOnlyMode: false))
        XCTAssertFalse(RoutingSettings.localSummariesAllowed(useLocalModel: false, localOnlyMode: false))
        XCTAssertTrue(RoutingSettings.localSummariesAllowed(useLocalModel: false, localOnlyMode: true), "local-only always uses the local model")
        XCTAssertTrue(RoutingSettings.localSummariesAllowed(useLocalModel: true, localOnlyMode: true))
    }

    @MainActor
    func testCheapFirstAndUseLocalModelDefaultOnPersistAndReachTheRoutingJSON() throws {
        let settings = RoutingSettings()
        XCTAssertTrue(settings.cheapFirst, "core's default is on; an unset key must not read as false")
        XCTAssertTrue(settings.useLocalModel)

        settings.cheapFirst = false
        settings.useLocalModel = false
        XCTAssertFalse(RoutingSettings().cheapFirst, "must persist across a fresh instance")
        XCTAssertFalse(RoutingSettings().useLocalModel)

        // The wire shape, without touching the Keychain: the field names core parses.
        let config = CoreRoutingConfig(
            anthropicKey: nil, openaiKey: nil, googleKey: nil, typesafeKey: nil,
            userDailyCapCents: nil, globalDailyCapCents: nil, sensitive: false,
            preferredProvider: "ollama", preferredModel: "gemma4:12b",
            customInstructions: "", dailyDigestInstructions: "", weeklyDigestInstructions: "",
            cheapFirst: settings.cheapFirst, useLocalModel: settings.useLocalModel
        )
        let json = try XCTUnwrap(String(data: JSONEncoder().encode(config), encoding: .utf8))
        XCTAssertTrue(json.contains("\"cheap_first\":false"), json)
        XCTAssertTrue(json.contains("\"use_local_model\":false"), json)
        let defaults = CoreRoutingConfig(
            anthropicKey: nil, openaiKey: nil, googleKey: nil, typesafeKey: nil,
            userDailyCapCents: nil, globalDailyCapCents: nil, sensitive: false,
            preferredProvider: "ollama", preferredModel: "gemma4:12b",
            customInstructions: "", dailyDigestInstructions: "", weeklyDigestInstructions: ""
        )
        let defaultsJSON = try XCTUnwrap(String(data: JSONEncoder().encode(defaults), encoding: .utf8))
        XCTAssertTrue(defaultsJSON.contains("\"cheap_first\":true"), "the memberwise default matches core's")
        XCTAssertTrue(defaultsJSON.contains("\"use_local_model\":true"), defaultsJSON)
        XCTAssertTrue(defaultsJSON.contains("\"openrouter_model\":\"\""), defaultsJSON)
        // X6: core needs the Ollama model to keep local-only mode off Ollama's cloud.
        XCTAssertTrue(defaultsJSON.contains("\"ollama_model\":\"\""), defaultsJSON)
        var withModel = defaults
        withModel.ollamaModel = "gpt-oss:120b-cloud"
        let modelJSON = try XCTUnwrap(String(data: JSONEncoder().encode(withModel), encoding: .utf8))
        XCTAssertTrue(modelJSON.contains("\"ollama_model\":\"gpt-oss:120b-cloud\""), modelJSON)
        XCTAssertEqual(settings.routingConfig(preferredProvider: .ollama, preferredModel: "").ollamaModel, settings.ollamaDefaultModel)
        // A cloud model picked while Ollama is preferred is the model streamed, so the gate judges it as hosted.
        let cloud = settings.routingConfig(preferredProvider: .ollama, preferredModel: "gpt-oss:120b-cloud")
        XCTAssertEqual(cloud.ollamaModel, "gpt-oss:120b-cloud")
        XCTAssertEqual(cloud.streamedOllamaModel, "gpt-oss:120b-cloud")

        var priced = defaults
        priced.openrouterPrices = ["v/m": .init(in: 0.1, out: 0.5)]
        let encoder = JSONEncoder()
        encoder.outputFormatting = .withoutEscapingSlashes  // "v\/m" is valid JSON too; keep the probe readable
        let pricedJSON = try XCTUnwrap(String(data: encoder.encode(priced), encoding: .utf8))
        XCTAssertTrue(pricedJSON.contains(#""openrouter_prices":{"v/m":{"#), "core reads {model: {in, out}}: \(pricedJSON)")
        XCTAssertTrue(pricedJSON.contains(#""in":0.1"#) && pricedJSON.contains(#""out":0.5"#), pricedJSON)
    }

    /// Core keeps the Limited Use settings process-wide and turns them off for a routing
    /// JSON without them, so every routing JSON must carry all three keys.
    @MainActor
    func testEveryRoutingJSONCarriesTheLimitedUseKeys() throws {
        func json(_ config: CoreRoutingConfig) throws -> [String: Any] {
            try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(config)) as? [String: Any])
        }
        let settings = RoutingSettings()
        XCTAssertFalse(settings.googleAiBillingConfirmed, "off by default")
        XCTAssertFalse(settings.remoteOllamaGoogleData, "off by default")
        settings.ollamaDefaultModel = "gemma4:12b"

        let off = try json(settings.routingConfig(preferredProvider: .anthropic, preferredModel: "claude-x"))
        XCTAssertEqual(off["google_ai_billing_confirmed"] as? Bool, false)
        XCTAssertEqual(off["remote_ollama_google_data"] as? Bool, false)
        XCTAssertEqual(off["streamed_ollama_model"] as? String, "gemma4:12b", "not on Ollama: the default Ollama model")
        XCTAssertEqual(off["streamed_ollama_base_url"] as? String, "", "the Mac streams to core's default localhost Ollama")

        settings.googleAiBillingConfirmed = true
        settings.remoteOllamaGoogleData = true
        XCTAssertTrue(RoutingSettings().googleAiBillingConfirmed, "must persist across a fresh instance")
        XCTAssertTrue(RoutingSettings().remoteOllamaGoogleData)
        let ollama = try json(settings.routingConfig(preferredProvider: .ollama, preferredModel: "gpt-oss:120b-cloud"))
        XCTAssertEqual(ollama["google_ai_billing_confirmed"] as? Bool, true)
        XCTAssertEqual(ollama["remote_ollama_google_data"] as? Bool, true)
        XCTAssertEqual(ollama["streamed_ollama_model"] as? String, "gpt-oss:120b-cloud", "on Ollama: the model the call streams against")
        XCTAssertEqual(ollama["streamed_ollama_base_url"] as? String, "")

        XCTAssertEqual(RoutingSettings.streamedOllamaModel(preferredProvider: .ollama, preferredModel: " ", ollamaDefaultModel: "m"), "m")

        // The memberwise default (tests, window Ask) still encodes all three, off.
        let bare = try json(CoreRoutingConfig(
            anthropicKey: nil, openaiKey: nil, googleKey: nil, typesafeKey: nil,
            userDailyCapCents: nil, globalDailyCapCents: nil, sensitive: false,
            preferredProvider: "ollama", preferredModel: "gemma4:12b",
            customInstructions: "", dailyDigestInstructions: "", weeklyDigestInstructions: ""
        ).withTypesafeKey("k"))
        XCTAssertEqual(bare["google_ai_billing_confirmed"] as? Bool, false)
        XCTAssertEqual(bare["remote_ollama_google_data"] as? Bool, false)
        XCTAssertEqual(bare["streamed_ollama_model"] as? String, "")
        XCTAssertEqual(bare["streamed_ollama_base_url"] as? String, "")
        var hosted = settings.routingConfig(preferredProvider: .ollama, preferredModel: "llama3")
        hosted.streamedOllamaBaseUrl = "http://10.0.0.5:11434"
        XCTAssertEqual(try json(hosted.withTypesafeKey(nil))["streamed_ollama_base_url"] as? String, "http://10.0.0.5:11434", "the copy keeps it")
    }

    @MainActor
    func testOpenRouterModelDefaultsToUnpickedAndPersists() {
        UserDefaults.standard.removeObject(forKey: "com.mpointer.kestrel.routingOpenRouterDefaultModel")
        let settings = RoutingSettings()
        XCTAssertEqual(settings.openrouterDefaultModel, "", "no baked-in OpenRouter model: unpicked keeps it out of every chain")
        settings.openrouterDefaultModel = "vendor/model:free"
        XCTAssertEqual(RoutingSettings().openrouterDefaultModel, "vendor/model:free")
        UserDefaults.standard.removeObject(forKey: "com.mpointer.kestrel.routingOpenRouterDefaultModel")
    }

    func testPastedKeysAreTrimmedBeforeSaving() {
        XCTAssertEqual(RoutingSettings.trimmed("  sk-ant-abc\n"), "sk-ant-abc")
        XCTAssertEqual(RoutingSettings.trimmed("sk-ant-abc"), "sk-ant-abc")
    }

    func testKeyCheckDecodesOffItsStatusTagAndSaysTheRightLine() throws {
        let decode = { (json: String) -> CoreKeyCheck in
            try JSONDecoder().decode(CoreKeyCheck.self, from: Data(json.utf8))
        }
        let valid = try decode(#"{"status":"valid","models":["a","b"]}"#)
        XCTAssertEqual(valid, .valid(models: ["a", "b"], prices: []))
        XCTAssertEqual(valid.message, "Saved. 2 models available.")
        XCTAssertFalse(valid.isError)

        let openrouter = try decode(#"{"status":"valid","models":["v/m"],"prices":[{"id":"v/m","in_cents_per_1k":0.1,"out_cents_per_1k":0.5}]}"#)
        XCTAssertEqual(openrouter, .valid(models: ["v/m"], prices: [CoreOpenRouterModel(id: "v/m", inCentsPer1k: 0.1, outCentsPer1k: 0.5)]))

        let refused = try decode(#"{"status":"refused","message":"Anthropic refused this key. Check it on Anthropic's key page."}"#)
        XCTAssertEqual(refused.message, "Anthropic refused this key. Check it on Anthropic's key page.")
        XCTAssertTrue(refused.isError)

        let offline = try decode(#"{"status":"unreachable","message":"Couldn't reach Google. The key is saved; models will load when you're online."}"#)
        XCTAssertFalse(offline.isError, "offline is a note, not a problem with the key")

        XCTAssertEqual(try decode(#"{"status":"other","message":"x"}"#), .other(message: "x"))
        XCTAssertEqual(try decode(#"{"status":"weird"}"#), .other(message: "Couldn't check the key."))
    }

    func testUsageTotalsAndRowsDecodeFromCoreAndARoutineWithoutAPrefReadsDefault() throws {
        let totals = try JSONDecoder().decode(CoreUsageTotals.self, from: Data(#"{"today_cents":1,"last_30_days_cents":12,"month_to_date_cents":3,"last_30_days_by_provider":[{"provider":"openai","cents":12}]}"#.utf8))
        XCTAssertEqual(totals.cents(for: "openai"), 12)
        XCTAssertEqual(totals.cents(for: "google"), 0)

        let rows = try JSONDecoder().decode([CoreUsageRow].self, from: Data(#"[{"ts_unix_ms":5,"task":"ask","provider":"ollama","model":"gemma4:12b","input_tokens":null,"output_tokens":null,"estimated_cost_cents":0,"local":true}]"#.utf8))
        XCTAssertEqual(rows.count, 1)
        XCTAssertTrue(rows[0].local)
        XCTAssertNil(rows[0].inputTokens)

        let old = try JSONDecoder().decode(CoreRoutine.self, from: Data(#"{"id":1,"name":"Daily Brief","template":"daily_brief","schedule_hhmm":"08:30","enabled":true,"auto_approve_write_actions":false,"created_at_unix_ms":0}"#.utf8))
        XCTAssertEqual(old.modelPref, "default")
        let new = try JSONDecoder().decode(CoreRoutine.self, from: Data(#"{"id":1,"name":"Daily Brief","template":"daily_brief","schedule_hhmm":"08:30","enabled":true,"auto_approve_write_actions":false,"model_pref":"cheapest","created_at_unix_ms":0}"#.utf8))
        XCTAssertEqual(new.modelPref, "cheapest")
    }

    func testCostLineUsesTheUsersOwnFigureOnceThereIsOne() {
        let google = CoreProviderInfo(id: "google", name: "Google Gemini", keyPageUrl: nil, policyUrl: nil, keyPrefix: "AIza", dataTerms: nil, cheapModel: "gemini-2.0-flash")
        XCTAssertEqual(
            AIProvidersSettingsPane.costLine(info: google, totals: nil),
            "Small tasks use gemini-2.0-flash. Most people spend under a dollar a month at this setting."
        )
        let totals = CoreUsageTotals(todayCents: 0, last30DaysCents: 37, monthToDateCents: 37, last30DaysByProvider: [.init(provider: "google", cents: 37)])
        XCTAssertEqual(
            AIProvidersSettingsPane.costLine(info: google, totals: totals),
            "Small tasks use gemini-2.0-flash. In the last 30 days you spent $0.37 on Google Gemini."
        )
        let openrouter = CoreProviderInfo(id: "openrouter", name: "OpenRouter", keyPageUrl: nil, policyUrl: nil, keyPrefix: "sk-or-", dataTerms: nil, cheapModel: "")
        XCTAssertEqual(
            AIProvidersSettingsPane.costLine(info: openrouter, totals: totals),
            "In the last 30 days you spent $0.00 on OpenRouter."
        )
    }

    func testUsageRowsGroupByDayInArrivalOrder() {
        let day = Int64(24 * 60 * 60 * 1000)
        let noon = Int64(1_800_000_000_000) + 12 * 60 * 60 * 1000
        let row = { (ts: Int64) in
            CoreUsageRow(tsUnixMs: ts, task: "ask", provider: "openai", model: "gpt-4o-mini", inputTokens: 1, outputTokens: 1, estimatedCostCents: 1, local: false)
        }
        let groups = AIProvidersSettingsPane.groupedByDay([row(noon), row(noon - 60_000), row(noon - day), row(noon - 2 * day)])
        XCTAssertEqual(groups.map(\.rows.count), [2, 1, 1])
        XCTAssertEqual(AIProvidersSettingsPane.tokensLabel(row(noon)), "1 in, 1 out")
        XCTAssertEqual(AIProvidersSettingsPane.dollars(1234), "$12.34")
    }

    @MainActor
    func testCustomPromptInstructionsDefaultsToEmptyAndPersists() {
        let settings = RoutingSettings()
        XCTAssertEqual(settings.customPromptInstructions, "", "default must be empty, matching the no-op behavior on the Rust side")

        settings.customPromptInstructions = "group decisions by topic"
        XCTAssertEqual(UserDefaults.standard.string(forKey: "com.mpointer.kestrel.summaryCustomPromptInstructions"), "group decisions by topic")

        let reloaded = RoutingSettings()
        XCTAssertEqual(reloaded.customPromptInstructions, "group decisions by topic", "must persist across a fresh RoutingSettings instance")
    }

    @MainActor
    func testHostedModelDefaultsAreNeverEmptyBeforeAModelIsExplicitlyPicked() {
        // Bug fixed 2026-08-06: these used to default to "" when nothing was stored yet
        // (i.e. before the user ever picked a model from Settings' fetched-model
        // dropdown) — an empty model name reaches the real Anthropic/OpenAI API as
        // `"model": ""`, which both correctly reject with 400, surfaced to the user as
        // the misleading "Couldn't reach the AI provider" even with a fully valid key.
        let settings = RoutingSettings()
        XCTAssertFalse(settings.anthropicDefaultModel.isEmpty, "must fall back to a real model name, not an empty string")
        XCTAssertFalse(settings.openaiDefaultModel.isEmpty, "must fall back to a real model name, not an empty string")
        // A never-configured default is core's current default for that provider, the same
        // model core's chain falls back to (#747), so the two never disagree.
        XCTAssertEqual(settings.anthropicDefaultModel, HostedModelDefaults.resolve(provider: "anthropic", stored: nil))
        XCTAssertEqual(settings.openaiDefaultModel, HostedModelDefaults.resolve(provider: "openai", stored: nil))
    }

    @MainActor
    func testExplicitlyPickedHostedModelStillOverridesTheFallback() {
        let settings = RoutingSettings()
        settings.anthropicDefaultModel = "claude-opus-4"
        XCTAssertEqual(UserDefaults.standard.string(forKey: "com.mpointer.kestrel.routingAnthropicDefaultModel"), "claude-opus-4")

        let reloaded = RoutingSettings()
        XCTAssertEqual(reloaded.anthropicDefaultModel, "claude-opus-4", "an explicit pick must persist and override the fallback")
    }
}

extension RoutingSettingsTests {
    private static let ollamaKey = "com.mpointer.kestrel.routingOllamaDefaultModel"

    /// Windows' first support case: the default `gemma4:12b` wasn't pulled, so every summary
    /// failed though other models were installed. An installed one stands in, in memory only.
    @MainActor
    func testAnInstalledOllamaModelStandsInForAMissingDefaultWithoutBeingSavedOrSynced() {
        let settings = RoutingSettings()
        settings.ollamaModels = ["llama3.2:3b", "qwen3:8b"]
        XCTAssertEqual(settings.ollamaDefaultModel, "llama3.2:3b")
        XCTAssertEqual(settings.preferredModel, "llama3.2:3b", "Ollama is the preferred provider by default")
        XCTAssertEqual(settings.defaultSelection().ollamaModel, "llama3.2:3b")
        XCTAssertEqual(settings.storedOllamaModel, RoutingSettings.builtInOllamaModel, "the pick is never stored, so it never syncs")
        XCTAssertNil(UserDefaults.standard.string(forKey: Self.ollamaKey))

        // A stored default (Settings used to save it) still counts as no choice.
        UserDefaults.standard.set(RoutingSettings.builtInOllamaModel, forKey: Self.ollamaKey)
        let stored = RoutingSettings()
        stored.ollamaModels = ["llama3.2:3b"]
        XCTAssertEqual(stored.ollamaDefaultModel, "llama3.2:3b")

        // Ollama unreachable before any list: nothing to pick, the default stays.
        XCTAssertEqual(RoutingSettings().ollamaDefaultModel, RoutingSettings.builtInOllamaModel)
    }

    @MainActor
    func testAnInstalledModelIsKeptAndADefaultStandInRaisesNoWarning() {
        let settings = RoutingSettings()
        settings.ollamaModels = ["qwen3:8b", "gemma4:12b"]
        XCTAssertEqual(settings.ollamaDefaultModel, "gemma4:12b", "the default is installed")

        settings.ollamaDefaultModel = "qwen3:8b"
        XCTAssertEqual(settings.ollamaDefaultModel, "qwen3:8b", "a chosen, installed model: no fallback")
        XCTAssertNil(settings.ollamaMissingChoice, "nothing to warn about")
        XCTAssertEqual(UserDefaults.standard.string(forKey: Self.ollamaKey), "qwen3:8b", "a pick in Settings is saved")

        settings.storedOllamaModel = RoutingSettings.builtInOllamaModel
        settings.ollamaModels = ["llama3.2:3b"]
        XCTAssertEqual(settings.ollamaDefaultModel, "llama3.2:3b")
        XCTAssertNil(settings.ollamaMissingChoice, "nobody chose the built-in default: no warning")
    }

    /// Mike's call on PR #581: a chosen model that isn't installed is kept, a warning says
    /// so, and the first installed model is used meanwhile, in memory only.
    @MainActor
    func testAChosenModelThatIsntInstalledIsKeptWhileAnInstalledOneIsUsed() {
        let settings = RoutingSettings()
        settings.ollamaDefaultModel = "qwen3:8b"
        settings.ollamaModels = ["llama3.2:3b", "mistral:latest"]
        XCTAssertEqual(settings.ollamaDefaultModel, "llama3.2:3b")
        XCTAssertEqual(settings.storedOllamaModel, "qwen3:8b")
        XCTAssertEqual(UserDefaults.standard.string(forKey: Self.ollamaKey), "qwen3:8b", "the pick stays saved")
        XCTAssertEqual(settings.ollamaMissingChoice?.chosen, "qwen3:8b")
        XCTAssertEqual(settings.ollamaMissingChoice?.using, "llama3.2:3b")

        settings.ollamaModels = []
        XCTAssertEqual(settings.ollamaDefaultModel, "qwen3:8b", "nothing installed or Ollama unreachable: the stored model")
        XCTAssertNil(settings.ollamaMissingChoice)
    }

    /// Settings sync pushes and applies the stored model, never this Mac's stand-in.
    @MainActor
    func testSettingsSyncPushesAndAppliesTheStoredOllamaModelNotTheStandIn() {
        let routing = RoutingSettings()
        routing.ollamaModels = ["llama3.2:3b"]
        XCTAssertEqual(routing.ollamaDefaultModel, "llama3.2:3b", "precondition: a stand-in is in effect")
        let sync = SettingsSyncCoordinator(
            routing: routing, retention: RetentionSettings(), promptLibrary: PromptLibrarySettings(),
            profile: ProfileSettings(defaults: UserDefaults(suiteName: "RoutingSettingsTests.sync")!),
            routineHost: RoutineHostSettings(defaults: UserDefaults(suiteName: "RoutingSettingsTests.sync")!),
            syncState: SyncState(signIn: nil, worker: nil)
        )
        XCTAssertEqual(sync.gatherLocalSettings().fields["routing.ollamaDefaultModel"]?.value, RoutingSettings.builtInOllamaModel)

        let pulled = CoreMemoryStore.SyncSettingsField(value: "qwen3:8b", updatedAtUnixMs: 1, isDeleted: false)
        XCTAssertTrue(sync.apply(fieldKey: "routing.ollamaDefaultModel", field: pulled))
        XCTAssertEqual(routing.storedOllamaModel, "qwen3:8b")
        XCTAssertEqual(routing.ollamaDefaultModel, "llama3.2:3b", "a synced choice that isn't installed: the stand-in, in memory")
        XCTAssertEqual(sync.gatherLocalSettings().fields["routing.ollamaDefaultModel"]?.value, "qwen3:8b", "the choice syncs, not the stand-in")

        // A routine saved as the built-in default still finds its option.
        routing.storedOllamaModel = RoutingSettings.builtInOllamaModel
        XCTAssertTrue(RoutinesSettingsPane.modelPrefOptions(routing: routing).contains { $0.value == "ollama/gemma4:12b" })
    }
}

extension RoutingSettingsTests {
    func test_routing_json_carries_output_language() throws {
        var config = CoreRoutingConfig(
            anthropicKey: nil, openaiKey: nil, googleKey: nil, typesafeKey: nil,
            userDailyCapCents: nil, globalDailyCapCents: nil, sensitive: false,
            preferredProvider: "ollama", preferredModel: "m",
            customInstructions: "", dailyDigestInstructions: "", weeklyDigestInstructions: ""
        )
        config.outputLanguage = "es-US"
        let json = try XCTUnwrap(String(data: JSONEncoder().encode(config.withTypesafeKey("k")), encoding: .utf8))
        XCTAssertTrue(json.contains(#""output_language":"es-US""#), json)
    }
}

final class AppLanguageTests: XCTestCase {
    func test_write_in_lists_the_wave_2_languages() {
        XCTAssertEqual(AppLanguage.writeInOptions, ["en-US", "en-GB", "en-CA", "en-AU", "es-US", "fr-CA", "fr-FR", "de-DE", "pt-BR"])
    }
    func test_uiTag_joins_region() { XCTAssertEqual(AppLanguage.uiTag(preferred: "es", region: "MX"), "es-MX") }
    func test_uiTag_bare_en_is_en_US() {
        XCTAssertEqual(AppLanguage.uiTag(preferred: "en", region: nil), "en-US")
        XCTAssertEqual(AppLanguage.uiTag(preferred: "en", region: "US"), "en-US")
    }
    func test_en_GB_keeps_variant() { XCTAssertEqual(AppLanguage.uiTag(preferred: "en", region: "GB"), "en-GB") }
    func test_outputTag_en_US_english_model_is_empty() {
        XCTAssertEqual(AppLanguage.outputTag(uiTag: "en-US", writeIn: "", multilingual: false), "")
    }
    func test_outputTag_en_US_multilingual_is_en_US() {
        XCTAssertEqual(AppLanguage.outputTag(uiTag: "en-US", writeIn: "", multilingual: true), "en-US")
    }
    func test_outputTag_writeIn_wins() {
        XCTAssertEqual(AppLanguage.outputTag(uiTag: "en-US", writeIn: "es-US", multilingual: false), "es-US")
    }
    func test_outputTag_explicit_en_US_writeIn_is_still_empty() {
        XCTAssertEqual(AppLanguage.outputTag(uiTag: "fr-CA", writeIn: "en-US", multilingual: false), "")
    }
    func test_unsupported_ui_language_gives_english() {
        let ui = AppLanguage.uiTag(preferred: "en", region: "IT")
        XCTAssertEqual(ui, "en-US")
        XCTAssertEqual(AppLanguage.outputTag(uiTag: ui, writeIn: "", multilingual: false), "")
    }

    /// Google retired gemini-2.5-flash (404), so a stored copy reads as core's current default.
    @MainActor func testRetiredGoogleModelReadsAsTheCurrentDefault() {
        let key = "com.mpointer.kestrel.routingGoogleDefaultModel"
        let saved = UserDefaults.standard.object(forKey: key)
        defer { UserDefaults.standard.set(saved, forKey: key) }
        UserDefaults.standard.set("gemini-2.5-flash", forKey: key)
        XCTAssertEqual(RoutingSettings().googleDefaultModel, HostedModelDefaults.resolve(provider: "google", stored: nil))
        UserDefaults.standard.set("gemini-2.5-pro", forKey: key)
        XCTAssertEqual(RoutingSettings().googleDefaultModel, "gemini-2.5-pro", "a model the user chose is kept")
        UserDefaults.standard.removeObject(forKey: key)
        XCTAssertEqual(RoutingSettings().googleDefaultModel, "gemini-flash-latest")
    }

    /// An earlier Anthropic or OpenAI default, saved by an old routing save, follows core's
    /// current default; a model the user chose is kept; re-resolving stores nothing.
    @MainActor func testOldHostedDefaultsFollowCoresDefault() {
        let keys = ["com.mpointer.kestrel.routingAnthropicDefaultModel", "com.mpointer.kestrel.routingOpenAIDefaultModel"]
        let saved = keys.map { UserDefaults.standard.object(forKey: $0) }
        defer { for (key, value) in zip(keys, saved) { UserDefaults.standard.set(value, forKey: key) } }
        UserDefaults.standard.set("claude-haiku-4-5", forKey: keys[0])
        UserDefaults.standard.set("gpt-4o-mini", forKey: keys[1])
        let routing = RoutingSettings()
        XCTAssertEqual(routing.anthropicDefaultModel, HostedModelDefaults.resolve(provider: "anthropic", stored: nil))
        XCTAssertNotEqual(routing.anthropicDefaultModel, "claude-haiku-4-5")
        XCTAssertEqual(routing.openaiDefaultModel, HostedModelDefaults.resolve(provider: "openai", stored: nil))
        routing.resolveHostedDefaults()
        XCTAssertEqual(UserDefaults.standard.string(forKey: keys[0]), "claude-haiku-4-5", "re-resolving never stores a default")
        UserDefaults.standard.set("claude-opus-5-5", forKey: keys[0])
        XCTAssertEqual(RoutingSettings().anthropicDefaultModel, "claude-opus-5-5", "a model the user chose is kept")
    }

    func testIncludingPutsTheCurrentDefaultFirstOnlyWhenMissing() {
        XCTAssertEqual(RoutingSettings.including("a-latest", in: ["b", "c"]), ["a-latest", "b", "c"])
        XCTAssertEqual(RoutingSettings.including("b", in: ["b", "c"]), ["b", "c"])
        XCTAssertEqual(RoutingSettings.including("a", in: []), [])
    }

    // MARK: The user's own server (issue 1480). Made-up addresses and keys; nothing is contacted and no Keychain is read.

    private static let madeUpKey = "sk-made-up-custom-server-key"
    private static let providerKey = "com.mpointer.kestrel.routingPreferredProvider"

    private func json(_ config: CoreRoutingConfig) throws -> String {
        try XCTUnwrap(String(data: JSONEncoder().encode(config), encoding: .utf8))
    }

    /// The choice of the custom server is this Mac's own: the synced provider never holds "custom", another device's
    /// "custom" is ignored, and a provider pulled while the server is preferred is kept for later.
    @MainActor func testTheCustomChoiceStaysOnThisMacAndNeverSyncs() {
        let settings = RoutingSettings()
        settings.preferredProvider = .anthropic
        settings.customBaseUrl = "http://192.168.1.20:8080"
        settings.customModel = "made-up-model"
        settings.preferredProvider = .custom

        XCTAssertEqual(UserDefaults.standard.string(forKey: Self.providerKey), "anthropic", "the synced setting keeps the last shared provider")
        XCTAssertEqual(settings.sharedProvider, .anthropic)
        XCTAssertEqual(RoutingSettings().preferredProvider, .custom, "the choice survives a restart")
        XCTAssertFalse(RoutingSettings.Provider.pickable.contains(.custom), "Ask's picker and the classic pane list it only while it is the choice")

        XCTAssertFalse(settings.applyShared(provider: .custom), "another device's own server means nothing here")
        XCTAssertTrue(settings.applyShared(provider: .openai))
        XCTAssertEqual(settings.preferredProvider, .custom, "a pulled provider never replaces this Mac's own server")
        XCTAssertEqual(settings.sharedProvider, .openai, "but it is kept for when the server is dropped")

        // A stored "custom" (from a hand edit or an old build) reads as never chosen.
        UserDefaults.standard.set("custom", forKey: Self.providerKey)
        XCTAssertEqual(RoutingSettings.storedSharedProvider(), .ollama)
        UserDefaults.standard.set("openai", forKey: Self.providerKey)

        settings.preferredProvider = .google
        XCTAssertEqual(RoutingSettings().preferredProvider, .google)
        XCTAssertEqual(RoutingSettings().sharedProvider, .google)
    }

    /// What sync pushes: a shared provider, and nothing of the server (address, model, context window, key).
    @MainActor func testSyncNeverCarriesTheCustomServer() {
        let suite = "RoutingSettingsTests.custom.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let routing = RoutingSettings()
        routing.preferredProvider = .openai
        routing.customBaseUrl = "http://192.168.1.20:8080"
        routing.customModel = "made-up-model"
        routing.customContextTokens = 4096
        routing.preferredProvider = .custom
        let sync = SettingsSyncCoordinator(
            routing: routing, retention: RetentionSettings(), promptLibrary: PromptLibrarySettings(),
            profile: ProfileSettings(defaults: defaults), routineHost: RoutineHostSettings(defaults: defaults),
            syncState: SyncState(signIn: nil, worker: nil), awaySync: AwaySyncSettings(defaults: defaults), ownDeviceId: "MADE-UP-MAC"
        )
        let pushed = sync.gatherLocalSettings().fields
        XCTAssertEqual(pushed["routing.preferredProvider"]?.value, "openai")
        for (key, field) in pushed {
            XCTAssertFalse(key.lowercased().contains("custom") && key.hasPrefix("routing."), "\(key) must not sync")
            XCTAssertNotEqual(field.value, "custom", key)
            XCTAssertFalse(field.value.contains("192.168.1.20"), key)
            XCTAssertFalse(field.value.contains("made-up-model"), key)
        }
        let pulled = CoreMemoryStore.SyncSettingsField(value: "custom", updatedAtUnixMs: 1, isDeleted: false)
        XCTAssertFalse(sync.apply(fieldKey: "routing.preferredProvider", field: pulled), "a pulled \"custom\" is not taken")
        XCTAssertEqual(routing.preferredProvider, .custom)
        XCTAssertEqual(routing.sharedProvider, .openai)
    }

    /// Core gets the address, model, key and context window only with a call that names the server. The key is in
    /// no other call and in no stored setting.
    @MainActor func testTheServerAndItsKeyReachCoreOnlyForTheCustomProvider() throws {
        let settings = RoutingSettings()
        settings.customBaseUrl = " http://localhost:8080 "
        settings.customModel = "made-up-model"
        settings.customContextTokens = 4096
        let keys = RoutingSettings.ProviderKeys(customServer: Self.madeUpKey)

        let custom = settings.routingConfig(preferredProvider: .custom, preferredModel: "made-up-model", keys: keys, whimbrelCredentials: false)
        XCTAssertEqual(custom.preferredProvider, "custom")
        XCTAssertEqual(custom.customBaseUrl, "http://localhost:8080")
        XCTAssertEqual(custom.customModel, "made-up-model")
        XCTAssertEqual(custom.customApiKey, Self.madeUpKey)
        XCTAssertEqual(custom.customContextTokens, 4096)
        let wire = try json(custom)
        for field in ["\"custom_base_url\":", "\"custom_model\":\"made-up-model\"", "\"custom_api_key\":", "\"custom_context_tokens\":4096"] {
            XCTAssertTrue(wire.contains(field), "\(field) missing: core reads these names")
        }

        for provider in [RoutingSettings.Provider.ollama, .anthropic, .openai, .google, .openrouter, .whimbrel] {
            let other = settings.routingConfig(preferredProvider: provider, preferredModel: "m", keys: keys, whimbrelCredentials: false)
            XCTAssertEqual(other.customBaseUrl, "")
            XCTAssertEqual(other.customModel, "")
            XCTAssertNil(other.customApiKey)
            XCTAssertNil(other.customContextTokens)
            let text = try json(other)
            XCTAssertFalse(text.contains(Self.madeUpKey), "\(provider) must not carry the server's key")
            XCTAssertFalse(text.contains("localhost:8080"), "\(provider) must not carry the server's address")
        }

        // The key is a Keychain item (KeychainService.Provider.customServer), never a setting.
        XCTAssertEqual(KeychainService.Provider.customServer.rawValue, "custom-server-api-key")
        XCTAssertNil(RoutingSettings.Provider.custom.keychain, "it is not one of the synced provider keys")
        for (name, value) in UserDefaults.standard.dictionaryRepresentation() where name.hasPrefix("com.mpointer.kestrel.") {
            XCTAssertFalse(String(describing: value).contains(Self.madeUpKey), "\(name) holds the key")
        }
        // A check result has nowhere to hold the key, so a logged one cannot show it.
        let check = CoreCustomServerCheck(scope: "this_computer", models: ["made-up-model"], problem: nil)
        XCTAssertFalse(String(describing: check).contains("key"))
    }

    /// Without an address core accepts and a model, the server is not named to core at all: Ollama answers.
    @MainActor func testAnIncompleteSetupFallsBackToOllama() throws {
        let settings = RoutingSettings()
        settings.storedOllamaModel = "gemma4:12b"
        settings.preferredProvider = .custom
        let keys = RoutingSettings.ProviderKeys(customServer: Self.madeUpKey)
        let incomplete: [(address: String, model: String)] = [
            ("", ""), ("http://localhost:8080", ""), ("http://localhost:8080", "   "), ("", "made-up-model"),
            ("ftp://localhost", "made-up-model"), ("http://user:pass@localhost:8080", "made-up-model"),
            ("http://8.8.8.8:8080", "made-up-model"),  // a public address must use https
        ]
        for (address, model) in incomplete {
            settings.customBaseUrl = address
            settings.customModel = model
            XCTAssertFalse(settings.customSetUp, "\(address) \(model)")
            XCTAssertFalse(settings.customAnswers)
            XCTAssertEqual(settings.effectiveProvider, .ollama)
            XCTAssertEqual(settings.preferredModel, settings.ollamaDefaultModel, "the model shown is the one that answers")
            let config = settings.routingConfig(preferredProvider: .custom, preferredModel: model, keys: keys, whimbrelCredentials: false)
            XCTAssertEqual(config.preferredProvider, "ollama", "\(address) \(model)")
            XCTAssertEqual(config.preferredModel, settings.ollamaDefaultModel)
            XCTAssertEqual(config.customBaseUrl, "")
            XCTAssertNil(config.customApiKey)
            XCTAssertFalse(try json(config).contains(Self.madeUpKey))
            XCTAssertNil(askStreamRoute(
                provider: .custom, modelLabel: model, localOnlyMode: false, replacesOllama: false, whimbrelCredentials: nil,
                customServer: nil, loadKey: { _ in Self.madeUpKey })?.apiKey, "the fallback stream carries no key")
        }
        settings.customBaseUrl = "http://localhost:8080"
        settings.customModel = "made-up-model"
        XCTAssertTrue(settings.customSetUp)
        XCTAssertEqual(settings.effectiveProvider, .custom)
        XCTAssertEqual(settings.preferredModel, "made-up-model")
    }

    /// Routines wait for the person's own request only when the model on this Mac may run them. A custom server that
    /// is chosen but not set up means Ollama really answers, so they wait then too.
    @MainActor func testRoutinesWaitForTheLocalModelWhenOllamaReallyAnswers() {
        let settings = RoutingSettings()
        let localOnlyBefore = settings.localOnlyMode
        defer { settings.localOnlyMode = localOnlyBefore }
        settings.localOnlyMode = false

        settings.preferredProvider = .ollama
        XCTAssertTrue(settings.routinesMayUseLocalModel)

        settings.preferredProvider = .custom
        settings.customBaseUrl = ""
        settings.customModel = ""
        XCTAssertEqual(settings.effectiveProvider, .ollama)
        XCTAssertTrue(settings.routinesMayUseLocalModel, "not set up: Ollama answers")

        settings.customBaseUrl = "http://192.168.1.20:8080"
        settings.customModel = "made-up-model"
        XCTAssertEqual(settings.effectiveProvider, .custom)
        XCTAssertFalse(settings.routinesMayUseLocalModel, "set up: the server answers")
        settings.localOnlyMode = true
        XCTAssertTrue(settings.routinesMayUseLocalModel, "Local-only mode: a model on this Mac answers")
        settings.localOnlyMode = false

        settings.preferredProvider = .anthropic
        XCTAssertFalse(settings.routinesMayUseLocalModel)
    }

    /// Core's rule, read through the bridge: a server on the person's network is local, and Local-only mode keeps it,
    /// but no screen may call it "on this Mac".
    @MainActor func testAServerOnTheOwnNetworkIsLocalUntilTurnedOff() {
        let settings = RoutingSettings()
        defer { settings.lanServerIsLocal = true }
        settings.preferredProvider = .custom
        settings.customModel = "made-up-model"
        settings.localOnlyMode = true
        for network in ["http://192.168.1.20:8080", "http://100.64.0.7:8080"] {
            settings.customBaseUrl = network
            settings.lanServerIsLocal = true
            XCTAssertTrue(settings.customIsLocal, network)
            XCTAssertTrue(settings.customOnOwnNetwork, network)
            XCTAssertFalse(settings.customOnThisMac, network)
            XCTAssertTrue(settings.customServerElsewhereInUse, "text still leaves this Mac")
            XCTAssertTrue(settings.customAnswers, network)
            settings.lanServerIsLocal = false
            XCTAssertFalse(settings.customIsLocal, network)
            XCTAssertFalse(settings.customAnswers, network)
        }
    }

    /// With the network rule off, only a server on this Mac is local. In Local-only mode one anywhere else gets
    /// nothing, and Ollama answers.
    @MainActor func testLocalOnlyModeRefusesAServerElsewhere() {
        let settings = RoutingSettings()
        settings.preferredProvider = .custom
        settings.customModel = "made-up-model"
        settings.lanServerIsLocal = false
        defer { settings.lanServerIsLocal = true }
        let load: (KeychainService.Provider) -> String? = { $0 == .customServer ? Self.madeUpKey : nil }

        for elsewhere in ["http://192.168.1.20:8080", "http://100.64.0.7:8080", "http://models.example.internal:8080", "https://models.example.com"] {
            settings.customBaseUrl = elsewhere
            XCTAssertTrue(settings.customSetUp, elsewhere)
            XCTAssertFalse(settings.customOnThisMac, elsewhere)
            XCTAssertTrue(settings.customServerElsewhereInUse, elsewhere)
            settings.localOnlyMode = false
            XCTAssertTrue(settings.customAnswers)
            let open = askStreamRoute(
                provider: .custom, modelLabel: "made-up-model", localOnlyMode: false, replacesOllama: false, whimbrelCredentials: nil,
                customServer: (address: elsewhere, isLocal: false), loadKey: load)
            XCTAssertEqual(open?.provider, .custom)
            XCTAssertEqual(open?.baseURLOverride, elsewhere)
            XCTAssertEqual(open?.apiKey, Self.madeUpKey)

            settings.localOnlyMode = true
            XCTAssertFalse(settings.customAnswers, "\(elsewhere) is hosted as far as Local-only mode goes")
            let kept = askStreamRoute(
                provider: .custom, modelLabel: "made-up-model", localOnlyMode: true, replacesOllama: false, whimbrelCredentials: nil,
                customServer: (address: elsewhere, isLocal: false), loadKey: load)
            XCTAssertEqual(kept?.provider, .ollama, "Ollama answers")
            XCTAssertNil(kept?.baseURLOverride, "the address is not used")
            XCTAssertNil(kept?.apiKey, "the key is not sent")
            let config = settings.routingConfig(preferredProvider: .custom, preferredModel: "made-up-model", keys: .init(customServer: Self.madeUpKey), whimbrelCredentials: false)
            XCTAssertTrue(config.sensitive, "core gets Local-only mode and keeps a server elsewhere out of the chain")
            XCTAssertEqual(HotkeyPanelModel.destination(config), .localOnly)
        }

        for here in ["http://localhost:8080", "http://127.0.0.1:1234/v1", "http://[::1]:8080"] {
            settings.customBaseUrl = here
            settings.localOnlyMode = true
            XCTAssertTrue(settings.customOnThisMac, here)
            XCTAssertFalse(settings.customServerElsewhereInUse)
            XCTAssertTrue(settings.customAnswers, "a server on this Mac is local")
            let route = askStreamRoute(
                provider: .custom, modelLabel: "made-up-model", localOnlyMode: true, replacesOllama: false, whimbrelCredentials: nil,
                customServer: (address: here, isLocal: true), loadKey: load)
            XCTAssertEqual(route?.provider, .customLocal)
            XCTAssertEqual(route?.baseURLOverride, here)
            XCTAssertTrue(AskRunner.streamIsOnDevice(route, model: "made-up-model"))
        }

        // One of Ollama's cloud models behind a local address runs elsewhere: never local.
        settings.customBaseUrl = "http://localhost:11434"
        settings.customModel = "gpt-oss:120b-cloud"
        XCTAssertTrue(settings.customSetUp)
        XCTAssertFalse(settings.customOnThisMac)
        XCTAssertFalse(settings.customAnswers)

        // A copy kept on this computer still names the server: core decides, from the address, whether it may answer.
        settings.customModel = "made-up-model"
        settings.localOnlyMode = false
        let local = settings.routingConfig(preferredProvider: .custom, preferredModel: "made-up-model", keys: .init(), whimbrelCredentials: false).localOnly()
        XCTAssertTrue(local.sensitive)
        XCTAssertEqual(local.preferredProvider, "custom")
        XCTAssertEqual(local.customBaseUrl, "http://localhost:11434")
        XCTAssertEqual(settings.routingConfig(preferredProvider: .anthropic, preferredModel: "m", keys: .init(), whimbrelCredentials: false).localOnly().preferredProvider, "ollama")
    }

    @MainActor func testWhereTheTextGoesNamesTheCustomServer() {
        let settings = RoutingSettings()
        settings.customModel = "made-up-model"
        settings.customBaseUrl = "http://localhost:8080"
        let here = settings.routingConfig(preferredProvider: .custom, preferredModel: "made-up-model", keys: .init(), whimbrelCredentials: false)
        XCTAssertEqual(HotkeyPanelModel.destination(here), .local)
        XCTAssertEqual(HotkeyPanelModel.destinationText(here), "This will be answered on this computer")
        settings.customBaseUrl = "http://192.168.1.20:8080"
        let onNetwork = settings.routingConfig(preferredProvider: .custom, preferredModel: "made-up-model", keys: .init(), whimbrelCredentials: false)
        XCTAssertEqual(HotkeyPanelModel.destination(onNetwork), .local)
        settings.customBaseUrl = "https://93.184.216.34"
        let elsewhere = settings.routingConfig(preferredProvider: .custom, preferredModel: "made-up-model", keys: .init(), whimbrelCredentials: false)
        XCTAssertEqual(HotkeyPanelModel.destination(elsewhere), .hosted(provider: "custom"))
        XCTAssertEqual(HotkeyPanelModel.destinationText(elsewhere), "The text above will be sent to your custom server")

        XCTAssertTrue(AskRunner.madeOnThisComputer(provider: "custom_local", model: "made-up-model", keptLocal: false))
        XCTAssertFalse(AskRunner.madeOnThisComputer(provider: "custom", model: "made-up-model", keptLocal: false))

        // "What leaves this Mac": the row is on only for a server elsewhere, and off in Local-only mode.
        func providers(_ custom: Bool, localOnly: Bool = false) -> YourData.Outbound {
            YourData.outbound(YourData.Inputs(
                hostedProviders: [], localOnly: localOnly, syncOn: false, syncDevices: 0, googleAccounts: [], typesafeOn: false,
                customServer: custom))[0]
        }
        XCTAssertTrue(providers(true).active)
        XCTAssertEqual(providers(true).state, "Custom server.")
        XCTAssertTrue(providers(true).sees.contains("Your custom server receives the text needed for each request, at the address you entered."))
        XCTAssertFalse(providers(false).active)
        XCTAssertEqual(providers(false).state, "No hosted keys. Only local models run.")
        XCTAssertFalse(providers(true, localOnly: true).active)

        // A routine set to Default says so only when the server is elsewhere.
        settings.customBaseUrl = "http://192.168.1.20:8080"
        settings.preferredProvider = .custom
        XCTAssertEqual(CustomRoutineAdapter.hostedProvider(modelPref: "default", routing: settings), CustomRoutineAdapter.customServerMark)
        settings.customBaseUrl = "http://localhost:8080"
        XCTAssertNil(CustomRoutineAdapter.hostedProvider(modelPref: "default", routing: settings))
        settings.customModel = ""
        XCTAssertNil(CustomRoutineAdapter.hostedProvider(modelPref: "default", routing: settings), "not set up: Ollama runs the routine")
    }

    func testCustomServerWordsForTheCardAndForAFailure() throws {
        XCTAssertEqual(RoutingSettings.contextTokens(from: ""), .some(nil))
        XCTAssertEqual(RoutingSettings.contextTokens(from: " 0 "), .some(nil))
        XCTAssertEqual(RoutingSettings.contextTokens(from: "131072"), .some(131072))
        XCTAssertNil(RoutingSettings.contextTokens(from: "8k"))
        XCTAssertNil(RoutingSettings.contextTokens(from: "-1"))
        XCTAssertNil(RoutingSettings.contextTokens(from: "1.5"))
        XCTAssertNil(RoutingSettings.contextTokens(from: "4294967296"), "core keeps it in 32 bits")

        XCTAssertEqual(AIAdapter.customProblemLine("needs_https"), "A server on the public internet needs an address that starts with https://.")
        XCTAssertEqual(AIAdapter.customProblemLine("refused"), "The server answered but refused the request. Check the key.")
        XCTAssertEqual(AIAdapter.customProblemLine("unreachable"), "Whimbrel couldn't reach the server. Check that it is running and that the address and port are right.")
        XCTAssertEqual(AIAdapter.customProblemLine("a code this build does not know"), AIAdapter.customProblemLine("unreachable"))
        XCTAssertEqual(
            AIAdapter.customCheckLine(CoreCustomServerCheck(scope: "private_network", models: ["a", "b", "c"], problem: nil)),
            "This server is on your private network or Tailscale. Models found: 3.")
        XCTAssertEqual(AIAdapter.customCheckLine(CoreCustomServerCheck(scope: "this_computer", models: [], problem: "unreachable")), "This server is on this Mac.")
        XCTAssertNil(AIAdapter.customCheckLine(CoreCustomServerCheck(scope: nil, models: [], problem: "invalid")))
        XCTAssertEqual(AIAdapter.customModelControl(models: [], selection: "typed"), .text(value: "typed"))
        XCTAssertEqual(AIAdapter.customModelControl(models: ["a", "b"], selection: "b"), .picker(options: ["a", "b"], selection: "b"))
        XCTAssertEqual(AIAdapter.customModelControl(models: ["a", "b"], selection: "typed"), .picker(options: ["typed", "a", "b"], selection: "typed"))

        XCTAssertNil(AIAdapter.customProviderNote(isCustom: false, localOnly: true, setUp: false, onThisMac: false))
        XCTAssertNil(AIAdapter.customProviderNote(isCustom: true, localOnly: false, setUp: true, onThisMac: false))
        XCTAssertEqual(AIAdapter.customProviderNote(isCustom: true, localOnly: true, setUp: true, onThisMac: true),
                       "Local-only mode is on: AI requests go to your custom server on this Mac.")
        XCTAssertEqual(AIAdapter.customProviderNote(isCustom: true, localOnly: false, setUp: false, onThisMac: false),
                       "Your custom server needs an address and a model, so requests go to Ollama for now. Set it up under Providers.")

        for provider in ["custom", "custom_local"] {
            let error = try JSONDecoder().decode(CoreLLMError.self, from: Data(#"{"kind":"provider_failure","reason":{"kind":"network","provider":"\#(provider)"}}"#.utf8))
            XCTAssertEqual(error, .providerFailureBecause(.customServerUnreachable))
            XCTAssertEqual(error.userFacingMessage, "Whimbrel couldn't reach your custom server. Check that it is running, and its address in Settings → AI.")
        }
        let other = try JSONDecoder().decode(CoreLLMError.self, from: Data(#"{"kind":"provider_failure","reason":{"kind":"network","provider":"ollama"}}"#.utf8))
        XCTAssertEqual(other, .providerFailure, "any other provider keeps the general line")
        XCTAssertEqual(CoreLLMError.providerNames["custom_local"], "Custom server")
    }
}
