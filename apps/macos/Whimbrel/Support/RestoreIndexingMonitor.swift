import Foundation

/// The Backups card's indexing line after a restore ("Keyword search works now. Search by meaning is still being built: 40
/// percent."). It reads the rebuild progress of the open library while a restored library is in use, and stops asking once
/// nothing is left to build. Nothing here is shown for a library that was not restored.
@MainActor
final class RestoreIndexingMonitor: ObservableObject {
    @Published private(set) var line: String?

    /// Whether the library in use is a restored one (the swap marker says so).
    var applies: () -> Bool
    /// The rebuild progress of the open library; nil when it cannot be read.
    var read: () async -> RestoreIndexingProgress?
    var interval: Duration
    private var task: Task<Void, Never>?

    init(applies: @escaping () -> Bool, read: @escaping () async -> RestoreIndexingProgress?, interval: Duration = .seconds(15)) {
        self.applies = applies
        self.read = read
        self.interval = interval
    }

    /// Starts polling once. A restored library that is already fully indexed shows no line and polls no more.
    func start() {
        guard task == nil, applies() else { return }
        task = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                let finished = await self.refresh()
                if finished { return }
                try? await Task.sleep(for: self.interval)
            }
        }
    }

    func stop() { task?.cancel(); task = nil }

    /// One look. True when there is nothing more to wait for (finished, or not a restored library).
    @discardableResult
    func refresh() async -> Bool {
        guard applies() else { line = nil; return true }
        guard let progress = await read() else { return false }
        line = progress.line
        return progress.percent == nil
    }
}
