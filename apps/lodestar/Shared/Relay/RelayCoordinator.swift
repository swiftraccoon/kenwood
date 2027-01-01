// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import Observation
import OSLog

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "relay")

/// Generates valid D-STAR indices independently of raw radio counter bytes.
struct RelayVoiceSequence: Sendable {
    private var index: UInt8 = 0

    var current: VoiceSequence { index }

    mutating func take() -> VoiceSequence {
        let value = index
        index = index == 20 ? 0 : index + 1
        return value
    }
}

/// Bridges MMDVM D-STAR frames between a TH-D75 in Reflector Terminal
/// Mode and an active `ReflectorSession`. When started:
///
/// - **Radio → Reflector:** reads MMDVM frames off the transport and
///   passes each header, voice frame and end of a transmission to
///   `ReflectorSession.sendHeader` / `sendVoice` / `sendEot`.
/// - **Reflector → Radio:** hooks into `ReflectorCoordinator` so every
///   reflector voice event is re-wrapped as an MMDVM frame and sent
///   back down the transport.
///
/// Both directions run only while the radio mode is `.mmdvm` and the
/// reflector session is connected; `stop()` is idempotent. A
/// transmission that runs when the relay stops gets its end, on
/// whichever side is still there.
@Observable
@MainActor
public final class RelayCoordinator {
    public enum RelayState: Equatable, Sendable {
        case stopped
        case starting
        case running
        case failed(String)
    }

    public private(set) var state: RelayState = .stopped
    public private(set) var framesFromRadio: Int = 0
    public private(set) var framesFromReflector: Int = 0
    public private(set) var lastError: String?

    private let transportCoordinator: TransportCoordinator
    private let reflectorCoordinator: ReflectorCoordinator

    private var mmdvmReader: MmdvmReader?
    private var readerTask: Task<Void, Never>?

    /// The link that the radio's voice goes to while the relay runs.
    private var session: (any ReflectorSessionProtocol)?

    /// Reflector→radio mailbox: the relay hook yields here and ONE
    /// task drains it, preserving header→data→EOT write order.
    private var relayEventContinuation: AsyncStream<ReflectorEvent>.Continuation?

    /// Ends by itself when the mailbox is finished. Never cancel it: a
    /// cancelled write breaks the Bluetooth link to the radio.
    private var relayEventPump: Task<Void, Never>?

    /// The radio has a part of a transmission, and no end yet.
    private var radioIsReceiving = false

    /// A transmission of the radio, on its way to the reflector. The
    /// reflector does not echo it back, so the heard list gets it from
    /// here.
    private struct Outbound {
        /// Never zero: `StreamId::new` in Rust rejects that.
        let streamId = UInt16.random(in: 1...UInt16.max)
        var sequence = RelayVoiceSequence()
        let mycall: String
        let suffix: String
        let urcall: String
        let startedAt = Date()
        var frames: UInt32 = 0
    }

    /// The one that runs, if any.
    private var outbound: Outbound?

    public init(
        transport: TransportCoordinator,
        reflector: ReflectorCoordinator
    ) {
        self.transportCoordinator = transport
        self.reflectorCoordinator = reflector
        transport.beforeClose = { [weak self] in await self?.stop() }
        reflector.beforeUnlink = { [weak self] session in await self?.leave(session) }
    }

    // MARK: - Public API

    /// Start bidirectional relay. Requires: transport connected, radio
    /// in MMDVM mode, reflector session connected.
    public func start() async {
        guard state != .running, state != .starting else { return }
        state = .starting
        lastError = nil
        // What the last run still writes comes first. Nothing below
        // waits, so a `stop()` finds the relay whole or not at all.
        await relayEventPump?.value
        guard state == .starting else { return }

        // Gate on preconditions.
        guard transportCoordinator.radioMode == .mmdvm else {
            failWith("radio is not in MMDVM mode (current: \(transportCoordinator.radioMode))")
            return
        }
        guard let session = reflectorCoordinator.activeSession else {
            failWith("no active reflector session")
            return
        }
        guard let transport = transportCoordinator.relayTransport else {
            failWith("transport is not available")
            return
        }

        // Reflector→radio: drain hook events through a serial mailbox
        // so header→data→EOT MMDVM writes never reorder. The hook only
        // yields; ONE pump task performs the (awaiting) transport writes.
        var continuation: AsyncStream<ReflectorEvent>.Continuation!
        let events = AsyncStream<ReflectorEvent>(bufferingPolicy: .unbounded) { c in
            continuation = c
        }
        relayEventContinuation = continuation
        relayEventPump = Task { [weak self] in
            for await event in events {
                // Once the relay stops, only the end still goes out.
                guard self?.relayEventContinuation != nil else { break }
                await self?.handleReflectorEvent(event, transport: transport)
            }
            await self?.endLastTransmission(on: transport)
        }
        reflectorCoordinator.relayHook = { [weak self] event in
            self?.relayEventContinuation?.yield(event)
        }

        // Radio→reflector: start the MMDVM reader.
        startReader(on: transport, session: session)

        state = .running
        // The radio speaker now owns the audio path; silence the
        // on-device monitor so reflector voice doesn't play twice.
        reflectorCoordinator.suppressMonitorForRelay = true
        log.info("Relay: running")
    }

    /// Start the MMDVM reader and pump its frames into the reflector
    /// session until the stream ends, then run full teardown.
    private func startReader(
        on transport: RadioTransport,
        session: any ReflectorSessionProtocol
    ) {
        let reader = MmdvmReader(transport: transport)
        mmdvmReader = reader
        self.session = session
        readerTask = Task { [weak self] in
            await reader.start()
            for await frame in reader.frames {
                await self?.handleRadioFrame(frame, session: session)
            }
            // Stream ended (transport closed or reader stopped).
            await self?.breakOffOutbound(on: session)
            self?.markStopped()
        }
    }

    /// Stop the relay. Idempotent. Returns when both sides have the end
    /// of a transmission that was running. Voice that still waits for the
    /// radio is not sent.
    public func stop() async {
        // The pump of this run: another run can begin while this waits.
        let reflectorToRadio = relayEventPump
        await stopReading()
        await reflectorToRadio?.value
    }

    // MARK: - Internal

    /// Read no more of the radio. Returns when its transmission has its end
    /// on the reflector, and does not wait for writes to the radio.
    private func stopReading() async {
        let (reader, radioToReflector) = (mmdvmReader, readerTask)
        if reader == nil { state = .stopped }
        await reader?.stop()
        await radioToReflector?.value
    }

    /// Stop reading for `session`, which is about to end. Another one that
    /// the relay runs on by now is left alone.
    private func leave(_ session: any ReflectorSessionProtocol) async {
        guard session === self.session else { return }
        await stopReading()
    }

    private func handleRadioFrame(
        _ frame: RadioFrame,
        session: any ReflectorSessionProtocol
    ) async {
        framesFromRadio += 1
        do {
            switch frame {
            case .header(let mycall, let suffix, let urcall, let headerBytes):
                await breakOffOutbound(on: session)
                let new = Outbound(mycall: mycall, suffix: suffix, urcall: urcall)
                outbound = new
                log.info("Relay: radio → reflector HEADER, streamId=0x\(String(new.streamId, radix: 16))")
                try await session.sendHeader(
                    headerBytes: headerBytes,
                    streamId: new.streamId
                )
            case .voice(let voiceBytes):
                guard let streamId = outbound?.streamId, let seq = outbound?.sequence.take() else {
                    log.warning("Relay: ignoring voice with no header yet")
                    return
                }
                outbound?.frames &+= 1
                try await session.sendVoice(streamId: streamId, seq: seq, voiceBytes: voiceBytes)
            case .end, .lost:
                try await endOutbound(on: session)
            case .version, .other:
                // Nothing that a reflector gets.
                log.info("Relay: ignoring \(String(describing: frame))")
            }
            // Frames are flowing again; clear any stale relay error.
            lastError = nil
        } catch {
            log.error("Relay: radio → reflector failed: \(error)")
            lastError = error.displayMessage
        }
    }

    /// End the transmission of the radio on the reflector, if one runs.
    /// It is over then, and in the heard list, also if this throws the
    /// error of the reflector session.
    private func endOutbound(on session: any ReflectorSessionProtocol) async throws {
        guard let ended = outbound else { return }
        outbound = nil
        // The message that the radio has sent with its voice.
        var text: String?
        defer {
            reflectorCoordinator.logLocalTransmission(
                mycall: ended.mycall, suffix: ended.suffix, urcall: ended.urcall,
                startedAt: ended.startedAt, frames: ended.frames, text: text
            )
        }
        text = try await session.sendEot(streamId: ended.streamId, seq: ended.sequence.current)
        log.info("Relay: radio → reflector EOT")
    }

    /// End a transmission of the radio whose own end does not come: a new
    /// one has begun, or the reader has ended.
    private func breakOffOutbound(on session: any ReflectorSessionProtocol) async {
        do {
            try await endOutbound(on: session)
        } catch {
            log.error("Relay: a transmission broke off, and its end failed: \(error)")
        }
    }

    private func handleReflectorEvent(_ event: ReflectorEvent, transport: RadioTransport) async {
        do {
            switch event {
            case .voiceStart(_, _, _, _, _, _, let headerBytes):
                framesFromReflector += 1
                radioIsReceiving = true
                try await transport.write(Array(mmdvmHeaderFrame(headerBytes: headerBytes)))
                log.info("Relay: reflector → radio HEADER (\(headerBytes.count) bytes)")
            case .voiceFrame(_, _, let voiceBytes):
                framesFromReflector += 1
                radioIsReceiving = true
                try await transport.write(Array(mmdvmVoiceFrame(voiceBytes: voiceBytes)))
            case .voiceEnd:
                radioIsReceiving = false
                try await transport.write(Array(mmdvmEndFrame()))
                log.info("Relay: reflector → radio EOT")
            case .connected, .disconnected, .keepalive, .slowDataUpdate, .ended, .unknown:
                // Slow-data text / GPS is surfaced by the reflector
                // coordinator for the UI; it isn't relayed to the
                // radio as a standalone frame (the text/GPS bytes
                // already ride inside every .voiceFrame).
                break
            }
        } catch {
            log.error("Relay: reflector → radio failed: \(error)")
            lastError = error.displayMessage
        }
    }

    /// The relay writes nothing more to the radio. If the radio still
    /// waits for the end of a transmission, send it.
    private func endLastTransmission(on transport: RadioTransport) async {
        guard radioIsReceiving else { return }
        radioIsReceiving = false
        do {
            try await transport.write(Array(mmdvmEndFrame()))
            log.info("Relay: reflector → radio EOT, the transmission broke off")
        } catch {
            log.info("Relay: the radio left during a transmission: \(error)")
        }
    }

    /// Teardown of a run, after its reader has ended. Clears the
    /// reflector→radio hook so a dead transport can't keep receiving
    /// events.
    private func markStopped() {
        relayEventContinuation?.finish()
        relayEventContinuation = nil
        reflectorCoordinator.relayHook = nil
        // The relay has released the audio path; let the on-device
        // monitor resume (subject to the user's monitor toggle).
        reflectorCoordinator.suppressMonitorForRelay = false
        readerTask = nil
        mmdvmReader = nil
        session = nil
        state = .stopped
        log.info("Relay: stopped (reader ended or stop())")
    }

    private func failWith(_ msg: String) {
        state = .failed(msg)
        lastError = msg
        log.error("Relay: \(msg)")
    }
}
