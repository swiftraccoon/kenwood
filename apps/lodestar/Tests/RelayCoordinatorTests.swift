// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Lodestar

@MainActor
final class RelayCoordinatorTests: XCTestCase {
    private var settings = SavedSettings([])

    override func setUp() async throws {
        settings = SavedSettings(Station.settings + [
            "lodestar.rememberedRadioAddress", "lodestar.rememberedRadioName",
            "lodestar.persistRecentlyHeard", "lodestar.monitorAudio",
        ])
    }

    override func tearDown() async throws {
        settings.restore()
    }

    // The frames as the radio has them on the line, written out by hand.
    private static let header: [UInt8] = [0, 0, 0]
        + Array("DIRECT  DIRECT  CQCQCQ  W1AW    D75 ".utf8) + [0, 0]
    private static let voice = [UInt8](repeating: 0x55, count: 12)
    private let headerFrame: [UInt8] = [0xE0, 0x2C, 0x10] + header
    private let voiceFrame: [UInt8] = [0xE0, 0x0F, 0x11] + voice
    private let endFrame: [UInt8] = [0xE0, 0x03, 0x13]

    private func connected(_ radio: SlowRadio) async -> TransportCoordinator {
        let transport = await TransportCoordinator.connected(to: radio)
        XCTAssertEqual(transport.radioMode, .mmdvm)
        return transport
    }

    /// What the radio got after the question for its mode.
    private func heard(by radio: SlowRadio) async -> [[UInt8]] {
        Array(await radio.line.writtenBytes().dropFirst())
    }

    func testOutboundIndicesRepeatCompleteSuperframesAndResetForANewStream() {
        var sequence = RelayVoiceSequence()
        let expected = Array(UInt8(0)...20)
        for _ in 0..<2 {
            let actual = expected.map { _ in sequence.take() }
            XCTAssertEqual(actual, expected)
            XCTAssertEqual(sequence.current, 0)
        }
        XCTAssertEqual(sequence.take(), 0)
        XCTAssertEqual(sequence.current, 1)
        sequence = RelayVoiceSequence()
        XCTAssertEqual(sequence.current, 0)
    }

    func testWithoutALinkTheRelayDoesNotStart() async {
        let station = Station()
        let transport = await connected(SlowRadio())
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        guard case .failed = relay.state else {
            return XCTFail("expected failed start without session, got \(relay.state)")
        }
        XCTAssertNil(station.coordinator.relayHook)
    }

    func testTheReflectorHearsTheRadio() async throws {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        XCTAssertTrue(station.audio.isSuspended, "the voice comes from the radio now")

        await radio.line.push(headerFrame + voiceFrame + voiceFrame + endFrame)
        let session = station.network.sessions[0]
        let isDone = await becomesTrue { session.calls.count == 4 }
        XCTAssertTrue(isDone)
        guard case .header(let header, let stream) = session.calls.first else {
            return XCTFail("the header comes first, got \(session.calls)")
        }
        XCTAssertEqual(Array(header), Self.header)
        XCTAssertNotEqual(stream, 0)
        XCTAssertEqual(session.calls.dropFirst(), [
            .voice(Data(Self.voice), stream: stream, seq: 0),
            .voice(Data(Self.voice), stream: stream, seq: 1),
            .end(stream: stream, seq: 2),
        ])
        let isLogged = await becomesTrue { station.coordinator.recentlyHeard.count == 1 }
        XCTAssertTrue(isLogged)
        XCTAssertEqual(station.coordinator.recentlyHeard.first?.mycall, "W1AW")

        await relay.stop()
        XCTAssertFalse(station.audio.isSuspended)
        XCTAssertEqual(session.calls.count, 4, "a transmission has one end")
    }

    func testASecondHeaderEndsTheTransmissionBeforeIt() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()

        // The end of the first one was not received.
        await radio.line.push(headerFrame + voiceFrame + headerFrame + voiceFrame + endFrame)
        let session = station.network.sessions[0]
        let isDone = await becomesTrue { station.coordinator.recentlyHeard.count == 2 }
        XCTAssertTrue(isDone, "both are in the list, got \(session.calls)")
        let streams = session.calls.compactMap { call -> UInt16? in
            guard case .header(_, let stream) = call else { return nil }
            return stream
        }
        XCTAssertEqual(streams.count, 2)
        XCTAssertEqual(session.calls, streams.flatMap { stream -> [FakeSession.Call] in [
            .header(Data(Self.header), stream: stream),
            .voice(Data(Self.voice), stream: stream, seq: 0),
            .end(stream: stream, seq: 1),
        ] })
        XCTAssertEqual(station.coordinator.recentlyHeard.map(\.frames), [1, 1])
        await relay.stop()
    }

    func testAnEndThatTheReflectorRefusesIsStillTheEnd() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        let session = station.network.sessions[0]
        session.refusesEnds = true

        await radio.line.push(headerFrame + voiceFrame + endFrame)
        let isLogged = await becomesTrue { station.coordinator.recentlyHeard.count == 1 }
        XCTAssertTrue(isLogged, "the list has it at once")
        XCTAssertEqual(relay.lastError, "no answer")

        await radio.line.push(voiceFrame + headerFrame)
        let hasBegun = await becomesTrue { session.calls.count == 3 }
        XCTAssertTrue(hasBegun)
        guard case .header = session.calls.last else {
            return XCTFail("voice without a header is not passed on, got \(session.calls)")
        }
        await relay.stop()
        XCTAssertEqual(station.coordinator.recentlyHeard.count, 2)
    }

    func testTheRadioHearsTheReflector() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()

        station.network.sessions[0].receive(
            .start(of: 1, from: "N0CALL"), .frame(of: 1), .frame(of: 1, 1), .end(of: 1)
        )
        let isDone = await becomesTrue { await self.heard(by: radio).count == 4 }
        XCTAssertTrue(isDone)
        await relay.stop()
        let written = await heard(by: radio)
        let silence: [UInt8] = [0xE0, 0x0F, 0x11] + [UInt8](repeating: 0, count: 12)
        XCTAssertEqual(written, [
            [0xE0, 0x2C, 0x10] + [UInt8](repeating: 0x20, count: 41),
            silence, silence, endFrame,
        ], "the stop adds no second end")
    }

    func testAStopEndsTheTransmissionOnTheRadio() async {
        let station = Station()
        let radio = SlowRadio(writeTime: .milliseconds(30))
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()

        station.network.sessions[0].receive(.start(of: 1, from: "N0CALL"), .frame(of: 1))
        let hasBegun = await becomesTrue { relay.framesFromReflector == 2 }
        XCTAssertTrue(hasBegun)
        // The voice frame is on its way now.
        await relay.stop()

        let written = await heard(by: radio)
        XCTAssertEqual(written.count, 3)
        XCTAssertEqual(written.last, endFrame)
        let wasCancelled = await radio.wasCancelled
        XCTAssertFalse(wasCancelled, "a cancelled write breaks the link to the radio")
        XCTAssertEqual(relay.state, .stopped)
    }

    func testTheRadioGetsTheEndBeforeTheUserDisconnectsIt() async {
        let station = Station()
        let radio = SlowRadio(writeTime: .milliseconds(30))
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()

        let session = station.network.sessions[0]
        session.receive(.start(of: 1, from: "N0CALL"))
        for seq in UInt8(0)...20 { session.receive(.frame(of: 1, seq)) }
        let hasBegun = await becomesTrue { relay.framesFromReflector == 2 }
        XCTAssertTrue(hasBegun)
        // The first voice frame is on its way now, and the others wait.
        await transport.disconnect()

        let written = await heard(by: radio)
        XCTAssertEqual(written.count, 3, "what waits is not sent")
        XCTAssertEqual(written.last, endFrame)
        let isClosed = await radio.state == .disconnected
        XCTAssertTrue(isClosed)
        XCTAssertEqual(relay.state, .stopped)
    }

    func testTheReflectorGetsTheEndBeforeTheUserEndsTheLink() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        await radio.line.push(headerFrame + voiceFrame)
        let session = station.network.sessions[0]
        let isHeard = await becomesTrue { session.calls.count == 2 }
        XCTAssertTrue(isHeard)

        await station.coordinator.disconnect()
        guard case .header(_, let stream) = session.calls.first else {
            return XCTFail("the header comes first, got \(session.calls)")
        }
        XCTAssertEqual(session.calls.dropFirst(2), [.end(stream: stream, seq: 1), .disconnect])
        XCTAssertEqual(relay.state, .stopped)
        XCTAssertEqual(station.coordinator.recentlyHeard.map(\.frames), [1])
    }

    func testARadioThatHangsDoesNotHoldTheEndOfTheLink() async {
        let station = Station()
        let writing = Gate()
        let radio = SlowRadio(writing: writing)
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        writing.close()
        let session = station.network.sessions[0]
        session.receive(.start(of: 1, from: "N0CALL"))
        let hasBegun = await becomesTrue { relay.framesFromReflector == 1 }
        XCTAssertTrue(hasBegun)

        let ending = Task { await station.coordinator.disconnect() }
        let isUnlinked = await becomesTrue { session.calls == [.disconnect] }
        XCTAssertTrue(isUnlinked)
        writing.open()
        await ending.value
        await relay.stop()
        let written = await heard(by: radio)
        XCTAssertEqual(written.last, endFrame, "the radio gets its end when it can")
    }

    func testTheEndOfALateLinkLeavesTheRelayAlone() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        let late = station.network.handshake
        late.close()
        let earlier = Task { await station.coordinator.connect(to: .first) }
        let isAccepted = await becomesTrue { station.network.sessions.count == 1 }
        XCTAssertTrue(isAccepted)
        station.network.handshake = Gate()
        await station.coordinator.connect(to: .second)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        await radio.line.push(headerFrame)
        let present = station.network.sessions[1]
        let hasBegun = await becomesTrue { present.calls.count == 1 }
        XCTAssertTrue(hasBegun)

        late.open()
        await earlier.value
        XCTAssertEqual(station.network.sessions[0].calls, [.disconnect])
        XCTAssertEqual(relay.state, .running)
        XCTAssertEqual(present.calls.count, 1, "the transmission of the radio goes on")
        await relay.stop()
    }

    func testTheNextRunWaitsForTheEndOfTheLastOne() async {
        let station = Station()
        let radio = SlowRadio(writeTime: .milliseconds(30))
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        let session = station.network.sessions[0]
        session.receive(.start(of: 1, from: "N0CALL"), .frame(of: 1))
        let hasBegun = await becomesTrue { relay.framesFromReflector == 2 }
        XCTAssertTrue(hasBegun)

        // The voice frame is on its way now, and the end comes after it.
        let stopping = Task { await relay.stop() }
        let hasStopped = await becomesTrue { relay.state == .stopped }
        XCTAssertTrue(hasStopped)
        await relay.start()
        XCTAssertEqual(relay.state, .running)
        session.receive(.start(of: 2, from: "W1AW"))
        let isDone = await becomesTrue { await self.heard(by: radio).count == 4 }
        XCTAssertTrue(isDone)
        let written = await heard(by: radio)
        XCTAssertEqual(written.firstIndex(of: endFrame), 2, "it comes before the next header")
        await stopping.value
        await relay.stop()
    }

    func testALostRadioStopsTheRelayAndItsTransmission() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        await radio.line.push(headerFrame + voiceFrame)
        let session = station.network.sessions[0]
        let isHeard = await becomesTrue { session.calls.count == 2 }
        XCTAssertTrue(isHeard)

        // Let the reader park its `transport.read` BEFORE the close, so
        // the close resumes that parked read with an empty chunk (EOF),
        // the signal that ends the reader stream. A read that parks
        // *after* close would block forever.
        await settle()
        await radio.line.simulateUnexpectedClose()
        let hasStopped = await becomesTrue { relay.state == .stopped }
        XCTAssertTrue(hasStopped)
        XCTAssertNil(station.coordinator.relayHook,
                     "reader death must clear the reflector→radio hook")
        guard case .end(_, seq: 1) = session.calls.last else {
            return XCTFail("the reflector must get an end, got \(session.calls)")
        }
        XCTAssertEqual(station.coordinator.recentlyHeard.count, 1)
    }

    func testALinkMadeWhileTheRelayStopsGetsItsRelay() async {
        let station = Station()
        let writing = Gate()
        let radio = SlowRadio(writing: writing)
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let coordinator = SessionCoordinator(transport: transport, reflector: station.coordinator)
        let isRunning = await becomesTrue { coordinator.relay.state == .running }
        XCTAssertTrue(isRunning)

        // The link breaks during a transmission, and the radio takes its
        // time with that.
        writing.close()
        station.pauses.end.close()
        station.network.sessions[0].receive(.start(of: 1, from: "N0CALL"))
        let hasBegun = await becomesTrue { coordinator.relay.framesFromReflector == 1 }
        XCTAssertTrue(hasBegun)
        station.network.sessions[0].end(.networkFailed)
        let hasStopped = await becomesTrue { coordinator.relay.state == .stopped }
        XCTAssertTrue(hasStopped)
        await station.coordinator.connect(to: .second)
        writing.open()

        let isBack = await becomesTrue { coordinator.relay.state == .running }
        XCTAssertTrue(isBack)
        await radio.line.push(headerFrame)
        let isRelayed = await becomesTrue { station.network.sessions.last?.calls.count == 1 }
        XCTAssertTrue(isRelayed, "the radio must reach the new reflector")
        await transport.disconnect()
    }
}
