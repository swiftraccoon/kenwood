// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
@testable import Azimuth

/// A controller with a stand-in for the core and for the port. The test holds the
/// calls of the core, or lets them fail.
@MainActor
struct TestRadio {
    static let beepOff = ValidatedRadioSettingChange(
        settingID: "radio.Beep",
        previousValue: .boolean(true),
        targetValue: .boolean(false)
    )

    let core = IntegrationTestCore()
    let transport = IntegrationTestTransport()
    let controller: AzimuthLiveRadioController

    init() throws {
        let core = self.core
        controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { _ in core },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) }
        )
    }

    static func connected() async throws -> TestRadio {
        let radio = try TestRadio()
        try await radio.controller.connect()
        return radio
    }

    /// Start APRS with a callsign, so that packets can be sent.
    func startAPRS() async throws {
        try await controller.refreshSettings()
        var configuration = APRSSessionConfiguration.receiveOnly
        configuration.stationCallsign = "N0CALL-7"
        try await controller.startAPRS(configuration)
    }

    /// Run `work` beside the test, and hold it where the core does `call`.
    func begin<Value: Sendable>(
        _ call: IntegrationTestCore.Call,
        _ work: @escaping @MainActor @Sendable () async throws -> Value
    ) async throws -> Task<Value, any Error> {
        core.hold(call)
        let task = Task { try await work() }
        try await waitFor { core.isHolding(call) }
        return task
    }
}

/// Holds calls back until the test lets them go on.
@MainActor
final class Gate {
    private var isOpen = true
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func close() { isOpen = false }

    func open() {
        isOpen = true
        let calls = waiting
        waiting = []
        for call in calls { call.resume() }
    }

    func pass() async {
        guard !isOpen else { return }
        await withCheckedContinuation { waiting.append($0) }
    }
}

/// Something did not happen within the limit of the test.
struct Late: Error {}

/// Wait until something is so. Throws `Late` after 5 seconds.
@MainActor
func waitFor(_ condition: @MainActor () -> Bool) async throws {
    let deadline = ContinuousClock.now.advanced(by: .seconds(5))
    while !condition() {
        guard ContinuousClock.now < deadline else { throw Late() }
        try await Task.sleep(for: .milliseconds(1))
    }
}

/// Time for everything to happen that can happen without a new cause.
@MainActor
func settle() async {
    try? await Task.sleep(for: .milliseconds(50))
}

extension Task {
    /// The result of the task. Throws `Late` if there is none within `limit`, so
    /// that a test does not wait for a task that never ends.
    func value(within limit: Duration) async throws -> Success {
        let (results, continuation) = AsyncStream.makeStream(
            of: Result<Success, Failure>.self
        )
        Task<Void, Never> {
            continuation.yield(await result)
            continuation.finish()
        }
        let end = Task<Void, Never> {
            try? await Task<Never, Never>.sleep(for: limit)
            continuation.finish()
        }
        defer { end.cancel() }
        for await result in results { return try result.get() }
        throw Late()
    }
}
