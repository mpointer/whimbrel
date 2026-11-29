import AppKit
import Foundation

/// Whether the Mac is in use, for background work that has nothing to do while nobody is
/// looking: asleep, screens off, locked, or behind the screen saver.
struct SystemActivityState: Equatable {
    enum Event: Equatable {
        case willSleep, didWake
        case screensSlept, screensWoke
        case locked, unlocked
        case screenSaverStarted, screenSaverStopped
    }

    private(set) var asleep = false
    private(set) var screensOff = false
    private(set) var locked = false
    private(set) var screenSaver = false

    /// True when none of the signals say the Mac is in use.
    var isIdle: Bool { asleep || screensOff || locked || screenSaver }

    mutating func apply(_ event: Event) {
        switch event {
        case .willSleep: asleep = true
        case .didWake: asleep = false
        case .screensSlept: screensOff = true
        case .screensWoke: screensOff = false
        case .locked: locked = true
        case .unlocked: locked = false
        case .screenSaverStarted: screenSaver = true
        case .screenSaverStopped: screenSaver = false
        }
    }
}

/// Whether the background work should be paused right now. Never while a meeting records.
enum SystemPausePolicy {
    static func shouldPause(idle: Bool, recording: Bool) -> Bool { idle && !recording }

    /// The job loops wait only while the Mac sleeps. Locked, on the screen saver or with the display
    /// off they keep running, so a summary still finishes after the user walks away.
    static func shouldParkLoops(asleep: Bool, recording: Bool) -> Bool { asleep && !recording }
}

/// Work that stopped itself while the Mac was idle and starts again when it is back, each
/// under a name so a loop that parks twice runs once.
struct ParkedWork {
    private var work: [String: () -> Void] = [:]

    mutating func park(_ name: String, _ resume: @escaping () -> Void) { work[name] = resume }

    /// Everything parked, in no particular order. Leaves nothing parked.
    mutating func takeAll() -> [() -> Void] {
        defer { work = [:] }
        return Array(work.values)
    }

    var isEmpty: Bool { work.isEmpty }
}

/// Watches sleep, wake, screen sleep, screen lock and the screen saver. Reports every change
/// of the state; `AppState` decides what to pause.
@MainActor
final class SystemActivityMonitor {
    private(set) var state = SystemActivityState()
    var onChange: (() -> Void)?

    private var tokens: [(center: NotificationCenter, token: NSObjectProtocol)] = []

    func start() {
        guard tokens.isEmpty else { return }
        let workspace = NSWorkspace.shared.notificationCenter
        let distributed = DistributedNotificationCenter.default()
        observe(workspace, NSWorkspace.willSleepNotification, .willSleep)
        observe(workspace, NSWorkspace.didWakeNotification, .didWake)
        observe(workspace, NSWorkspace.screensDidSleepNotification, .screensSlept)
        observe(workspace, NSWorkspace.screensDidWakeNotification, .screensWoke)
        observe(distributed, Notification.Name("com.apple.screenIsLocked"), .locked)
        observe(distributed, Notification.Name("com.apple.screenIsUnlocked"), .unlocked)
        observe(distributed, Notification.Name("com.apple.screensaver.didstart"), .screenSaverStarted)
        observe(distributed, Notification.Name("com.apple.screensaver.didstop"), .screenSaverStopped)
    }

    func stop() {
        for (center, token) in tokens { center.removeObserver(token) }
        tokens = []
    }

    private func observe(_ center: NotificationCenter, _ name: Notification.Name, _ event: SystemActivityState.Event) {
        let token = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.apply(event) }
        }
        tokens.append((center, token))
    }

    private func apply(_ event: SystemActivityState.Event) {
        let before = state
        state.apply(event)
        if state != before { onChange?() }
    }
}

extension Timer {
    /// About 10% of the interval and never under 0.1 s, so the system can fire this timer with
    /// others instead of waking the Mac on its own.
    static func tolerance(forInterval interval: TimeInterval) -> TimeInterval {
        max(0.1, interval * 0.1)
    }

    /// `scheduledTimer(withTimeInterval:repeats:block:)` with `tolerance` set (default: see
    /// `tolerance(forInterval:)`).
    static func scheduledCoalescedTimer(withTimeInterval interval: TimeInterval, tolerance: TimeInterval? = nil,
                                        repeats: Bool, block: @escaping (Timer) -> Void) -> Timer {
        let timer = Timer.scheduledTimer(withTimeInterval: interval, repeats: repeats, block: block)
        timer.tolerance = tolerance ?? Timer.tolerance(forInterval: interval)
        return timer
    }

    /// `Timer(timeInterval:repeats:block:)` with `tolerance` set, for a caller that adds it to a run loop.
    static func coalescedTimer(timeInterval interval: TimeInterval, tolerance: TimeInterval? = nil,
                               repeats: Bool, block: @escaping (Timer) -> Void) -> Timer {
        let timer = Timer(timeInterval: interval, repeats: repeats, block: block)
        timer.tolerance = tolerance ?? Timer.tolerance(forInterval: interval)
        return timer
    }
}
