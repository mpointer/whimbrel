import Testing
@testable import WhimbrelUI

/// Every paid plan can use cloud apps, existing Cloud plans included.
@MainActor
@Suite struct CloudAppsPlanTests {
    @Test func testCloudPlanAccountSeesTheSwitchEnabled() {
        #expect(CloudAppsCardModel.planAllowsCloudApps(plan: "cloud"))
        let model = CloudAppsCardModel(
            onPlus: CloudAppsCardModel.planAllowsCloudApps(plan: "cloud"), status: .off, address: nil,
            pairingSecondsLeft: nil, clients: [], calls: [])
        #expect(model.switchIsEnabled)
        #expect(model.plusNote == nil)
    }

    @Test func testUnpaidAccountStillNeedsPlus() {
        #expect(!CloudAppsCardModel.planAllowsCloudApps(plan: "free"))
        #expect(!CloudAppsCardModel.planAllowsCloudApps(plan: nil))
        let model = CloudAppsCardModel(onPlus: false, status: .off, address: nil, pairingSecondsLeft: nil, clients: [], calls: [])
        #expect(!model.switchIsEnabled)
        #expect(model.plusNote == CloudAppsLabels().needsPlus)
    }
}
