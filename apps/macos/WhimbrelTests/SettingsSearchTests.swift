import XCTest
@testable import Whimbrel

final class SettingsSearchTests: XCTestCase {
    func testEmptyQueryReturnsNothing() {
        XCTAssertEqual(SettingsSearch.results(for: ""), [])
    }

    func testWhitespaceQueryReturnsNothing() {
        XCTAssertEqual(SettingsSearch.results(for: "   \n\t "), [])
    }

    func testFindsLocalOnlyByTitle() {
        XCTAssertTrue(SettingsSearch.results(for: "local").map(\.id).contains("ai.localOnly"))
    }

    func testFindsPlanByKeyword() {
        let hits = SettingsSearch.results(for: "refund")
        XCTAssertFalse(hits.isEmpty)
        XCTAssertTrue(hits.contains { $0.section == .plan })
    }

    func testDiacriticAndCaseInsensitive() {
        let plain = SettingsSearch.results(for: "local").map(\.id)
        XCTAssertEqual(SettingsSearch.results(for: "LOCÁL").map(\.id), plain)
        XCTAssertEqual(SettingsSearch.results(for: "  loCal ").map(\.id), plain)
    }

    func testTitleMatchesComeBeforeKeywordOnlyMatches() {
        let hits = SettingsSearch.results(for: "local")
        let firstKeywordOnly = hits.firstIndex { !$0.title.localizedStandardContains("local") }
        let lastTitle = hits.lastIndex { $0.title.localizedStandardContains("local") }
        if let k = firstKeywordOnly, let t = lastTitle { XCTAssertLessThan(t, k) }
    }

    func testRegexCharactersDoNotCrash() {
        for q in ["[a", "\\", ".*", "+"] {
            XCTAssertEqual(SettingsSearch.results(for: q), [], "query \(q)")
        }
        // "(" is plain text, so every title that contains one is found.
        XCTAssertEqual(SettingsSearch.results(for: "(").map(\.id), ["ai.imageSearch", "connectors.cloudApps"])
    }

    func testSignOutDoesNotFindDeleteAccount() {
        XCTAssertFalse(SettingsSearch.results(for: "sign out").map(\.id).contains("devices.deleteAccount"))
    }

    func testFindsPermissionsEntry() {
        XCTAssertTrue(SettingsSearch.results(for: "microphone").map(\.id).contains("general.permissions"))
    }

    func testNoMatchReturnsEmpty() {
        XCTAssertEqual(SettingsSearch.results(for: "zzzzqxj"), [])
    }

    func testTellAFriendIsFoundInSyncAndDevicesByItsTitleAndByShare() {
        for query in ["tell a friend", "share", "friend"] {
            let hit = SettingsSearch.results(for: query).first { $0.id == "devices.tellAFriend" }
            XCTAssertEqual(hit?.section, .devices, query)
        }
    }

    /// MCP relay (task 11): the cloud apps card is found by its title, by claude.ai and by the words people use.
    func testSettingsSearchFindsCloudApps() {
        for query in ["claude.ai", "cloud apps", "custom connector", "relay"] {
            let hit = SettingsSearch.results(for: query).first { $0.id == "connectors.cloudApps" }
            XCTAssertEqual(hit?.section, .connectors, query)
        }
        XCTAssertEqual(SettingsAnchorID.connectorsCloudApps.rawValue, "connectors.cloudApps")
        XCTAssertTrue(SettingsAnchorID.connectors.all.contains("connectors.cloudApps"))
    }

    func testEntryIdsAreUnique() {
        let ids = SettingsSearch.entries.map(\.id)
        XCTAssertEqual(ids.count, Set(ids).count)
    }

    func testEveryEntryAnchorExistsInSource() throws {
        // apps/macos/WhimbrelTests/SettingsSearchTests.swift -> apps/macos/Whimbrel/UI
        let ui = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Whimbrel/UI")
        let files = try XCTUnwrap(FileManager.default.enumerator(
            at: ui, includingPropertiesForKeys: [.isRegularFileKey],
            options: [.skipsHiddenFiles, .skipsPackageDescendants]))
        var source = ""
        for case let url as URL in files where url.pathExtension == "swift" {
            guard (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true else { continue }
            source += try String(contentsOf: url, encoding: .utf8) + "\n"
        }
        XCTAssertFalse(source.isEmpty, "no sources found under \(ui.path)")
        for entry in SettingsSearch.entries {
            let needle = ".settingsAnchor(\"\(entry.id)\")"
            let count = source.components(separatedBy: needle).count - 1
            // The redrawn sections anchor their rows through `SettingsAnchorID`, which the redesign tests check against the
            // registry. A literal call remains only in a pane that the Settings window still hosts or whose helpers are still
            // used, and then once.
            let allowed = entry.inClassicPane ? 1 : 0
            XCTAssertLessThanOrEqual(count, allowed, "anchor \(entry.id) appears \(count) times in the UI source, at most \(allowed) expected")
        }

        // Orphans: a call site whose id is not in the registry.
        let known = Set(SettingsSearch.entries.map(\.id))
        let prefix = ".settingsAnchor(\""
        for piece in source.components(separatedBy: prefix).dropFirst() {
            guard let end = piece.firstIndex(of: "\"") else { continue }
            let id = String(piece[..<end])
            XCTAssertTrue(known.contains(id), "orphan anchor \(id) is not in the registry")
        }
    }

    // Issue 1055: titles and keywords in the app's language, with the English words still working.

    func testKeywordListsSplitAtCommas() {
        XCTAssertEqual(SettingsSearch.words(in: "erase, wipe,  remove data ,"), ["erase", "wipe", "remove data"])
        XCTAssertEqual(SettingsSearch.words(in: ""), [])
    }

    func testEnglishEntriesCarryTheirEnglishKeywords() {
        for entry in SettingsSearch.entries {
            XCTAssertFalse(entry.keywords.isEmpty, entry.id)
            XCTAssertFalse(entry.localizedTitle.isEmpty, entry.id)
            XCTAssertFalse(entry.localizedKeywords.isEmpty, entry.id)
        }
        XCTAssertTrue(SettingsSearch.results(for: "wipe").map(\.id).contains("capture.delete"))
    }

    func testTitlesAndKeywordsHaveGermanTranslations() {
        var german = LocalizedStringResource("erase, wipe, remove data")
        german.locale = Locale(identifier: "de")
        let words = SettingsSearch.words(in: String(localized: german))
        XCTAssertFalse(words.isEmpty)
        XCTAssertNotEqual(words, ["erase", "wipe", "remove data"])
        var title = LocalizedStringResource("Appearance")
        title.locale = Locale(identifier: "de")
        XCTAssertNotEqual(String(localized: title), "Appearance")
    }

    // Issue 1055, part 2: rows inside a card are found through the card's entry; short queries match word starts.

    func testRowsInsideACardAreFound() {
        XCTAssertTrue(SettingsSearch.results(for: "conversations").map(\.id).contains("capture.retention"))
        XCTAssertTrue(SettingsSearch.results(for: "shrink images").map(\.id).contains("capture.media"))
        XCTAssertTrue(SettingsSearch.results(for: "monthly budget").map(\.id).contains("ai.anthropicKey"))
        XCTAssertTrue(SettingsSearch.results(for: "sync to devices").map(\.id).contains("ai.openrouterKey"))
        XCTAssertTrue(SettingsSearch.results(for: "openrouter model").map(\.id).contains("ai.openrouterKey"))
        XCTAssertEqual(SettingsSearch.results(for: "image search").first?.id, "ai.imageSearch")
    }

    func testShortQueriesMatchOnlyAtTheStartOfAWord() {
        XCTAssertEqual(SettingsSearch.matchStrength("Remember people's voices", "vo"), 2)
        XCTAssertEqual(SettingsSearch.matchStrength("Ollama", "ll"), 1)
        XCTAssertEqual(SettingsSearch.matchStrength("Ollama", "zz"), 0)
        // Not "ll": Ollama's "llm" keyword starts a word, so "ll" rightly finds it. "am" is only inside "Ollama".
        XCTAssertEqual(SettingsSearch.matchStrength("Ollama", "am"), 1)
        XCTAssertFalse(SettingsSearch.results(for: "am").map(\.id).contains("ai.ollama"))
        XCTAssertTrue(SettingsSearch.results(for: "oll").map(\.id).contains("ai.ollama"))
    }

    func testWordStartMatchesComeFirst() {
        // "Anthropic API Key" has "key" as a word; "Hotkey panel" has it inside one.
        let ids = SettingsSearch.results(for: "key").map(\.id)
        guard let anthropic = ids.firstIndex(of: "ai.anthropicKey"), let hotkey = ids.firstIndex(of: "capture.hotkey") else {
            return XCTFail("both should match: \(ids)")
        }
        XCTAssertLessThan(anthropic, hotkey)
    }
}
