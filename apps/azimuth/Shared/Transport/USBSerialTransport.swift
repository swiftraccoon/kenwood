// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import OSLog

private let azimuthUSBTransportLog = Logger(
    subsystem: "org.swiftraccoon.azimuth",
    category: "usb-serial"
)

/// Build diagnostic messages as ordinary strings, then mark the complete
/// value public at the unified-log boundary. Besides keeping radio metadata
/// visible, this avoids `OSLogMessage` concatenation at multiline call sites.
private let azimuthVerboseUSBTracing =
    ProcessInfo.processInfo.environment["AZIMUTH_VERBOSE_USB_TRACE"] == "1"

private func azimuthUSBTrace(_ message: String) {
    guard azimuthVerboseUSBTracing else { return }
    azimuthUSBTransportLog.debug("\(message, privacy: .public)")
}

private func azimuthUSBNotice(_ message: String) {
    azimuthUSBTransportLog.notice("\(message, privacy: .public)")
}

private func azimuthUSBError(_ message: String) {
    azimuthUSBTransportLog.error("\(message, privacy: .public)")
}

private let azimuthUSBServicePollNanoseconds: UInt64 = 100_000_000
private let azimuthIOReturnNoDevice = Int32(bitPattern: 0xE00002C0)
private let azimuthIOReturnTimeout = Int32(bitPattern: 0xE00002D6)
private let azimuthIOReturnOffline = Int32(bitPattern: 0xE00002D7)
private let azimuthIOReturnNotReady = Int32(bitPattern: 0xE00002D8)
private let azimuthIOReturnNotAttached = Int32(bitPattern: 0xE00002D9)
private let azimuthIOReturnAborted = Int32(bitPattern: 0xE00002EB)
private let azimuthIOReturnNotResponding = Int32(bitPattern: 0xE00002ED)

/// Synchronous generation gate for callbacks that may arrive on an OS queue
/// after the actor has closed and reopened the underlying USB session.
private final class AzimuthUSBConnectionGeneration: @unchecked Sendable {
    private let lock = NSLock()
    private var value: UInt64 = 0

    func advance() -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        value &+= 1
        return value
    }

    func isCurrent(_ generation: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return value == generation
    }

    func current() -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        return value
    }
}

/// Direct TH-D75 transport shared by the iPad DriverKit and native macOS CDC
/// implementations. The link protocol hides their different OS plumbing.
///
/// Received bytes wait in one buffer until a read takes them, also after the
/// link has gone down. `close` and `open` empty it.
public actor AzimuthUSBSerialTransport: AzimuthRadioTransport {
    public let device: AzimuthRadioDevice
    private let link: any AzimuthUSBSerialLink
    private let waitForRetry: @Sendable (ContinuousClock.Instant) async throws -> Void

    private var currentState: AzimuthRadioTransportState = .disconnected
    private let stateContinuation: AsyncStream<AzimuthRadioTransportState>.Continuation
    public nonisolated let stateStream: AsyncStream<AzimuthRadioTransportState>

    private var receiveBuffer: [UInt8] = []
    /// Reads that wait for bytes, the oldest first.
    private var waitingReads: [(id: UInt64, continuation: CheckedContinuation<Void, Never>)] = []
    private var nextReadID: UInt64 = 0
    /// How often `open` began. A read that waited meanwhile belongs to a
    /// connection that has ended.
    private var openings: UInt64 = 0
    private var linkDown = true
    private nonisolated let connectionGeneration = AzimuthUSBConnectionGeneration()
    /// The dext returns a rolling snapshot. Remember the last event already
    /// emitted so repeated lifecycle snapshots do not flood Xcode's console.
    private var lastLoggedDextEntry: AzimuthUSBDextLogEntry?

    /// 20 retries at 10 ms gives bounded, 200 ms backpressure tolerance.
    private static let backpressureRetries = 20
    private static let backpressureDelay: Duration = .milliseconds(10)
    private static let maximumLoggedDextEntries = 16

    public init(
        device: AzimuthRadioDevice = .thD75USBC,
        link: any AzimuthUSBSerialLink
    ) {
        self.init(device: device, link: link) { deadline in
            try await Task.sleep(until: deadline, clock: .continuous)
        }
    }

    /// The wait suspends a transient open or write until its retry deadline.
    /// The caller rechecks the connection generation after each suspension.
    init(
        device: AzimuthRadioDevice = .thD75USBC,
        link: any AzimuthUSBSerialLink,
        waitForRetry: @escaping @Sendable (ContinuousClock.Instant) async throws -> Void
    ) {
        self.device = device
        self.link = link
        self.waitForRetry = waitForRetry
        var continuation: AsyncStream<AzimuthRadioTransportState>.Continuation!
        stateStream = AsyncStream { continuation = $0 }
        stateContinuation = continuation
    }

    public var state: AzimuthRadioTransportState { currentState }

    public var hardwareSerialNumber: String? { link.hardwareSerialNumber }

    public var macOSUSBDeviceRegistryEntryID: UInt64? {
        guard let registryEntryID = link.macOSUSBDeviceRegistryEntryID,
              registryEntryID != 0 else {
            return nil
        }
        return registryEntryID
    }

    public func open() async throws {
        guard currentState != .connected else { return }
        var generation = connectionGeneration.advance()
        openings &+= 1
        receiveBuffer.removeAll(keepingCapacity: false)
        updateState(.connecting)

        let registrationWaitNanoseconds = link.serviceRegistrationWaitNanoseconds
        let registrationDeadline = Self.registrationDeadline(
            waitNanoseconds: registrationWaitNanoseconds
        )

        var dataServicePresent = link.servicePresent()
        var controlServicePresent = link.commServicePresent()
        azimuthUSBNotice(
            "[Azimuth USB] open requested: path=\(link.connectionDescription) "
                + "dataService=\(dataServicePresent) "
                + "controlService=\(Self.presenceText(controlServicePresent))"
        )

        do {
            if (!dataServicePresent || controlServicePresent == false),
               registrationWaitNanoseconds > 0 {
                let attempts = max(
                    1,
                    Int(registrationWaitNanoseconds / azimuthUSBServicePollNanoseconds)
                )
                azimuthUSBNotice(
                    "[Azimuth USB] waiting for DriverKit data/control services: "
                        + "timeoutMs=\(registrationWaitNanoseconds / 1_000_000)"
                )
                var completedChecks = 0
                for attempt in 0..<attempts {
                    dataServicePresent = link.servicePresent()
                    controlServicePresent = link.commServicePresent()
                    completedChecks = attempt + 1
                    if dataServicePresent && controlServicePresent != false { break }
                    try await Task.sleep(nanoseconds: azimuthUSBServicePollNanoseconds)
                    try ensureOpenIsCurrent(generation)
                }
                try ensureOpenIsCurrent(generation)
                if !dataServicePresent { dataServicePresent = link.servicePresent() }
                if controlServicePresent == false {
                    controlServicePresent = link.commServicePresent()
                }
                azimuthUSBNotice(
                    "[Azimuth USB] DriverKit wait complete: "
                        + "checks=\(completedChecks) "
                        + "dataService=\(dataServicePresent) "
                        + "controlService=\(Self.presenceText(controlServicePresent))"
                )
            }
            try ensureOpenIsCurrent(generation)
        } catch is CancellationError {
            cancelOpeningConnectionIfCurrent(
                generation: generation,
                closeAttemptedLink: false
            )
            throw CancellationError()
        }
        guard dataServicePresent else {
            let reason = Self.missingServiceDescription
            emitDiagnosticSnapshot(context: "open failed before IOServiceOpen", includeDriverDetails: false)
            azimuthUSBError("[Azimuth USB] open failed: \(reason)")
            updateState(.failed(message: reason))
            throw AzimuthRadioTransportError.openFailed(reason: reason)
        }
        guard controlServicePresent != false else {
            let reason = Self.missingControlServiceDescription
            emitDiagnosticSnapshot(
                context: "open failed before IOServiceOpen",
                includeDriverDetails: false
            )
            azimuthUSBError("[Azimuth USB] open failed: \(reason)")
            updateState(.failed(message: reason))
            throw AzimuthRadioTransportError.openFailed(reason: reason)
        }

        var linkOpenWasAttempted = false
        do {
            try ensureOpenIsCurrent(generation)
            azimuthUSBNotice("[Azimuth USB] opening DriverKit user client")
            linkOpenWasAttempted = true
            var openAttempt = 1
            while true {
                do {
                    try ensureOpenIsCurrent(generation)
                    try link.open()
                    try ensureOpenIsCurrent(generation)
                    linkDown = false
                    try armDoorbell(generation: generation)
                    // The dext/tty may already contain bytes. This also closes
                    // the arm-vs-arrival race when the link's immediate
                    // callback is async.
                    try drainEverything(source: "open")
                    try ensureOpenIsCurrent(generation)
                    break
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    guard Self.isTransientSessionEstablishmentError(error),
                          let registrationDeadline,
                          ContinuousClock.now < registrationDeadline else {
                        throw error
                    }
                    try ensureOpenIsCurrent(generation)

                    // A terminating dext can vanish after IOServiceOpen but
                    // before its doorbell/read selectors become usable. Move
                    // to a fresh callback generation, close the complete
                    // partial session, and retry within the original service
                    // registration window.
                    generation = connectionGeneration.advance()
                    linkDown = true
                    link.close()
                    receiveBuffer.removeAll(keepingCapacity: false)
                    wakeReads()
                    azimuthUSBNotice(
                        "[Azimuth USB] transient DriverKit session failure: "
                            + "attempt=\(openAttempt) "
                            + "error=\(Self.describe(error)); retrying"
                    )
                    let retryAt = ContinuousClock.now.advanced(
                        by: .nanoseconds(Int64(azimuthUSBServicePollNanoseconds))
                    )
                    try await waitForRetry(min(retryAt, registrationDeadline))
                    try ensureOpenIsCurrent(generation)
                    guard ContinuousClock.now < registrationDeadline else {
                        throw error
                    }
                    openAttempt += 1
                }
            }
            try ensureOpenIsCurrent(generation)
            azimuthUSBNotice(
                "[Azimuth USB] DriverKit session establishment succeeded: "
                    + "attempt=\(openAttempt)"
            )
            updateState(.connected)
            emitDiagnosticSnapshot(context: "open complete", includeDriverDetails: true)
        } catch is CancellationError {
            cancelOpeningConnectionIfCurrent(
                generation: generation,
                closeAttemptedLink: linkOpenWasAttempted
            )
            throw CancellationError()
        } catch {
            guard connectionGeneration.isCurrent(generation) else {
                throw CancellationError()
            }
            let reason = Self.describe(error)
            emitDiagnosticSnapshot(context: "open failed", includeDriverDetails: true)
            azimuthUSBError("[Azimuth USB] open failed: \(reason)")
            linkDown = true
            _ = connectionGeneration.advance()
            link.close()
            updateState(.failed(message: reason))
            throw AzimuthRadioTransportError.openFailed(reason: reason)
        }
    }

    public func close() async {
        receiveBuffer.removeAll(keepingCapacity: false)
        guard currentState != .disconnected || !linkDown else { return }
        azimuthUSBNotice("[Azimuth USB] close requested: state=\(currentState)")
        if !linkDown {
            // Capture the dext while the user client is still valid. This is
            // especially important when the radio core rejects qualification
            // immediately after the USB transport itself opened successfully.
            emitDiagnosticSnapshot(context: "pre-close", includeDriverDetails: true)
        }
        linkDown = true
        _ = connectionGeneration.advance()
        link.close()
        wakeReads()
        updateState(.disconnected)
        azimuthUSBNotice("[Azimuth USB] close complete")
    }

    /// This remains nonisolated and synchronous for the generated core
    /// callback. Link implementations serialize the actual OS operation.
    public nonisolated func setBaudRate(baud: UInt32) throws {
        guard AzimuthUSBABIV2.supportedBaudRates.contains(baud) else {
            throw AzimuthUSBLinkError.unsupportedBaudRate(baud)
        }
        azimuthUSBNotice("[Azimuth USB] set baud requested: baud=\(baud)")
        do {
            try link.setBaudRate(baud: baud)
            azimuthUSBTrace("[Azimuth USB] set baud accepted: baud=\(baud)")
        } catch {
            azimuthUSBError(
                "[Azimuth USB] set baud failed: baud=\(baud) error=\(error)"
            )
            throw error
        }
    }

    public func write(_ bytes: [UInt8]) async throws {
        guard currentState == .connected, !linkDown else {
            throw AzimuthRadioTransportError.notConnected
        }
        guard !bytes.isEmpty else { return }
        let generation = connectionGeneration.current()

        // Selector v1 is explicitly bounded to 4096 bytes. Chunking here lets
        // callers submit larger automation payloads without widening the ABI.
        var offset = 0
        while offset < bytes.count {
            let end = min(offset + AzimuthUSBABIV1.maximumTransferBytes, bytes.count)
            try await writeChunk(
                Array(bytes[offset..<end]),
                generation: generation
            )
            offset = end
        }
    }

    public func read(maxBytes: Int) async throws -> [UInt8] {
        guard maxBytes > 0 else {
            throw AzimuthRadioTransportError.readFailed(reason: "maxBytes must be positive")
        }
        let opening = openings
        while opening == openings {
            // The bytes are taken in the same step as this check. A cancelled
            // read therefore leaves them to the next one.
            try Task.checkCancellation()
            if !receiveBuffer.isEmpty {
                let bytes = takeBuffered(maxBytes: maxBytes)
                azimuthUSBTrace(
                    "[Azimuth USB] read returned: bytes=\(bytes.count) "
                        + "bufferedRemaining=\(receiveBuffer.count)"
                )
                return bytes
            }
            if linkDown { break }
            await waitForBytes()
        }
        azimuthUSBNotice("[Azimuth USB] read returned EOF: the connection has ended")
        return []
    }

    /// Return when bytes have come, the link has gone down or the task is
    /// cancelled.
    private func waitForBytes() async {
        let id = nextReadID
        nextReadID &+= 1
        azimuthUSBTrace("[Azimuth USB] read waits: id=\(id)")
        await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                waitingReads.append((id: id, continuation: continuation))
            }
        } onCancel: {
            Task { await self.wakeRead(id: id) }
        }
    }

    private func writeChunk(_ bytes: [UInt8], generation: UInt64) async throws {
        for attempt in 0...Self.backpressureRetries {
            try ensureWriteIsCurrent(generation)
            azimuthUSBTrace(
                "[Azimuth USB] write chunk: bytes=\(bytes.count) "
                    + "attempt=\(attempt + 1)/\(Self.backpressureRetries + 1)"
            )
            do {
                try link.write(bytes)
                azimuthUSBTrace(
                    "[Azimuth USB] write accepted: bytes=\(bytes.count) attempt=\(attempt + 1)"
                )
                return
            } catch AzimuthUSBLinkError.backpressure {
                azimuthUSBNotice(
                    "[Azimuth USB] write backpressure: bytes=\(bytes.count) "
                        + "attempt=\(attempt + 1)"
                )
                guard attempt < Self.backpressureRetries else {
                    throw AzimuthRadioTransportError.writeFailed(
                        reason: "USB transmit queue stayed full for 200 ms"
                    )
                }
                try await waitForRetry(ContinuousClock.now.advanced(by: Self.backpressureDelay))
                try ensureWriteIsCurrent(generation)
            } catch {
                let reason = Self.describe(error)
                azimuthUSBError("[Azimuth USB] write failed: \(reason)")
                handleLinkDrop()
                throw AzimuthRadioTransportError.writeFailed(reason: reason)
            }
        }
    }

    // MARK: Doorbell + drain

    private func ensureOpenIsCurrent(_ generation: UInt64) throws {
        guard connectionGeneration.isCurrent(generation) else {
            throw CancellationError()
        }
        try Task.checkCancellation()
    }

    private func ensureWriteIsCurrent(_ generation: UInt64) throws {
        guard connectionGeneration.isCurrent(generation),
              currentState == .connected,
              !linkDown else {
            throw AzimuthRadioTransportError.notConnected
        }
        try Task.checkCancellation()
    }

    private func cancelOpeningConnectionIfCurrent(
        generation: UInt64,
        closeAttemptedLink: Bool
    ) {
        guard connectionGeneration.isCurrent(generation) else { return }
        _ = connectionGeneration.advance()
        linkDown = true
        if closeAttemptedLink { link.close() }
        receiveBuffer.removeAll(keepingCapacity: false)
        wakeReads()
        updateState(.disconnected)
    }

    private func armDoorbell(generation: UInt64) throws {
        try link.armDoorbell { [weak self] hasData in
            guard let self, self.connectionGeneration.isCurrent(generation) else {
                return
            }
            Task {
                await self.doorbellFired(
                    hasData: hasData,
                    generation: generation
                )
            }
        }
        azimuthUSBTrace(
            "[Azimuth USB] one-shot doorbell armed: generation=\(generation)"
        )
    }

    private func doorbellFired(hasData: Bool, generation: UInt64) {
        guard connectionGeneration.isCurrent(generation), !linkDown else { return }
        azimuthUSBTrace(
            "[Azimuth USB] doorbell fired: hasData=\(hasData) generation=\(generation)"
        )
        guard hasData else {
            handleLinkDrop(reason: "doorbell reported link down")
            return
        }
        do {
            // Consume the edge that fired this one-shot before re-arming it.
            // The dext serializes read and arm: bytes arriving in the gap make
            // RegisterDoorbell fire immediately, while later bytes fire the
            // newly armed notification normally.
            try drainEverything(source: "doorbell")
            try armDoorbell(generation: generation)
        } catch {
            azimuthUSBError("[Azimuth USB] receive pump failed: \(Self.describe(error))")
            handleLinkDrop(reason: "receive pump failed: \(Self.describe(error))")
        }
    }

    private func drainEverything(source: String) throws {
        var chunks = 0
        var totalBytes = 0
        while true {
            let bytes = try link.drain(maxBytes: AzimuthUSBABIV1.maximumTransferBytes)
            if bytes.isEmpty { break }
            chunks += 1
            totalBytes += bytes.count
            receiveBuffer.append(contentsOf: bytes)
        }
        azimuthUSBTrace(
            "[Azimuth USB] drain complete: source=\(source) "
                + "chunks=\(chunks) bytes=\(totalBytes) buffered=\(receiveBuffer.count)"
        )
        if !receiveBuffer.isEmpty { wakeReads() }
    }

    private func takeBuffered(maxBytes: Int) -> [UInt8] {
        let count = min(maxBytes, receiveBuffer.count)
        let result = Array(receiveBuffer.prefix(count))
        receiveBuffer.removeFirst(count)
        return result
    }

    private func wakeRead(id: UInt64) {
        guard let index = waitingReads.firstIndex(where: { $0.id == id }) else { return }
        waitingReads.remove(at: index).continuation.resume()
    }

    /// Let every waiting read look at the buffer and the link again.
    private func wakeReads() {
        for waiting in waitingReads { waiting.continuation.resume() }
        waitingReads.removeAll()
    }

    private func handleLinkDrop(reason: String = "link dropped") {
        guard !linkDown else { return }
        azimuthUSBError("[Azimuth USB] link down: \(reason)")
        emitDiagnosticSnapshot(context: "link down", includeDriverDetails: true)
        linkDown = true
        _ = connectionGeneration.advance()
        link.close()
        wakeReads()
        updateState(.disconnected)
    }

    /// Write what the driver says into the system log, where Xcode shows it
    /// while an iPad connects.
    private func emitDiagnosticSnapshot(context: String, includeDriverDetails: Bool) {
        let dataPresent = link.servicePresent()
        let controlPresent = link.commServicePresent()
        azimuthUSBNotice(
            "[Azimuth USB] \(context): path=\(link.connectionDescription) "
                + "dataService=\(dataPresent) "
                + "controlService=\(Self.presenceText(controlPresent))"
        )
        guard includeDriverDetails else { return }

        do {
            if let status = try link.status() {
                azimuthUSBNotice("[Azimuth DEXT] \(context): \(status.text)")
            } else {
                azimuthUSBTrace("[Azimuth DEXT] \(context): status not applicable")
            }
        } catch {
            azimuthUSBNotice(
                "[Azimuth DEXT] \(context): status unavailable: \(Self.describe(error))"
            )
        }

        do {
            let entries = try link.dextLog()
            let newEntries: ArraySlice<AzimuthUSBDextLogEntry>
            if let lastLoggedDextEntry,
               let lastIndex = entries.lastIndex(of: lastLoggedDextEntry) {
                newEntries = entries[entries.index(after: lastIndex)...]
            } else {
                newEntries = entries[...]
            }
            if let newest = entries.last { lastLoggedDextEntry = newest }

            if entries.isEmpty {
                azimuthUSBTrace("[Azimuth DEXT] \(context): diagnostic ring empty")
            } else if newEntries.isEmpty {
                azimuthUSBTrace(
                    "[Azimuth DEXT] \(context): no new ring events "
                        + "(latestSequence=\(entries.last?.sequence ?? 0))"
                )
            } else {
                let entriesToLog = newEntries.suffix(Self.maximumLoggedDextEntries)
                let omittedCount = newEntries.count - entriesToLog.count
                azimuthUSBNotice(
                    omittedCount == 0
                        ? "[Azimuth DEXT] \(context): emitting \(entriesToLog.count) new ring event(s)"
                        : "[Azimuth DEXT] \(context): emitting last \(entriesToLog.count) "
                            + "of \(newEntries.count) unseen ring event(s)"
                )
                for entry in entriesToLog {
                    azimuthUSBNotice("[Azimuth DEXT] \(entry.text)")
                }
            }
        } catch {
            azimuthUSBNotice(
                "[Azimuth DEXT] \(context): ring unavailable: \(Self.describe(error))"
            )
        }
    }

    private func updateState(_ state: AzimuthRadioTransportState) {
        currentState = state
        stateContinuation.yield(state)
    }

    private static func describe(_ error: Error) -> String {
        switch error {
        case AzimuthUSBLinkError.unsupportedEnvironment(let reason):
            return reason
        case AzimuthUSBLinkError.serviceNotFound:
            return "Azimuth found no TH-D75 on USB."
        case AzimuthUSBLinkError.ambiguousDevices(let paths):
            let names = paths.map { ($0 as NSString).lastPathComponent }
                .joined(separator: ", ")
            return "More than one TH-D75 is connected over USB (\(names)). "
                + "Choose one of them, or disconnect the others."
        case AzimuthUSBLinkError.openedDeviceIdentityUnstable(let path):
            return "The USB device \((path as NSString).lastPathComponent) changed while Azimuth opened it. "
                + "Azimuth sent nothing to it. Disconnect the USB-C cable, connect it again, then try again."
        case AzimuthUSBLinkError.openedDeviceSerialMismatch(
            let path,
            let expected,
            let actual
        ):
            return "The USB device \((path as NSString).lastPathComponent) belongs to another radio now: "
                + "its USB serial number is \(actual ?? "unknown") and not \(expected). "
                + "Azimuth sent nothing to it. Refresh the connections, then choose the radio again."
        case AzimuthUSBLinkError.openFailed(let code):
            return "The USB connection could not be opened: \(azimuthKernReturnString(code))"
        case AzimuthUSBLinkError.notOpen:
            return "The USB connection is not open."
        case AzimuthUSBLinkError.invalidTransferLength(let length):
            return "\(length) bytes cannot be sent over USB at once."
        case AzimuthUSBLinkError.unsupportedBaudRate(let baud):
            return "The USB connection has no speed of \(baud) baud."
        case AzimuthUSBLinkError.backpressure:
            return "The radio takes no more data over USB."
        case AzimuthUSBLinkError.callFailed(let code):
            return "The USB driver reported an error: \(azimuthKernReturnString(code))"
        case AzimuthUSBLinkError.systemCall(let operation, let code):
            return "\(operation) failed (errno \(code))"
        default:
            return String(describing: error)
        }
    }

    private static func presenceText(_ presence: Bool?) -> String {
        presence.map(String.init) ?? "not-applicable"
    }

    private static func registrationDeadline(
        waitNanoseconds: UInt64
    ) -> ContinuousClock.Instant? {
        guard waitNanoseconds > 0 else { return nil }
        let boundedNanoseconds = min(waitNanoseconds, UInt64(Int64.max))
        return ContinuousClock.now.advanced(
            by: .nanoseconds(Int64(boundedNanoseconds))
        )
    }

    /// Only registry and dext-lifetime failures are retried. Permission,
    /// exclusivity, bad arguments, and ABI failures remain terminal.
    private static func isTransientSessionEstablishmentError(_ error: Error) -> Bool {
        switch error {
        case AzimuthUSBLinkError.serviceNotFound:
            return true
        case AzimuthUSBLinkError.openFailed(let code):
            return code == azimuthIOReturnNoDevice
                || code == azimuthIOReturnNotAttached
        case AzimuthUSBLinkError.notOpen:
            return true
        case AzimuthUSBLinkError.callFailed(let code):
            return code == azimuthIOReturnNoDevice
                || code == azimuthIOReturnTimeout
                || code == azimuthIOReturnOffline
                || code == azimuthIOReturnNotReady
                || code == azimuthIOReturnNotAttached
                || code == azimuthIOReturnAborted
                || code == azimuthIOReturnNotResponding
        default:
            return false
        }
    }

    private static var missingServiceDescription: String {
        #if targetEnvironment(simulator)
        return "USB does not work in the Simulator. Use an iPad with an M-series chip."
        #elseif os(iOS)
        return "Azimuth found no TH-D75 on USB-C. Switch the radio on, set Menu 980 (USB Function) to COM + AF/IF Output, and connect it with a USB-C cable that carries data. If it is still not found, open the page of Azimuth in the Settings app: the TH-D75 driver of Azimuth has to be on, and that of any other app off."
        #else
        return "Azimuth found no TH-D75 on USB. Switch the radio on, set Menu 980 (USB Function) to COM + AF/IF Output, and connect it with a USB cable that carries data."
        #endif
    }

    private static var missingControlServiceDescription: String {
        "Azimuth found the TH-D75 on USB-C, but cannot use it yet. Disconnect the USB-C cable, connect it again, then try again."
    }
}
