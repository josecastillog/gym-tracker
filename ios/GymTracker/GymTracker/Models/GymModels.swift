import Foundation

enum WeightUnit: String, CaseIterable, Codable, Identifiable, Sendable {
    case lb
    case kg

    var id: String { rawValue }
}

struct Exercise: Identifiable, Hashable, Codable, Sendable {
    let id: UUID
    var name: String
    var muscleGroup: String
    var equipment: String
    var defaultUnit: WeightUnit

    init(
        id: UUID = UUID(),
        name: String,
        muscleGroup: String,
        equipment: String = "Machine",
        defaultUnit: WeightUnit = .lb
    ) {
        self.id = id
        self.name = name
        self.muscleGroup = muscleGroup
        self.equipment = equipment
        self.defaultUnit = defaultUnit
    }
}

struct PrescribedExercise: Identifiable, Hashable, Codable, Sendable {
    let id: UUID
    var exercise: Exercise
    var sortOrder: Int
    var targetSets: Int
    var targetRepMin: Int
    var targetRepMax: Int
    var targetRir: Double?

    init(
        id: UUID = UUID(),
        exercise: Exercise,
        sortOrder: Int,
        targetSets: Int,
        targetRepMin: Int,
        targetRepMax: Int,
        targetRir: Double? = nil
    ) {
        self.id = id
        self.exercise = exercise
        self.sortOrder = sortOrder
        self.targetSets = targetSets
        self.targetRepMin = targetRepMin
        self.targetRepMax = targetRepMax
        self.targetRir = targetRir
    }

    var prescriptionText: String {
        targetRepMin == targetRepMax
            ? "\(targetSets)×\(targetRepMin)"
            : "\(targetSets)×\(targetRepMin)-\(targetRepMax)"
    }
}

struct PlanDay: Identifiable, Hashable, Codable, Sendable {
    let id: UUID
    var name: String
    var dayOrder: Int
    var focusSubtitle: String
    var exercises: [PrescribedExercise]

    init(
        id: UUID = UUID(),
        name: String,
        dayOrder: Int,
        focusSubtitle: String = "",
        exercises: [PrescribedExercise]
    ) {
        self.id = id
        self.name = name
        self.dayOrder = dayOrder
        self.focusSubtitle = focusSubtitle
        self.exercises = exercises
    }
}

struct WorkoutPlan: Identifiable, Hashable, Codable, Sendable {
    let id: UUID
    var name: String
    var description: String
    var isActive: Bool
    var days: [PlanDay]

    init(
        id: UUID = UUID(),
        name: String,
        description: String,
        isActive: Bool = true,
        days: [PlanDay]
    ) {
        self.id = id
        self.name = name
        self.description = description
        self.isActive = isActive
        self.days = days
    }
}

struct LoggedSet: Identifiable, Hashable, Codable, Sendable {
    let id: UUID
    var setNumber: Int
    var weight: Double
    var unit: WeightUnit
    var reps: Int
    var rir: Double?
    var isWarmup: Bool
    var isCompleted: Bool

    init(
        id: UUID = UUID(),
        setNumber: Int,
        weight: Double,
        unit: WeightUnit = .lb,
        reps: Int,
        rir: Double? = nil,
        isWarmup: Bool = false,
        isCompleted: Bool = false
    ) {
        self.id = id
        self.setNumber = setNumber
        self.weight = weight
        self.unit = unit
        self.reps = reps
        self.rir = rir
        self.isWarmup = isWarmup
        self.isCompleted = isCompleted
    }
}

struct SessionExerciseBlock: Identifiable, Hashable, Codable, Sendable {
    let id: UUID
    var exercise: Exercise
    var prescription: PrescribedExercise?
    var sets: [LoggedSet]
    var swappedFromExerciseName: String?

    init(
        id: UUID = UUID(),
        exercise: Exercise,
        prescription: PrescribedExercise? = nil,
        sets: [LoggedSet],
        swappedFromExerciseName: String? = nil
    ) {
        self.id = id
        self.exercise = exercise
        self.prescription = prescription
        self.sets = sets
        self.swappedFromExerciseName = swappedFromExerciseName
    }

    var completedWorkingSets: [LoggedSet] {
        sets.filter { $0.isCompleted && !$0.isWarmup && $0.reps > 0 }
    }

    var workingVolumeLb: Double {
        completedWorkingSets.reduce(0) { partial, set in
            let lb = set.unit == .kg ? set.weight * 2.20462 : set.weight
            return partial + lb * Double(set.reps)
        }
    }
}

struct WorkoutSession: Identifiable, Hashable, Codable, Sendable {
    let id: UUID
    var planDayId: UUID?
    var title: String
    var startedAt: Date
    var completedAt: Date?
    var notes: String
    var blocks: [SessionExerciseBlock]

    init(
        id: UUID = UUID(),
        planDayId: UUID? = nil,
        title: String,
        startedAt: Date = .now,
        completedAt: Date? = nil,
        notes: String = "",
        blocks: [SessionExerciseBlock]
    ) {
        self.id = id
        self.planDayId = planDayId
        self.title = title
        self.startedAt = startedAt
        self.completedAt = completedAt
        self.notes = notes
        self.blocks = blocks
    }

    var totalVolumeLb: Double {
        blocks.reduce(0) { $0 + $1.workingVolumeLb }
    }

    var completedSetCount: Int {
        blocks.reduce(0) { $0 + $1.sets.filter(\.isCompleted).count }
    }

    var totalPlannedSetCount: Int {
        blocks.reduce(0) { $0 + $1.sets.count }
    }

    var durationMinutes: Int? {
        guard let completedAt else { return nil }
        return max(1, Int(completedAt.timeIntervalSince(startedAt) / 60))
    }
}

enum ProgressionStatus: Equatable, Sendable {
    case increaseWeight(String)
    case addReps(String)
    case hold(String)
    case unlogged

    var badgeTitle: String {
        switch self {
        case .increaseWeight: "Ready to progress"
        case .addReps: "Build reps"
        case .hold: "Hold weight"
        case .unlogged: "First time"
        }
    }
}
