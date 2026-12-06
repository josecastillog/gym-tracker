import Foundation

struct GymCacheSnapshot: Codable, Sendable {
    var plans: [WorkoutPlan]
    var exercises: [Exercise]
    var sessions: [WorkoutSession]
    var activeSession: WorkoutSession?
    var pendingSyncSessionIds: Set<UUID>
    var pendingDeleteSessionIds: Set<UUID>
    var lastSyncedAt: Date?
    var hasSyncedWithServer: Bool

    init(
        plans: [WorkoutPlan],
        exercises: [Exercise],
        sessions: [WorkoutSession],
        activeSession: WorkoutSession?,
        pendingSyncSessionIds: Set<UUID>,
        pendingDeleteSessionIds: Set<UUID> = [],
        lastSyncedAt: Date?,
        hasSyncedWithServer: Bool
    ) {
        self.plans = plans
        self.exercises = exercises
        self.sessions = sessions
        self.activeSession = activeSession
        self.pendingSyncSessionIds = pendingSyncSessionIds
        self.pendingDeleteSessionIds = pendingDeleteSessionIds
        self.lastSyncedAt = lastSyncedAt
        self.hasSyncedWithServer = hasSyncedWithServer
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        plans = try container.decode([WorkoutPlan].self, forKey: .plans)
        exercises = try container.decode([Exercise].self, forKey: .exercises)
        sessions = try container.decode([WorkoutSession].self, forKey: .sessions)
        activeSession = try container.decodeIfPresent(WorkoutSession.self, forKey: .activeSession)
        pendingSyncSessionIds = try container.decodeIfPresent(Set<UUID>.self, forKey: .pendingSyncSessionIds) ?? []
        pendingDeleteSessionIds = try container.decodeIfPresent(Set<UUID>.self, forKey: .pendingDeleteSessionIds) ?? []
        lastSyncedAt = try container.decodeIfPresent(Date.self, forKey: .lastSyncedAt)
        hasSyncedWithServer = try container.decodeIfPresent(Bool.self, forKey: .hasSyncedWithServer) ?? false
    }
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
