import Foundation

struct GymCacheSnapshot: Codable, Sendable {
    var plans: [WorkoutPlan]
    var exercises: [Exercise]
    var sessions: [WorkoutSession]
    var activeSession: WorkoutSession?
    var pendingSyncSessionIds: Set<UUID>
    var lastSyncedAt: Date?
    var hasSyncedWithServer: Bool
}

enum LocalCacheStore {
    private static var cacheURL: URL? {
        guard let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
            return nil
        }
        let dir = appSupport.appendingPathComponent("GymTracker", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent("cache_v1.json")
    }

    static func load() -> GymCacheSnapshot? {
        guard let url = cacheURL,
              let data = try? Data(contentsOf: url)
        else {
            return nil
        }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return try? decoder.decode(GymCacheSnapshot.self, from: data)
    }

    static func save(_ snapshot: GymCacheSnapshot) {
        guard let url = cacheURL else { return }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        guard let data = try? encoder.encode(snapshot) else { return }
        try? data.write(to: url, options: .atomic)
    }

    static func clear() {
        guard let url = cacheURL else { return }
        try? FileManager.default.removeItem(at: url)
    }
}
