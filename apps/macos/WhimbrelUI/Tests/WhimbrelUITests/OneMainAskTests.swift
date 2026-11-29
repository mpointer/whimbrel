import Foundation
import Testing
@testable import WhimbrelUI

/// P1 item 4, one main Ask: the Find page can be search only, and the chat view's top greets, asks and offers presets.
@Suite struct OneMainAskUITests {
    @Test func theFindPageAsksUnlessTheAppSaysOtherwise() {
        #expect(WFindModel().asksHere, "a gallery or older caller keeps the page as it was")
        var m = WFindModel()
        m.asksHere = false
        #expect(!m.asksHere)
    }

    @MainActor @Test func theChatStartSampleGreetsWithoutANameAndOffersPresets() {
        let m = WConversationGallery.chatStartModel
        #expect(["Good morning", "Good afternoon", "Good evening"].contains(m.greeting))
        #expect(!m.presets.isEmpty)
        #expect(m.presets.allSatisfy { !$0.question.isEmpty })
        if case .available = m.ask {} else { Issue.record("the sample can ask") }
    }
}
