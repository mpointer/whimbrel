import Foundation
import Testing
@testable import WhimbrelUI

private let enUS = Locale(identifier: "en_US")

@Suite struct SettingsMeetingsAITests {
    // MARK: Pages (#1338)

    /// Every search anchor of a section is on its first page (`top`) or on exactly one page, so a hit always lands.
    private func checkPages(_ pages: [WSettingsSubpage], all: [String], top: [String]) {
        let onPages = pages.flatMap(\.anchors)
        #expect(Set(onPages).count == onPages.count, "an anchor is on two pages")
        #expect(Set(onPages).isDisjoint(with: top), "an anchor is on a page and on the first page")
        #expect(Set(onPages).union(top) == Set(all), "an anchor is on no page")
        #expect(Set(pages.map(\.id)).count == pages.count)
        for page in pages {
            #expect(!page.title.isEmpty && !page.summary.isEmpty)
            #expect(!(page.title + page.summary).contains("\u{2014}") && !(page.title + page.summary).contains("\u{2013}"))
        }
    }

    @MainActor @Test func everySyncAnchorLandsOnOnePageAndTheDevicesStayFirst() {
        let m = WSettingsWindowGallery.sync(extras: true)
        let pages = WSyncDevicesSettingsView.pages(m)
        let a = m.anchors
        // Approvals, the code check, this device's name, Sync now and deleting the account never sit behind a click.
        checkPages(pages, all: a.all, top: [a.overview, a.syncNow, a.name, a.deleteAccount])
        #expect(WSettingsSubpage.page(for: a.backups, in: pages) == "devices.page.backups")
        #expect(WSettingsSubpage.page(for: a.syncNow, in: pages) == nil)
    }

    @MainActor @Test func theBackupsRowSaysTheBackupState() {
        let m = WSettingsWindowGallery.sync(extras: true, backupProblem: true)
        let row = WSyncDevicesSettingsView.pages(m).first { $0.id == "devices.page.backups" }
        #expect(row?.summary == m.backups?.line)
        #expect(row?.title == m.backups?.heading)
        // Issue 1392: a problem is drawn as one in the list, not in the grey of a healthy state.
        #expect(row?.summaryIsProblem == true)
        let healthy = WSettingsWindowGallery.sync(extras: true)
        #expect(WSyncDevicesSettingsView.pages(healthy).first { $0.id == "devices.page.backups" }?.summaryIsProblem == false)
    }

    @MainActor @Test func syncListsOnlyThePagesItHas() {
        let m = WSettingsWindowGallery.sync()
        #expect(m.backups == nil && m.tellAFriend == nil)
        #expect(WSyncDevicesSettingsView.pages(m).map(\.id) == ["devices.page.phone"])
    }

    @MainActor @Test func thePhoneHasAPageOnlyForTheBetaCard() {
        // Connected: one line, on the first page.
        let connected = WSettingsWindowGallery.sync(phone: .connected, extras: true)
        checkPages(WSyncDevicesSettingsView.pages(connected), all: connected.anchors.all,
                   top: [connected.anchors.overview, connected.anchors.syncNow, connected.anchors.name, connected.anchors.deleteAccount, connected.anchors.phone])
        // Loading: nothing to show, so no row that opens an empty page.
        let loading = WSettingsWindowGallery.sync(phone: .loading, extras: true)
        #expect(!WSyncDevicesSettingsView.pages(loading).contains { $0.id == "devices.page.phone" })
        // The beta card without a code to scan: the row does not promise one.
        #expect(!WSyncLabels().phonePageSummary.lowercased().contains("scan"))
    }

    @MainActor @Test func everyConnectorsAnchorLandsOnOnePage() {
        let m = WSettingsWindowGallery.connectors()
        let pages = WConnectorsSettingsView.pages(m)
        checkPages(pages, all: m.anchors.all, top: [])
        // Your own Google client is for Gmail reading, so a search for it opens Gmail, then Advanced.
        #expect(WSettingsSubpage.page(for: m.anchors.ownClient, in: pages) == "connectors.page.gmail")
        #expect(WSettingsSubpage.page(for: m.anchors.mcp, in: pages) == "connectors.page.mcp")
    }

    @MainActor @Test func aServicesRowSaysItsState() {
        let l = WConnectorsLabels()
        func service(_ accounts: [WAccountRow]) -> WConnectorModel {
            WConnectorModel(heading: "Gmail", accounts: accounts, addTitle: "Add", addState: .idle, anchor: "a")
        }
        #expect(WConnectorsSettingsView.summary(service([]), l) == l.notConnected)
        let ok = WAccountRow(email: "a@example.com", isDefault: true, detail: "", reconnect: nil, showsMakeDefault: false, removeQuestion: nil)
        var stale = WAccountRow(email: "b@example.org", isDefault: false, detail: "", reconnect: "Reconnect needed.", showsMakeDefault: true, removeQuestion: nil)
        #expect(WConnectorsSettingsView.summary(service([ok]), l) == "a@example.com")
        #expect(WConnectorsSettingsView.summary(service([ok, stale]), l) == l.reconnectNeededFor("b@example.org"))
        stale.reconnect = nil
        #expect(WConnectorsSettingsView.summary(service([ok, stale]), l) == "a@example.com, b@example.org")
    }

    @MainActor @Test func everyMeetingsAnchorLandsOnOnePageAndTheNoticeStaysFirst() {
        let m = WSettingsWindowGallery.meetings()
        checkPages(WMeetingsSettingsView.pages(labels: m.labels, anchors: m.anchors), all: m.anchors.all, top: [m.anchors.recordingNotice])
        #expect(WSettingsSubpage.page(for: m.anchors.voices, in: WMeetingsSettingsView.pages(labels: m.labels, anchors: m.anchors)) == "meetings.page.alerts")
        #expect(WSettingsSubpage.page(for: m.anchors.autoStart, in: WMeetingsSettingsView.pages(labels: m.labels, anchors: m.anchors)) == "meetings.page.recording")
        #expect(WSettingsSubpage.page(for: m.anchors.recordingNotice, in: WMeetingsSettingsView.pages(labels: m.labels, anchors: m.anchors)) == nil)
        #expect(WSettingsSubpage.page(for: nil, in: WMeetingsSettingsView.pages(labels: m.labels, anchors: m.anchors)) == nil)
    }

    @MainActor @Test func everyAIAnchorLandsOnOnePageAndLocalOnlyStaysFirst() {
        let m = WSettingsWindowGallery.ai()
        checkPages(WAISettingsView.pages(labels: m.labels, anchors: m.anchors), all: m.anchors.all, top: [m.anchors.localOnly])
        // The custom server (issue 1480) is a card on Providers, after Ollama, and search can jump to it.
        #expect(m.anchors.customServer == "ai.customServer")
        #expect(m.anchors.all.contains(m.anchors.customServer))
        #expect(WSettingsSubpage.page(for: m.anchors.customServer, in: WAISettingsView.pages(labels: m.labels, anchors: m.anchors)) == WAISettingsView.providersPage)
        // Nothing of the card says "PC", and an empty card is not in use and not set up.
        #expect(!m.labels.customServerNote.contains("PC") && m.labels.customServerNote.contains("stay on this Mac"))
        #expect(!m.labels.customServerSends.contains("PC") && !m.labels.removeServerKeyTitle.contains("PC"))
        #expect(WCustomServerModel() == WCustomServerModel(address: "", isSetUp: false, inUse: false))
        #expect(m.customServer.key.isSaved == false)
        #expect(WSettingsSubpage.page(for: m.anchors.dailyCap, in: WAISettingsView.pages(labels: m.labels, anchors: m.anchors)) == "ai.page.tasks")
        // A button that sets up AI opens Providers, unless the first page shows "Pick where AI runs".
        #expect(WAISettingsView.page(for: WAISettingsView.providersPage, model: m) == WAISettingsView.providersPage)
        #expect(WAISettingsView.page(for: WAISettingsView.providersPage, model: WSettingsWindowGallery.ai(onRamp: true)) == nil)
        #expect(WAISettingsView.page(for: m.anchors.ollama, model: WSettingsWindowGallery.ai(onRamp: true)) == WAISettingsView.providersPage)
    }

    @MainActor @Test func everyMemoryAnchorLandsOnOnePageAndPrivacyStaysFirst() {
        let m = WSettingsWindowGallery.memoryPrivacy()
        let a = m.anchors
        // Memory, Never captured, What leaves this Mac and every retention control are never behind a click.
        checkPages(WMemoryPrivacySettingsView.pages(labels: m.labels, anchors: m.anchors), all: a.all,
                   top: [a.screenCaptures, a.excludeApps, a.excludeSites, a.storage, a.retention, a.media])
        #expect(WSettingsSubpage.page(for: a.encryption, in: WMemoryPrivacySettingsView.pages(labels: m.labels, anchors: m.anchors)) == "capture.page.data")
    }

    @Test func aPageIdOpensThatPage() {
        let pages = [WSettingsSubpage(id: "x.page.a", title: "A", summary: "a", anchors: ["x.one"])]
        #expect(WSettingsSubpage.page(for: "x.page.a", in: pages) == "x.page.a")
        #expect(WSettingsSubpage.page(for: "x.one", in: pages) == "x.page.a")
        #expect(WSettingsSubpage.page(for: "x.two", in: pages) == nil)
    }

    @Test func noCopyPointsAtACardOnAnotherPage() {
        #expect(!WMeetingsLabels().calendarsNote.contains("above"))
        #expect(!WAILabels().noModelsLoaded.contains("above"))
    }

    @Test func theBackLinkSaysWhereItGoes() {
        #expect(WSettingsStrings().backTo("Meetings") == "Back to Meetings")
    }

    @Test func theEmptyTopicsLineOnlyPointsToSuggestionsWhenThereAreSome() {
        let l = WTopicsLabels()
        #expect(l.noTopicsText(hasSuggestions: true).contains("suggestion"))
        #expect(!l.noTopicsText(hasSuggestions: false).contains("suggestion"))
        #expect(l.noTopicsText(hasSuggestions: false) == "No topics yet. Add one.")
    }

    @Test func theAwayLineNamesTheOtherMacOnlyWhenThereIsOne() {
        let l = WMeetingsLabels()
        #expect(l.awayRunsOn("Studio Mac") == "Away Mode runs on Studio Mac.")
        #expect(WAwayModel.available(enabled: false, runsOn: nil) != .available(enabled: false, runsOn: "Studio Mac"))
        #expect(WAwayModel.available(enabled: true, runsOn: "Studio Mac") == .available(enabled: true, runsOn: "Studio Mac"))
    }

    /// #1328: a Mac removed from sync says why Away Mode is paused there.
    @MainActor @Test func theRemovedFromSyncNoteShowsOnlyOnARemovedMac() {
        #expect(WSettingsWindowGallery.meetings(away: .available(enabled: true, runsOn: nil), removedFromSync: true).awayRemovedFromSync)
        #expect(!WSettingsWindowGallery.meetings(away: .available(enabled: true, runsOn: nil)).awayRemovedFromSync)
        #expect(WMeetingsLabels().awayRemovedFromSync
            == "This Mac was removed from sync on another device, so Away Mode is paused here. To use it, ask to join sync again in Sync & Devices.")
    }

    @MainActor @Test func theAccessibilityNoteShowsOnlyWhileAwayModeIsOnAndCantJoin() {
        #expect(WSettingsWindowGallery.meetings(away: .available(enabled: true, runsOn: nil), accessibility: false).awayNeedsAccessibility)
        #expect(!WSettingsWindowGallery.meetings(away: .available(enabled: true, runsOn: nil), accessibility: true).awayNeedsAccessibility)
        #expect(!WSettingsWindowGallery.meetings(away: .available(enabled: false, runsOn: nil), accessibility: false).awayNeedsAccessibility)
        #expect(!WSettingsWindowGallery.meetings(away: .comingSoon, accessibility: false).awayNeedsAccessibility)
        #expect(WMeetingsLabels().awayAccessibilityOff
            == "Away Mode can't join meetings until you allow Whimbrel in System Settings, Privacy & Security, Accessibility.")
    }

    // MARK: Key rows

    @Test func aKeyStatusIsAnInfoLineOrAnErrorLine() {
        #expect(WKeyStatusMapping.status(text: nil, isError: false) == nil)
        #expect(WKeyStatusMapping.status(text: "", isError: true) == nil)
        #expect(WKeyStatusMapping.status(text: "Saved.", isError: false) == .info("Saved."))
        #expect(WKeyStatusMapping.status(text: "Failed to save key.", isError: true) == .problem("Failed to save key."))
    }

    @Test func aKeyRowModelCarriesOnlyWhetherAKeyIsSaved() {
        let row = WKeyRowModel(title: "Anthropic API Key", isSaved: true, placeholder: "sk-example-not-a-key")
        // The model has no field a secret could be stored in other than the fixed placeholder the app chooses.
        let mirror = Mirror(reflecting: row)
        #expect(Set(mirror.children.compactMap(\.label)) == ["title", "isSaved", "placeholder", "status", "anchor", "refused"])
        #expect(row.isSaved)
    }

    // MARK: Budgets

    @Test func aBudgetIsBlankZeroOrAFigureWithinTheRange() {
        let rule = WBudgetRule.rule(maxCents: 100_000_000)
        #expect(rule.allowsEmpty)
        #expect(rule.fractionDigits == 2)
        #expect(rule.minimum == 0)
        #expect(rule.maximum == 1_000_000)
        #expect(WNumberInput.parse("", rule: rule, locale: enUS) == .empty)
        #expect(WNumberInput.parse("25", rule: rule, locale: enUS) == .value(25))
        #expect(WNumberInput.parse("0", rule: rule, locale: enUS) == .value(0))
        #expect(WNumberInput.parse("12.345", rule: rule, locale: enUS) == .invalid(.tooManyDecimals(2)))
        #expect(WNumberInput.parse("-1", rule: rule, locale: enUS) == .invalid(.belowMinimum(0)))
        #expect(WNumberInput.parse("2000000", rule: rule, locale: enUS) == .invalid(.aboveMaximum(1_000_000)))
        #expect(WNumberInput.parse("abc", rule: rule, locale: enUS) == .invalid(.notANumber))
    }

    @Test func aBudgetFieldShowsNoneForNoBudgetAndDollarsOtherwise() {
        #expect(WBudgetRule.dollars(cents: nil) == nil)
        #expect(WBudgetRule.dollars(cents: 0) == nil)
        #expect(WBudgetRule.dollars(cents: 2500) == 25)
        #expect(WBudgetRule.dollars(for: .clear) == nil)
        #expect(WBudgetRule.dollars(for: .set(12.5)) == 12.5)
    }

    // MARK: Daily caps

    @Test func aBlankCapIsTheBuiltInDefaultAndZeroTurnsTheCapOff() {
        #expect(WCapRule.cents(for: .clear) == nil)
        #expect(WCapRule.cents(for: .set(0)) == 0)
        #expect(WCapRule.cents(for: .set(250)) == 250)
        #expect(WCapRule.meaning(of: nil) == .builtInDefault)
        #expect(WCapRule.meaning(of: 0) == .off)
        #expect(WCapRule.meaning(of: 40) == .limit(40))
        #expect(WCapRule.value(cents: nil) == nil)
        #expect(WCapRule.value(cents: 0) == 0)
    }

    @Test func aCapEntryThatCannotBeStoredIsRefusedNotTrapped() {
        let rule = WCapRule.rule
        #expect(WNumberInput.parse("1.5", rule: rule, locale: enUS) == .invalid(.tooManyDecimals(0)))
        #expect(WNumberInput.parse("-3", rule: rule, locale: enUS) == .invalid(.belowMinimum(0)))
        #expect(WNumberInput.parse("99999999999999999999", rule: rule, locale: enUS) == .invalid(.aboveMaximum(WCapRule.maximum)))
        #expect(WCapRule.cents(for: .set(.infinity)) == nil)
        #expect(WCapRule.cents(for: .set(.nan)) == nil)
        #expect(WCapRule.cents(for: .set(-1)) == nil)
        #expect(WCapRule.cents(for: .set(WCapRule.maximum)) == 1_000_000_000)
    }

    // MARK: Model downloads and the local model

    @Test func aDownloadShowsProgressWhileRunningAndRetryAfterAFailure() {
        #expect(!WModelDownloadState.none.showsProgress)
        #expect(!WModelDownloadState.none.canRetry)
        #expect(WModelDownloadState.downloading(fraction: 0.4).showsProgress)
        #expect(WModelDownloadState.downloading(fraction: 0.4).fraction == 0.4)
        #expect(WModelDownloadState.downloading(fraction: 1.7).fraction == 1)
        #expect(WModelDownloadState.downloading(fraction: -1).fraction == 0)
        #expect(WModelDownloadState.downloading(fraction: nil).fraction == nil)
        #expect(WModelDownloadState.downloading(fraction: .nan).fraction == nil)
        #expect(WModelDownloadState.failed.canRetry)
        #expect(!WModelDownloadState.failed.showsProgress)
    }

    @Test func theSmallLocalModelOffersRemoveOnlyWhenInstalled() {
        #expect(!WLocalModelCard.notInstalled.offersRemove)
        #expect(WLocalModelCard.installed.offersRemove)
    }

    // MARK: Estimates

    @Test func anEstimateLineFollowsTheClassicOrder() {
        #expect(WEstimateLines.lines(WEstimateInput()).isEmpty)
        #expect(WEstimateLines.lines(WEstimateInput(awaitingStart: true, estimateFailed: true)) == [.estimateFailed])
        #expect(WEstimateLines.lines(WEstimateInput(awaitingStart: true, estimate: .init(indexing: true, sources: 40, usd: 0.5))) == [.stillSorting])
        #expect(WEstimateLines.lines(WEstimateInput(awaitingStart: true, estimate: .init(indexing: false, sources: 0, usd: 0))) == [.stillSorting])
        #expect(WEstimateLines.lines(WEstimateInput(awaitingStart: true, estimate: .init(indexing: false, sources: 40, usd: 0.5))) == [.ready(items: 40, usd: 0.5)])
        // Not awaiting: an estimate on its own shows nothing.
        #expect(WEstimateLines.lines(WEstimateInput(estimate: .init(indexing: false, sources: 40, usd: 0.5))).isEmpty)
        #expect(WEstimateLines.lines(WEstimateInput(startFailed: true, keyRejected: true, overBudget: true)) == [.startFailed, .keyRejected, .overBudget])
    }

    // MARK: Topics

    @Test func aTopicNeedsANameAndItsAliasesAreSplitOnCommas() {
        #expect(WTopicEditorRule.problem(name: "") == .emptyName)
        #expect(WTopicEditorRule.problem(name: "   ") == .emptyName)
        #expect(WTopicEditorRule.problem(name: " Harbor ") == nil)
        #expect(WTopicEditorRule.trimmedName(" Harbor ") == "Harbor")
        #expect(WTopicEditorRule.aliases(from: "Harbor, HR ,, ") == ["Harbor", "HR"])
        #expect(WTopicEditorRule.aliases(from: "") == [])
        #expect(WTopicEditorRule.aliasesText(["a", "b"]) == "a, b")
        #expect(WTopicEditorRule.kinds == ["customer", "product", "project", "subject"])
    }

    @Test func aTopicDetailLineIsTheKindThenTheAliases() {
        #expect(WTopicEditorRule.detail(kindLabel: "Project", aliases: ["HR", "Harbor"]) == "Project \u{00B7} HR, Harbor")
        #expect(WTopicEditorRule.detail(kindLabel: nil, aliases: ["HR"]) == "HR")
        #expect(WTopicEditorRule.detail(kindLabel: "Customer", aliases: []) == "Customer")
        #expect(WTopicEditorRule.detail(kindLabel: nil, aliases: []) == nil)
    }

    @Test func theNamesYouGoByAreTrimmedWithoutBlanksOrRepeats() {
        #expect(WNamesRule.cleaned([" Sam ", "", "sam", "Sam Rivera", "SAM RIVERA"]) == ["Sam", "Sam Rivera"])
        #expect(WNamesRule.cleaned([]) == [])
    }

    @Test func nameChipsLeaveOutNamesAlreadyListedAndStopAtFour() {
        #expect(WNamesRule.chips(existing: ["Sam"], suggested: ["sam", "Sammy", " "], profileName: "Sam Rivera") == ["Sammy", "Sam Rivera"])
        #expect(WNamesRule.chips(existing: [], suggested: ["a", "b", "c", "d", "e"], profileName: "f").count == 4)
        #expect(WNamesRule.chips(existing: ["a"], suggested: [], profileName: "A").isEmpty)
    }

    // MARK: Usage

    @Test func aUsageRowIsSpokenInColumnOrderWithoutEmptyColumns() {
        let row = WUsageRowModel(id: "1", time: "9:41 AM", task: "ask", model: "anthropic example", tokens: "12 in, 3 out", cost: "$0.04")
        #expect(row.spoken == "9:41 AM, ask, anthropic example, 12 in, 3 out, $0.04")
        let local = WUsageRowModel(id: "2", time: "9:12 AM", task: "title", model: "ollama example", tokens: "", cost: "local")
        #expect(local.spoken == "9:12 AM, title, ollama example, local")
    }

    // MARK: Anchors and the gallery

    @Test func theSectionsDeclareEveryAnchorOnce() async {
        await MainActor.run {
            #expect(WSettingsWindowGallery.anchorsMeetings.all.count == 8)
            #expect(WSettingsWindowGallery.anchorsAI.all.count == 16)  // 15, and the custom server card (issue 1480)
            #expect(WSettingsWindowGallery.anchorsTopics.all.count == 3)
            let all = WSettingsWindowGallery.anchorsMeetings.all + WSettingsWindowGallery.anchorsAI.all + WSettingsWindowGallery.anchorsTopics.all
            #expect(Set(all).count == 27)
            #expect(WSettingsWindowGallery.meetingsAITopicsCases().count > 40)
        }
    }

    @Test func noSampleSentenceHasAnEmOrEnDash() {
        let m = WMeetingsLabels()
        let a = WAILabels()
        let t = WTopicsLabels()
        let all = [
            m.consentNote, m.qualifyingNote, m.heuristicNote, m.checkInNote, m.awayNote, m.awayRunsOn("x"), m.awayRemovedFromSync, m.liveTranscriptNote, m.snapshotsNote, m.questionsNote,
            m.addYourNameFirst, m.rememberVoicesNote, m.calendarsNote, m.noCalendars, m.modelFileNote, m.multilingualNote, m.diarizationNote,
            a.intro, a.localOnlyNote, a.onRampIntro, a.onRampNote, a.noModelsLoaded, a.cheapFirstNote, a.imageSearchNote, a.rankEmailNote,
            a.sortTopicsNote, a.titleCheckNote, a.capNote, a.promptsNote, a.removeKeyMessage, a.removeKeyTitle("Anthropic"),
            t.intro, t.noTopics, t.deletePointer, t.suggestedEmpty, t.placeholderNote, t.namesNote, t.findStepsNote, t.mergeSentence("x"),
        ]
        for text in all { #expect(!text.contains("\u{2014}") && !text.contains("\u{2013}"), Comment(rawValue: text)) }
    }

    @Test func theAISectionNeverNamesItselfAiAndRouting() {
        let a = WAILabels()
        #expect(a.heading == "AI")
        for text in [a.heading, a.intro, a.localOnlyNote, a.defaultsHeading] { #expect(!text.contains("AI & Routing")) }
    }
}
