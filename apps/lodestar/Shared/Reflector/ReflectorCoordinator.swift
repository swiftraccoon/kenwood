// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import Observation
import OSLog

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "reflector")

/// UI-facing state store for the link to a D-STAR reflector.
///
/// Marshals each event of a session onto the main actor where SwiftUI
/// views can observe the state via `@Observable`. Owns the
/// `ReflectorSession` handle so the coordinator outlives any individual
/// view and survives tab switches without tearing the session down.
@Observable
@MainActor
public final class ReflectorCoordinator {
    /// Links to a reflector and passes the events to the observer.
    typealias MakeSession = @MainActor (
        ReflectorConnectionConfig, any ReflectorObserver
    ) async throws -> any ReflectorSessionProtocol

    /// Returns after this time, or when the task is cancelled.
    typealias Wait = @MainActor (Duration) async -> Void

    // MARK: - Persisted settings

    /// Operator callsign. Persisted via `UserDefaults`.
    public var callsign: String {
        didSet { UserDefaults.standard.set(callsign, forKey: Self.callsignKey) }
    }

    /// Local module letter presented to the reflector as the source module.
    public var localModule: String {
        didSet { UserDefaults.standard.set(localModule, forKey: Self.localModuleKey) }
    }

    /// Target module letter on the reflector (e.g. `C` on REF030C).
    public var reflectorModule: String {
        didSet { UserDefaults.standard.set(reflectorModule, forKey: Self.reflectorModuleKey) }
    }

    /// When `true`, the app links to the last-used reflector each time
    /// that the user opens it. Persisted.
    public var autoConnectReflector: Bool {
        didSet { UserDefaults.standard.set(autoConnectReflector, forKey: Self.autoConnectKey) }
    }

    /// Name (e.g. `REF030`) of the most recently connected reflector.
    /// Captured on every successful link-up; persisted so
    /// `tryAutoConnect()` can find it on the next launch.
    public private(set) var rememberedReflectorName: String? {
        didSet { UserDefaults.standard.set(rememberedReflectorName, forKey: Self.rememberedNameKey) }
    }

    /// User's starred reflectors, persisted. Surfaced ahead of the
    /// curated "Featured" list in the picker.
    public private(set) var favoriteReflectorNames: [String] {
        didSet { UserDefaults.standard.set(favoriteReflectorNames, forKey: Self.favoritesKey) }
    }

    /// When `true`, the recently-heard list is saved to
    /// `UserDefaults` on every mutation and restored on launch so
    /// the history survives quits and reboots.
    public var persistRecentlyHeard: Bool {
        didSet {
            UserDefaults.standard.set(persistRecentlyHeard, forKey: Self.persistHeardKey)
            if persistRecentlyHeard {
                saveHeardHistory()
            } else {
                UserDefaults.standard.removeObject(forKey: Self.heardHistoryKey)
            }
        }
    }

    /// Cap on how many heard rows render inline on the dashboard.
    /// Overflow lives behind the "Show all" sheet. Persisted.
    public var inlineHeardLimit: Int {
        didSet { UserDefaults.standard.set(inlineHeardLimit, forKey: Self.inlineHeardLimitKey) }
    }

    public func toggleFavorite(name: String) {
        if let idx = favoriteReflectorNames.firstIndex(of: name) {
            favoriteReflectorNames.remove(at: idx)
        } else {
            favoriteReflectorNames.append(name)
        }
    }

    public func isFavorite(_ name: String) -> Bool {
        favoriteReflectorNames.contains(name)
    }

    /// When `true`, reflector voice plays through this device's
    /// speakers (decoded on-device). Persisted. Automatically
    /// suppressed while the radio relay is running so audio doesn't
    /// play twice.
    public var monitorAudioEnabled: Bool {
        didSet {
            UserDefaults.standard.set(monitorAudioEnabled, forKey: Self.monitorAudioKey)
            updateMonitorSuspension()
        }
    }

    /// Set by the relay while it owns the audio path (radio speaker).
    public var suppressMonitorForRelay: Bool = false {
        didSet { updateMonitorSuspension() }
    }

    /// Loss statistics for the most recently ended stream, if any.
    public private(set) var lastStreamStats: RxStreamStats?

    /// On-device playback engine for decoded reflector voice.
    private let audio: any ReflectorAudioOutput
    private let rxPipeline = RxAudioPipeline()

    private func updateMonitorSuspension() {
        audio.isSuspended = !monitorAudioEnabled || suppressMonitorForRelay
    }

    // MARK: - Runtime state

    public private(set) var state: State = .disconnected
    public private(set) var recentlyHeard: [HeardEntry] = []
    public private(set) var lastError: String?

    /// The transmission that runs on the present link.
    public var currentStream: StreamSnapshot? { link?.stream }

    /// The reflector of the present link, also while it is being made.
    public var connectedReflector: Reflector? { link?.reflector }

    /// A link is being made or ended.
    public var isBusy: Bool { state == .connecting || unlinking != nil }

    /// A link is up or being made, or attempts to make one run by
    /// themselves. For that long the app stays awake in the background,
    /// and `disconnect()` has something to end.
    public var wantsLink: Bool { link != nil || attempts != nil }

    /// Every event of the present link is also forwarded to this hook
    /// (after state update). `RelayCoordinator` sets this to wire
    /// reflector→radio voice frames.
    public var relayHook: (@MainActor (ReflectorEvent) -> Void)?

    /// Runs before the app ends the session of a link. The session still
    /// takes packets then: `RelayCoordinator` ends the transmission of the
    /// radio that runs on it.
    var beforeUnlink: (@MainActor (any ReflectorSessionProtocol) async -> Void)?

    /// Runs when no link is wanted any more, while the audio still keeps
    /// the app awake. `SessionCoordinator` closes the radio here if the
    /// app is in the background.
    var beforeRest: (@MainActor () async -> Void)?

    /// The live session handle. Exposed so `RelayCoordinator` can call
    /// `sendHeader`/`sendVoice`/`sendEot` for the radio→reflector path.
    public var activeSession: (any ReflectorSessionProtocol)? { link?.session }

    // MARK: - Private

    private let makeSession: MakeSession
    private let notifier: any UserNotifier
    private let wait: Wait

    /// The present link, or the one that is being made. A link that the
    /// user ends, or replaces by another one, is no longer here: what
    /// its session still reports changes nothing but its transmission.
    private var link: Link?

    /// Ends the sessions that are no longer wanted, one after the other.
    private var unlinking: Task<Void, Never>?

    /// The attempts to link that run by themselves, one series at a time.
    /// Every action of the user ends them.
    private var attempts: (occasion: Occasion, task: Task<Void, Never>)?

    /// The audio keeps the app awake in the background.
    private var isKeptAwake = false

    /// Serial event mailbox. The Rust callback thread yields into the
    /// continuation; ONE main-actor pump task applies events in
    /// arrival order. Independent `Task {}` spawns per event would
    /// race each other and could apply voiceFrame before voiceStart.
    private let mailbox: AsyncStream<(Link, ReflectorEvent)>.Continuation
    private var eventPump: Task<Void, Never>?

    private static let callsignKey = "lodestar.callsign"
    private static let localModuleKey = "lodestar.localModule"
    private static let reflectorModuleKey = "lodestar.reflectorModule"
    private static let autoConnectKey = "lodestar.autoConnectReflector"
    private static let rememberedNameKey = "lodestar.rememberedReflectorName"
    private static let favoritesKey = "lodestar.favoriteReflectors"
    private static let persistHeardKey = "lodestar.persistRecentlyHeard"
    private static let heardHistoryKey = "lodestar.recentlyHeardArchive"
    private static let inlineHeardLimitKey = "lodestar.inlineHeardLimit"
    private static let monitorAudioKey = "lodestar.monitorAudio"

    // MARK: - Init

    public convenience init() {
        self.init(
            makeSession: { configuration, observer in
                try await ReflectorSession.connect(
                    configuration: configuration, observer: observer
                )
            },
            audio: ReflectorAudioPlayer(),
            notifier: NotificationManager.shared,
            wait: { try? await Task.sleep(for: $0) }
        )
    }

    /// Tests pass stand-ins for the network, the audio device, the
    /// notifications and the time.
    init(
        makeSession: @escaping MakeSession,
        audio: any ReflectorAudioOutput,
        notifier: any UserNotifier,
        wait: @escaping Wait
    ) {
        self.makeSession = makeSession
        self.audio = audio
        self.notifier = notifier
        self.wait = wait

        var continuation: AsyncStream<(Link, ReflectorEvent)>.Continuation!
        let stream = AsyncStream<(Link, ReflectorEvent)>(bufferingPolicy: .unbounded) { c in
            continuation = c
        }
        self.mailbox = continuation

        let defaults = UserDefaults.standard
        self.callsign = defaults.string(forKey: Self.callsignKey) ?? ""
        self.localModule = defaults.string(forKey: Self.localModuleKey) ?? "C"
        self.reflectorModule = defaults.string(forKey: Self.reflectorModuleKey) ?? "C"
        self.autoConnectReflector = defaults.bool(forKey: Self.autoConnectKey)
        self.rememberedReflectorName = defaults.string(forKey: Self.rememberedNameKey)
        self.favoriteReflectorNames = defaults.stringArray(forKey: Self.favoritesKey) ?? []
        self.persistRecentlyHeard = defaults.bool(forKey: Self.persistHeardKey)
        // The default is 5. Any program can write settings, so the value
        // is kept within 1…50.
        let storedLimit = defaults.integer(forKey: Self.inlineHeardLimitKey)
        self.inlineHeardLimit = max(1, min(50, storedLimit == 0 ? 5 : storedLimit))
        self.monitorAudioEnabled = defaults.object(forKey: Self.monitorAudioKey) as? Bool ?? true
        if persistRecentlyHeard {
            self.recentlyHeard = Self.loadHeardHistory()
        }

        eventPump = Task { @MainActor [weak self] in
            for await (link, event) in stream {
                guard let self else { return }
                self.apply(event, of: link)
            }
        }

        updateMonitorSuspension()
    }

    deinit {
        // The pump task holds the stream strongly, so dropping the
        // continuation alone never terminates it; finish explicitly
        // or the parked pump task leaks per coordinator instance.
        mailbox.finish()
    }

    // MARK: - Actions

    /// Link to a reflector for the user, in place of the present link.
    /// Attempts that run by themselves end.
    public func connect(to reflector: Reflector) async {
        guard !callsign.isEmpty else {
            let message = "Enter your operator callsign first."
            if !wantsLink { state = .failed(message) }
            lastError = message
            return
        }
        stopAttempts()
        _ = await makeLink(to: reflector)
        await restIfIdle()
    }

    /// Link to the remembered reflector, because the user has opened the
    /// app. Does nothing if the setting is off, if a link is wanted
    /// already, or if the bundled directory does not have the name.
    ///
    /// Makes four attempts within about half a minute: if the app was
    /// recently terminated without a graceful `disconnect()`, reflectors
    /// hold the previous UDP session in memory for 30–60 s until
    /// keepalive timeout and reject fresh LINK attempts during that
    /// window.
    public func tryAutoConnect() async {
        guard autoConnectReflector, !wantsLink else { return }
        guard let name = rememberedReflectorName else { return }
        guard !callsign.isEmpty else {
            // No callsign yet; can't connect. The user will configure
            // one the first time they open the picker.
            return
        }
        let target = defaultReflectors().first(where: { $0.name == name })
        guard let r = target else {
            lastError = "Auto-connect: reflector \(name) not in the bundled directory"
            return
        }

        await startAttempts(to: r, because: .opening).value
    }

    /// End the link for the user, and the attempts that run by
    /// themselves. Returns when the reflector has confirmed the end or
    /// had its time for that.
    public func disconnect() async {
        stopAttempts()
        let former = link
        link = nil
        state = .disconnected
        await unlink(former)
        await restIfIdle()
    }

    public func clearHeardHistory() {
        recentlyHeard.removeAll()
        if persistRecentlyHeard {
            UserDefaults.standard.removeObject(forKey: Self.heardHistoryKey)
        }
    }

    /// Insert a recently-heard entry for a transmission that originated
    /// on the local radio and was relayed to the reflector. Reflectors
    /// typically don't echo the sender's own stream back, so without
    /// this the operator's own transmissions never show up in the
    /// local history even though they're visible on the reflector's
    /// last-heard page.
    public func logLocalTransmission(
        mycall: String,
        suffix: String,
        urcall: String,
        startedAt: Date,
        frames: UInt32,
        text: String?
    ) {
        let entry = HeardEntry(
            mycall: mycall,
            suffix: suffix,
            urcall: urcall,
            endedAt: Date(),
            duration: Date().timeIntervalSince(startedAt),
            frames: frames,
            endReason: "local TX",
            text: text,
            position: nil
        )
        recentlyHeard.insert(entry, at: 0)
        if recentlyHeard.count > 100 {
            recentlyHeard.removeLast()
        }
        if persistRecentlyHeard {
            saveHeardHistory()
        }
    }

    // MARK: - Making links

    /// Link to `reflector`, in place of the present link. Returns whether
    /// the new link is up.
    ///
    /// The last call counts. One before it that has not come to its end
    /// gives up its link as soon as it has it.
    private func makeLink(to reflector: Reflector) async -> Bool {
        let former = self.link
        let link = Link(reflector: reflector)
        self.link = link
        state = .connecting
        lastError = nil
        stayAwake()
        await unlink(former)
        guard self.link === link else { return false }
        do {
            let configuration = try ReflectorConnectionConfig(candidate: ReflectorConnectionCandidate(
                callsign: callsign,
                reflector: reflector,
                localModule: localModule,
                reflectorModule: reflectorModule
            ))
            link.session = try await makeSession(
                configuration, LinkObserver(link: link, mailbox: mailbox)
            )
            guard self.link === link else {
                // The user wants something else by now, or the link broke
                // before this call came back.
                await unlink(link)
                return false
            }
            state = .connected
            // Remember this reflector so `tryAutoConnect()` can find it
            // on the next launch. Captured unconditionally; the user's
            // `autoConnectReflector` toggle controls whether we act on it.
            rememberedReflectorName = reflector.name
            return true
        } catch {
            guard self.link === link else { return false }
            self.link = nil
            state = .failed(error.displayMessage)
            lastError = error.displayMessage
            return false
        }
    }

    /// End the session of `former`. Returns when every session before it
    /// has ended too: a reflector can refuse a station that is still
    /// linked.
    private func unlink(_ former: Link?) async {
        let earlier = unlinking
        guard earlier != nil || former?.session != nil else { return }
        let task = Task {
            await earlier?.value
            guard let session = former?.session else { return }
            await beforeUnlink?(session)
            do {
                try await session.disconnect()
            } catch {
                log.warning("The link had ended before: \(error.displayMessage)")
            }
        }
        unlinking = task
        await task.value
        if unlinking == task { unlinking = nil }
    }

    /// Try to link after each pause, until a link is up and has held for
    /// the time of its trial. No other attempts may run.
    ///
    /// The task is cancelled as soon as the user acts, and touches
    /// nothing after that.
    @discardableResult
    private func startAttempts(
        to reflector: Reflector, because occasion: Occasion
    ) -> Task<Void, Never> {
        let task = Task { @MainActor [weak self, wait] in
            for (number, pause) in zip(1..., occasion.pauses) {
                guard !Task.isCancelled else { return }
                self?.announce(number, of: occasion, to: reflector, after: pause)
                await wait(pause)
                guard let self, !Task.isCancelled else { return }
                if occasion == .opening, !self.autoConnectReflector {
                    self.state = .disconnected
                    break
                }
                if await self.makeLink(to: reflector), await self.linkHolds(for: occasion.trial) {
                    break
                }
            }
            guard let self, !Task.isCancelled else { return }
            self.attempts = nil
            switch (occasion, self.state) {
            case (.brokenLink, .connected):
                self.notifier.reflectorReconnected(name: reflector.name)
            case (.brokenLink, .failed(let reason)):
                self.notifier.reflectorGivenUp(name: reflector.name, reason: reason)
            case (.opening, .failed(let reason)):
                self.notifier.autoConnectFailed(what: "Reflector", reason: reason)
            default:
                break
            }
            await self.restIfIdle()
        }
        attempts = (occasion, task)
        return task
    }

    private func stopAttempts() {
        attempts?.task.cancel()
        attempts = nil
    }

    /// Show in a pause which attempt follows and when, and why there is no
    /// link now. The first attempt of auto-connect has no pause.
    private func announce(
        _ number: Int, of occasion: Occasion, to reflector: Reflector, after pause: Duration
    ) {
        guard pause > .zero, case .failed(let reason) = state else { return }
        let now = Date()
        state = .waiting(NextAttempt(
            reflector: reflector.name,
            reason: reason,
            pause: now...(now + pause / .seconds(1)),
            number: number,
            count: occasion.pauses.count
        ))
    }

    /// Wait until the present link has held for this time. Returns `false`
    /// as soon as it ends.
    private func linkHolds(for time: Duration) async -> Bool {
        guard time > .zero else { return true }
        guard let link else { return false }
        let trial = Task { [wait] in await wait(time) }
        link.trial = trial
        await trial.value
        return self.link === link
    }

    /// Let the audio run: with it, the app stays awake in the background.
    /// An iPad lets it begin only while the app is in the foreground, so
    /// this cannot wait until the link is up.
    private func stayAwake() {
        audio.beginKeepAlive()
        isKeptAwake = true
    }

    /// Release the audio if no link is wanted any more, so that the app
    /// can suspend.
    private func restIfIdle() async {
        guard !wantsLink, isKeptAwake else { return }
        await beforeRest?()
        // The user can have linked again meanwhile.
        guard !wantsLink, isKeptAwake else { return }
        audio.endKeepAlive()
        isKeptAwake = false
    }

    // MARK: - Event application

    /// Apply an event of `link`. If that is not the present link, the
    /// event changes only the transmission that runs on it.
    private func apply(_ event: ReflectorEvent, of link: Link) {
        let isPresent = link === self.link
        defer {
            // Forward to the relay hook after state is updated. If the
            // hook throws or blocks, subsequent events wait; keep it fast.
            if isPresent { relayHook?(event) }
        }
        switch event {
        case .connected, .keepalive, .ended:
            // `makeLink(to:)` says when a link is up, and `.disconnected`
            // when it is over.
            break

        case .disconnected(let reason):
            link.trial?.cancel()
            let reasonText = reason.displayText
            if let s = link.stream {
                appendHeard(
                    from: s,
                    endReason: "interrupted: \(reasonText)",
                    text: s.latestText,
                    position: s.latestPosition
                )
                link.stream = nil
            }
            guard isPresent else { break }
            // The link broke. The sound that is left is dropped with the
            // next stream.
            self.link = nil
            state = .failed(reasonText)
            lastError = "reflector disconnected: \(reasonText)"
            // While attempts run, this was one of them. They go on.
            guard attempts == nil else { break }
            notifier.reflectorDisconnected(reason: reasonText)
            startAttempts(to: link.reflector, because: .brokenLink)

        case .voiceStart(let streamId, let mycall, let suffix, let urcall, let rpt1, let rpt2, _):
            // `_` = headerBytes. ReflectorCoordinator shows metadata
            // only; `RelayCoordinator` consumes the raw header to
            // forward it to the radio.
            if isPresent { rxPipeline.startStream() }
            link.stream = StreamSnapshot(
                id: streamId,
                mycall: mycall,
                suffix: suffix,
                urcall: urcall,
                rpt1: rpt1,
                rpt2: rpt2,
                framesReceived: 0,
                startedAt: Date(),
                latestText: nil,
                latestPosition: nil
            )

        case .voiceFrame(let streamId, let seq, let voiceBytes):
            if link.stream?.id == streamId {
                link.stream?.framesReceived &+= 1
            }
            guard isPresent else { break }
            do {
                let pcm = try rxPipeline.pushVoice(seq: seq, voiceBytes: voiceBytes)
                audio.enqueue(pcm)
            } catch {
                let detail = "RX audio frame was rejected: \(error.displayMessage)"
                lastError = detail
                log.error("\(detail)")
            }

        case .slowDataUpdate(let streamId, let text, let position):
            if link.stream?.id == streamId {
                link.stream?.latestText = text
                link.stream?.latestPosition = position
            }

        case .voiceEnd(let streamId, let reason, let text, let position):
            var endReason = reason.displayText
            if isPresent {
                do {
                    let streamEnd = try rxPipeline.endStream()
                    audio.enqueue(streamEnd.tailPcm)
                    lastStreamStats = streamEnd.stats
                    if streamEnd.stats.lost > 0 {
                        endReason += " · \(streamEnd.stats.lost) lost"
                    }
                } catch {
                    endReason = "interrupted: audio processing failed"
                    lastError = "RX audio could not finish: \(error.displayMessage)"
                    lastStreamStats = nil
                    rxPipeline.startStream()
                }
            }
            if let s = link.stream, s.id == streamId {
                // Prefer the values carried on VoiceEnd; fall back to
                // whatever the snapshot last saw.
                appendHeard(
                    from: s,
                    endReason: endReason,
                    text: text ?? s.latestText,
                    position: position ?? s.latestPosition
                )
            }
            link.stream = nil

        case .unknown(let detail):
            log.warning("Unrecognised reflector event: \(detail)")
        }
    }

    private func appendHeard(
        from s: StreamSnapshot,
        endReason: String,
        text: String?,
        position: GpsPosition?
    ) {
        let entry = HeardEntry(
            mycall: s.mycall,
            suffix: s.suffix,
            urcall: s.urcall,
            endedAt: Date(),
            duration: Date().timeIntervalSince(s.startedAt),
            frames: s.framesReceived,
            endReason: endReason,
            text: text,
            position: position
        )
        recentlyHeard.insert(entry, at: 0)
        // Cap so the list doesn't grow unbounded in long sessions.
        if recentlyHeard.count > 100 {
            recentlyHeard.removeLast()
        }
        if persistRecentlyHeard {
            saveHeardHistory()
        }
    }

    // MARK: - Heard-history persistence

    /// Codable projection of `HeardEntry` for UserDefaults archival.
    /// `HeardEntry` cannot be encoded directly because it embeds
    /// `GpsPosition` (a UniFFI-generated type without Codable).
    private struct PersistedHeard: Codable {
        let id: UUID
        let mycall: String
        let suffix: String
        let urcall: String
        let endedAt: Date
        let duration: TimeInterval
        let frames: UInt32
        let endReason: String
        let text: String?
        let lat: Double?
        let lon: Double?
        let callsign: String?
        let symbol: String?
        let comment: String?

        init(from entry: HeardEntry) {
            self.id = entry.id
            self.mycall = entry.mycall
            self.suffix = entry.suffix
            self.urcall = entry.urcall
            self.endedAt = entry.endedAt
            self.duration = entry.duration
            self.frames = entry.frames
            self.endReason = entry.endReason
            self.text = entry.text
            self.lat = entry.position?.latitude
            self.lon = entry.position?.longitude
            self.callsign = entry.position?.callsign
            self.symbol = entry.position?.symbol
            self.comment = entry.position?.comment
        }

        func toEntry() -> HeardEntry {
            let position: GpsPosition?
            if let lat, let lon {
                position = GpsPosition(
                    callsign: callsign ?? "",
                    latitude: lat,
                    longitude: lon,
                    symbol: symbol ?? "",
                    comment: comment
                )
            } else {
                position = nil
            }
            return HeardEntry(
                id: id,
                mycall: mycall,
                suffix: suffix,
                urcall: urcall,
                endedAt: endedAt,
                duration: duration,
                frames: frames,
                endReason: endReason,
                text: text,
                position: position
            )
        }
    }

    private func saveHeardHistory() {
        let archive = recentlyHeard.map(PersistedHeard.init(from:))
        guard let data = try? JSONEncoder().encode(archive) else { return }
        UserDefaults.standard.set(data, forKey: Self.heardHistoryKey)
    }

    private static func loadHeardHistory() -> [HeardEntry] {
        guard let data = UserDefaults.standard.data(forKey: Self.heardHistoryKey),
              let archive = try? JSONDecoder().decode([PersistedHeard].self, from: data)
        else {
            return []
        }
        return archive.map { $0.toEntry() }
    }

    // MARK: - Nested types

    /// Why the app links without being asked.
    private enum Occasion {
        /// The user has opened the app, with auto-connect on.
        case opening
        /// The link broke.
        case brokenLink

        /// Pauses before the attempts.
        var pauses: [Duration] {
            switch self {
            case .opening: [.zero, .seconds(3), .seconds(10), .seconds(20)]
            case .brokenLink: [.seconds(5), .seconds(15), .seconds(45)]
            }
        }

        /// How long a new link has to hold until it counts. If it breaks
        /// before that, the attempt has failed.
        var trial: Duration {
            switch self {
            case .opening: .zero
            // A silent link breaks after 60 seconds at the latest.
            case .brokenLink: .seconds(90)
            }
        }
    }

    /// One link: its session and the transmission that runs on it.
    @Observable
    @MainActor
    fileprivate final class Link {
        let reflector: Reflector
        /// `nil` until the reflector has accepted the link.
        var session: (any ReflectorSessionProtocol)?
        var stream: StreamSnapshot?
        /// Waits until this link counts, if it was made again.
        var trial: Task<Void, Never>?

        init(reflector: Reflector) {
            self.reflector = reflector
        }
    }

    /// Receives the events of one session on a background thread, and
    /// puts them into the mailbox together with the link they belong to.
    private final class LinkObserver: ReflectorObserver {
        private let link: Link
        private let mailbox: AsyncStream<(Link, ReflectorEvent)>.Continuation

        init(link: Link, mailbox: AsyncStream<(Link, ReflectorEvent)>.Continuation) {
            self.link = link
            self.mailbox = mailbox
        }

        func onEvent(event: ReflectorEvent) {
            mailbox.yield((link, event))
        }
    }

    public enum State: Equatable {
        /// There is no link, and none is wanted.
        case disconnected
        case connecting
        case connected
        /// There is no link. The app tries to make one after a pause.
        case waiting(NextAttempt)
        /// There is no link, for this reason: the last one broke, or could
        /// not be made.
        case failed(String)
    }

    /// An attempt to link that follows by itself.
    public struct NextAttempt: Equatable, Sendable {
        /// The name of the reflector.
        public let reflector: String
        /// Why there is no link now.
        public let reason: String
        /// The attempt begins at the end of it.
        public let pause: ClosedRange<Date>
        /// Which one it is, from 1 on.
        public let number: Int
        /// How many there are at most.
        public let count: Int

        /// The time of day at which it begins.
        public var time: String {
            pause.upperBound.formatted(date: .omitted, time: .standard)
        }
    }

    public struct StreamSnapshot: Identifiable, Equatable, Sendable {
        public let id: UInt16
        public let mycall: String
        public let suffix: String
        public let urcall: String
        public let rpt1: String
        public let rpt2: String
        public var framesReceived: UInt32
        public let startedAt: Date
        /// Latest assembled 20-byte TX message for this stream, if any.
        /// Kept in sync with `SlowDataUpdate` events.
        public var latestText: String?
        /// Latest parsed DPRS position for this stream, if any.
        public var latestPosition: GpsPosition?
    }

    public struct HeardEntry: Identifiable, Equatable, Sendable {
        public let id: UUID
        public let mycall: String
        public let suffix: String
        public let urcall: String
        public let endedAt: Date
        public let duration: TimeInterval
        public let frames: UInt32
        public let endReason: String
        /// Slow-data text message ("TX message" set on the operator's
        /// radio), if a complete 20-byte message was assembled during
        /// the stream.
        public let text: String?
        /// Final DPRS position reported during the stream, if any.
        public let position: GpsPosition?

        /// `id` defaults to a fresh UUID for newly-heard entries; the
        /// persistence layer passes the stored one back in so SwiftUI
        /// list identity survives quits and relaunches.
        public init(
            id: UUID = UUID(),
            mycall: String,
            suffix: String,
            urcall: String,
            endedAt: Date,
            duration: TimeInterval,
            frames: UInt32,
            endReason: String,
            text: String?,
            position: GpsPosition?
        ) {
            self.id = id
            self.mycall = mycall
            self.suffix = suffix
            self.urcall = urcall
            self.endedAt = endedAt
            self.duration = duration
            self.frames = frames
            self.endReason = endReason
            self.text = text
            self.position = position
        }
    }
}
