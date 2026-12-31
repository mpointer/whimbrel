import SwiftUI

/// One searchable setting. `id` is also the scroll anchor on the row (`.settingsAnchor(id)`).
/// Titles repeat the control's English label; keywords are the other words people reach for.
/// Setting values are never indexed. Search matches the English words and their translations (issue 1055): the
/// title is its own catalog key, and the keywords are one key per entry, the English words joined with ", ", whose
/// translation is a comma-separated list. Results show `localizedTitle`.
struct SettingsSearchEntry: Equatable {
    let id: String
    /// The English title (its catalog key).
    let title: String
    let section: SettingsSection
    /// The English keywords.
    let keywords: [String]
    /// The title in the app's language.
    var localizedTitle: String
    /// The keywords in the app's language (the English ones again where there is no translation).
    var localizedKeywords: [String]
    /// False for a card the classic panes do not have (Tell a friend): it has no `.settingsAnchor` call there. The redrawn
    /// section carries its id through `SettingsAnchorID`, as for every redrawn row.
    var inClassicPane = true
}

enum SettingsSearch {
    /// `title` and `keywords` are literals, so the catalog extracts both; the English text is each resource's key.
    private static func e(_ id: String, _ title: LocalizedStringResource, _ section: SettingsSection, _ keywords: LocalizedStringResource,
                          inClassicPane: Bool = true) -> SettingsSearchEntry {
        SettingsSearchEntry(
            id: id, title: title.key, section: section, keywords: words(in: keywords.key),
            localizedTitle: String(localized: title), localizedKeywords: words(in: String(localized: keywords)),
            inClassicPane: inClassicPane)
    }

    /// A comma-separated keyword list, split and trimmed.
    static func words(in list: String) -> [String] {
        list.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    static let entries: [SettingsSearchEntry] = [
        // General
        e("general.update", "Check for Updates", .general, "update, version, upgrade, restart, new version"),
        e("general.language", "Language", .general, "locale, translate, translation, espanol, french, german"),
        e("general.writeIn", "Write notes and summaries in", .general, "language, output language, summaries"),
        e("general.appearance", "Appearance", .general, "dark mode, light mode, theme, system, colors"),
        e("general.permissions", "Permissions", .general, "microphone, accessibility, screen recording, permission, notifications, access"),
        e("general.skin", "Skin", .general, "theme, gallery, colors, make a skin, look"),
        // Profile
        e("profile.use", "Use my profile in summaries and answers", .profile, "about me, personalize, context"),
        e("profile.suggest", "Suggest additions from my meetings", .profile, "suggestions, learned facts"),
        e("profile.about", "About me and my work", .profile, "name, role, organization, bio"),
        e("profile.facts", "Learned facts", .profile, "memory, remember, facts"),
        // Plan & billing
        e("plan.summary", "Plan & billing", .plan, "plus, cloud, subscription, refund, invoice, cancel, upgrade, price, payment"),
        e("plan.manage", "Manage subscription", .plan, "cancel, refund, invoice, payment method, stripe, billing portal"),
        e("plan.provider", "Use Whimbrel AI as your provider", .plan, "allowance, credit, plus ai, hosted ai"),
        // Capture & Privacy
        e("capture.yourData", "Your data", .capture, "privacy, what leaves this mac, storage, folder"),
        e("capture.export", "Export everything", .capture, "download, backup, markdown, json, take my data"),
        e("capture.delete", "Delete everything on this Mac", .capture, "erase, wipe, remove data"),
        e("capture.obsidian", "Keep an Obsidian vault up to date", .capture, "notes, markdown, vault"),
        e("capture.encryption", "Database encryption", .capture, "encrypt, passphrase, database, protect, password, key"),
        e("capture.screenCaptures", "Show screen captures in Library", .capture, "recent, screen text, ocr"),
        e("capture.excludeApps", "Exclude apps from screen-text capture", .capture, "ignore, block, blocklist, privacy, password manager"),
        e("capture.excludeSites", "Sites never captured", .capture, "websites, domains, block, private"),
        e("capture.hotkey", "Hotkey panel", .capture, "shortcut, keyboard, global, ask"),
        e("capture.retention", "Retention", .capture, "delete old, keep, history, days, purge, expire, screen text, meetings and recordings, conversations"),
        e("capture.media", "Media", .capture, "media folder, audio, recordings, slides, location, disk, compress audio after, delete audio after, shrink images after"),
        e("capture.storage", "Storage", .capture, "free up space, disk, space, compact, clean up"),
        // Meetings
        e("meetings.recordingNotice", "Remind me to tell people I'm recording", .meetings, "consent, notice, disclosure, legal"),
        e("meetings.autoStart", "Auto-start recording for calendar meetings", .meetings, "calendar, prompt, lead time, automatic"),
        e("meetings.liveTranscript", "Live transcript during meetings", .meetings, "captions, realtime, real time"),
        e("meetings.heuristic", "Detect meetings with no calendar entry", .meetings, "zoom, teams, detection, ad hoc"),
        e("meetings.snapshots", "Save slides and shared screens", .meetings, "snapshots, presentation, screenshots"),
        e("meetings.voices", "Remember people's voices", .meetings, "speaker, names, diarization, voice"),
        e("meetings.transcription", "Transcription", .meetings, "whisper, model, quality, speed, accuracy, diarization"),
        e("meetings.multilingual", "I have meetings in other languages", .meetings, "multilingual, language, translate"),
        // AI
        e("ai.localOnly", "Local-only mode", .ai, "offline, private, ollama, no cloud, privacy"),
        e("ai.whimbrelAI", "Whimbrel AI", .ai, "allowance, credit, balance, plus, prepaid, top up"),
        e("ai.anthropicKey", "Anthropic API Key", .ai, "api key, claude, key, monthly budget, sync to devices"),
        e("ai.openaiKey", "OpenAI API Key", .ai, "api key, gpt, chatgpt, key, monthly budget, sync to devices"),
        e("ai.googleKey", "Google API Key", .ai, "api key, gemini, key, monthly budget, sync to devices"),
        e("ai.openrouterKey", "OpenRouter API Key", .ai, "api key, key, monthly budget, sync to devices, openrouter model"),
        e("ai.ollama", "Ollama", .ai, "local model, offline, llm, gemma"),
        e("ai.customServer", "Custom server", .ai, "openai compatible, own server, lm studio, llama.cpp, vllm, server address, tailscale, lan", inClassicPane: false),
        e("ai.provider", "Default provider", .ai, "preferred provider, routing, which ai"),
        e("ai.model", "Default model", .ai, "preferred model, choose model, llm"),
        e("ai.dailyCap", "Daily cap per identity", .ai, "cents, limit, spend, budget, cost"),
        e("ai.spend", "Spend today", .ai, "usage, cost, budget"),
        e("ai.usage", "Model usage", .ai, "cost, tokens, spending, last 30 days"),
        e("ai.typesafe", "Reply priorities", .ai, "typesafe, email priority, rank, reply"),
        e("ai.prompts", "Prompts", .ai, "instructions, custom, tune, reset"),
        e("ai.imageSearch", "Image Search Key (Brave Search)", .ai, "image search, brave search, skin images", inClassicPane: false),
        // Topics
        e("topics.list", "Topics", .topics, "customers, projects, products, clients"),
        e("topics.add", "Add topic", .topics, "new topic, aliases"),
        e("topics.names", "Names I go by", .topics, "my name, nicknames, steps"),
        // Sync & Devices
        e("devices.overview", "Devices", .devices, "sync, macs, sign in, approve, account"),
        e("devices.syncNow", "Sync now", .devices, "sync, refresh, upload"),
        e("devices.name", "This device's name", .devices, "rename, device name"),
        e("devices.phone", "Whimbrel on your phone", .devices, "iphone, android, mobile, phone, beta, qr"),
        e("devices.deleteAccount", "Delete my sync account", .devices, "remove account, erase"),
        e("devices.backups", "Backups", .devices, "backup, restore, recovery key, back up now, history", inClassicPane: false),
        e("devices.tellAFriend", "Tell a friend", .devices, "share, recommend, invite, link, copy message, friend", inClassicPane: false),
        // Connectors
        e("connectors.calendar", "Google Calendar", .connectors, "calendar, accounts, connect, add account"),
        e("connectors.gmail", "Gmail", .connectors, "email, mail, google, accounts"),
        e("connectors.outlook", "Outlook 365", .connectors, "microsoft, email, calendar, office"),
        e("connectors.ownClient", "Use your own Google Cloud project", .connectors, "oauth, client id, client secret"),
        e("connectors.mcp", "MCP Clients", .connectors, "claude desktop, token, server, assistant, revoke"),
        e("connectors.cloudApps", "Use from claude.ai and other cloud apps (Plus)", .connectors,
          "claude.ai, claude, cloud apps, outlook, relay, remote, custom connector, add a cloud app, approved apps", inClassicPane: false),
    ]

    /// Queries this short match only at the start of a word, so "ai" finds "AI" and not "maintain" (issue 1055).
    static let shortQuery = 3

    /// How `query` sits in `text`, ignoring case and accents: 2 at the start of a word, 1 only inside a word, 0 not at all.
    static func matchStrength(_ text: String, _ query: String) -> Int {
        let fold = { (s: String) in s.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil) }
        let t = fold(text), q = fold(query)
        guard !q.isEmpty else { return 0 }
        var found = 0
        var from = t.startIndex
        while from < t.endIndex, let r = t.range(of: q, range: from..<t.endIndex) {
            if r.lowerBound == t.startIndex { return 2 }
            let before = t[t.index(before: r.lowerBound)]
            if !before.isLetter && !before.isNumber { return 2 }
            found = 1
            from = t.index(after: r.lowerBound)
        }
        return found
    }

    /// Entries matching `query` in the title, a keyword (English or translated) or the section's title: case- and
    /// diacritic-insensitive, never a regular expression. Title matches come first; within each, matches at the start of
    /// a word come before matches inside one. A query shorter than `shortQuery` matches only at the start of a word.
    static func results(for query: String, word: WorkWord = .current) -> [SettingsSearchEntry] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { return [] }
        let least = q.count < shortQuery ? 2 : 1
        let best = { (texts: [String]) in texts.map { matchStrength($0, q) }.max() ?? 0 }
        var tiers: [[SettingsSearchEntry]] = [[], [], [], []]
        for entry in entries {
            let title = best([entry.title, entry.localizedTitle])
            if title >= least {
                tiers[title == 2 ? 0 : 1].append(entry)
                continue
            }
            // The Topics page is also found by the word the person chose for the work they track.
            let chosen = entry.id == "topics.list" ? word.searchWords : []
            let other = best(entry.keywords + entry.localizedKeywords + [entry.section.title] + chosen)
            if other >= least { tiers[other == 2 ? 2 : 3].append(entry) }
        }
        return tiers.flatMap { $0 }
    }
}

/// Which anchor was just chosen from search, so its row can tint for a moment.
@MainActor
final class SettingsSearchState: ObservableObject {
    @Published private(set) var highlighted: String?
    private var clearTask: Task<Void, Never>?

    func flash(_ id: String) {
        clearTask?.cancel()
        highlighted = id
        clearTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            guard !Task.isCancelled else { return }
            self?.highlighted = nil
        }
    }
}

private struct SettingsSearchStateKey: EnvironmentKey {
    static let defaultValue: SettingsSearchState? = nil
}

extension EnvironmentValues {
    var settingsSearchState: SettingsSearchState? {
        get { self[SettingsSearchStateKey.self] }
        set { self[SettingsSearchStateKey.self] = newValue }
    }
}

private struct SettingsAnchorTint: View {
    let id: String
    @Environment(\.settingsSearchState) private var state

    var body: some View {
        if let state { Observed(state: state, id: id) }
    }

    private struct Observed: View {
        @ObservedObject var state: SettingsSearchState
        let id: String

        var body: some View {
            RoundedRectangle(cornerRadius: Radius.control)
                .fill(Color.whimbrelSelection)
                .padding(-4)
                .opacity(state.highlighted == id ? 1 : 0)
                .animation(.easeInOut(duration: 0.3), value: state.highlighted)
                .allowsHitTesting(false)
        }
    }
}

extension View {
    /// Marks a settings row as a search target: the scroll anchor, plus a brief highlight when chosen from search.
    func settingsAnchor(_ id: String) -> some View {
        self.id(id).background { SettingsAnchorTint(id: id) }
    }
}
