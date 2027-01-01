// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import SwiftUI

/// Top-level app destinations. Currently just the session view;
/// Map (future) and other routes would join here.
///
/// About is **not** a route: it lives in the macOS app menu via
/// `CommandGroup(replacing: .appInfo)` per Apple HIG.
enum AppRoute: String, CaseIterable, Hashable, Identifiable {
    case session

    var id: String { rawValue }

    var title: String {
        switch self {
        case .session: return "Session"
        }
    }

    var sfSymbol: String {
        switch self {
        case .session: return "dot.radiowaves.left.and.right"
        }
    }
}

struct LodestarShell: View {
    @Environment(SessionCoordinator.self) private var session
    @State private var route: AppRoute = .session

    /// Tells this window from the others of the app.
    @State private var window = UUID()
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            #if os(macOS)
            macShell
            #else
            iosShell
            #endif
        }
        .onChange(of: scenePhase) { _, phase in
            session.window(window, changedTo: phase)
        }
    }

    #if os(macOS)
    private var macShell: some View {
        // Single destination, so skip the NavigationSplitView.
        // If future routes land, reintroduce a sidebar here.
        NavigationStack {
            SessionScreen(session: session)
                .navigationTitle("Lodestar")
        }
    }
    #endif

    private var iosShell: some View {
        NavigationStack {
            SessionScreen(session: session)
                .navigationTitle("Lodestar")
        }
    }
}
