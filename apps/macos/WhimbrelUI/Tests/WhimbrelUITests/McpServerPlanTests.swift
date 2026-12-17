import Testing
@testable import WhimbrelUI

/// Which server the two switches need, and what the MCP card says about the local endpoint.
@Suite struct McpServerPlanTests {
    @Test func testBothOffRunsNothing() {
        let plan = McpServerPlan(localEnabled: false, cloudAppsEnabled: false)
        #expect(!plan.runs)
        #expect(!plan.closesLocalEndpoint)
    }

    @Test func testCloudAppsAloneKeepTheLocalEndpointClosed() {
        let plan = McpServerPlan(localEnabled: false, cloudAppsEnabled: true)
        #expect(plan.runs)
        #expect(!plan.localEndpoint)
        #expect(plan.closesLocalEndpoint)
    }

    @Test func testLocalServerOnOpensTheEndpointAsToday() {
        for cloud in [false, true] {
            let plan = McpServerPlan(localEnabled: true, cloudAppsEnabled: cloud)
            #expect(plan.runs)
            #expect(plan.localEndpoint)
            #expect(!plan.closesLocalEndpoint)
        }
    }

    @Test func testTogglingLocalWhileCloudAppsAreOnRestarts() {
        let closed = McpServerPlan(localEnabled: false, cloudAppsEnabled: true)
        let open = McpServerPlan(localEnabled: true, cloudAppsEnabled: true)
        #expect(McpServerPlan.needsRestart(running: closed, wanted: open))
        #expect(McpServerPlan.needsRestart(running: open, wanted: closed))
        #expect(!McpServerPlan.needsRestart(running: open, wanted: McpServerPlan(localEnabled: true, cloudAppsEnabled: false)))
        #expect(!McpServerPlan.needsRestart(running: nil, wanted: open), "nothing running: a start, not a restart")
    }

    @Test func testCardSaysRunningOnlyWhileTheLocalEndpointIsOpen() {
        #expect(McpServerPlan.showsLocalAddress(running: McpServerPlan(localEnabled: true, cloudAppsEnabled: false)))
        #expect(!McpServerPlan.showsLocalAddress(running: McpServerPlan(localEnabled: false, cloudAppsEnabled: true)))
        #expect(!McpServerPlan.showsLocalAddress(running: nil))
    }
}
