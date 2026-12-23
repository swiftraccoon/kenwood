// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import OSLog

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "mmdvm-reader")

/// Reads the MMDVM frames of the radio from a `RadioTransport` and
/// publishes them as an `AsyncStream<RadioFrame>`. Once started, runs
/// until `stop()` is called or the transport closes.
///
/// Used after Menu 985 routes DV Gateway to the attached interface and
/// Menu 650 enables terminal mode, so that interface carries MMDVM
/// frames instead of CAT ASCII. `lodestar-core` finds the frames in the
/// bytes; this only pulls the bytes through `transport.read(...)`, so
/// any `RadioTransport` will do.
public actor MmdvmReader {
    public let transport: RadioTransport
    public nonisolated let frames: AsyncStream<RadioFrame>
    private let continuation: AsyncStream<RadioFrame>.Continuation
    private let received = RadioFrameReader()
    private var runTask: Task<Void, Never>?
    private var stopped: Bool = false

    public init(transport: RadioTransport) {
        self.transport = transport
        var cont: AsyncStream<RadioFrame>.Continuation!
        self.frames = AsyncStream { c in cont = c }
        self.continuation = cont
    }

    /// Start pumping bytes from the transport. Emits parsed frames on
    /// `frames`; finishes the stream when `stop()` is called or the
    /// transport returns an empty read (closed).
    public func start() {
        guard runTask == nil, !stopped else { return }
        runTask = Task { [weak self] in
            await self?.runLoop()
        }
    }

    /// Stop reading and finish the stream. Idempotent.
    public func stop() {
        stopped = true
        runTask?.cancel()
        runTask = nil
        continuation.finish()
    }

    private func runLoop() async {
        log.info("MmdvmReader: starting")
        while !stopped, !Task.isCancelled {
            // Read whatever's available, up to a full max-length MMDVM frame.
            let chunk: [UInt8]
            do {
                chunk = try await transport.read(maxBytes: 512)
            } catch {
                log.error("MmdvmReader: read error: \(error)")
                continuation.finish()
                return
            }
            if chunk.isEmpty {
                log.info("MmdvmReader: transport closed")
                continuation.finish()
                return
            }
            for frame in received.push(bytes: Data(chunk)) {
                continuation.yield(frame)
            }
        }
        log.info("MmdvmReader: loop ended")
        continuation.finish()
    }
}
