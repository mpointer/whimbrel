import AppKit
import XCTest
import WhimbrelUI
@testable import Whimbrel

/// The pure parts of the redrawn Sync & Devices, Connectors and Automations sections, the last slice: the anchors, the
/// device rows, the shown-once values, the scope and client rows, the routine rules and the words. Nothing here opens a
/// window, reads the app's defaults or depends on the machine's language, time zone or date.
final class SettingsRedesignSyncConnectorsTests: XCTestCase {
    // MARK: Anchors and sections

    func testEachSectionDeclaresExactlyItsRegistryIds() {
        for (section, declared) in [(SettingsSection.devices, SettingsAnchorID.sync.all), (.connectors, SettingsAnchorID.connectors.all)] {
            let registry = SettingsSearch.entries.filter { $0.section == section }.map(\.id)
            XCTAssertEqual(Set(declared), Set(registry), "\(section)")
            XCTAssertEqual(declared.count, Set(declared).count, "\(section)")
            XCTAssertEqual(SettingsRedesign.declaredAnchorIDs(for: section), declared)
        }
        XCTAssertEqual(SettingsAnchorID.sync.all.count, 7)
        // Calendar, Gmail, Outlook, own client, MCP clients, and the cloud apps card (MCP relay, task 11).
        XCTAssertEqual(SettingsAnchorID.connectors.all.count, 6)
        // Routines have no search entries.
        XCTAssertTrue(SettingsSearch.entries.filter { $0.section == .automations }.isEmpty)
        XCTAssertEqual(SettingsRedesign.declaredAnchorIDs(for: .automations), [])
    }

    /// #1338: every search hit in Sync & Devices and Connectors is on the first page or on exactly one page, and the device
    /// list (approvals, the code check, the name), Sync now and deleting the account stay on the first page.
    func test_every_sync_and_connectors_search_hit_has_one_page_and_devices_stay_first() {
        let backups = WBackupsCardModel(heading: "Backups", statusText: nil, tone: .neutral, line: "Last backup today.")
        let sync = WSyncDevicesSettingsView.pages(labels: SyncDevicesAdapter.labels(), anchors: SettingsAnchorID.sync, phoneBeta: true, backups: backups, tellAFriend: true)
        let firstPage = [SettingsAnchorID.devicesOverview, .devicesSyncNow, .devicesName, .devicesDeleteAccount].map(\.rawValue)
        let syncRegistry = Set(SettingsSearch.entries.filter { $0.section == .devices }.map(\.id))
        XCTAssertEqual(Set(sync.flatMap(\.anchors)).union(firstPage), syncRegistry)
        XCTAssertTrue(Set(sync.flatMap(\.anchors)).isDisjoint(with: firstPage))
        XCTAssertTrue(sync.allSatisfy { !$0.title.isEmpty && !$0.summary.isEmpty && !syncRegistry.contains($0.id) })

        let a = SettingsAnchorID.connectors
        func service(_ anchor: String) -> WConnectorModel { WConnectorModel(heading: "Service", accounts: [], addTitle: "Add", addState: .idle, anchor: anchor) }
        let connectors = WConnectorsSettingsView.pages(
            labels: ConnectorsAdapter.labels(), anchors: a, calendar: service(a.calendar), gmail: service(a.gmail), outlook: service(a.outlook))
        let onPages = connectors.flatMap(\.anchors)
        let connectorsRegistry = Set(SettingsSearch.entries.filter { $0.section == .connectors }.map(\.id))
        XCTAssertEqual(onPages.count, Set(onPages).count)
        XCTAssertEqual(Set(onPages), connectorsRegistry)
        XCTAssertTrue(connectors.allSatisfy { !$0.title.isEmpty && !$0.summary.isEmpty && !connectorsRegistry.contains($0.id) })
    }

    func testNoSectionStillHostsAClassicPaneExceptDiagnostics() {
        for section in SettingsSection.allCases {
            XCTAssertEqual(SettingsRedesign.hostsClassicPanes(section), section == .diagnostics, "\(section)")
        }
    }

    func testEverySearchResultOfTheThreeSectionsOpensItsSection() {
        for entry in SettingsSearch.entries where [.devices, .connectors, .automations].contains(entry.section) {
            XCTAssertEqual(SettingsRedesign.section(forResult: entry.id), entry.section, entry.id)
        }
    }

    // MARK: Sync state and devices

    func testEverySyncStatusMapsToAPhase() {
        XCTAssertEqual(SyncDevicesAdapter.phase(.notSignedIn), .signedOut)
        XCTAssertEqual(SyncDevicesAdapter.phase(.signingIn), .signingIn)
        XCTAssertEqual(SyncDevicesAdapter.phase(.waitingForApproval), .waiting)
        XCTAssertEqual(SyncDevicesAdapter.phase(.waitingForGroupKey), .waiting)
        XCTAssertEqual(SyncDevicesAdapter.phase(.deviceLimit(kind: "computer", holders: [])), .deviceLimit)
        XCTAssertEqual(SyncDevicesAdapter.phase(.ready(tursoToken: "x", tursoDatabaseUrl: "y")), .ready)
        XCTAssertEqual(SyncDevicesAdapter.phase(.error("no")), .failed("no"))
        XCTAssertEqual(SyncDevicesAdapter.phase(.rateLimited), .failed(SyncDevicesAdapter.rateLimitedMessage))
        // #1339: a Mac removed from sync offers to ask again, except while a sign-in is running, waiting or done.
        XCTAssertEqual(SyncDevicesAdapter.phase(.error("revoked"), removed: true), .removed(nil))
        XCTAssertEqual(SyncDevicesAdapter.phase(.notSignedIn, removed: true), .removed(nil))
        // A failed ask says why under the removed state.
        XCTAssertEqual(SyncDevicesAdapter.phase(.error("revoked"), removed: true, requestFailure: "Try later"), .removed("Try later"))
        XCTAssertEqual(SyncDevicesAdapter.phase(.signingIn, removed: true), .signingIn)
        XCTAssertEqual(SyncDevicesAdapter.phase(.waitingForApproval, removed: true), .waiting)
    }

    private func record(_ id: String, key: String, status: String, platform: String? = "macos", name: String? = nil) -> SyncDeviceRecord {
        SyncDeviceRecord(id: id, accountId: "a", publicKey: key, name: name, platform: platform, status: status, enrolledAtUnixMs: 0, revokedAtUnixMs: nil)
    }

    func testDeviceRowsFlagTwoPendingDevicesThatShowTheSameCode() {
        let devices = [
            record("1", key: "k1", status: "pending", name: "Mac mini"), record("2", key: "k2", status: "pending", name: "Other"),
            record("3", key: "k3", status: "pending", name: "Third"), record("4", key: "k4", status: "approved", name: "Home"),
        ]
        let rows = SyncDevicesAdapter.rows(
            devices: devices, thisDeviceKey: "k4", runnerLastRanMs: nil, code: { ["k1": "111", "k2": "111", "k3": "222", "k4": "111"][$0] }, lastRan: { _ in "" })
        let byID = Dictionary(uniqueKeysWithValues: rows.map { ($0.id, $0) })
        XCTAssertEqual(["1", "2", "3", "4"].map { byID[$0]!.collides }, [true, true, false, false])
        XCTAssertEqual(byID["1"]!.code, .value("111"))
        XCTAssertFalse(byID["1"]!.approveIsEnabled)
        XCTAssertTrue(byID["3"]!.approveIsEnabled)
        XCTAssertEqual(byID["3"]!.approveKind, .secondary)
        XCTAssertFalse(byID["4"]!.canApprove)
        XCTAssertFalse(byID["4"]!.canResend, "this device's own key matches")
    }

    func testAPendingDeviceWithNoCodeCannotBeVerifiedAndTheRunnerCanOnlyBeRemoved() {
        let devices = [record("1", key: "k1", status: "pending", name: "Mac"), record("2", key: "k2", status: "approved", platform: "cloud")]
        let rows = SyncDevicesAdapter.rows(devices: devices, thisDeviceKey: "k0", runnerLastRanMs: 1_000, code: { _ in nil }, lastRan: { "ran \($0)" })
        XCTAssertEqual(rows[0].code, .unverifiable)
        XCTAssertEqual(rows[1].kind, .runner)
        XCTAssertEqual(rows[1].name, CloudRoutineCopy.runnerName)
        XCTAssertTrue(rows[1].canRemoveRunner)
        XCTAssertFalse(rows[1].canRevoke)
        XCTAssertEqual(rows[1].lastRan, "ran 1000")
        XCTAssertNil(rows[0].lastRan)
    }

    func testAnApprovedDeviceShowsWhenItLastSyncedAndAnUnknownTimeShowsNothing() {
        func device(_ id: String, status: String, seen: Int64?) -> SyncDeviceRecord {
            SyncDeviceRecord(id: id, accountId: "a", publicKey: "k\(id)", name: "Mac", platform: "macos", status: status, enrolledAtUnixMs: 0, revokedAtUnixMs: nil, lastSeenUnixMs: seen)
        }
        let rows = SyncDevicesAdapter.rows(
            devices: [device("1", status: "approved", seen: 5_000), device("2", status: "approved", seen: nil), device("3", status: "pending", seen: 5_000)],
            thisDeviceKey: "k0", runnerLastRanMs: nil, code: { _ in nil }, lastRan: { _ in "" }, lastSynced: { "synced \($0)" })
        let byID = Dictionary(uniqueKeysWithValues: rows.map { ($0.id, $0) })
        XCTAssertEqual(byID["1"]!.lastRan, "synced 5000")
        XCTAssertNil(byID["2"]!.lastRan)
        XCTAssertNil(byID["3"]!.lastRan)
    }

    // #1279: removed devices are hidden; this Mac first, then pending, then by last synced.
    private func seen(_ id: String, status: String = "approved", seen: Int64?, enrolled: Int64 = 0) -> SyncDeviceRecord {
        SyncDeviceRecord(
            id: id, accountId: "a", publicKey: "k\(id)", name: "Mac", platform: "macos", status: status, enrolledAtUnixMs: enrolled,
            revokedAtUnixMs: nil, lastSeenUnixMs: seen)
    }

    func testRevokedDevicesAreHidden() {
        let rows = SyncDevicesAdapter.rows(
            devices: [seen("1", seen: 1), seen("2", status: "revoked", seen: 2)], thisDeviceKey: "k1", runnerLastRanMs: nil, code: { _ in nil },
            lastRan: { _ in "" })
        XCTAssertEqual(rows.map(\.id), ["1"])
    }

    func testThisMacComesFirstThenPendingThenByLastSynced() {
        let devices = [
            seen("A", seen: 100), seen("B", seen: 300), seen("C", status: "pending", seen: nil), seen("D", seen: nil), seen("E", seen: 50),
        ]
        let rows = SyncDevicesAdapter.rows(devices: devices, thisDeviceKey: "kE", runnerLastRanMs: nil, code: { _ in nil }, lastRan: { _ in "" })
        XCTAssertEqual(rows.map(\.id), ["E", "C", "B", "A", "D"])
        XCTAssertEqual(rows.filter(\.isThisDevice).map(\.id), ["E"])
        XCTAssertTrue(rows[0].canRevoke, "this Mac keeps Remove: it is how a Mac leaves sync")
        XCTAssertFalse(rows[0].canResend)
        XCTAssertTrue(rows[2].canRevoke)
    }

    func testWithNoKeyOfItsOwnNoRowIsThisMac() {
        let rows = SyncDevicesAdapter.rows(
            devices: [seen("1", seen: 1), seen("2", seen: 2)], thisDeviceKey: nil, runnerLastRanMs: nil, code: { _ in nil }, lastRan: { _ in "" })
        XCTAssertTrue(rows.allSatisfy { !$0.isThisDevice && $0.canRevoke })
    }

    func testTheDeviceListDecodesWithAndWithoutLastSeen() throws {
        let json = #"[{"id":"1","accountId":"a","publicKey":"k","status":"approved","enrolledAtUnixMs":1,"lastSeenUnixMs":9},{"id":"2","accountId":"a","publicKey":"k2","status":"approved","enrolledAtUnixMs":1,"lastSeenUnixMs":null},{"id":"3","accountId":"a","publicKey":"k3","status":"approved","enrolledAtUnixMs":1}]"#
        let devices = try JSONDecoder().decode([SyncDeviceRecord].self, from: Data(json.utf8))
        XCTAssertEqual(devices.map(\.lastSeenUnixMs), [9, nil, nil])
    }

    func testAnUnnamedAndroidDeviceKeepsItsClassicName() {
        let rows = SyncDevicesAdapter.rows(devices: [record("1", key: "k", status: "approved", platform: "android")], thisDeviceKey: nil, runnerLastRanMs: nil, code: { _ in nil }, lastRan: { _ in "" })
        XCTAssertEqual(rows[0].name, String(localized: "Android phone"))
    }

    func testOnlyTheProvisionBundleIsASecretValue() {
        let values = SyncDevicesAdapter.provisionValues(RunnerProvision(provisionBundle: "bundle_example", approverPublicKey: "pub_example"), workerURL: "https://example.com")
        XCTAssertEqual(values.filter(\.isSecret).map(\.name), ["RUNNER_PROVISION"])
        XCTAssertEqual(values.count, 3)
    }

    // MARK: Shown once: nothing survives the close

    func testAShownTokenIsGoneFromItsStateOnceTheSheetCloses() {
        let secret = "whm_mcp_example_not_a_real_token"
        var state = WShownOnceState(values: ConnectorsAdapter.shownToken(secret))
        XCTAssertTrue(state.needsAskBeforeClosing)
        state.closed()
        XCTAssertTrue(state.values.isEmpty)
        XCTAssertFalse(String(reflecting: state).contains(secret))
    }

    func testNoConnectorsModelHasAFieldForASecret() {
        // The own client is an id and a flag; the secret has nowhere to live.
        let own = WOwnClientModel(isSaved: true, clientId: "id")
        XCTAssertEqual(Set(Mirror(reflecting: own).children.compactMap(\.label)), ["isSaved", "clientId", "error"])
        let row = WMcpClientRow(id: "1", name: "n", detail: "d")
        XCTAssertEqual(Set(Mirror(reflecting: row).children.compactMap(\.label)), ["id", "name", "detail", "revokedText"])
    }

    // MARK: Connectors

    func testTheAddFormOffersTheClassicScopesAndNotWrite() {
        let rows = ConnectorsAdapter.scopeRows(selected: ["memory"])
        XCTAssertEqual(rows.map(\.id), McpClientScopes.all)
        XCTAssertFalse(rows.map(\.id).contains(McpClientScopes.write))
        XCTAssertEqual(rows.filter(\.isOn).map(\.id), ["memory"])
        XCTAssertNotNil(rows.first { $0.id == McpClientScopes.googleData }?.detail)
    }

    func testAClientHoldingWriteIsListedInWordsAndARevokedOneCarriesItsDate() {
        let row = ConnectorsAdapter.clientRow(id: 7, name: "Desk", scopes: ["memory", "write"], createdMs: 1, revokedMs: 2, date: { "d\($0)" })
        XCTAssertEqual(row.id, "7")
        XCTAssertTrue(row.detail.contains(McpClientScopes.label("write")))
        XCTAssertTrue(row.detail.contains(McpClientScopes.label("memory")))
        XCTAssertNotNil(row.revokedText)
        XCTAssertNil(ConnectorsAdapter.clientRow(id: 8, name: "x", scopes: ["memory"], createdMs: 1, revokedMs: nil, date: { "\($0)" }).revokedText)
    }

    func testRemovingAGoogleAccountAsksWithTheClassicWords() {
        let ask = ConnectorsAdapter.removeQuestion(service: .gmail, revokes: false)
        XCTAssertEqual(ask.title, GoogleDisconnect.confirmationTitle)
        XCTAssertEqual(ask.message, GoogleDisconnect.confirmationMessage(for: .gmail, revokes: false))
    }

    func testTheClientIdAndSecretNeedBothAndSavingWhatIsSavedDoesNothing() {
        let saved = GoogleOAuthClient(clientId: "id", clientSecret: "s", isCustom: true)
        XCTAssertFalse(ConnectorsSettingsPane.canSaveCustomClient(id: "id", secret: "", saved: nil))
        XCTAssertTrue(ConnectorsSettingsPane.canSaveCustomClient(id: "id", secret: "s", saved: nil))
        XCTAssertFalse(ConnectorsSettingsPane.canSaveCustomClient(id: "id", secret: "s", saved: saved))
    }

    // MARK: Shown-once secrets reach the clipboard concealed

    /// Written to a private named pasteboard, never the general one, so the test cannot touch the owner's clipboard.
    func testACopiedSecretCarriesTheConcealedMarkAndTheText() {
        XCTAssertEqual(SettingsPasteboard.concealedType.rawValue, "org.nspasteboard.ConcealedType")
        let board = NSPasteboard(name: NSPasteboard.Name("whimbrel.test.\(UUID().uuidString)"))
        defer { board.releaseGlobally() }
        XCTAssertTrue(SettingsPasteboard.copy("whm_mcp_example_not_a_real_token", to: board))
        XCTAssertEqual(board.string(forType: .string), "whm_mcp_example_not_a_real_token")
        XCTAssertNotNil(board.data(forType: SettingsPasteboard.concealedType))
        XCTAssertTrue(board.types?.contains(SettingsPasteboard.concealedType) ?? false)
    }

    // MARK: Automations

    func testOnlyTheWriteCapableRoutinesOfferAutoApprove() {
        XCTAssertTrue(AutomationsAdapter.performsWriteActions(template: "eod_recap"))
        XCTAssertTrue(AutomationsAdapter.performsWriteActions(template: "focus_time"))
        XCTAssertTrue(AutomationsAdapter.performsWriteActions(template: "weekly_digest"))
        XCTAssertFalse(AutomationsAdapter.performsWriteActions(template: "daily_brief"))
        XCTAssertFalse(AutomationsAdapter.performsWriteActions(template: "unknown"))
    }

    func testTheReadyByTimeRoundTripsThroughADate() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        let day = Date(timeIntervalSince1970: 1_800_000_000)
        let date = AutomationsAdapter.readyByDate("08:05", day: day, calendar: calendar)
        XCTAssertEqual(AutomationsAdapter.hhmm(from: date, calendar: calendar), "08:05")
    }

    func testClassicArrowsAndDashesReadAsPlainSentences() {
        XCTAssertEqual(AutomationsAdapter.plain("Add it in Settings \u{2192} Devices."), "Add it in Settings, Devices.")
        XCTAssertEqual(AutomationsAdapter.plain("one \u{2014} two"), "one, two")
    }

    func testTheCloudNoteIsNotSaidTwiceWhenTheSwitchIsOffAndBlocked() {
        let reason = AutomationsAdapter.blockedReason(syncReady: false, routineEnabled: true, localOnly: false, hasSyncedKey: true)
        XCTAssertNotNil(reason)
        XCTAssertNil(AutomationsAdapter.statusNote(on: false, blockedReason: reason, runnerMissing: true, template: "daily_brief"))
        XCTAssertEqual(AutomationsAdapter.statusNote(on: true, blockedReason: reason, runnerMissing: true, template: "daily_brief"), reason)
    }

    func testTheRunsOnChoicesAreAnyDeviceThenApprovedNonRunnerDevices() {
        let devices = [record("1", key: "k1", status: "approved"), record("2", key: "k2", status: "pending"), record("3", key: "k3", status: "approved", platform: "cloud")]
        let options = AutomationsAdapter.runsOnOptions(devices: devices, label: { "device \($0)" })
        XCTAssertEqual(options.map(\.id), ["", "k1"])
    }

    // MARK: Words

    func testNoRedesignedSettingsStringSaysMemoryDatabaseOrUsesADash() {
        let setup = KeySetupStrings.library
        let all = SyncDevicesAdapter.ownStrings + ConnectorsAdapter.ownStrings() + AutomationsAdapter.ownStrings + MemoryPrivacyAdapter.ownStrings
            + LibraryCopyRedesign.all + [setup.intro, setup.wordsAreTheKey, setup.lostBoth, setup.sameDiskWarning, setup.encryptContinue]
        for text in all {
            XCTAssertFalse(text.lowercased().contains("memory database"), text)
            XCTAssertFalse(text.contains("\u{2014}") || text.contains("\u{2013}"), text)
        }
    }

    func testTheKeySetupSheetSaysYourLibraryAndTheClassicWordsAreKept() {
        XCTAssertNotEqual(KeySetupStrings.library.intro, KeySetupStrings.classic.intro)
        XCTAssertEqual(KeySetupStrings.classic.intro, EncryptionCopy.setupIntro)
        XCTAssertEqual(KeySetupStrings.library.continueTitle(EncryptionCopy.encryptContinue), KeySetupStrings.library.encryptContinue)
        XCTAssertEqual(KeySetupStrings.library.continueTitle(EncryptionCopy.continueDefault), EncryptionCopy.continueDefault)
    }

    func testEveryAttentionSentenceReadsAsYourLibrary() {
        let attention = [
            EncryptionCopy.attentionNeedsKey, EncryptionCopy.attentionKeyRejected, EncryptionCopy.attentionKeyUnavailable,
            EncryptionCopy.attentionMigrationInterrupted, EncryptionCopy.attentionDamaged, EncryptionCopy.attentionStartupFailed,
            EncryptionCopy.attentionUnexpected(42), EncryptionCopy.attentionUnexpected(-7),
        ]
        for text in attention { XCTAssertFalse(LibraryCopyRedesign.map(text).lowercased().contains("memory database"), text) }
        XCTAssertEqual(LibraryCopyRedesign.unexpectedCode(in: EncryptionCopy.attentionUnexpected(42)), 42)
        XCTAssertEqual(LibraryCopyRedesign.unexpectedCode(in: EncryptionCopy.attentionUnexpected(-7)), -7)
        XCTAssertNil(LibraryCopyRedesign.unexpectedCode(in: "something else"))
        XCTAssertEqual(LibraryCopyRedesign.map(EncryptionCopy.attentionKeyUnavailable), EncryptionCopy.attentionKeyUnavailable)
        XCTAssertEqual(LibraryCopyRedesign.map(EncryptionCopy.attentionUnexpected(42)), LibraryCopyRedesign.unexpected(42))
    }

    // MARK: Starter routines (P2 item 8)

    private func routine(_ id: Int64, _ template: String, enabled: Bool, at hhmm: String = "17:30") -> CoreRoutine {
        CoreRoutine(id: id, name: template, template: template, scheduleHhmm: hhmm, enabled: enabled, autoApproveWriteActions: false, createdAtUnixMs: 0)
    }

    func testStarterRoutinesAreTheOffOnesExceptAwayModes() {
        let all = [routine(1, "daily_brief", enabled: true), routine(2, "eod_recap", enabled: false),
                   routine(3, "away_follow_up", enabled: false), routine(4, "meeting_prep", enabled: false)]
        XCTAssertEqual(StarterRoutinesAdapter.starters(all).map(\.id), [2, 4])
    }

    func testStarterRoutinesSayWhenTheyRunAndWhatTheyDo() {
        let en = Locale(identifier: "en_US")
        XCTAssertEqual(StarterRoutinesAdapter.when(template: "eod_recap", scheduleHhmm: "17:30", locale: en), "Every day at 5:30\u{202F}PM")
        XCTAssertEqual(StarterRoutinesAdapter.when(template: "meeting_prep", scheduleHhmm: "00:00", locale: en), "Before each calendar meeting")
        for template in ["daily_brief", "focus_time", "eod_recap", "weekly_digest", "reply_priorities", "meeting_prep"] {
            XCTAssertFalse(StarterRoutinesAdapter.detail(template: template).isEmpty, template)
        }
        // A routine that calls a model says that a hosted model sees it unless Local-only is on.
        XCTAssertTrue(StarterRoutinesAdapter.detail(template: "daily_brief").contains("Local-only"))
    }

    func testTurningOneOnIsTheSettingsCallWithItsSyncNote() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        let view = try String(contentsOf: root.appendingPathComponent("Whimbrel/UI/AutomationsView.swift"), encoding: .utf8)
        XCTAssertTrue(view.contains("store.setRoutineEnabled(id: r.id, enabled: true)"))
        XCTAssertTrue(view.contains("RoutineSyncFields.noteLocalChange(template: r.template, field: .enabled)"))
    }


    // MARK: Integrations (P2 item 7)

    private func input(gmail: [String] = [], reconnect: Bool = false, connecting: Bool = false) -> IntegrationsAdapter.Input {
        IntegrationsAdapter.Input(
            calendar: .init(emails: [], connecting: false, needsReconnect: false),
            gmail: .init(emails: gmail, connecting: connecting, needsReconnect: reconnect),
            outlook: .init(emails: [], connecting: false, needsReconnect: false),
            appleCalendar: true, mcpServerOn: false, vaultOn: false)
    }

    private func state(_ model: WIntegrationsModel, _ id: String) -> WIntegrationState? { model.integrations.first { $0.id == id }?.state }

    func testGmailShowsAsConnectedWhenAnAccountIsThere() {
        XCTAssertEqual(state(IntegrationsAdapter.model(input(gmail: ["a@example.test"])), "gmail"), .connected(detail: "a@example.test"))
        XCTAssertEqual(state(IntegrationsAdapter.model(input(gmail: ["a@example.test", "b@example.test"])), "gmail"), .connected(detail: "2 accounts"))
        XCTAssertEqual(state(IntegrationsAdapter.model(input(gmail: ["a@example.test"], reconnect: true)), "gmail"), .needsAttention("Sign in again"))
        XCTAssertEqual(state(IntegrationsAdapter.model(input()), "gmail"), .available)
        XCTAssertEqual(state(IntegrationsAdapter.model(input(connecting: true)), "gmail"), .connecting)
    }

    func testTheOtherIntegrationsReadTheirOwnState() {
        let m = IntegrationsAdapter.model(input())
        XCTAssertEqual(state(m, "appleCalendar"), .connected(detail: nil))
        XCTAssertEqual(state(m, "mcp"), .available)
        XCTAssertEqual(state(m, "obsidian"), .available)
    }

    func testAFailedSignInIsSaidUnderConnect() {
        var i = input()
        i.gmail.error = "Gmail connector is not configured"
        let gmail = IntegrationsAdapter.model(i).integrations.first { $0.id == "gmail" }
        XCTAssertEqual(gmail?.state, .available)
        XCTAssertEqual(gmail?.note, "Gmail connector is not configured")
    }

    func testSwitchesThatAreOnSayOnNotConnected() {
        var i = input()
        i.mcpServerOn = true
        i.vaultOn = true
        let m = IntegrationsAdapter.model(i)
        XCTAssertEqual(state(m, "mcp"), .on)
        XCTAssertEqual(state(m, "obsidian"), .on)
    }

    func testOnlyTheFourChosenShowAsComingSoon() {
        let soon = IntegrationsAdapter.model(input()).integrations.filter { $0.state == .comingSoon }.map(\.id)
        XCTAssertEqual(soon, ["slack", "notion", "zoom", "teams"])
    }


    // #1279: a Mac waiting for approval names itself, so approving it can remove its old entry.
    func testAWaitingMacNamesItselfWithItsSavedNameElseItsComputerName() {
        XCTAssertEqual(SyncState.nameWhilePending(saved: "  Studio  ", hostName: "Mike's MacBook Pro"), "Studio")
        XCTAssertEqual(SyncState.nameWhilePending(saved: " ", hostName: "Mike's MacBook Pro"), "Mike's MacBook Pro")
        XCTAssertNil(SyncState.nameWhilePending(saved: "", hostName: nil))
        XCTAssertNil(SyncState.nameWhilePending(saved: "", hostName: "  "))
        XCTAssertEqual(SyncState.nameWhilePending(saved: String(repeating: "x", count: 80), hostName: nil)?.count, 64)
    }

    // Issue 1392: Manage on a connected connector opens that connector's page, not the Connectors list.
    func testManageOpensEachConnectorsOwnPage() {
        let a = SettingsAnchorID.connectors
        func service(_ anchor: String) -> WConnectorModel { WConnectorModel(heading: "Service", accounts: [], addTitle: "Add", addState: .idle, anchor: anchor) }
        let pages = WConnectorsSettingsView.pages(
            labels: ConnectorsAdapter.labels(), anchors: a, calendar: service(a.calendar), gmail: service(a.gmail), outlook: service(a.outlook))
        let expected = ["gmail": "connectors.page.gmail", "googleCalendar": "connectors.page.calendar",
                        "outlook": "connectors.page.outlook", "mcp": "connectors.page.mcp"]
        for (id, page) in expected {
            let anchor = IntegrationsAdapter.manageAnchor(id)
            XCTAssertNotNil(anchor, id)
            XCTAssertEqual(SettingsRedesign.section(forResult: anchor?.rawValue ?? ""), .connectors, id)
            XCTAssertEqual(WSettingsSubpage.page(for: anchor?.rawValue, in: pages), page, id)
        }
        // These keep their own routes (Memory & Privacy, the Calendar permission).
        XCTAssertNil(IntegrationsAdapter.manageAnchor("obsidian"))
        XCTAssertNil(IntegrationsAdapter.manageAnchor("appleCalendar"))
    }
}
