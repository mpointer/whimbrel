import Foundation
import Testing
@testable import WhimbrelUI

/// P1 item 4, one main Ask: the chat view's top greets, asks and offers presets. (The Find page is search only and has no Ask to test.)
@Suite struct OneMainAskUITests {
    @MainActor @Test func theChatStartSampleGreetsWithoutANameAndOffersPresets() {
        let m = WConversationGallery.chatStartModel
        #expect(["Good morning", "Good afternoon", "Good evening"].contains(m.greeting))
        #expect(!m.presets.isEmpty)
        #expect(m.presets.allSatisfy { !$0.question.isEmpty })
        if case .available = m.ask {} else { Issue.record("the sample can ask") }
    }
}
