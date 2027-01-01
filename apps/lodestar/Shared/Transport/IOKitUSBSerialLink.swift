// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import OSLog
import Synchronization

/// The doorbells that have not rung yet.
///
/// The driver gets a number for each, never a pointer: it can ring before the
/// call that arms a doorbell has returned, and even if that call fails. A
/// number that has rung or was removed does nothing.
final class Doorbells: Sendable {
    typealias Handler = @Sendable (_ dataAvailable: Bool) -> Void

    private struct Waiting {
        var lastNumber: UInt = 0
        var handlers: [UInt: Handler] = [:]
    }

    private let waiting = Mutex(Waiting())

    /// Keep `onFire` for the ring. The number for it is never 0.
    func add(_ onFire: @escaping Handler) -> UInt {
        waiting.withLock {
            $0.lastNumber += 1
            $0.handlers[$0.lastNumber] = onFire
            return $0.lastNumber
        }
    }

    /// Run the handler of `number`, which has only one ring.
    func ring(_ number: UInt, dataAvailable: Bool) {
        take(number)?(dataAvailable)
    }

    /// Forget a doorbell that is not to ring any more.
    func remove(_ number: UInt) {
        _ = take(number)
    }

    private func take(_ number: UInt) -> Handler? {
        waiting.withLock { $0.handlers.removeValue(forKey: number) }
    }
}

#if os(iOS)

// IOKit's C API arrives via the target bridging header (iPad/IOKitShim.h):
// the iOS SDK has the headers but no `import IOKit` Swift module.

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "usb-link")

/// `kIOReturnNoResources`: the header defines it via the
/// `iokit_common_err()` function-like macro, which Swift cannot import
/// through a bridging header. Same numeric value the dext returns for a
/// full write queue.
private let ioReturnNoResources = IOReturn(bitPattern: 0xE00002BE)

/// The doorbells of all links, because a C callback cannot hold a link.
private let doorbells = Doorbells()

/// C-convention trampoline for the armed async completion. `refcon` is the
/// number of the doorbell. `result` is the IOReturn the dext passed to
/// `AsyncCompletion`: success = data available, `kIOReturnAborted`/anything
/// else = teardown.
private func doorbellCallback(
    refcon: UnsafeMutableRawPointer?,
    result: IOReturn,
    args: UnsafeMutablePointer<UnsafeMutableRawPointer?>?,
    numArgs: UInt32
) {
    doorbells.ring(UInt(bitPattern: refcon), dataAvailable: result == kIOReturnSuccess)
}

/// Real `USBSerialLink` over the IOKit user-client C API.
///
/// Thread-safety: all mutable state behind `lock`; the notification
/// port delivers callbacks on a private serial dispatch queue.
public final class IOKitUSBSerialLink: USBSerialLink, @unchecked Sendable {
    /// The dext's IOUserClass, which is what the registered service is named.
    static let serviceName = "LodestarUSBSerialDriver"

    private let lock = NSLock()
    private var connection: io_connect_t = IO_OBJECT_NULL
    private var notifyPort: IONotificationPortRef?
    private let queue = DispatchQueue(label: "org.swiftraccoon.lodestar.usb-doorbell")
    /// The number of the last armed doorbell, which `close()` removes.
    private var armedDoorbell: UInt?

    public init() {}

    public func servicePresent() -> Bool {
        Self.registered(Self.serviceName)
    }

    /// Whether the companion control-interface driver is running.
    /// Diagnostics only (it has no user client).
    public func commServicePresent() -> Bool? {
        Self.registered("LodestarUSBCommDriver")
    }

    private static func registered(_ name: String) -> Bool {
        let service = IOServiceGetMatchingService(
            kIOMainPortDefault,
            IOServiceNameMatching(name)
        )
        guard service != IO_OBJECT_NULL else { return false }
        IOObjectRelease(service)
        return true
    }

    public func open() throws {
        lock.lock(); defer { lock.unlock() }
        guard connection == IO_OBJECT_NULL else { return }
        let service = IOServiceGetMatchingService(
            kIOMainPortDefault,
            IOServiceNameMatching(Self.serviceName)
        )
        guard service != IO_OBJECT_NULL else { throw USBLinkError.serviceNotFound }
        defer { IOObjectRelease(service) }

        var connect: io_connect_t = IO_OBJECT_NULL
        let kr = IOServiceOpen(service, mach_task_self_, 0, &connect)
        guard kr == kIOReturnSuccess, connect != IO_OBJECT_NULL else {
            throw USBLinkError.openFailed(kern: kr)
        }
        guard let port = IONotificationPortCreate(kIOMainPortDefault) else {
            IOServiceClose(connect)
            throw USBLinkError.openFailed(kern: ioReturnNoResources)
        }
        IONotificationPortSetDispatchQueue(port, queue)
        connection = connect
        notifyPort = port
        log.info("user client opened")
    }

    public func close() {
        lock.lock()
        let connect = connection
        let port = notifyPort
        let doorbell = armedDoorbell
        connection = IO_OBJECT_NULL
        notifyPort = nil
        armedDoorbell = nil
        lock.unlock()
        if let doorbell { doorbells.remove(doorbell) }
        if let port { IONotificationPortDestroy(port) }
        if connect != IO_OBJECT_NULL { IOServiceClose(connect) }
    }

    public func write(_ bytes: [UInt8]) throws {
        let connect = try currentConnection()
        let kr = bytes.withUnsafeBytes { raw in
            IOConnectCallStructMethod(
                connect, USBSerialSelector.write.rawValue,
                raw.baseAddress, raw.count, nil, nil
            )
        }
        switch kr {
        case kIOReturnSuccess: return
        case ioReturnNoResources: throw USBLinkError.backpressure
        default: throw USBLinkError.callFailed(kern: kr)
        }
    }

    public func drain(maxBytes: Int) throws -> [UInt8] {
        let connect = try currentConnection()
        var out = [UInt8](repeating: 0, count: min(maxBytes, 4096))
        var outLen = out.count
        let kr = out.withUnsafeMutableBytes { raw in
            IOConnectCallStructMethod(
                connect, USBSerialSelector.read.rawValue,
                nil, 0, raw.baseAddress, &outLen
            )
        }
        guard kr == kIOReturnSuccess else { throw USBLinkError.callFailed(kern: kr) }
        out.removeLast(out.count - outLen)
        return out
    }

    public func armDoorbell(onFire: @escaping @Sendable (Bool) -> Void) throws {
        let connect = try currentConnection()
        lock.lock()
        guard let port = notifyPort else {
            lock.unlock()
            throw USBLinkError.notOpen
        }
        let machPort = IONotificationPortGetMachPort(port)
        // Before the call below: the driver can ring before that returns.
        let doorbell = doorbells.add(onFire)
        armedDoorbell = doorbell
        lock.unlock()

        // io_async_ref64_t layout per OSMessageNotification.h:
        // slot 0 = kIOAsyncReservedIndex (kernel-owned; the wake port
        // lands here), slot 1 = kIOAsyncCalloutFuncIndex (callback fn
        // ptr), slot 2 = kIOAsyncCalloutRefconIndex; the ref count is
        // kIOAsyncCalloutCount = 3. Putting the callback in slot 0 is
        // the classic off-by-one that silently never fires.
        var asyncRef: [UInt64] = Array(repeating: 0, count: 8)
        asyncRef[1] = UInt64(UInt(bitPattern: unsafeBitCast(
            doorbellCallback as IOAsyncCallback, to: Int.self)))
        asyncRef[2] = UInt64(doorbell)

        let kr = IOConnectCallAsyncStructMethod(
            connect, USBSerialSelector.armDoorbell.rawValue,
            machPort, &asyncRef, 3, nil, 0, nil, nil
        )
        guard kr == kIOReturnSuccess else {
            doorbells.remove(doorbell)
            throw USBLinkError.callFailed(kern: kr)
        }
    }

    public func status() throws -> USBDextStatus? {
        let connect = try currentConnection()
        var out = [UInt64](repeating: 0, count: 4)
        var outCnt: UInt32 = 4
        let kr = IOConnectCallScalarMethod(
            connect, USBSerialSelector.status.rawValue, nil, 0, &out, &outCnt
        )
        guard kr == kIOReturnSuccess, outCnt == 4 else {
            throw USBLinkError.callFailed(kern: kr)
        }
        return USBDextStatus(
            rxBuffered: out[0], rxOverflowBytes: out[1],
            linkUp: out[2] == 1, doorbellArmed: out[3] == 1
        )
    }

    public func dextLog() throws -> [USBDextLogEntry] {
        let connect = try currentConnection()
        var raw = [UInt8](repeating: 0, count: 4096)
        var rawLen = raw.count
        let kr = raw.withUnsafeMutableBytes { buf in
            IOConnectCallStructMethod(
                connect, USBSerialSelector.copyLog.rawValue,
                nil, 0, buf.baseAddress, &rawLen
            )
        }
        guard kr == kIOReturnSuccess else { throw USBLinkError.callFailed(kern: kr) }
        var entries: [USBDextLogEntry] = []
        var offset = 0
        while offset + USBDextLogEntry.wireSize <= rawLen {
            if let e = USBDextLogEntry(bytes: raw[offset..<(offset + USBDextLogEntry.wireSize)]) {
                entries.append(e)
            }
            offset += USBDextLogEntry.wireSize
        }
        return entries
    }

    private func currentConnection() throws -> io_connect_t {
        lock.lock(); defer { lock.unlock() }
        guard connection != IO_OBJECT_NULL else { throw USBLinkError.notOpen }
        return connection
    }
}

public extension USBSerialTransport {
    /// Probe for a connected TH-D75 over USB. Returns the synthetic
    /// descriptor iff the dext service is registered.
    nonisolated static func availableDevices() -> [BluetoothDevice] {
        IOKitUSBSerialLink().servicePresent() ? [.usbSynthetic] : []
    }
}

#endif
