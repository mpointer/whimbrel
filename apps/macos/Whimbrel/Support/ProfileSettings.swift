import Foundation

struct ProfileFact: Codable, Identifiable, Equatable {
    var id: String
    var text: String
    var sourceMeetingId: Int64?
}

enum ProfileComposer {
    static let maxChars = 2000
    static let maxFactChars = 200
    static let maxFacts = 30

    /// The block core receives as `RoutingConfig.profile`: labelled lines, blank ones skipped, capped.
    static func compose(name: String, role: String, organization: String, about: String, facts: [ProfileFact]) -> String {
        var lines: [String] = []
        for (label, value) in [("Name", name), ("Role", role), ("Organization", organization), ("About", about)] {
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { lines.append("\(label): \(trimmed)") }
        }
        let texts = facts.map { $0.text.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !texts.isEmpty { lines.append("Facts:\n" + texts.map { "- \($0)" }.joined(separator: "\n")) }
        return String(lines.joined(separator: "\n").prefix(maxChars))
    }

    /// Lowercase, collapse whitespace, drop trailing punctuation: the key for "same fact" (mirrors core).
    static func normalize(_ text: String) -> String {
        let collapsed = text.split(whereSeparator: \.isWhitespace).joined(separator: " ").lowercased()
        return String(collapsed.reversed().drop(while: { $0.isPunctuation }).reversed())
    }
}

/// The user's Profile: four fields and a list of facts, per person, so synced. Reaches core as
/// `RoutingConfig.profile` (empty when the switch is off). See
/// docs/superpowers/specs/2026-10-06-profile-design.md.
/// The word the person chose for the work they track (issue 1403): "Clients" unless they chose another. It syncs as
/// three profile settings, `profile.workWord`, `profile.workWordOne` and `profile.workWordMany`, the same names on
/// every device. Each listed word has its own full sentences, because many languages change the words around it. A
/// word of the person's own is shown as typed, in sentences written to work with any word. The data never changes.
struct WorkWord: Equatable {
    static let client = "client"
    static let custom = "custom"
    /// The listed words, in the order Settings offers them.
    static let listed = [client, "customer", "project", "engagement", "product", "matter", "case", "account"]
    /// The names of the three settings, after `profile.`.
    static let wordField = "workWord"
    static let oneField = "workWordOne"
    static let manyField = "workWordMany"

    /// One of `listed`, or `custom`.
    let word: String
    /// The person's own word for one and for many, when `word` is `custom`.
    let one: String
    let many: String
    /// The client threads switch. Off: a stored or synced word is not used, and every text is what the app said before
    /// there was a word to choose.
    let on: Bool

    /// Unset, a value this build does not know, or an own word with no word for many: "Clients".
    init(word: String = WorkWord.client, one: String = "", many: String = "", on: Bool = true) {
        let one = one.trimmingCharacters(in: .whitespacesAndNewlines)
        let many = many.trimmingCharacters(in: .whitespacesAndNewlines)
        self.on = on
        if !on {
            (self.word, self.one, self.many) = (Self.client, "", "")
        } else if word == Self.custom, !many.isEmpty {
            (self.word, self.one, self.many) = (word, one, many)
        } else {
            (self.word, self.one, self.many) = (Self.listed.contains(word) ? word : Self.client, "", "")
        }
    }

    /// The word as stored on this Mac, while the client threads switch is on.
    static var current: WorkWord { WorkWord(defaults: .standard, on: ClientThreadsSwitch.enabled) }

    /// The word as stored on this Mac, for the Clients tab: that tab is drawn only while the switch is on.
    static var stored: WorkWord { WorkWord(defaults: .standard) }

    init(defaults: UserDefaults, on: Bool = true) {
        func string(_ key: String) -> String { defaults.string(forKey: ProfileSettings.defaultsPrefix + key) ?? "" }
        self.init(word: string(Self.wordField), one: string(Self.oneField), many: string(Self.manyField), on: on)
    }

    /// The word for many: the tab's name, and a choice in Settings.
    static func manyTitle(_ word: String) -> String {
        switch word {
        case "customer": String(localized: "Customers", comment: "Home: the word the person chose for the work they track, as the name of the tab and as a choice in Settings.")
        case "project": String(localized: "Projects", comment: "Home: the word the person chose for the work they track, as the name of the tab and as a choice in Settings.")
        case "engagement": String(localized: "Engagements", comment: "Home: the word the person chose for the work they track, as the name of the tab and as a choice in Settings. An engagement is a piece of paid work for a client.")
        case "product": String(localized: "Products", comment: "Home: the word the person chose for the work they track, as the name of the tab and as a choice in Settings.")
        case "matter": String(localized: "Matters", comment: "Home: the word the person chose for the work they track, as the name of the tab and as a choice in Settings. A matter is a piece of legal work for a client.")
        case "case": String(localized: "Cases", comment: "Home: the word the person chose for the work they track, as the name of the tab and as a choice in Settings.")
        case "account": String(localized: "workWord.accounts", defaultValue: "Accounts", comment: "Home: the word the person chose for the work they track, as the name of the tab and as a choice in Settings. An account is a customer, not a sign-in.")
        default: String(localized: "Clients", comment: "Home: the tab that lists clients and topics, and the default word for the work a person tracks.")
        }
    }

    /// The name of Home's tab.
    var tabTitle: String { word == Self.custom ? many : Self.manyTitle(word) }

    /// "Clients and topics".
    var heading: String {
        switch word {
        case "customer": String(localized: "Customers and topics", comment: "Home: heading of the list, for people who chose this word for the work they track.")
        case "project": String(localized: "Projects and topics", comment: "Home: heading of the list, for people who chose this word for the work they track.")
        case "engagement": String(localized: "Engagements and topics", comment: "Home: heading of the list, for people who chose this word for the work they track.")
        case "product": String(localized: "Products and topics", comment: "Home: heading of the list, for people who chose this word for the work they track.")
        case "matter": String(localized: "Matters and topics", comment: "Home: heading of the list, for people who chose this word for the work they track.")
        case "case": String(localized: "Cases and topics", comment: "Home: heading of the list, for people who chose this word for the work they track.")
        case "account": String(localized: "Accounts and topics", comment: "Home: heading of the list, for people who chose this word for the work they track. An account is a customer.")
        case Self.custom: String(localized: "\(many) and topics", comment: "Home: heading of the list. The placeholder is the person's own word for the work they track, in the plural.")
        default: String(localized: "Clients and topics", comment: "Home, Clients tab: heading of the list of clients and topics.")
        }
    }

    /// "Show only this client". With a word of the person's own it names the row, which works with any word.
    func showOnlyTitle(name: String) -> String {
        switch word {
        case "customer": String(localized: "Show only this customer", comment: "Home, an opened row: filters Home to this one, for people who chose this word for the work they track.")
        case "project": String(localized: "Show only this project", comment: "Home, an opened row: filters Home to this one, for people who chose this word for the work they track.")
        case "engagement": String(localized: "Show only this engagement", comment: "Home, an opened row: filters Home to this one, for people who chose this word for the work they track.")
        case "product": String(localized: "Show only this product", comment: "Home, an opened row: filters Home to this one, for people who chose this word for the work they track.")
        case "matter": String(localized: "Show only this matter", comment: "Home, an opened row: filters Home to this one, for people who chose this word for the work they track.")
        case "case": String(localized: "Show only this case", comment: "Home, an opened row: filters Home to this one, for people who chose this word for the work they track.")
        case "account": String(localized: "Show only this account", comment: "Home, an opened row: filters Home to this one, for people who chose this word for the work they track.")
        case Self.custom: String(localized: "Show only \(name)", comment: "Home, an opened row: filters Home to this one. The placeholder is its name.")
        default: String(localized: "Show only this client", comment: "Client threads on Home, an opened client: filters Home to this client.")
        }
    }

    /// "Clients could not be loaded."
    var loadError: String {
        switch word {
        case "customer": String(localized: "Customers could not be loaded.", comment: "Home: the list could not be read, for people who chose this word for the work they track.")
        case "project": String(localized: "Projects could not be loaded.", comment: "Home: the list could not be read, for people who chose this word for the work they track.")
        case "engagement": String(localized: "Engagements could not be loaded.", comment: "Home: the list could not be read, for people who chose this word for the work they track.")
        case "product": String(localized: "Products could not be loaded.", comment: "Home: the list could not be read, for people who chose this word for the work they track.")
        case "matter": String(localized: "Matters could not be loaded.", comment: "Home: the list could not be read, for people who chose this word for the work they track.")
        case "case": String(localized: "Cases could not be loaded.", comment: "Home: the list could not be read, for people who chose this word for the work they track.")
        case "account": String(localized: "Accounts could not be loaded.", comment: "Home: the list could not be read, for people who chose this word for the work they track.")
        case Self.custom: String(localized: "\(many) could not be loaded.", comment: "Home: the list could not be read. The placeholder is the person's own word for the work they track, in the plural.")
        default: String(localized: "Clients could not be loaded.", comment: "Home, Clients tab: the list of clients could not be read.")
        }
    }

    /// The word for one: the heading over a topic page's delete, export, keep and exclude controls. An own word with
    /// no word for one reads "Client".
    var oneTitle: String {
        switch word {
        case "customer": String(localized: "workWord.customerOne", defaultValue: "Customer", comment: "The word for one of them, for people who chose this word for the work they track: a heading on its page. Its own word, not the word for a client, which many languages also use for a customer.")
        case "project": String(localized: "Project")
        case "engagement": String(localized: "Engagement", comment: "The word for one of them, for people who chose this word for the work they track: a heading on its page and its kind. An engagement is a piece of paid work for a client.")
        case "product": String(localized: "Product")
        case "matter": String(localized: "Matter", comment: "The word for one of them, for people who chose this word for the work they track: a heading on its page and its kind. A matter is a piece of legal work for a client.")
        case "case": String(localized: "Case", comment: "The word for one of them, for people who chose this word for the work they track: a heading on its page and its kind.")
        case "account": String(localized: "Account", comment: "The word for one of them, for people who chose this word for the work they track: a heading on its page and its kind. An account is a customer, not a sign-in.")
        case Self.custom where !one.isEmpty: one
        default: String(localized: "Client")
        }
    }

    /// What a topic of the customer kind is called: the chosen word when that word is a name for a customer (Clients,
    /// Customers, Accounts), and "Customer" otherwise.
    var customerKindLabel: String {
        guard on else { return String(localized: "Customer") }
        switch word {
        case Self.client, "account": return oneTitle
        default: return String(localized: "Customer")
        }
    }

    /// Words Settings search also finds the Topics page by: the chosen word, as shown.
    var searchWords: [String] { on ? [tabTitle, oneTitle] : [] }
}

@MainActor
final class ProfileSettings: ObservableObject {
    nonisolated static let defaultsPrefix = "com.mpointer.kestrel.profile."
    private static let prefix = defaultsPrefix
    private let defaults: UserDefaults

    nonisolated static func fieldKey(_ name: String) -> String { "profile.\(name)" }

    @Published var name: String { didSet { store("name", name) } }
    @Published var role: String { didSet { store("role", role) } }
    @Published var organization: String { didSet { store("organization", organization) } }
    @Published var about: String { didSet { store("about", about) } }
    /// "Other names people call you", comma-separated, for live question alerts.
    @Published var otherNames: String { didSet { store("other_names", otherNames) } }
    @Published var facts: [ProfileFact] { didSet { storeFacts() } }
    @Published var enabled: Bool { didSet { store("enabled", enabled ? "true" : "false") } }
    @Published var suggestEnabled: Bool { didSet { store("suggest_enabled", suggestEnabled ? "true" : "false") } }
    /// The word for the work the person tracks (issue 1403): one of `WorkWord.listed`, `custom`, or empty when never
    /// chosen, which reads as "Clients". The own word for one and for many follows.
    @Published var workWord: String { didSet { store(WorkWord.wordField, workWord) } }
    @Published var workWordOne: String { didSet { store(WorkWord.oneField, workWordOne) } }
    @Published var workWordMany: String { didSet { store(WorkWord.manyField, workWordMany) } }

    /// The word as chosen here, with its sentences.
    var word: WorkWord { WorkWord(word: workWord, one: workWordOne, many: workWordMany) }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        func string(_ key: String) -> String { defaults.string(forKey: Self.prefix + key) ?? "" }
        func flag(_ key: String) -> Bool { defaults.object(forKey: Self.prefix + key) == nil ? true : defaults.string(forKey: Self.prefix + key) == "true" }
        name = string("name")
        role = string("role")
        organization = string("organization")
        about = string("about")
        otherNames = string("other_names")
        enabled = flag("enabled")
        suggestEnabled = flag("suggest_enabled")
        workWord = string(WorkWord.wordField)
        workWordOne = string(WorkWord.oneField)
        workWordMany = string(WorkWord.manyField)
        facts = (try? JSONDecoder().decode([ProfileFact].self, from: Data(string("facts").utf8))) ?? []
    }

    private func store(_ key: String, _ value: String) {
        defaults.set(value, forKey: Self.prefix + key)
        SettingsFieldTimestamps.touch(Self.fieldKey(key))
    }

    private func storeFacts() {
        store("facts", Self.encode(facts))
    }

    private static func encode(_ facts: [ProfileFact]) -> String {
        (try? JSONEncoder().encode(facts)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
    }

    /// What core receives: empty when the switch is off or there is nothing written.
    var routingProfile: String {
        guard enabled else { return "" }
        return ProfileComposer.compose(name: name, role: role, organization: organization, about: about, facts: facts)
    }

    var factTexts: [String] { facts.map(\.text) }

    /// The names live question alerts listen for: the full name, the first name and each other
    /// name, trimmed, without repeats (ignoring case). Empty when nothing is set.
    nonisolated static func names(profileName: String, otherNames: String) -> [String] {
        let full = profileName.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        let first = full.split(separator: " ").first.map(String.init) ?? ""
        let others = otherNames.split(separator: ",").map { $0.split(whereSeparator: \.isWhitespace).joined(separator: " ") }
        var seen = Set<String>()
        return ([full, first] + others).filter { !$0.isEmpty && seen.insert($0.lowercased()).inserted }
    }

    var liveQuestionNames: [String] { Self.names(profileName: name, otherNames: otherNames) }

    /// True once the user has written anything (a field or a fact).
    var hasContent: Bool {
        [name, role, organization, about].contains { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } || !facts.isEmpty
    }

    /// Whether the daily suggestion job may call a model: the switch is on AND the user has
    /// engaged with the Profile. A profile nobody has written to never causes a send.
    var suggestionsActive: Bool { suggestEnabled && hasContent }

    /// A fact is one line: whitespace runs (including newlines) collapse to single spaces, so a fact
    /// cannot open a new section of a prompt.
    private static func oneLine(_ text: String) -> String {
        text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    private func isAcceptable(_ text: String, excluding id: String? = nil) -> Bool {
        let t = Self.oneLine(text)
        guard !t.isEmpty, t.count <= ProfileComposer.maxFactChars else { return false }
        let key = ProfileComposer.normalize(t)
        return !facts.contains { $0.id != id && ProfileComposer.normalize($0.text) == key }
    }

    @discardableResult
    func addFact(_ text: String, sourceMeetingId: Int64?) -> Bool {
        guard facts.count < ProfileComposer.maxFacts, isAcceptable(text) else { return false }
        facts.append(ProfileFact(id: UUID().uuidString, text: Self.oneLine(text), sourceMeetingId: sourceMeetingId))
        return true
    }

    @discardableResult
    func updateFact(id: String, text: String) -> Bool {
        guard let index = facts.firstIndex(where: { $0.id == id }), isAcceptable(text, excluding: id) else { return false }
        facts[index].text = Self.oneLine(text)
        return true
    }

    func removeFact(id: String) { facts.removeAll { $0.id == id } }

    // MARK: settings sync

    /// Current values keyed for `SettingsSyncCoordinator.gatherLocalSettings`.
    func syncValues() -> [(key: String, value: String)] {
        [
            (Self.fieldKey("name"), name), (Self.fieldKey("role"), role),
            (Self.fieldKey("organization"), organization), (Self.fieldKey("about"), about),
            (Self.fieldKey("other_names"), otherNames),
            (Self.fieldKey("facts"), Self.encode(facts)),
            (Self.fieldKey("enabled"), enabled ? "true" : "false"),
            (Self.fieldKey("suggest_enabled"), suggestEnabled ? "true" : "false"),
            (Self.fieldKey(WorkWord.wordField), workWord), (Self.fieldKey(WorkWord.oneField), workWordOne),
            (Self.fieldKey(WorkWord.manyField), workWordMany),
        ]
    }

    /// Applies one pulled value; false (not applied) on an unknown key or a value that does not parse.
    func apply(fieldKey: String, value: String) -> Bool {
        switch fieldKey {
        case Self.fieldKey("name"): name = value
        case Self.fieldKey("role"): role = value
        case Self.fieldKey("organization"): organization = value
        case Self.fieldKey("about"): about = value
        case Self.fieldKey("other_names"): otherNames = value
        case Self.fieldKey("facts"):
            guard let decoded = try? JSONDecoder().decode([ProfileFact].self, from: Data(value.utf8)) else { return false }
            facts = decoded
        case Self.fieldKey("enabled"), Self.fieldKey("suggest_enabled"):
            guard value == "true" || value == "false" else { return false }
            if fieldKey == Self.fieldKey("enabled") { enabled = value == "true" } else { suggestEnabled = value == "true" }
        case Self.fieldKey(WorkWord.wordField):
            // A word a newer build added is not applied here: this Mac keeps the word it has.
            guard value.isEmpty || value == WorkWord.custom || WorkWord.listed.contains(value) else { return false }
            workWord = value
        case Self.fieldKey(WorkWord.oneField): workWordOne = value
        case Self.fieldKey(WorkWord.manyField): workWordMany = value
        default: return false
        }
        return true
    }
}
