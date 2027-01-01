// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import OSLog

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "mcp")

/// An update of the menus in the radio, from the first question to the end of
/// the connection.
///
/// It runs in a task of its own that nobody cancels: the radio would stay in
/// programming mode until someone switches it off. It ends by itself within
/// `McpSession.longestUpdate`.
final class RadioUpdate: Sendable {
    let session: McpSession
    private let work: Task<(any Error)?, Never>
    /// Holds one member for as long as `work` runs.
    private let running: DispatchGroup

    /// Begin to set the menus for Reflector Terminal Mode over `interface`.
    init(session: McpSession, interface: PcOutputInterface) {
        self.session = session
        let running = DispatchGroup()
        self.running = running
        running.enter()
        work = Task.detached(priority: .userInitiated) {
            defer { running.leave() }
            do {
                try await session.enableReflectorTerminalMode(on: interface)
                return nil
            } catch {
                return error
            }
        }
    }

    /// Why the update has failed, or `nil`. Returns when it has ended.
    var failure: (any Error)? {
        get async { await work.value }
    }

    /// End the update early, at the next point where the radio is whole.
    /// Blocks the thread until then, for at most `limit`.
    func endNow(within limit: DispatchTimeInterval) {
        Task.detached(priority: .userInitiated) { [session] in
            await session.endEarly()
        }
        if running.wait(timeout: .now() + limit) == .timedOut {
            log.error("MCP: no time left, and the radio may still be in programming mode")
        }
    }
}
