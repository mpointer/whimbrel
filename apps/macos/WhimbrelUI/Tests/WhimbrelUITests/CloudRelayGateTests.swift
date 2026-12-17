import Testing
@testable import WhimbrelUI

@MainActor
@Suite struct CloudRelayGateTests {
    /// The calls a fake admin channel saw, in order.
    final class Calls { var log: [String] = [] }

    @Test func testSwitchOffWhilePutIsInFlightSendsDelete() async throws {
        let gate = CloudRelayGate()
        let calls = Calls()
        var enabled = true
        let started = gate.generation
        let result: String? = try await gate.perform(started: started, enabled: { enabled }, {
            calls.log.append("PUT")
            await Task.yield()
            // The user turns the switch off while the PUT is suspended.
            enabled = false
            gate.invalidate()
            await Task.yield()
            return "relay up"
        }, withdraw: { calls.log.append("DELETE") })
        #expect(result == nil)
        #expect(calls.log == ["PUT", "DELETE"])
    }

    @Test func testNewEndpointWhilePutIsInFlightSendsDelete() async throws {
        let gate = CloudRelayGate()
        let calls = Calls()
        let started = gate.generation
        let result: Int? = try await gate.perform(started: started, enabled: { true }, {
            calls.log.append("PUT")
            gate.invalidate()  // setAdmin with a new endpoint; the switch stays on
            return 1
        }, withdraw: { calls.log.append("DELETE") })
        #expect(result == nil)
        #expect(calls.log == ["PUT", "DELETE"])
    }

    @Test func testStaleBringUpMakesNoCall() async throws {
        let gate = CloudRelayGate()
        let calls = Calls()
        let started = gate.generation
        gate.invalidate()
        let result: Int? = try await gate.perform(started: started, enabled: { true }, {
            calls.log.append("PUT")
            return 1
        }, withdraw: { calls.log.append("DELETE") })
        #expect(result == nil)
        #expect(calls.log.isEmpty)
    }

    @Test func testCurrentBringUpKeepsTheRelay() async throws {
        let gate = CloudRelayGate()
        let calls = Calls()
        let result: Int? = try await gate.perform(started: gate.generation, enabled: { true }, {
            calls.log.append("PUT")
            return 7
        }, withdraw: { calls.log.append("DELETE") })
        #expect(result == 7)
        #expect(calls.log == ["PUT"])
    }

    // A PUT that throws after the switch went off may still have reached the server: it is withdrawn.

    struct Timeout: Error {}

    @Test func testSwitchOffWhilePutIsSuspendedThenPutThrowsSendsDelete() async {
        let gate = CloudRelayGate()
        let calls = Calls()
        var enabled = true
        await #expect(throws: Timeout.self) {
            let _: Int? = try await gate.perform(started: gate.generation, enabled: { enabled }, {
                calls.log.append("PUT")
                await Task.yield()
                enabled = false
                gate.invalidate()
                throw Timeout()
            }, withdraw: { calls.log.append("DELETE") })
        }
        #expect(calls.log == ["PUT", "DELETE"])
    }

    @Test func testPutThatThrowsWhileCurrentIsNotWithdrawn() async {
        let gate = CloudRelayGate()
        let calls = Calls()
        await #expect(throws: Timeout.self) {
            let _: Int? = try await gate.perform(started: gate.generation, enabled: { true }, {
                calls.log.append("PUT")
                throw Timeout()
            }, withdraw: { calls.log.append("DELETE") })
        }
        #expect(calls.log == ["PUT"])
    }
}
