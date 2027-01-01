// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import OSLog

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "mcp")

/// Runs the binary MCP programming protocol over any `RadioTransport`.
///
/// Each session verifies the CAT model and firmware, sends a single
/// programming request and checks the complete acknowledgement before
/// sending any binary command. The session may send an exit byte only
/// after confirmed entry or a fully acknowledged page exchange. Partial
/// exchanges close the transport without sending any more bytes.
public actor McpSession {
    public let transport: RadioTransport

    private enum Phase: String, Sendable {
        case inactive
        case qualifying
        case entering
        case active
        case exchangingPage
        case exitSent
        case terminal
    }

    /// The longest time for each step, and the waits between steps, in seconds.
    private enum Limit {
        /// To send a CAT command, and again for its answer.
        static let cat = 2.0
        static let beforeEntry = 0.005
        /// To send the request for programming mode, and again for its answer.
        static let entry = 5.0
        static let afterEntry = 0.05
        /// To send a page or the request for one, and again for the answer.
        static let page = 5.0
        /// Between the bytes of the app and those of the radio.
        static let turnaround = 0.01
        /// To send one of the bytes that end a page or programming mode, and
        /// again for the answer.
        static let acknowledgement = 1.0
        /// To close the connection.
        static let close = 1.0
    }

    /// The longest time that `enableReflectorTerminalMode(on:)` can take: the
    /// limits of all its steps together, with the one retry of each read. A
    /// radio that answers needs a few seconds. One that falls silent ends the
    /// update at that step, within about ten.
    public static let longestUpdate: Duration = {
        let qualification = 2 * 2 * Limit.cat
        let entry = Limit.beforeEntry + 2 * Limit.entry + Limit.afterEntry
        let pageRead = 2 * (Limit.page + Limit.turnaround + Limit.acknowledgement)
        let pageWrite = 2 * Limit.page + Limit.turnaround
        // Each of the two pages is read, written, and read again.
        let pages = 2 * (2 * 2 * pageRead + pageWrite)
        let exit = 2 * Limit.acknowledgement + Limit.close
        return .seconds(qualification + entry + pages + exit)
    }()

    private var phase: Phase = .inactive
    private var operationInFlight = false
    private var exclusiveFlowInProgress = false
    /// The radio has been asked to enter programming mode.
    private var entryRequested = false
    private var exitAcknowledged = false
    /// `stayOut()` and `endEarly()` take these away.
    private var mayEnter = true
    private var mayBeginPage = true
    private let replies = mcpReplies()
    private let pageReadTimeoutSeconds: Double
    private let catTimeoutSeconds: Double

    public init(transport: RadioTransport) {
        self.transport = transport
        self.pageReadTimeoutSeconds = Limit.page
        self.catTimeoutSeconds = Limit.cat
    }

    init(
        transport: RadioTransport,
        pageReadTimeoutSeconds: Double,
        catTimeoutSeconds: Double = 2
    ) {
        self.transport = transport
        self.pageReadTimeoutSeconds = pageReadTimeoutSeconds
        self.catTimeoutSeconds = catTimeoutSeconds
    }

    // MARK: - Ending early

    /// Do not enter programming mode from now on. An update for which the
    /// radio has already been asked to enter it goes on to its end.
    public func stayOut() {
        mayEnter = false
    }

    /// End the update where the radio is whole. A page that is under way is
    /// finished and checked. No other one begins, and the radio leaves
    /// programming mode. The update then fails with `endedEarly`.
    public func endEarly() {
        mayEnter = false
        mayBeginPage = false
    }

    // MARK: - Primitive steps

    /// Check the MCP-D75 schema target and send the 11-byte `0M PROGRAM\r` request.
    ///
    /// The host waits 5 ms after the firmware reply before sending the request.
    /// The write and reply each have a five-second deadline. The reply must
    /// be exactly `0M\r`, which may span reads. After the final byte the host
    /// waits 50 ms for the mode change before permitting page or exit traffic.
    /// Failure or cancellation during entry or this wait closes the transport
    /// without sending an exit byte.
    public func enterProgramming() async throws {
        try requireNoExclusiveFlow(operation: "enter programming mode")
        try await enterProgrammingOwned()
    }

    private func enterProgrammingOwned() async throws {
        try requirePhase(.inactive, operation: "enter programming mode")
        phase = .qualifying
        do {
            try await qualifyFirmwareOffsetTarget()
            try await Task.sleep(for: .seconds(Limit.beforeEntry))
            try Task.checkCancellation()
            // Nothing suspends between this check and the request below.
            guard mayEnter else { throw McpOrchestratorError.endedEarly }
        } catch {
            if isCompletedQualificationRejection(error) {
                // The radio returned complete typed CAT lines and no MCP byte
                // was sent, so this specific refusal is safe to retry.
                phase = .inactive
            } else {
                // A timeout, cancellation, transport failure, or malformed
                // framing leaves the outcome of CAT I/O unproved. Close the
                // byte stream and make this McpSession permanently terminal.
                phase = .terminal
                await transport.close()
            }
            throw error
        }

        phase = .entering
        entryRequested = true
        operationInFlight = true
        do {
            log.info("MCP enter: sending 0M PROGRAM to qualified MCP-D75 schema target")
            try await writeWithDeadline(
                Array(buildEnterCmd()),
                operation: "MCP entry",
                timeoutSeconds: Limit.entry
            )

            let expected = Array(replies.enter)
            var buffer: [UInt8] = []
            let deadline = ContinuousClock.now.advanced(by: .seconds(Limit.entry))

            while buffer != expected {
                try Task.checkCancellation()
                if ContinuousClock.now >= deadline {
                    log.error("MCP enter: timeout; received so far: \(Self.hex(buffer))")
                    throw McpOrchestratorError.enterTimeout(receivedSoFar: buffer)
                }
                guard let chunk = try await transport.read(
                    maxBytes: 64, until: deadline
                ) else {
                    continue
                }
                try Task.checkCancellation()
                buffer.append(contentsOf: chunk)
                guard !chunk.isEmpty, expected.starts(with: buffer) else {
                    log.error("MCP enter: unexpected reply: \(Self.hex(buffer))")
                    throw McpOrchestratorError.enterUnexpectedReply(received: buffer)
                }
            }
            // The reply can precede the transition to binary mode. Keep
            // both page and exit commands blocked throughout the wait.
            try await Task.sleep(for: .seconds(Limit.afterEntry))
            try Task.checkCancellation()
            operationInFlight = false
            phase = .active
            log.info("MCP enter: confirmed")
        } catch {
            operationInFlight = false
            throw await terminateAfterOperationFailure(error)
        }
    }

    /// Read one 256-byte page and require its echoed address to match.
    ///
    /// Retry once after an acknowledged stale address. A partial frame or
    /// unconfirmed acknowledgement closes the transport without an exit byte.
    public func readPage(_ page: UInt16) async throws -> Data {
        try requireNoExclusiveFlow(operation: "read MCP page")
        return try await readPageOwned(page)
    }

    private func readPageOwned(_ page: UInt16) async throws -> Data {
        try requireMorePages()
        try beginActiveOperation("read MCP page")
        do {
            let data = try await readPageWithRetry(page)
            operationInFlight = false
            return data
        } catch {
            let terminalError = await terminateAfterOperationFailure(error)
            operationInFlight = false
            throw terminalError
        }
    }

    /// Write one page, require ACK, then verify all 256 bytes by read-back.
    ///
    /// An incomplete write or read-back exchange closes the transport
    /// without an exit byte. A fully acknowledged read-back mismatch still
    /// permits a single exit attempt.
    public func writePage(_ page: UInt16, data: Data) async throws {
        try requireNoExclusiveFlow(operation: "write MCP page")
        try await writePageOwned(page, data: data)
    }

    private func writePageOwned(_ page: UInt16, data: Data) async throws {
        try requireMorePages()
        try beginActiveOperation("write MCP page")
        do {
            log.info("MCP write page 0x\(String(page, radix: 16, uppercase: true))")

            let cmd = try McpPage(page: page, data: data).writeCommand()
            phase = .exchangingPage
            try await writeWithDeadline(
                Array(cmd),
                operation: "MCP page write",
                timeoutSeconds: Limit.page
            )
            try await Task.sleep(for: .seconds(Limit.turnaround))

            let ack = try await readExact(count: 1, timeoutSeconds: Limit.page)
            guard let actual = ack.first, actual == replies.acknowledgement else {
                let got = ack.first ?? 0
                log.error("MCP write: bad ACK 0x\(String(got, radix: 16))")
                throw McpOrchestratorError.badWriteAck(actual: got)
            }
            phase = .active

            let verified = try await readPageWithRetry(page)
            let expectedBytes = [UInt8](data)
            let actualBytes = [UInt8](verified)
            if let mismatch = zip(expectedBytes, actualBytes).enumerated().first(
                where: { $0.element.0 != $0.element.1 }
            ) {
                throw McpOrchestratorError.writeVerificationMismatch(
                    page: page,
                    offset: mismatch.offset,
                    expected: mismatch.element.0,
                    actual: mismatch.element.1
                )
            }
            guard expectedBytes.count == actualBytes.count else {
                throw McpOrchestratorError.writeVerificationLengthMismatch(
                    page: page,
                    expected: expectedBytes.count,
                    actual: actualBytes.count
                )
            }
            log.info("MCP write page 0x\(String(page, radix: 16, uppercase: true)) verified")
            operationInFlight = false
        } catch {
            let terminalError = await terminateAfterOperationFailure(error)
            operationInFlight = false
            throw terminalError
        }
    }

    /// From an idle, active session send one exit command, require its
    /// acknowledgement and close.
    public func exitProgramming() async throws {
        try requireNoExclusiveFlow(operation: "exit programming mode")
        try await exitProgrammingOwned()
    }

    private func exitProgrammingOwned() async throws {
        try beginActiveOperation("exit programming mode")
        defer { operationInFlight = false }
        do {
            try await sendExitOnce()
        } catch let error as McpOrchestratorError {
            await transport.close()
            throw error
        } catch {
            await transport.close()
            throw McpOrchestratorError.exitNotProved(detail: error.displayMessage)
        }
        await transport.close()
    }

    /// Whether a coordinator must detach its reference to this transport.
    ///
    /// False only before qualification starts, or after the radio returned a
    /// complete typed rejection. Ambiguous CAT I/O is terminal and requires
    /// the coordinator to detach this transport just like attempted MCP entry.
    public func requiresTransportDetach() -> Bool {
        switch phase {
        case .inactive:
            return false
        case .qualifying, .entering, .active, .exchangingPage, .exitSent, .terminal:
            return true
        }
    }

    /// True only when the radio returned the exact ACK for this session's E.
    public func exitWasProved() -> Bool {
        exitAcknowledged
    }

    // MARK: - High-level orchestration

    /// Route DV Gateway to `interface` and enable Reflector Terminal Mode.
    ///
    /// One programming session reads both affected pages before writing
    /// either one, patches Menu 985 and Menu 650, verifies every changed page
    /// by read-back, then exits programming mode.
    /// Once programming entry begins, this session owns cleanup and closes the
    /// transport. A successful exit reboots the radio into the new mode.
    ///
    /// Do not cancel the task that runs this: the radio could stay in
    /// programming mode until someone switches it off. Use `stayOut()` or
    /// `endEarly()`. It ends by itself within `longestUpdate`.
    public func enableReflectorTerminalMode(
        on interface: PcOutputInterface
    ) async throws {
        try beginExclusiveFlow(operation: "enable Reflector Terminal Mode")
        defer { exclusiveFlowInProgress = false }
        let settings = reflectorTerminalSettings(interface: interface)
        var possiblyWritten: [TerminalModeMenu] = []
        var verified: [TerminalModeMenu] = []
        do {
            try await enterProgrammingOwned()

            let interfacePage = pageOf(offset: settings.interfaceOffset)
            let interfaceByte = byteOf(offset: settings.interfaceOffset)
            let modePage = pageOf(offset: settings.modeOffset)
            let modeByte = byteOf(offset: settings.modeOffset)

            // Read both pages before either write. A read failure cannot leave
            // the radio with only half of the requested setting pair changed.
            let currentInterface = try await readPageOwned(interfacePage)
            let currentMode = try await readPageOwned(modePage)
            let patchedInterface = try McpPage(
                page: interfacePage, data: currentInterface
            ).withByte(
                offset: interfaceByte,
                value: settings.interfaceValue
            ).data()
            let patchedMode = try McpPage(
                page: modePage, data: currentMode
            ).withByte(
                offset: modeByte,
                value: settings.modeValue
            ).data()

            // Route the interface first, then enable the mode. Each write is
            // followed by a complete page read-back before the next begins.
            if currentInterface == patchedInterface {
                log.info("MCP: Menu 985 already selects the requested interface")
            } else {
                try requireMorePages()
                possiblyWritten.append(.dvGateway)
                try await writePageOwned(interfacePage, data: patchedInterface)
                verified.append(.dvGateway)
            }

            if currentMode == patchedMode {
                log.info("MCP: Menu 650 already selects Reflector Terminal Mode")
            } else {
                try requireMorePages()
                possiblyWritten.append(.dvGatewayMode)
                try await writePageOwned(modePage, data: patchedMode)
                verified.append(.dvGatewayMode)
            }

            try await exitProgrammingOwned()
        } catch {
            let terminalError = await finishHighLevelFailure(error)
            throw McpOrchestratorError.terminalSettingsUpdateFailed(
                detail: terminalError.displayMessage,
                possiblyWritten: possiblyWritten,
                verified: verified,
                radio: stateAfterUpdate
            )
        }
    }

    /// What this session has left behind.
    private var stateAfterUpdate: RadioAfterUpdate {
        if exitAcknowledged { return .restarts }
        return entryRequested ? .mayBeProgramming : .untouched
    }

    // MARK: - Private helpers

    private func qualifyFirmwareOffsetTarget() async throws {
        let target = mcpD75SchemaTarget()
        let identity = try await transactCat(.identify)
        guard case .identify(let model) = identity else {
            throw McpOrchestratorError.unexpectedCatResponse(
                command: "ID", actual: String(describing: identity)
            )
        }
        guard model == target.model else {
            throw McpOrchestratorError.unsupportedModel(
                actual: model,
                accepted: target.model
            )
        }

        let firmware = try await transactCat(.firmwareVersion)
        guard case .firmwareVersion(let version) = firmware else {
            throw McpOrchestratorError.unexpectedCatResponse(
                command: "FV", actual: String(describing: firmware)
            )
        }
        guard target.firmwareIdentities.contains(version) else {
            throw McpOrchestratorError.unsupportedFirmware(
                actual: version,
                accepted: target.firmwareIdentities
            )
        }

        log.info(
            "MCP target qualified: \(model, privacy: .public) \(version, privacy: .public)"
        )
    }

    private func transactCat(_ command: CatCommand) async throws -> CatResponse {
        try await writeWithDeadline(
            encodeCat(command: command),
            operation: "CAT \(String(describing: command))",
            timeoutSeconds: catTimeoutSeconds
        )

        var buffer: [UInt8] = []
        let deadline = ContinuousClock.now.advanced(
            by: .seconds(catTimeoutSeconds)
        )
        while !buffer.contains(0x0D) {
            if ContinuousClock.now >= deadline {
                throw McpOrchestratorError.catResponseTimeout(
                    command: String(describing: command),
                    receivedSoFar: buffer
                )
            }
            guard let chunk = try await transport.read(
                maxBytes: 256, until: deadline
            ) else {
                continue
            }
            if chunk.isEmpty {
                throw McpOrchestratorError.catTransportClosed(
                    command: String(describing: command)
                )
            }
            buffer.append(contentsOf: chunk)
            if buffer.count > 512 {
                throw McpOrchestratorError.catResponseTooLong(
                    command: String(describing: command),
                    received: buffer
                )
            }
        }

        let end = buffer.firstIndex(of: 0x0D) ?? buffer.endIndex
        return parseCatLine(line: Array(buffer[..<end]))
    }

    private func isCompletedQualificationRejection(_ error: Error) -> Bool {
        guard let error = error as? McpOrchestratorError else { return false }
        switch error {
        case .unexpectedCatResponse, .unsupportedModel, .unsupportedFirmware, .endedEarly:
            return true
        default:
            return false
        }
    }

    private func readPageWithRetry(_ page: UInt16) async throws -> Data {
        do {
            return try await readPageAttempt(page)
        } catch McpOrchestratorError.pageEchoMismatch where phase == .active {
            log.warning(
                "MCP read page 0x\(String(page, radix: 16, uppercase: true)) returned a stale page. Retrying once."
            )
            return try await readPageAttempt(page)
        }
    }

    private func readPageAttempt(_ page: UInt16) async throws -> Data {
        log.info("MCP read page 0x\(String(page, radix: 16, uppercase: true))")

        phase = .exchangingPage
        try await writeWithDeadline(
            Array(buildReadPageCmd(page: page)),
            operation: "MCP page read request",
            timeoutSeconds: Limit.page
        )
        try await Task.sleep(for: .seconds(Limit.turnaround))

        let frame = try await readExact(
            count: Int(replies.pageFrameSize), timeoutSeconds: pageReadTimeoutSeconds
        )
        let parsed = try McpPage.parse(bytes: frame)

        // A complete W frame always requires the host ACK before the
        // radio emits its trailing ACK. Finish that exchange even when
        // the echoed page is stale; only a fully realigned exchange may
        // be retried.
        try await writeWithDeadline(
            [replies.acknowledgement],
            operation: "MCP page read ACK",
            timeoutSeconds: Limit.acknowledgement
        )
        try await Task.sleep(for: .seconds(Limit.turnaround))
        do {
            let ack = try await readExact(
                count: 1, timeoutSeconds: Limit.acknowledgement
            )
            guard let actual = ack.first, actual == replies.acknowledgement else {
                let got = ack.first ?? 0
                throw McpOrchestratorError.badPageReadAck(
                    page: parsed.page(), actual: got
                )
            }
        } catch {
            if let error = error as? McpOrchestratorError,
               case .badPageReadAck = error {
                throw error
            }
            throw McpOrchestratorError.pageReadAckNotProved(
                page: parsed.page(), detail: error.displayMessage
            )
        }

        phase = .active
        guard parsed.page() == page else {
            throw McpOrchestratorError.pageEchoMismatch(
                requested: page, actual: parsed.page()
            )
        }

        log.info("MCP read page 0x\(String(page, radix: 16, uppercase: true)) complete")
        return parsed.data()
    }

    private func sendExitOnce() async throws {
        try requirePhase(.active, operation: "send MCP exit")

        // This transition happens before the awaited write. From here
        // onward an ambiguous transport result must never trigger a
        // second E.
        phase = .exitSent
        defer { phase = .terminal }

        do {
            log.info("MCP exit")
            try await writeWithDeadline(
                Array(buildExitCmd()),
                operation: "MCP exit",
                timeoutSeconds: Limit.acknowledgement
            )

            let ack = try await readExact(
                count: 1, timeoutSeconds: Limit.acknowledgement
            )
            guard let actual = ack.first, actual == replies.acknowledgement else {
                let got = ack.first ?? 0
                log.error("MCP exit: bad ACK 0x\(String(got, radix: 16))")
                throw McpOrchestratorError.badExitAck(actual: got)
            }
            exitAcknowledged = true
            log.info("MCP exit ACKed")
        } catch let error as McpOrchestratorError {
            switch error {
            case .badExitAck, .exitNotProved:
                throw error
            default:
                throw McpOrchestratorError.exitNotProved(detail: error.displayMessage)
            }
        } catch {
            throw McpOrchestratorError.exitNotProved(detail: error.displayMessage)
        }
    }

    private func terminateAfterOperationFailure(_ operation: Error) async -> Error {
        guard phase != .inactive else { return operation }

        if phase == .entering {
            phase = .terminal
            await transport.close()
            return McpOrchestratorError.entryUnconfirmed(detail: operation.displayMessage)
        }
        if phase == .exchangingPage {
            phase = .terminal
            await transport.close()
            return McpOrchestratorError.pageExchangeUnconfirmed(detail: operation.displayMessage)
        }

        var cleanupError: Error?
        if phase == .active {
            do {
                try await sendExitOnce()
            } catch {
                cleanupError = error
            }
        } else if phase == .exitSent {
            cleanupError = McpOrchestratorError.exitNotProved(
                detail: "the one-shot exit write was already started"
            )
            phase = .terminal
        }

        await transport.close()

        if let cleanupError {
            return McpOrchestratorError.operationAndCleanupFailed(
                operation: operation.displayMessage,
                cleanup: cleanupError.displayMessage
            )
        }
        return operation
    }

    private func finishHighLevelFailure(_ error: Error) async -> Error {
        if phase == .entering || phase == .active || phase == .exchangingPage || phase == .exitSent {
            return await terminateAfterOperationFailure(error)
        }
        if phase == .terminal {
            await transport.close()
        }
        return error
    }

    private func requirePhase(_ expected: Phase, operation: String) throws {
        guard phase == expected else {
            throw McpOrchestratorError.invalidPhase(
                operation: operation,
                expected: expected.rawValue,
                actual: phase.rawValue
            )
        }
    }

    private func beginActiveOperation(_ operation: String) throws {
        guard !operationInFlight else {
            throw McpOrchestratorError.operationInProgress(operation: operation)
        }
        try requirePhase(.active, operation: operation)
        operationInFlight = true
    }

    private func requireMorePages() throws {
        guard mayBeginPage else { throw McpOrchestratorError.endedEarly }
    }

    private func requireNoExclusiveFlow(operation: String) throws {
        guard !exclusiveFlowInProgress else {
            throw McpOrchestratorError.operationInProgress(operation: operation)
        }
    }

    private func beginExclusiveFlow(operation: String) throws {
        try requireNoExclusiveFlow(operation: operation)
        try requirePhase(.inactive, operation: operation)
        guard !operationInFlight else {
            throw McpOrchestratorError.operationInProgress(operation: operation)
        }
        exclusiveFlowInProgress = true
    }

    private func readExact(count: Int, timeoutSeconds: Double) async throws -> Data {
        var buffer = Data()
        buffer.reserveCapacity(count)
        let deadline = ContinuousClock.now.advanced(by: .seconds(timeoutSeconds))

        while buffer.count < count {
            try Task.checkCancellation()
            if ContinuousClock.now >= deadline {
                log.error(
                    "MCP readExact: timeout after \(timeoutSeconds)s, got \(buffer.count)/\(count) bytes: \(Self.hex(Array(buffer)))"
                )
                throw McpOrchestratorError.readTimeout(expected: count, got: buffer.count)
            }
            let remaining = count - buffer.count
            guard let chunk = try await transport.read(
                maxBytes: remaining, until: deadline
            ) else {
                continue // timed out; top of loop throws readTimeout
            }
            if chunk.isEmpty {
                try await Task.sleep(nanoseconds: 50_000_000)
                continue
            }
            buffer.append(contentsOf: chunk)
        }
        return buffer
    }

    private func writeWithDeadline(
        _ bytes: [UInt8],
        operation: String,
        timeoutSeconds: Double
    ) async throws {
        let transport = self.transport
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask {
                try await transport.write(bytes)
            }
            group.addTask {
                try await Task.sleep(for: .seconds(timeoutSeconds))
                throw McpOrchestratorError.writeTimeout(operation: operation)
            }
            defer { group.cancelAll() }
            _ = try await group.next()
        }
    }

    private static func hex(_ bytes: [UInt8]) -> String {
        bytes.map { String(format: "%02x", $0) }.joined(separator: " ")
    }
}

/// The two menus that Reflector Terminal Mode needs, in the order in which
/// `McpSession` writes them.
public enum TerminalModeMenu: Equatable, Sendable {
    /// Menu 985: the interface that Reflector Terminal Mode uses.
    case dvGateway
    /// Menu 650: Reflector Terminal Mode itself.
    case dvGatewayMode

    /// The menu with its number and name on the display of the radio.
    public var name: String {
        switch self {
        case .dvGateway: return "Menu 985 (DV Gateway)"
        case .dvGatewayMode: return "Menu 650 (DV Gateway Mode)"
        }
    }
}

/// What a failed update has left behind in the radio.
public enum RadioAfterUpdate: Equatable, Sendable {
    /// The radio was never asked to enter programming mode.
    case untouched
    /// The radio has confirmed the end of programming mode, and restarts.
    case restarts
    /// Nothing says whether the radio is still in programming mode.
    case mayBeProgramming

    /// What the user has to know and to do.
    var advice: String? {
        switch self {
        case .untouched:
            return nil
        case .restarts:
            return "The radio has left programming mode and restarts. When it is ready, "
                + "connect again and choose Enable Terminal Mode again."
        case .mayBeProgramming:
            return "The radio may still be in programming mode. If its display shows PROG MCP, "
                + "switch it off and on. Then connect again and choose Enable Terminal Mode again."
        }
    }
}

/// Errors from `McpSession`.
public enum McpOrchestratorError: Error, Equatable, Sendable {
    /// An MCP step was invoked before entry or after the terminal exit attempt.
    case invalidPhase(operation: String, expected: String, actual: String)
    /// Another primitive already owns the session's transport exchange.
    case operationInProgress(operation: String)
    /// CAT did not return a complete line before qualification timed out.
    case catResponseTimeout(command: String, receivedSoFar: [UInt8])
    /// CAT transport closed while qualifying the radio.
    case catTransportClosed(command: String)
    /// CAT returned an unbounded line while qualifying the radio.
    case catResponseTooLong(command: String, received: [UInt8])
    /// A transport write did not complete within its MCP safety deadline.
    case writeTimeout(operation: String)
    /// A CAT response did not match the command used for qualification.
    case unexpectedCatResponse(command: String, actual: String)
    /// Firmware-offset MCP access is limited to the schema-qualified model.
    case unsupportedModel(actual: String, accepted: String)
    /// Firmware-offset MCP access is limited to the schema-qualified identities.
    case unsupportedFirmware(actual: String, accepted: [String])
    /// `stayOut()` or `endEarly()` has ended the update.
    case endedEarly
    /// The update of Menus 985 and 650 failed. `possiblyWritten` holds each
    /// menu whose page was sent, `verified` those that were read back.
    case terminalSettingsUpdateFailed(
        detail: String,
        possiblyWritten: [TerminalModeMenu],
        verified: [TerminalModeMenu],
        radio: RadioAfterUpdate
    )
    /// Did not receive the whole entry reply from the radio within the timeout.
    case enterTimeout(receivedSoFar: [UInt8])
    /// Received something other than the entry reply.
    case enterUnexpectedReply(received: [UInt8])
    /// Entry or the following wait failed. The transport closed without sending an exit byte.
    case entryUnconfirmed(detail: String)
    /// A page exchange ended before the radio acknowledged it. The transport closed without an exit byte.
    case pageExchangeUnconfirmed(detail: String)
    /// Expected `count` bytes, only got `got` before the timeout.
    case readTimeout(expected: Int, got: Int)
    /// A page response echoed a different address than the request.
    case pageEchoMismatch(requested: UInt16, actual: UInt16)
    /// The radio's trailing ACK after a page read was the wrong byte.
    case badPageReadAck(page: UInt16, actual: UInt8)
    /// The radio's trailing ACK after a page read could not be proved.
    case pageReadAckNotProved(page: UInt16, detail: String)
    /// Radio replied with another byte than the acknowledgement after a page write.
    case badWriteAck(actual: UInt8)
    /// Page read-back differed from the 256 bytes sent.
    case writeVerificationMismatch(
        page: UInt16, offset: Int, expected: UInt8, actual: UInt8
    )
    /// Page read-back had an unexpected length.
    case writeVerificationLengthMismatch(page: UInt16, expected: Int, actual: Int)
    /// Radio replied with another byte than the acknowledgement after the
    /// programming-mode exit.
    case badExitAck(actual: UInt8)
    /// The one-shot MCP exit could not be proved.
    case exitNotProved(detail: String)
    /// An operation failed and its one-shot MCP cleanup also could not be proved.
    case operationAndCleanupFailed(operation: String, cleanup: String)
}

extension McpOrchestratorError: LocalizedError {
    /// What happened. `terminalSettingsUpdateFailed` is the one that the user
    /// gets to see: it adds what has changed, the state of the radio, and what
    /// to do now.
    public var errorDescription: String? {
        switch self {
        case .invalidPhase(let operation, let expected, let actual):
            return "Cannot \(operation): programming mode is \(actual), expected \(expected)."
        case .operationInProgress(let operation):
            return "Cannot \(operation): another exchange with the radio is still running."
        case .catResponseTimeout:
            return "The radio did not answer in time. Check that it is on, then connect again."
        case .catTransportClosed:
            return "The connection to the radio ended before it answered. Connect again."
        case .catResponseTooLong(_, let received):
            return "The radio sent \(received.count) bytes that are not an answer. Connect again."
        case .writeTimeout:
            return "The radio did not take the data in time."
        case .unexpectedCatResponse(let command, let actual):
            return "The radio gave an unexpected answer to \(command): \(actual)."
        case .unsupportedModel(let actual, let accepted):
            return "This radio is a \(actual). Lodestar can set up only the \(accepted)."
        case .unsupportedFirmware(let actual, let accepted):
            return "This radio has firmware \(actual). Lodestar can change its menus only with "
                + "firmware \(accepted.joined(separator: ", ")). Set "
                + "\(TerminalModeMenu.dvGateway.name) and "
                + "\(TerminalModeMenu.dvGatewayMode.name) on the radio itself."
        case .endedEarly:
            return "Lodestar had to stop before the set-up was complete."
        case .terminalSettingsUpdateFailed(
            let detail, let possiblyWritten, let verified, let radio
        ):
            return [
                detail.asSentence,
                Self.changes(possiblyWritten: possiblyWritten, verified: verified),
                radio.advice,
            ].compactMap { $0 }.joined(separator: " ")
        case .enterTimeout:
            return "The radio did not confirm programming mode in time."
        case .enterUnexpectedReply(let received):
            return "The radio answered the request for programming mode with "
                + "\(received.count) unexpected bytes."
        case .entryUnconfirmed(let detail), .pageExchangeUnconfirmed(let detail):
            return detail
        case .readTimeout(let expected, let got):
            return "The radio stopped answering: \(got) of \(expected) bytes came."
        case .pageEchoMismatch(let requested, let actual):
            return "The radio sent page \(Self.hex(actual)) of its memory instead of page "
                + "\(Self.hex(requested))."
        case .badPageReadAck(let page, let actual):
            return "The radio did not confirm page \(Self.hex(page)) of its memory: it sent "
                + "\(Self.hex(actual))."
        case .pageReadAckNotProved(let page, let detail):
            return "The radio did not confirm page \(Self.hex(page)) of its memory. \(detail)"
        case .badWriteAck(let actual):
            return "The radio refused the new values: it sent \(Self.hex(actual))."
        case .writeVerificationMismatch(let page, let offset, let expected, let actual):
            return "The radio did not store what Lodestar sent: byte \(offset) of page "
                + "\(Self.hex(page)) is \(Self.hex(actual)) instead of \(Self.hex(expected))."
        case .writeVerificationLengthMismatch(let page, let expected, let actual):
            return "The radio sent \(actual) bytes of page \(Self.hex(page)) instead of \(expected)."
        case .badExitAck(let actual):
            return "The radio did not confirm the end of programming mode: it sent "
                + "\(Self.hex(actual))."
        case .exitNotProved(let detail):
            return "The radio did not confirm the end of programming mode. \(detail)"
        case .operationAndCleanupFailed(let operation, let cleanup):
            return "\(operation) \(cleanup)"
        }
    }

    /// Which of the two menus have a new value.
    private static func changes(
        possiblyWritten: [TerminalModeMenu], verified: [TerminalModeMenu]
    ) -> String {
        guard !possiblyWritten.isEmpty else {
            return "The menus of the radio are unchanged."
        }
        return possiblyWritten
            .map { $0.name + (verified.contains($0) ? " is changed." : " may be changed.") }
            .joined(separator: " ")
    }

    private static func hex(_ value: some BinaryInteger) -> String {
        let digits = String(value, radix: 16, uppercase: true)
        return "0x" + (digits.count < 2 ? "0" + digits : digits)
    }
}
