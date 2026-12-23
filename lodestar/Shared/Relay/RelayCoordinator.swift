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

    /// Reflector→radio mailbox: the relay hook yields here and ONE
    /// task drains it, preserving header→data→EOT write order.
    private var relayEventContinuation: AsyncStream<ReflectorEvent>.Continuation?

    /// Ends by itself when the mailbox is finished and empty. Never
    /// cancel it: a cancelled write breaks the Bluetooth link to the
    /// radio.
    private var relayEventPump: Task<Void, Never>?

    /// The radio has a part of a transmission, and no end yet.
    private var radioIsReceiving = false

    /// Outbound (radio→reflector) stream state. `nil` between streams.
    private var outboundStreamId: UInt16?
    private var outboundSequence = RelayVoiceSequence()

    /// Summary of the current local TX, captured on header and flushed
    /// on EOT so a recently-heard entry can be inserted for the
    /// relayed stream (the reflector does not echo it back).
    private struct LocalTxTracker {
        let mycall: String
        let suffix: String
        let urcall: String
        let startedAt: Date
        var frames: UInt32
    }
    private var localTx: LocalTxTracker?

    public init(
        transport: TransportCoordinator,
        reflector: ReflectorCoordinator
    ) {
        self.transportCoordinator = transport
        self.reflectorCoordinator = reflector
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
        readerTask = Task { [weak self] in
            await reader.start()
            for await frame in reader.frames {
                await self?.handleRadioFrame(frame, session: session)
            }
            // Stream ended (transport closed or reader stopped). A
            // transmission of the radio that still runs breaks off here.
            if self?.outboundStreamId != nil {
                await self?.handleRadioFrame(.lost, session: session)
            }
            self?.markStopped()
        }
    }

    /// Stop the relay. Idempotent. Returns when both sides have the end
    /// of a transmission that was running.
    public func stop() async {
        // The three of one run: another can begin while this waits.
        let (reader, radioToReflector, reflectorToRadio) =
            (mmdvmReader, readerTask, relayEventPump)
        if reader == nil { state = .stopped }
        await reader?.stop()
        await radioToReflector?.value
        await reflectorToRadio?.value
    }

    // MARK: - Internal

    private func handleRadioFrame(
        _ frame: RadioFrame,
        session: any ReflectorSessionProtocol
    ) async {
        framesFromRadio += 1
        do {
            switch frame {
            case .header(let mycall, let suffix, let urcall, let headerBytes):
                // New inbound stream from the radio. Generate a fresh
                // stream ID (non-zero) and forward the header.
                let streamId = Self.freshStreamId()
                outboundStreamId = streamId
                outboundSequence = RelayVoiceSequence()
                // Keep the callsigns so we can synthesise a
                // recently-heard entry for our own TX on EOT; the
                // reflector won't echo it back.
                localTx = LocalTxTracker(
                    mycall: mycall,
                    suffix: suffix,
                    urcall: urcall,
                    startedAt: Date(),
                    frames: 0
                )
                log.info("Relay: radio → reflector HEADER, streamId=0x\(String(streamId, radix: 16))")
                try await session.sendHeader(
                    headerBytes: headerBytes,
                    streamId: streamId
                )
            case .voice(let voiceBytes):
                guard let sid = outboundStreamId else {
                    log.warning("Relay: ignoring voice with no header yet")
                    return
                }
                let seq = outboundSequence.take()
                if localTx != nil {
                    localTx?.frames &+= 1
                }
                try await session.sendVoice(streamId: sid, seq: seq, voiceBytes: voiceBytes)
            case .end, .lost:
                guard let sid = outboundStreamId else { return }
                let seq = outboundSequence.current
                // send_eot returns the assembled TX message (Kenwood
                // 4-block text) the radio transmitted during this
                // stream, so we can include it in the local heard entry.
                let txText = try await session.sendEot(streamId: sid, seq: seq)
                outboundStreamId = nil
                outboundSequence = RelayVoiceSequence()
                if let tx = localTx {
                    reflectorCoordinator.logLocalTransmission(
                        mycall: tx.mycall,
                        suffix: tx.suffix,
                        urcall: tx.urcall,
                        startedAt: tx.startedAt,
                        frames: tx.frames,
                        text: txText
                    )
                }
                localTx = nil
                log.info("Relay: radio → reflector EOT")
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
    /// events, and flushes any in-progress local TX.
    private func markStopped() {
        relayEventContinuation?.finish()
        relayEventContinuation = nil
        reflectorCoordinator.relayHook = nil
        // The relay has released the audio path; let the on-device
        // monitor resume (subject to the user's monitor toggle).
        reflectorCoordinator.suppressMonitorForRelay = false
        readerTask = nil
        mmdvmReader = nil
        outboundStreamId = nil
        outboundSequence = RelayVoiceSequence()
        if let tx = localTx {
            reflectorCoordinator.logLocalTransmission(
                mycall: tx.mycall, suffix: tx.suffix, urcall: tx.urcall,
                startedAt: tx.startedAt, frames: tx.frames, text: nil
            )
            localTx = nil
        }
        state = .stopped
        log.info("Relay: stopped (reader ended or stop())")
    }

    private func failWith(_ msg: String) {
        state = .failed(msg)
        lastError = msg
        log.error("Relay: \(msg)")
    }

    /// Generate a non-zero `StreamId` for an outbound stream from a
    /// random u16, never zero (Rust-side `StreamId::new` rejects zero).
    private static func freshStreamId() -> UInt16 {
        var sid: UInt16
        repeat {
            sid = UInt16.random(in: 1...UInt16.max)
        } while sid == 0
        return sid
    }
}
