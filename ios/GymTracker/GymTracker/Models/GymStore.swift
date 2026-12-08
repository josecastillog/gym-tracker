import Foundation
import Network
import Observation

@MainActor
@Observable
final class GymStore {
    var plans: [WorkoutPlan]
    var exercises: [Exercise]
    var sessions: [WorkoutSession]
    var activeSession: WorkoutSession?

    // Backend sync state
    var pendingSyncSessionIds: Set<UUID>
    var pendingDeleteSessionIds: Set<UUID>
    var lastSyncedAt: Date?
    var isSyncing = false
    var isOnline = true
    var lastSyncError: String?
    var connectedDisplayName: String?
    var connectedEmail: String?
    private var hasSyncedWithServer: Bool
    private let pathMonitor = NWPathMonitor()
    private let pathMonitorQueue = DispatchQueue(label: "plainsets.network.monitor")

    var isBackendConfigured: Bool {
        BackendConfigStore.isConfigured
    }

    var pendingChangeCount: Int {
        pendingSyncSessionIds.count + pendingDeleteSessionIds.count
    }

    init() {
        if let cached = LocalCacheStore.load() {
            self.plans = cached.plans
            self.exercises = cached.exercises
            self.sessions = cached.sessions
            self.activeSession = cached.activeSession
            self.pendingSyncSessionIds = cached.pendingSyncSessionIds
            self.pendingDeleteSessionIds = cached.pendingDeleteSessionIds
            self.lastSyncedAt = cached.lastSyncedAt
            self.hasSyncedWithServer = cached.hasSyncedWithServer
        } else {
            let seeded = DummySeedData.makeSeed()
            self.exercises = seeded.exercises
            self.plans = seeded.plans
            self.sessions = seeded.sessions
            self.activeSession = nil
            self.pendingSyncSessionIds = []
            self.pendingDeleteSessionIds = []
            self.lastSyncedAt = nil
            self.hasSyncedWithServer = false
        }
        startNetworkMonitor()
    }

    private func startNetworkMonitor() {
        pathMonitor.pathUpdateHandler = { [weak self] path in
            let reachable = path.status == .satisfied
            Task { @MainActor [weak self] in
                guard let self else { return }
                let wasOffline = !self.isOnline
                self.isOnline = reachable
                if reachable && self.isBackendConfigured && (wasOffline || self.pendingChangeCount > 0) {
                    await self.syncPendingSessions()
                }
            }
        }
        pathMonitor.start(queue: pathMonitorQueue)
    }

    var activePlan: WorkoutPlan? {
        plans.first(where: \.isActive) ?? plans.first
    }

    /// Returns the next day in the plan's rotation based on the most recently completed
    /// workout session matching any day in `plan`, wrapping from the last day back to the first.
    func nextUpDay(in plan: WorkoutPlan) -> PlanDay? {
        let sortedDays = plan.days.sorted { $0.dayOrder < $1.dayOrder }
        guard !sortedDays.isEmpty else { return nil }
        guard sortedDays.count > 1 else { return sortedDays.first }

        let completed = sessions
            .filter { $0.completedAt != nil }
            .sorted { ($0.completedAt ?? $0.startedAt) > ($1.completedAt ?? $1.startedAt) }

        for session in completed {
            if let planDayId = session.planDayId,
               let idx = sortedDays.firstIndex(where: { $0.id == planDayId }) {
                return sortedDays[(idx + 1) % sortedDays.count]
            }
            let normalizedTitle = session.title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if let idx = sortedDays.firstIndex(where: {
                $0.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == normalizedTitle
            }) {
                return sortedDays[(idx + 1) % sortedDays.count]
            }
        }

        return sortedDays.first
    }

    func otherDays(in plan: WorkoutPlan, excluding upNext: PlanDay) -> [PlanDay] {
        plan.days
            .sorted { $0.dayOrder < $1.dayOrder }
            .filter { $0.id != upNext.id }
    }

    private func makeClient() -> GymAPIClient? {
        guard let baseURL = BackendConfigStore.baseURL,
              let token = BackendConfigStore.apiToken
        else {
            return nil
        }
        return GymAPIClient(baseURL: baseURL, apiToken: token)
    }

    private func persistCache() {
        LocalCacheStore.save(
            GymCacheSnapshot(
                plans: plans,
                exercises: exercises,
                sessions: sessions,
                activeSession: activeSession,
                pendingSyncSessionIds: pendingSyncSessionIds,
                pendingDeleteSessionIds: pendingDeleteSessionIds,
                lastSyncedAt: lastSyncedAt,
                hasSyncedWithServer: hasSyncedWithServer
            )
        )
    }

    // MARK: - Backend Sync

    func saveAndTestConnection(baseURL: String, apiToken: String, mcpToken: String) async -> Bool {
        BackendConfigStore.baseURLString = baseURL
        KeychainStore.save(apiToken, for: .apiToken)
        if !mcpToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            KeychainStore.save(mcpToken, for: .mcpToken)
        }

        guard let client = makeClient() else {
            lastSyncError = GymAPIError.invalidURL.localizedDescription
            return false
        }

        lastSyncError = nil
        do {
            let me = try await client.fetchMe()
            connectedDisplayName = me.displayName
            connectedEmail = me.email
            await refreshFromServer()
            return lastSyncError == nil
        } catch {
            connectedDisplayName = nil
            connectedEmail = nil
            lastSyncError = error.localizedDescription
            return false
        }
    }

    func completeOAuthSignIn(baseURL: String, token: String, displayName: String, email: String? = nil) async -> Bool {
        BackendConfigStore.baseURLString = baseURL
        KeychainStore.save(token, for: .apiToken)
        connectedDisplayName = displayName
        connectedEmail = email
        lastSyncError = nil
        await refreshFromServer()
        return lastSyncError == nil
    }

    func signOut() async {
        if let client = makeClient() {
            try? await client.logout()
        }
        KeychainStore.delete(.apiToken)
        connectedDisplayName = nil
        connectedEmail = nil
        lastSyncError = nil
        lastSyncedAt = nil
        hasSyncedWithServer = false
        persistCache()
    }

    func deleteAccount() async throws {
        guard let client = makeClient() else {
            throw GymAPIError.unauthorized
        }
        try await client.deleteAccount()
        KeychainStore.delete(.apiToken)
        KeychainStore.delete(.mcpToken)
        plans = []
        sessions = []
        activeSession = nil
        pendingSyncSessionIds = []
        pendingDeleteSessionIds = []
        connectedDisplayName = nil
        connectedEmail = nil
        lastSyncError = nil
        lastSyncedAt = nil
        hasSyncedWithServer = false
        persistCache()
    }

    func refreshFromServer() async {
        guard let client = makeClient(), !isSyncing else { return }
        isSyncing = true
        lastSyncError = nil
        defer { isSyncing = false }

        do {
            if connectedDisplayName == nil || connectedEmail == nil {
                let me = try await client.fetchMe()
                connectedDisplayName = me.displayName
                connectedEmail = me.email
            }

            // 1. Push any offline-queued deletes & sessions first (idempotent by UUID)
            try await flushPendingDeletes(using: client)
            try await flushPendingSessions(using: client)

            // 2. Pull authoritative plans, exercises, and recent sessions
            async let plansTask = client.fetchPlans()
            async let exercisesTask = client.fetchExercises()
            async let sessionsTask = client.fetchSessions(limit: 50)

            let remotePlans = try await plansTask
            let remoteExercises = try await exercisesTask
            let remoteSessions = try await sessionsTask

            let domainExercises = remoteExercises.map { $0.toDomain() }
            if !domainExercises.isEmpty {
                exercises = domainExercises
            }

            let exercisesById = Dictionary(uniqueKeysWithValues: exercises.map { ($0.id, $0) })
            var prescriptionsById: [UUID: PrescribedExercise] = [:]

            if !remotePlans.isEmpty {
                let domainPlans = remotePlans.map { $0.toDomain() }
                plans = domainPlans
                for plan in domainPlans {
                    for day in plan.days {
                        for rx in day.exercises {
                            prescriptionsById[rx.id] = rx
                        }
                    }
                }
            } else if !hasSyncedWithServer {
                plans = []
            }

            let mappedRemote = remoteSessions
                .filter { !pendingDeleteSessionIds.contains($0.id) }
                .map {
                    $0.toDomain(exercisesById: exercisesById, prescriptionsById: prescriptionsById)
                }
            let remoteIds = Set(mappedRemote.map(\.id))

            // Keep any still-pending local sessions so offline workouts are never lost
            let stillPendingLocal = sessions.filter {
                pendingSyncSessionIds.contains($0.id) && !remoteIds.contains($0.id)
            }

            sessions = (stillPendingLocal + mappedRemote).sorted { $0.startedAt > $1.startedAt }
            hasSyncedWithServer = true
            lastSyncedAt = .now
            persistCache()
        } catch {
            lastSyncError = error.localizedDescription
        }
    }

    func syncPendingSessions() async {
        guard let client = makeClient(), pendingChangeCount > 0 else { return }
        do {
            try await flushPendingDeletes(using: client)
            try await flushPendingSessions(using: client)
            lastSyncError = nil
            lastSyncedAt = .now
            persistCache()
        } catch {
            lastSyncError = error.localizedDescription
        }
    }

    private func flushPendingDeletes(using client: GymAPIClient) async throws {
        guard !pendingDeleteSessionIds.isEmpty else { return }
        for sessionId in Array(pendingDeleteSessionIds) {
            try await client.deleteSession(sessionId: sessionId)
            pendingDeleteSessionIds.remove(sessionId)
        }
    }

    private func flushPendingSessions(using client: GymAPIClient) async throws {
        let toSync = sessions.filter { pendingSyncSessionIds.contains($0.id) }
        guard !toSync.isEmpty else { return }

        let dtos = toSync.map { SyncSessionDTO(from: $0) }
        let result = try await client.syncSessions(dtos)

        for syncedId in result.syncedSessionIds {
            pendingSyncSessionIds.remove(syncedId)
        }

        if !result.exerciseIdMap.isEmpty {
            reconcileExerciseIds(result.exerciseIdMap)
        }
    }

    private func reconcileExerciseIds(_ idMap: [String: UUID]) {
        var uuidMap: [UUID: UUID] = [:]
        for (rawKey, canonicalId) in idMap {
            if let localId = UUID(uuidString: rawKey) {
                uuidMap[localId] = canonicalId
            }
        }
        guard !uuidMap.isEmpty else { return }

        for sIdx in sessions.indices {
            for bIdx in sessions[sIdx].blocks.indices {
                let current = sessions[sIdx].blocks[bIdx].exercise
                if let canonical = uuidMap[current.id] {
                    sessions[sIdx].blocks[bIdx].exercise = Exercise(
                        id: canonical,
                        name: current.name,
                        muscleGroup: current.muscleGroup,
                        equipment: current.equipment,
                        defaultUnit: current.defaultUnit
                    )
                }
            }
        }
    }

    // MARK: - Workout Lifecycle

    func startSession(for day: PlanDay) {
        let blocks: [SessionExerciseBlock] = day.exercises
            .sorted { $0.sortOrder < $1.sortOrder }
            .map { prescribed in
                let prior = latestCompletedBlock(for: prescribed.exercise.id)
                let defaultWeight = prior?.completedWorkingSets.first?.weight ?? 0
                let defaultUnit = prior?.completedWorkingSets.first?.unit ?? prescribed.exercise.defaultUnit
                let sets = (1...prescribed.targetSets).map { setNum in
                    let priorReps = prior?.completedWorkingSets.first(where: { $0.setNumber == setNum })?.reps
                        ?? prescribed.targetRepMin
                    return LoggedSet(
                        setNumber: setNum,
                        weight: defaultWeight,
                        unit: defaultUnit,
                        reps: priorReps,
                        rir: prescribed.targetRir,
                        isWarmup: false,
                        isCompleted: false
                    )
                }
                return SessionExerciseBlock(
                    exercise: prescribed.exercise,
                    prescription: prescribed,
                    sets: sets
                )
            }

        activeSession = WorkoutSession(
            planDayId: day.id,
            title: day.name,
            startedAt: .now,
            blocks: blocks
        )
        persistCache()
    }

    func finishActiveSession() {
        guard var session = activeSession else { return }
        session.completedAt = .now
        sessions.insert(session, at: 0)
        pendingSyncSessionIds.insert(session.id)
        activeSession = nil
        persistCache()

        if isBackendConfigured {
            Task { await self.syncPendingSessions() }
        }
    }

    func discardActiveSession() {
        activeSession = nil
        persistCache()
    }

    func swapExerciseInActiveSession(blockId: UUID, newExerciseName: String, updatePlanToo: Bool) {
        let trimmed = newExerciseName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              var session = activeSession,
              let bIdx = session.blocks.firstIndex(where: { $0.id == blockId }) else { return }

        let oldBlock = session.blocks[bIdx]
        guard oldBlock.exercise.name.compare(trimmed, options: .caseInsensitive) != .orderedSame else {
            return
        }

        let replacement = resolveOrCreateExercise(named: trimmed)
        let prior = latestCompletedBlock(for: replacement.id)
        let priorWeight = prior?.completedWorkingSets.first?.weight ?? 0
        let priorUnit = prior?.completedWorkingSets.first?.unit ?? replacement.defaultUnit

        session.blocks[bIdx].exercise = replacement
        for sIdx in session.blocks[bIdx].sets.indices where !session.blocks[bIdx].sets[sIdx].isCompleted {
            session.blocks[bIdx].sets[sIdx].weight = priorWeight
            session.blocks[bIdx].sets[sIdx].unit = priorUnit
        }

        if updatePlanToo,
           let dayId = session.planDayId,
           let rxId = oldBlock.prescription?.id
        {
            session.blocks[bIdx].prescription?.exercise = replacement
            session.blocks[bIdx].swappedFromExerciseName = nil

            for pIdx in plans.indices {
                if let dIdx = plans[pIdx].days.firstIndex(where: { $0.id == dayId }),
                   let eIdx = plans[pIdx].days[dIdx].exercises.firstIndex(where: { $0.id == rxId })
                {
                    plans[pIdx].days[dIdx].exercises[eIdx].exercise = replacement
                }
            }

            if let client = makeClient() {
                Task {
                    do {
                        let updatedDay = try await client.replacePlanDayExercise(
                            dayId: dayId,
                            prescribedId: rxId,
                            newExerciseName: replacement.name
                        )
                        let domainDay = updatedDay.toDomain()
                        for pIdx in self.plans.indices {
                            if let dIdx = self.plans[pIdx].days.firstIndex(where: { $0.id == domainDay.id }) {
                                self.plans[pIdx].days[dIdx] = domainDay
                            }
                        }
                        self.lastSyncError = nil
                        self.lastSyncedAt = .now
                        self.persistCache()
                    } catch {
                        self.lastSyncError = error.localizedDescription
                    }
                }
            }
        } else {
            let originalName = oldBlock.swappedFromExerciseName ?? oldBlock.exercise.name
            session.blocks[bIdx].swappedFromExerciseName = originalName
        }

        activeSession = session
        persistCache()
    }

    func deleteSession(id sessionId: UUID) {
        sessions.removeAll { $0.id == sessionId }
        pendingSyncSessionIds.remove(sessionId)
        pendingDeleteSessionIds.insert(sessionId)
        persistCache()

        if isBackendConfigured {
            Task { await self.syncPendingSessions() }
        }
    }

    func updateCompletedSessionSet(
        sessionId: UUID,
        blockId: UUID,
        setId: UUID,
        weight: Double,
        reps: Int
    ) {
        guard let sIdx = sessions.firstIndex(where: { $0.id == sessionId }),
              let bIdx = sessions[sIdx].blocks.firstIndex(where: { $0.id == blockId }),
              let setIdx = sessions[sIdx].blocks[bIdx].sets.firstIndex(where: { $0.id == setId })
        else { return }

        sessions[sIdx].blocks[bIdx].sets[setIdx].weight = max(0, weight)
        sessions[sIdx].blocks[bIdx].sets[setIdx].reps = max(0, reps)
        sessions[sIdx].blocks[bIdx].sets[setIdx].isCompleted = true
        pendingSyncSessionIds.insert(sessionId)
        persistCache()

        if isBackendConfigured {
            Task { await self.syncPendingSessions() }
        }
    }

    func deleteCompletedSessionSet(sessionId: UUID, blockId: UUID, setId: UUID) {
        guard let sIdx = sessions.firstIndex(where: { $0.id == sessionId }),
              let bIdx = sessions[sIdx].blocks.firstIndex(where: { $0.id == blockId })
        else { return }

        sessions[sIdx].blocks[bIdx].sets.removeAll { $0.id == setId }
        for idx in sessions[sIdx].blocks[bIdx].sets.indices {
            sessions[sIdx].blocks[bIdx].sets[idx].setNumber = idx + 1
        }
        if sessions[sIdx].blocks[bIdx].sets.isEmpty {
            sessions[sIdx].blocks.remove(at: bIdx)
        }
        pendingSyncSessionIds.insert(sessionId)
        persistCache()

        if isBackendConfigured {
            Task { await self.syncPendingSessions() }
        }
    }

    func deletePlanDay(dayId: UUID) {
        for pIdx in plans.indices {
            let before = plans[pIdx].days.count
            plans[pIdx].days.removeAll { $0.id == dayId }
            if plans[pIdx].days.count < before {
                for dIdx in plans[pIdx].days.indices {
                    plans[pIdx].days[dIdx].dayOrder = dIdx + 1
                }
            }
        }
        persistCache()

        if let client = makeClient() {
            Task {
                do {
                    try await client.deletePlanDay(dayId: dayId)
                    self.lastSyncError = nil
                    self.lastSyncedAt = .now
                    self.persistCache()
                } catch {
                    self.lastSyncError = error.localizedDescription
                }
            }
        }
    }

    func addSet(to blockId: UUID) {
        guard var session = activeSession,
              let idx = session.blocks.firstIndex(where: { $0.id == blockId }) else { return }
        let last = session.blocks[idx].sets.last
        let nextNum = (last?.setNumber ?? 0) + 1
        session.blocks[idx].sets.append(
            LoggedSet(
                setNumber: nextNum,
                weight: last?.weight ?? 0,
                unit: last?.unit ?? session.blocks[idx].exercise.defaultUnit,
                reps: last?.reps ?? session.blocks[idx].prescription?.targetRepMin ?? 10,
                rir: last?.rir,
                isWarmup: false,
                isCompleted: false
            )
        )
        activeSession = session
        persistCache()
    }

    func updateSet(blockId: UUID, setId: UUID, weight: Double? = nil, reps: Int? = nil, rir: Double?? = nil, isCompleted: Bool? = nil, propagateWeightToUncompleted: Bool = false) {
        guard var session = activeSession,
              let bIdx = session.blocks.firstIndex(where: { $0.id == blockId }),
              let sIdx = session.blocks[bIdx].sets.firstIndex(where: { $0.id == setId }) else { return }

        if let weight {
            session.blocks[bIdx].sets[sIdx].weight = max(0, weight)
            if propagateWeightToUncompleted {
                for i in session.blocks[bIdx].sets.indices where i > sIdx && !session.blocks[bIdx].sets[i].isCompleted {
                    session.blocks[bIdx].sets[i].weight = max(0, weight)
                }
            }
        }
        if let reps {
            session.blocks[bIdx].sets[sIdx].reps = max(0, reps)
        }
        if let rir {
            session.blocks[bIdx].sets[sIdx].rir = rir
        }
        if let isCompleted {
            session.blocks[bIdx].sets[sIdx].isCompleted = isCompleted
        }

        activeSession = session
        persistCache()
    }

    func latestCompletedBlock(for exerciseId: UUID) -> SessionExerciseBlock? {
        for session in sessions {
            if let block = session.blocks.first(where: { $0.exercise.id == exerciseId && !$0.completedWorkingSets.isEmpty }) {
                return block
            }
        }
        return nil
    }

    func lastSessionSummary(for exerciseId: UUID) -> String? {
        guard let block = latestCompletedBlock(for: exerciseId) else { return nil }
        let working = block.completedWorkingSets
        guard let first = working.first else { return nil }
        let weightStr = first.weight.truncatingRemainder(dividingBy: 1) == 0
            ? String(Int(first.weight))
            : String(format: "%.1f", first.weight)
        let repsStr = working.map { String($0.reps) }.joined(separator: " ")
        return "Last: \(weightStr) \(first.unit.rawValue) · \(repsStr)"
    }

    struct WeightBumpSuggestion: Equatable {
        let priorWeight: Double
        let delta: Double
        let targetWeight: Double
        let unit: WeightUnit
        let targetRepMin: Int
        let targetRepMax: Int
        let reason: String

        var formattedTargetWeight: String {
            Self.formatNumber(targetWeight)
        }

        var formattedDelta: String {
            Self.formatNumber(delta)
        }

        private static func formatNumber(_ value: Double) -> String {
            value.truncatingRemainder(dividingBy: 1) == 0
                ? String(Int(value))
                : String(format: "%.1f", value)
        }
    }

    func suggestedWeightIncrement(for exercise: Exercise, unit: WeightUnit) -> Double {
        let lower = exercise.name.lowercased()
        let isHeavyLowerCompound = lower.contains("squat")
            || lower.contains("deadlift")
            || lower.contains("leg press")

        switch unit {
        case .lb:
            return isHeavyLowerCompound ? 10 : 5
        case .kg:
            return isHeavyLowerCompound ? 5 : 2.5
        }
    }

    func weightBumpSuggestion(for prescribed: PrescribedExercise) -> WeightBumpSuggestion? {
        guard case .increaseWeight(let reason) = progressionStatus(for: prescribed),
              let block = latestCompletedBlock(for: prescribed.exercise.id),
              let first = block.completedWorkingSets.first,
              first.weight > 0 else {
            return nil
        }

        let delta = suggestedWeightIncrement(for: prescribed.exercise, unit: first.unit)
        return WeightBumpSuggestion(
            priorWeight: first.weight,
            delta: delta,
            targetWeight: first.weight + delta,
            unit: first.unit,
            targetRepMin: prescribed.targetRepMin,
            targetRepMax: prescribed.targetRepMax,
            reason: reason
        )
    }

    func applyWeightBump(to blockId: UUID, newWeight: Double, resetRepsTo repMin: Int) {
        guard var session = activeSession,
              let bIdx = session.blocks.firstIndex(where: { $0.id == blockId }) else { return }

        for sIdx in session.blocks[bIdx].sets.indices where !session.blocks[bIdx].sets[sIdx].isCompleted {
            session.blocks[bIdx].sets[sIdx].weight = max(0, newWeight)
            session.blocks[bIdx].sets[sIdx].reps = max(1, repMin)
        }

        activeSession = session
        persistCache()
    }

    func progressionStatus(for prescribed: PrescribedExercise) -> ProgressionStatus {
        guard let block = latestCompletedBlock(for: prescribed.exercise.id) else {
            return .unlogged
        }
        let sets = block.completedWorkingSets
        guard !sets.isEmpty else { return .unlogged }

        let allHitCeiling = sets.count >= prescribed.targetSets && sets.allSatisfy { $0.reps >= prescribed.targetRepMax }
        let anyInRange = sets.contains { $0.reps >= prescribed.targetRepMin }

        if allHitCeiling {
            return .increaseWeight("Hit \(prescribed.targetSets)×\(prescribed.targetRepMax)+ — bump weight")
        } else if anyInRange {
            return .addReps("Aim for \(prescribed.targetRepMax) reps across all \(prescribed.targetSets) sets")
        } else {
            return .hold("Below \(prescribed.targetRepMin) reps — repeat weight")
        }
    }

    func exerciseHistory(for exerciseId: UUID) -> [(session: WorkoutSession, block: SessionExerciseBlock)] {
        sessions.compactMap { session in
            guard let block = session.blocks.first(where: { $0.exercise.id == exerciseId && !$0.completedWorkingSets.isEmpty }) else {
                return nil
            }
            return (session, block)
        }
    }

    func resolveOrCreateExercise(named rawName: String) -> Exercise {
        let trimmed = rawName.trimmingCharacters(in: .whitespacesAndNewlines)
        if let existing = exercises.first(where: { $0.name.compare(trimmed, options: .caseInsensitive) == .orderedSame }) {
            return existing
        }
        let created = Exercise(name: trimmed, muscleGroup: "Custom", equipment: "Custom")
        exercises.append(created)
        return created
    }

    @discardableResult
    func importPlanText(_ raw: String) -> Bool {
        guard let parsed = PlanTextParser.parse(raw) else { return false }

        for i in plans.indices {
            plans[i].isActive = false
        }

        let planDays: [PlanDay] = parsed.days.enumerated().map { dayOffset, parsedDay in
            let prescribed = parsedDay.exercises.enumerated().map { exOffset, ex in
                let resolved = resolveOrCreateExercise(named: ex.name)
                return PrescribedExercise(
                    exercise: resolved,
                    sortOrder: exOffset + 1,
                    targetSets: ex.targetSets,
                    targetRepMin: ex.repMin,
                    targetRepMax: ex.repMax
                )
            }
            let subtitle = prescribed.prefix(3).map(\.exercise.name).joined(separator: " · ")
            return PlanDay(
                name: parsedDay.name,
                dayOrder: dayOffset + 1,
                focusSubtitle: subtitle,
                exercises: prescribed
            )
        }

        let newPlan = WorkoutPlan(
            name: parsed.planName,
            description: "\(planDays.count)-day split",
            isActive: true,
            days: planDays
        )
        plans.insert(newPlan, at: 0)
        persistCache()
        return true
    }

    func importPlanTextAsync(_ raw: String) async -> Bool {
        guard PlanTextParser.parse(raw) != nil else { return false }

        if let client = makeClient() {
            do {
                if let remotePlan = try await client.importPlan(text: raw) {
                    let domainPlan = remotePlan.toDomain()
                    for idx in plans.indices {
                        plans[idx].isActive = false
                    }
                    plans.removeAll { $0.id == domainPlan.id }
                    plans.insert(domainPlan, at: 0)
                    for day in domainPlan.days {
                        for rx in day.exercises where !exercises.contains(where: { $0.id == rx.exercise.id }) {
                            exercises.append(rx.exercise)
                        }
                    }
                    hasSyncedWithServer = true
                    lastSyncedAt = .now
                    lastSyncError = nil
                    persistCache()
                    return true
                }
            } catch {
                lastSyncError = error.localizedDescription
                // Fall back to local import so the user is never blocked offline
                return importPlanText(raw)
            }
        }

        return importPlanText(raw)
    }

    func activatePlan(id planId: UUID) {
        guard plans.contains(where: { $0.id == planId }) else { return }
        for idx in plans.indices {
            plans[idx].isActive = (plans[idx].id == planId)
        }
        persistCache()

        if let client = makeClient() {
            Task { @MainActor [weak self] in
                guard let self else { return }
                do {
                    if let updated = try await client.activatePlan(planId: planId)?.toDomain() {
                        for idx in self.plans.indices {
                            self.plans[idx].isActive = false
                        }
                        if let existingIdx = self.plans.firstIndex(where: { $0.id == updated.id }) {
                            self.plans[existingIdx] = updated
                        } else {
                            self.plans.insert(updated, at: 0)
                        }
                        self.lastSyncedAt = .now
                        self.lastSyncError = nil
                        self.persistCache()
                    }
                } catch {
                    self.lastSyncError = error.localizedDescription
                }
            }
        }
    }

    func deletePlan(id planId: UUID) {
        let wasActive = plans.first(where: { $0.id == planId })?.isActive ?? false
        plans.removeAll { $0.id == planId }
        if wasActive, !plans.isEmpty, !plans.contains(where: \.isActive) {
            plans[0].isActive = true
        }
        persistCache()

        let fallbackActiveId = wasActive ? plans.first?.id : nil
        if let client = makeClient() {
            Task { @MainActor [weak self] in
                guard let self else { return }
                do {
                    try await client.deletePlan(planId: planId)
                    if let fallbackActiveId {
                        _ = try? await client.activatePlan(planId: fallbackActiveId)
                    }
                    let refreshed = try await client.fetchPlans().map { $0.toDomain() }
                    self.plans = refreshed
                    self.lastSyncedAt = .now
                    self.lastSyncError = nil
                    self.persistCache()
                } catch {
                    self.lastSyncError = error.localizedDescription
                }
            }
        }
    }

    func addExerciseToDay(dayId: UUID, exerciseName: String, targetSets: Int, repMin: Int, repMax: Int) {
        let trimmed = exerciseName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              let planIdx = plans.firstIndex(where: { $0.days.contains(where: { $0.id == dayId }) }),
              let dayIdx = plans[planIdx].days.firstIndex(where: { $0.id == dayId }) else { return }

        let exercise = resolveOrCreateExercise(named: trimmed)
        let nextOrder = (plans[planIdx].days[dayIdx].exercises.map(\.sortOrder).max() ?? 0) + 1
        let item = PrescribedExercise(
            exercise: exercise,
            sortOrder: nextOrder,
            targetSets: targetSets,
            targetRepMin: repMin,
            targetRepMax: repMax
        )
        plans[planIdx].days[dayIdx].exercises.append(item)
        persistCache()

        if let client = makeClient() {
            Task {
                do {
                    let updatedDay = try await client.addExerciseToPlanDay(
                        dayId: dayId,
                        exerciseName: trimmed,
                        targetSets: targetSets,
                        targetRepMin: repMin,
                        targetRepMax: repMax
                    ).toDomain()
                    if let pIdx = self.plans.firstIndex(where: { $0.days.contains(where: { $0.id == updatedDay.id }) }),
                       let dIdx = self.plans[pIdx].days.firstIndex(where: { $0.id == updatedDay.id })
                    {
                        self.plans[pIdx].days[dIdx] = updatedDay
                        self.lastSyncedAt = .now
                        self.lastSyncError = nil
                        self.persistCache()
                    }
                } catch {
                    self.lastSyncError = error.localizedDescription
                }
            }
        }
    }

    func addFreeformExerciseToActiveSession(name: String, sets: Int = 3, repMin: Int = 8, repMax: Int = 12) {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, var session = activeSession else { return }
        let exercise = resolveOrCreateExercise(named: trimmed)
        let prior = latestCompletedBlock(for: exercise.id)
        let defaultWeight = prior?.completedWorkingSets.first?.weight ?? 0
        let loggedSets = (1...max(1, sets)).map { setNum in
            LoggedSet(setNumber: setNum, weight: defaultWeight, unit: exercise.defaultUnit, reps: repMin)
        }
        let rx = PrescribedExercise(exercise: exercise, sortOrder: session.blocks.count + 1, targetSets: sets, targetRepMin: repMin, targetRepMax: repMax)
        session.blocks.append(SessionExerciseBlock(exercise: exercise, prescription: rx, sets: loggedSets))
        activeSession = session
        persistCache()
    }
}

enum PlanTextParser {
    struct ParsedPlanExercise: Equatable {
        let name: String
        let targetSets: Int
        let repMin: Int
        let repMax: Int
    }

    struct ParsedPlanDay: Equatable {
        let name: String
        let exercises: [ParsedPlanExercise]
    }

    struct ParsedPlan: Equatable {
        let planName: String
        let days: [ParsedPlanDay]
    }

    static func parse(_ raw: String) -> ParsedPlan? {
        let lines = raw
            .components(separatedBy: .newlines)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }

        guard !lines.isEmpty else { return nil }

        var idx = 0
        var planName = "Custom Split"
        if lines.count >= 2 && !hasPrescription(lines[0]) && !looksLikeDayHeader(lines[0]) {
            planName = lines[0]
            idx = 1
        }

        var days: [ParsedPlanDay] = []
        var currentDayName: String?
        var currentExercises: [ParsedPlanExercise] = []

        while idx < lines.count {
            let line = lines[idx]
            if let rx = parsePrescriptionLine(line) {
                if currentDayName == nil {
                    currentDayName = "DAY 1"
                }
                currentExercises.append(rx)
            } else {
                if let existingDay = currentDayName, !currentExercises.isEmpty {
                    days.append(ParsedPlanDay(name: existingDay, exercises: currentExercises))
                    currentExercises = []
                }
                currentDayName = line
            }
            idx += 1
        }

        if let existingDay = currentDayName, !currentExercises.isEmpty {
            days.append(ParsedPlanDay(name: existingDay, exercises: currentExercises))
        }

        return days.isEmpty ? nil : ParsedPlan(planName: planName, days: days)
    }

    private static func looksLikeDayHeader(_ line: String) -> Bool {
        line.lowercased().hasPrefix("day ")
    }

    private static func hasPrescription(_ line: String) -> Bool {
        parsePrescriptionLine(line) != nil
    }

    private static func parsePrescriptionLine(_ line: String) -> ParsedPlanExercise? {
        guard let openIdx = line.lastIndex(of: "("), line.hasSuffix(")") else { return nil }
        let name = String(line[..<openIdx]).trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty else { return nil }

        let inner = String(line[line.index(after: openIdx)..<line.index(before: line.endIndex)])
            .trimmingCharacters(in: .whitespaces)
            .lowercased()
            .replacingOccurrences(of: "×", with: "x")

        let parts = inner.split(separator: "x", maxSplits: 1).map(String.init)
        guard parts.count == 2, let sets = Int(parts[0].trimmingCharacters(in: .whitespaces)), sets > 0 else {
            return nil
        }

        let repPart = parts[1].trimmingCharacters(in: .whitespaces)
        if let dashIdx = repPart.firstIndex(of: "-") {
            guard let minR = Int(repPart[..<dashIdx]),
                  let maxR = Int(repPart[repPart.index(after: dashIdx)...]),
                  minR > 0, maxR >= minR else { return nil }
            return ParsedPlanExercise(name: name, targetSets: sets, repMin: minR, repMax: maxR)
        } else {
            guard let exact = Int(repPart), exact > 0 else { return nil }
            return ParsedPlanExercise(name: name, targetSets: sets, repMin: exact, repMax: exact)
        }
    }
}

private enum DummySeedData {
    static func makeSeed() -> (exercises: [Exercise], plans: [WorkoutPlan], sessions: [WorkoutSession]) {
        let squat = Exercise(name: "Barbell Squat", muscleGroup: "Legs", equipment: "Barbell")
        let inclinePress = Exercise(name: "Incline Chest Press Machine", muscleGroup: "Chest", equipment: "Machine")
        let latPulldown = Exercise(name: "Lat Pulldown", muscleGroup: "Back", equipment: "Cable")
        let legCurl = Exercise(name: "Seated Leg Curl", muscleGroup: "Legs", equipment: "Machine")
        let lateralRaise = Exercise(name: "Machine Lateral Raise", muscleGroup: "Shoulders", equipment: "Machine")
        let facePull = Exercise(name: "Face Pull", muscleGroup: "Shoulders", equipment: "Cable")
        let ropePushdown = Exercise(name: "Rope Pushdown", muscleGroup: "Arms", equipment: "Cable")
        let dbCurl = Exercise(name: "Standing DB Curl", muscleGroup: "Arms", equipment: "Dumbbell")

        // Day B exercises
        let rdl = Exercise(name: "Romanian Deadlift", muscleGroup: "Legs", equipment: "Barbell")
        let cableRow = Exercise(name: "Seated Cable Row", muscleGroup: "Back", equipment: "Cable")
        let ohp = Exercise(name: "DB Shoulder Press", muscleGroup: "Shoulders", equipment: "Dumbbell")
        let legExt = Exercise(name: "Leg Extension", muscleGroup: "Legs", equipment: "Machine")
        let chestFly = Exercise(name: "Pec Deck Fly", muscleGroup: "Chest", equipment: "Machine")
        let hammerCurl = Exercise(name: "Hammer Curl", muscleGroup: "Arms", equipment: "Dumbbell")

        let allExercises = [
            squat, inclinePress, latPulldown, legCurl, lateralRaise, facePull, ropePushdown, dbCurl,
            rdl, cableRow, ohp, legExt, chestFly, hammerCurl,
        ]

        let dayAPrescribed: [PrescribedExercise] = [
            PrescribedExercise(exercise: squat, sortOrder: 1, targetSets: 4, targetRepMin: 6, targetRepMax: 10),
            PrescribedExercise(exercise: inclinePress, sortOrder: 2, targetSets: 4, targetRepMin: 8, targetRepMax: 12),
            PrescribedExercise(exercise: latPulldown, sortOrder: 3, targetSets: 4, targetRepMin: 8, targetRepMax: 12),
            PrescribedExercise(exercise: legCurl, sortOrder: 4, targetSets: 3, targetRepMin: 10, targetRepMax: 15),
            PrescribedExercise(exercise: lateralRaise, sortOrder: 5, targetSets: 4, targetRepMin: 12, targetRepMax: 20),
            PrescribedExercise(exercise: facePull, sortOrder: 6, targetSets: 2, targetRepMin: 15, targetRepMax: 20),
            PrescribedExercise(exercise: ropePushdown, sortOrder: 7, targetSets: 3, targetRepMin: 10, targetRepMax: 15),
            PrescribedExercise(exercise: dbCurl, sortOrder: 8, targetSets: 3, targetRepMin: 10, targetRepMax: 15),
        ]

        let dayBPrescribed: [PrescribedExercise] = [
            PrescribedExercise(exercise: rdl, sortOrder: 1, targetSets: 3, targetRepMin: 6, targetRepMax: 10),
            PrescribedExercise(exercise: cableRow, sortOrder: 2, targetSets: 4, targetRepMin: 8, targetRepMax: 12),
            PrescribedExercise(exercise: ohp, sortOrder: 3, targetSets: 3, targetRepMin: 8, targetRepMax: 12),
            PrescribedExercise(exercise: legExt, sortOrder: 4, targetSets: 3, targetRepMin: 10, targetRepMax: 15),
            PrescribedExercise(exercise: chestFly, sortOrder: 5, targetSets: 3, targetRepMin: 12, targetRepMax: 15),
            PrescribedExercise(exercise: hammerCurl, sortOrder: 6, targetSets: 3, targetRepMin: 10, targetRepMax: 15),
        ]

        let dayA = PlanDay(
            name: "DAY A",
            dayOrder: 1,
            focusSubtitle: "Squat · Incline · Pulldown · Shoulders & Arms",
            exercises: dayAPrescribed
        )
        let dayB = PlanDay(
            name: "DAY B",
            dayOrder: 2,
            focusSubtitle: "RDL · Row · OHP · Accessories",
            exercises: dayBPrescribed
        )

        let plan = WorkoutPlan(
            name: "Full Body Split",
            description: "2-day rotating hypertrophy split with double progression",
            isActive: true,
            days: [dayA, dayB]
        )

        let calendar = Calendar.current
        let threeDaysAgo = calendar.date(byAdding: .day, value: -3, to: .now) ?? .now
        let sevenDaysAgo = calendar.date(byAdding: .day, value: -7, to: .now) ?? .now
        let tenDaysAgo = calendar.date(byAdding: .day, value: -10, to: .now) ?? .now

        func sets(_ weight: Double, _ reps: [Int], rir: Double? = nil) -> [LoggedSet] {
            reps.enumerated().map { idx, rep in
                LoggedSet(setNumber: idx + 1, weight: weight, unit: .lb, reps: rep, rir: rir, isCompleted: rep > 0)
            }
        }

        let recentDayA = WorkoutSession(
            planDayId: dayA.id,
            title: "DAY A",
            startedAt: threeDaysAgo,
            completedAt: threeDaysAgo.addingTimeInterval(52 * 60),
            notes: "Felt strong on incline press — ready to move up.",
            blocks: [
                SessionExerciseBlock(exercise: squat, prescription: dayAPrescribed[0], sets: []),
                SessionExerciseBlock(exercise: inclinePress, prescription: dayAPrescribed[1], sets: sets(20, [12, 12, 12, 12], rir: 1.5)),
                SessionExerciseBlock(exercise: latPulldown, prescription: dayAPrescribed[2], sets: sets(99, [12, 12, 12, 6], rir: 0.5)),
                SessionExerciseBlock(exercise: legCurl, prescription: dayAPrescribed[3], sets: sets(44, [15, 15, 15], rir: 1.0)),
                SessionExerciseBlock(exercise: lateralRaise, prescription: dayAPrescribed[4], sets: sets(33, [20, 13, 12, 10])),
                SessionExerciseBlock(exercise: facePull, prescription: dayAPrescribed[5], sets: []),
                SessionExerciseBlock(exercise: ropePushdown, prescription: dayAPrescribed[6], sets: sets(15, [15, 15, 10])),
                SessionExerciseBlock(exercise: dbCurl, prescription: dayAPrescribed[7], sets: sets(10, [15, 10])),
            ]
        )

        let priorDayB = WorkoutSession(
            planDayId: dayB.id,
            title: "DAY B",
            startedAt: sevenDaysAgo,
            completedAt: sevenDaysAgo.addingTimeInterval(47 * 60),
            blocks: [
                SessionExerciseBlock(exercise: rdl, prescription: dayBPrescribed[0], sets: sets(155, [8, 8, 7], rir: 2.0)),
                SessionExerciseBlock(exercise: cableRow, prescription: dayBPrescribed[1], sets: sets(100, [11, 10, 10, 9], rir: 1.0)),
                SessionExerciseBlock(exercise: ohp, prescription: dayBPrescribed[2], sets: sets(35, [12, 11, 10])),
                SessionExerciseBlock(exercise: legExt, prescription: dayBPrescribed[3], sets: sets(90, [15, 14, 13])),
                SessionExerciseBlock(exercise: chestFly, prescription: dayBPrescribed[4], sets: sets(85, [15, 15, 14])),
                SessionExerciseBlock(exercise: hammerCurl, prescription: dayBPrescribed[5], sets: sets(22.5, [13, 12, 11])),
            ]
        )

        let olderDayA = WorkoutSession(
            planDayId: dayA.id,
            title: "DAY A",
            startedAt: tenDaysAgo,
            completedAt: tenDaysAgo.addingTimeInterval(49 * 60),
            blocks: [
                SessionExerciseBlock(exercise: squat, prescription: dayAPrescribed[0], sets: sets(135, [8, 8, 7, 7], rir: 2.0)),
                SessionExerciseBlock(exercise: inclinePress, prescription: dayAPrescribed[1], sets: sets(20, [12, 11, 10, 9])),
                SessionExerciseBlock(exercise: latPulldown, prescription: dayAPrescribed[2], sets: sets(90, [12, 12, 12, 12])),
                SessionExerciseBlock(exercise: legCurl, prescription: dayAPrescribed[3], sets: sets(40, [15, 15, 15])),
                SessionExerciseBlock(exercise: lateralRaise, prescription: dayAPrescribed[4], sets: sets(30, [20, 18, 16, 15])),
                SessionExerciseBlock(exercise: ropePushdown, prescription: dayAPrescribed[6], sets: sets(15, [14, 12, 10])),
                SessionExerciseBlock(exercise: dbCurl, prescription: dayAPrescribed[7], sets: sets(10, [14, 10, 8])),
            ]
        )

        return (allExercises, [plan], [recentDayA, priorDayB, olderDayA])
    }
}
