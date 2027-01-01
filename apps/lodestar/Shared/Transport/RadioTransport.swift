// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation

/// Connection state for a `RadioTransport`.
public enum RadioTransportState: Sendable, Equatable {
    case disconnected
    case connecting
    case connected
    case failed(message: String)
}

/// Abstract transport to a radio. Bytes in, bytes out.
///
/// Implementations:
/// - `IOBluetoothTransport` (native macOS, via IOBluetooth RFCOMM).
/// - `USBSerialTransport` (iPad, via the embedded `LodestarDriver`
///   DriverKit extension; M-series iPads only).
/// - `MockRadioTransport` (unit tests, in-memory).
public protocol RadioTransport: Sendable {
    /// The device this transport talks to.
    var device: BluetoothDevice { get }

    /// Menu 985 value corresponding to this transport's physical link.
    var pcOutputInterface: PcOutputInterface { get }

    /// Current state. Kept in sync with `stateStream`.
    var state: RadioTransportState { get async }

    /// Async stream of state transitions. Finishes when the transport is deallocated.
    var stateStream: AsyncStream<RadioTransportState> { get }

    /// Open the connection. Throws on failure.
    func open() async throws

    /// Close the connection cleanly. Safe to call even if already closed.
    func close() async

    /// Write `bytes` to the radio. Throws on failure.
    func write(_ bytes: [UInt8]) async throws

    /// Read at most `maxBytes` bytes. Blocks until at least 1 byte is available
    /// or the transport closes. Returns an empty array on clean close.
    ///
    /// Bytes come in the order in which the radio sent them. A read that is
    /// cancelled returns an empty array and leaves its bytes for the next one,
    /// or it returns those that it has already taken.
    func read(maxBytes: Int) async throws -> [UInt8]
}

public extension RadioTransport {
    /// Read like `read(maxBytes:)`, but not past `deadline`.
    ///
    /// Returns `nil` if nothing came in time, and an empty array if the
    /// transport is closed. Bytes that the read takes at the very moment of
    /// the deadline are returned, so that none is lost.
    func read(
        maxBytes: Int,
        until deadline: ContinuousClock.Instant
    ) async throws -> [UInt8]? {
        try await withThrowingTaskGroup(of: [UInt8]?.self) { group in
            group.addTask {
                try await self.read(maxBytes: maxBytes)
            }
            group.addTask {
                try? await Task.sleep(until: deadline, clock: .continuous)
                return nil
            }
            defer { group.cancelAll() }

            let first: [UInt8]? = try await group.next() ?? nil
            if let first { return first }

            group.cancelAll()
            let late: [UInt8]? = try? await group.next() ?? nil
            guard let late, !late.isEmpty else { return nil }
            return late
        }
    }
}

/// Errors surfaced by any `RadioTransport`.
public enum RadioTransportError: Error, Sendable, Equatable {
    case notAvailableOnPlatform(reason: String)
    case notConnected
    case openFailed(reason: String)
    case writeFailed(reason: String)
    case readFailed(reason: String)
    case deviceNotFound(address: String)
}

extension RadioTransportError: LocalizedError {
    public var errorDescription: String? {
        switch self {
        case .notAvailableOnPlatform(let reason),
             .openFailed(let reason),
             .writeFailed(let reason),
             .readFailed(let reason):
            return reason
        case .notConnected:
            return "The radio is not connected."
        case .deviceNotFound(let address):
            return "Device not found: \(address)"
        }
    }
}
