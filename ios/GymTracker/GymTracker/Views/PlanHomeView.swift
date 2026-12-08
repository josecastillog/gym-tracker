import SwiftUI
import UIKit

struct PlanHomeView: View {
    @Environment(GymStore.self) private var store
    let onStartedWorkout: () -> Void

    @State private var showingImportPlan = false
    @State private var showingPlanSwitcher = false
    @State private var showingSettings = false

    private var needsAttentionBadge: Bool {
        !store.isBackendConfigured || store.pendingChangeCount > 0 || store.lastSyncError != nil
    }

    private var readyToProgressCount: Int {
        guard let days = store.activePlan?.days else { return 0 }
        return days.flatMap(\.exercises).filter {
            if case .increaseWeight = store.progressionStatus(for: $0) { return true }
            return false
        }.count
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    if let plan = store.activePlan {
                        // Tappable split switcher + summary metadata
                        HStack(spacing: 8) {
                            Button {
                                showingPlanSwitcher = true
                            } label: {
                                HStack(spacing: 5) {
                                    Text(plan.name)
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(.primary)
                                        .lineLimit(1)
                                    Image(systemName: "chevron.up.chevron.down")
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                }
                                .padding(.horizontal, 10)
                                .padding(.vertical, 5)
                                .background(AppTheme.surface, in: Capsule())
                                .overlay(Capsule().stroke(AppTheme.hairline, lineWidth: 1))
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Switch workout plan")

                            Text("\(plan.days.count) days")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                            if readyToProgressCount > 0 {
                                Text("·")
                                    .foregroundStyle(.tertiary)
                                Text("\(readyToProgressCount) ready ↑")
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(AppTheme.accent)
                            }
                            Spacer(minLength: 4)
                            if store.isSyncing {
                                ProgressView()
                                    .controlSize(.mini)
                            } else if !store.isOnline {
                                Label("Offline", systemImage: "wifi.slash")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.secondary)
                            } else if store.pendingChangeCount > 0 {
                                Label("\(store.pendingChangeCount) pending", systemImage: "icloud.and.arrow.up")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(AppTheme.accent)
                            }
                        }
                        .padding(.horizontal, 2)

                        if let upNext = store.nextUpDay(in: plan) {
                            NavigationLink {
                                PlanDayDetailView(day: upNext, onStart: {
                                    store.startSession(for: upNext)
                                    onStartedWorkout()
                                })
                            } label: {
                                HeroDayCard(day: upNext, badgeText: "UP NEXT") {
                                    store.startSession(for: upNext)
                                    onStartedWorkout()
                                }
                            }
                            .buttonStyle(.plain)

                            let remainingDays = store.otherDays(in: plan, excluding: upNext)
                            if !remainingDays.isEmpty {
                                VStack(alignment: .leading, spacing: 10) {
                                    Text("OTHER SPLIT DAYS")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 4)

                                    VStack(spacing: 0) {
                                        ForEach(Array(remainingDays.enumerated()), id: \.element.id) { idx, day in
                                            if idx > 0 { Divider().padding(.leading, 16) }
                                            HStack(spacing: 12) {
                                                NavigationLink {
                                                    PlanDayDetailView(day: day, onStart: {
                                                        store.startSession(for: day)
                                                        onStartedWorkout()
                                                    })
                                                } label: {
                                                    VStack(alignment: .leading, spacing: 3) {
                                                        Text(day.name)
                                                            .font(.system(.headline, design: .rounded))
                                                            .foregroundStyle(.primary)
                                                        Text("\(day.exercises.count) exercises · \(day.focusSubtitle)")
                                                            .font(.caption)
                                                            .foregroundStyle(.secondary)
                                                            .lineLimit(1)
                                                    }
                                                    .frame(maxWidth: .infinity, alignment: .leading)
                                                    .padding(.vertical, 14)
                                                    .contentShape(Rectangle())
                                                }
                                                .buttonStyle(.plain)

                                                Button {
                                                    store.startSession(for: day)
                                                    onStartedWorkout()
                                                } label: {
                                                    Text("Start")
                                                        .font(.subheadline.weight(.semibold))
                                                        .padding(.horizontal, 14)
                                                        .padding(.vertical, 7)
                                                        .background(AppTheme.accentSoft, in: Capsule())
                                                        .foregroundStyle(AppTheme.accent)
                                                }
                                                .buttonStyle(.plain)
                                            }
                                            .padding(.horizontal, 16)
                                        }
                                    }
                                    .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                                    .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
                                }
                            }
                        }
                    } else {
                        ContentUnavailableView {
                            Label("No Active Split", systemImage: "list.bullet.clipboard")
                        } description: {
                            Text("Import a workout split or create one with your AI assistant to get started.")
                        } actions: {
                            Button {
                                showingImportPlan = true
                            } label: {
                                Text("Import Split")
                                    .font(.headline)
                            }
                            .buttonStyle(.borderedProminent)
                        }
                        .padding(.top, 48)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 6)
                .padding(.bottom, 28)
            }
            .refreshable {
                await store.refreshFromServer()
            }
            .background(AppTheme.canvas)
            .navigationTitle("Plan")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        showingSettings = true
                    } label: {
                        Image(systemName: "gearshape")
                            .overlay(alignment: .topTrailing) {
                                if needsAttentionBadge {
                                    Circle()
                                        .fill(AppTheme.accent)
                                        .frame(width: 7, height: 7)
                                        .offset(x: 2, y: -2)
                                }
                            }
                    }
                    .accessibilityLabel("Settings")
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        showingImportPlan = true
                    } label: {
                        Image(systemName: "square.and.arrow.down")
                    }
                    .accessibilityLabel("Import Plan")
                }
            }
            .sheet(isPresented: $showingImportPlan) {
                PlanImportSheet()
            }
            .sheet(isPresented: $showingPlanSwitcher) {
                PlanSwitcherSheet(onRequestImport: {
                    showingPlanSwitcher = false
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) {
                        showingImportPlan = true
                    }
                })
            }
            .sheet(isPresented: $showingSettings) {
                SettingsSheet()
            }
        }
    }
}

struct PlanSwitcherSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store

    let onRequestImport: () -> Void

    @State private var planPendingDelete: WorkoutPlan?

    private var sortedPlans: [WorkoutPlan] {
        store.plans.sorted { lhs, rhs in
            if lhs.isActive != rhs.isActive { return lhs.isActive }
            return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
        }
    }

    var body: some View {
        NavigationStack {
            List {
                if sortedPlans.isEmpty {
                    Section {
                        ContentUnavailableView(
                            "No Saved Splits",
                            systemImage: "list.bullet.clipboard",
                            description: Text("Import a workout split to see it here.")
                        )
                    }
                } else {
                    Section {
                        ForEach(sortedPlans) { plan in
                            let isCurrent = store.activePlan?.id == plan.id
                            Button {
                                if !isCurrent {
                                    UISelectionFeedbackGenerator().selectionChanged()
                                    store.activatePlan(id: plan.id)
                                }
                                dismiss()
                            } label: {
                                HStack(spacing: 12) {
                                    VStack(alignment: .leading, spacing: 4) {
                                        HStack(spacing: 8) {
                                            Text(plan.name)
                                                .font(.body.weight(.semibold))
                                                .foregroundStyle(.primary)
                                            if isCurrent {
                                                Text("Active")
                                                    .font(.caption2.weight(.bold))
                                                    .padding(.horizontal, 7)
                                                    .padding(.vertical, 2)
                                                    .background(AppTheme.accentSoft, in: Capsule())
                                                    .foregroundStyle(AppTheme.accent)
                                            }
                                        }

                                        let dayNames = plan.days
                                            .sorted { $0.dayOrder < $1.dayOrder }
                                            .map(\.name)
                                            .joined(separator: " · ")
                                        Text("\(plan.days.count) \(plan.days.count == 1 ? "day" : "days")\(dayNames.isEmpty ? "" : " · \(dayNames)")")
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                    }

                                    Spacer()

                                    if isCurrent {
                                        Image(systemName: "checkmark")
                                            .font(.subheadline.weight(.semibold))
                                            .foregroundStyle(AppTheme.accent)
                                    }
                                }
                                .padding(.vertical, 4)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                                Button(role: .destructive) {
                                    planPendingDelete = plan
                                } label: {
                                    Label("Delete", systemImage: "trash")
                                }
                            }
                        }
                    } header: {
                        Text("Saved Splits")
                    } footer: {
                        Text("Tap a split to make it active. Swipe left to delete — your logged workout history is always kept.")
                    }
                }

                Section {
                    Button {
                        onRequestImport()
                    } label: {
                        Label("Import New Split", systemImage: "square.and.arrow.down")
                            .font(.body.weight(.medium))
                            .foregroundStyle(AppTheme.accent)
                    }
                }
            }
            .listStyle(.insetGrouped)
            .navigationTitle("Your Plans")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                        .fontWeight(.semibold)
                }
            }
            .alert(
                "Delete \(planPendingDelete?.name ?? "split")?",
                isPresented: Binding(
                    get: { planPendingDelete != nil },
                    set: { if !$0 { planPendingDelete = nil } }
                )
            ) {
                Button("Delete Split", role: .destructive) {
                    if let target = planPendingDelete {
                        store.deletePlan(id: target.id)
                    }
                    planPendingDelete = nil
                }
                Button("Cancel", role: .cancel) {
                    planPendingDelete = nil
                }
            } message: {
                Text("This removes the split from your plans. Your logged workout history is kept.")
            }
        }
    }
}

struct HeroDayCard: View {
    let day: PlanDay
    let badgeText: String
    let onStart: () -> Void

    private var exercisePreview: String {
        let names = day.exercises.sorted { $0.sortOrder < $1.sortOrder }.map(\.exercise.name)
        if names.count <= 3 { return names.joined(separator: " · ") }
        return "\(names[0]) · \(names[1]) · \(names[2]) +\(names.count - 3)"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text(badgeText)
                    .font(.caption2.weight(.bold))
                    .tracking(0.8)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 4)
                    .background(AppTheme.accentSoft, in: Capsule())
                    .foregroundStyle(AppTheme.accent)

                Spacer()

                Text("\(day.exercises.count) exercises")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
            }

            VStack(alignment: .leading, spacing: 6) {
                Text(day.name)
                    .font(.system(.title, design: .rounded, weight: .bold))
                    .foregroundStyle(.primary)

                Text(exercisePreview)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }

            Button(action: onStart) {
                HStack(spacing: 8) {
                    Image(systemName: "play.fill")
                        .font(.subheadline)
                    Text("Start \(day.name)")
                        .font(.system(.headline, design: .rounded, weight: .semibold))
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 13)
                .background(AppTheme.accent, in: RoundedRectangle(cornerRadius: 13, style: .continuous))
                .foregroundStyle(.white)
            }
            .buttonStyle(.plain)
            .padding(.top, 4)
        }
        .padding(18)
        .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
    }
}

struct PlanDayDetailView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store
    let day: PlanDay
    let onStart: () -> Void

    @State private var showingAddExercise = false
    @State private var showingDeleteConfirm = false
    @State private var selectedExerciseForProgress: Exercise?

    private var currentDay: PlanDay {
        store.activePlan?.days.first(where: { $0.id == day.id }) ?? day
    }

    var body: some View {
        ScrollView {
            VStack(spacing: 16) {
                VStack(spacing: 0) {
                    let sorted = currentDay.exercises.sorted { $0.sortOrder < $1.sortOrder }
                    ForEach(Array(sorted.enumerated()), id: \.element.id) { idx, item in
                        if idx > 0 { Divider().padding(.leading, 48) }
                        let status = store.progressionStatus(for: item)
                        Button {
                            selectedExerciseForProgress = item.exercise
                        } label: {
                            HStack(alignment: .center, spacing: 14) {
                                Text("\(item.sortOrder)")
                                    .font(.system(.subheadline, design: .rounded, weight: .semibold).monospacedDigit())
                                    .foregroundStyle(.secondary)
                                    .frame(width: 22, alignment: .leading)

                                VStack(alignment: .leading, spacing: 3) {
                                    Text(item.exercise.name)
                                        .font(.body.weight(.medium))
                                        .foregroundStyle(.primary)

                                    if let last = store.lastSessionSummary(for: item.exercise.id) {
                                        Text(last)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }

                                    if let bump = store.weightBumpSuggestion(for: item) {
                                        Text("Ready ↑ · Try \(bump.formattedTargetWeight) \(bump.unit.rawValue) (+\(bump.formattedDelta))")
                                            .font(.caption2.weight(.semibold))
                                            .foregroundStyle(AppTheme.accent)
                                    } else if case .increaseWeight(let msg) = status {
                                        Text(msg)
                                            .font(.caption2.weight(.semibold))
                                            .foregroundStyle(AppTheme.accent)
                                    }
                                }

                                Spacer()

                                Text(item.prescriptionText)
                                    .font(.system(.subheadline, design: .rounded, weight: .semibold).monospacedDigit())
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.horizontal, 16)
                            .padding(.vertical, 13)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))

                Button(action: onStart) {
                    HStack(spacing: 8) {
                        Image(systemName: "play.fill")
                        Text("Start \(currentDay.name)")
                            .font(.system(.headline, design: .rounded, weight: .semibold))
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
                    .background(AppTheme.accent, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .foregroundStyle(.white)
                }
                .buttonStyle(.plain)
            }
            .padding(16)
        }
        .background(AppTheme.canvas)
        .navigationTitle(currentDay.name)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    showingAddExercise = true
                } label: {
                    Image(systemName: "plus")
                }
            }

            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button("Delete \(currentDay.name)", systemImage: "trash", role: .destructive) {
                        showingDeleteConfirm = true
                    }
                } label: {
                    Image(systemName: "ellipsis")
                }
            }
        }
        .confirmationDialog("Delete \(currentDay.name)?", isPresented: $showingDeleteConfirm, titleVisibility: .visible) {
            Button("Delete \(currentDay.name)", role: .destructive) {
                store.deletePlanDay(dayId: currentDay.id)
                dismiss()
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Removes this split day from your active plan. Your logged workout history is kept.")
        }
        .sheet(isPresented: $showingAddExercise) {
            FreeformExerciseSheet { name, sets, repMin, repMax in
                store.addExerciseToDay(dayId: currentDay.id, exerciseName: name, targetSets: sets, repMin: repMin, repMax: repMax)
            }
        }
        .sheet(item: $selectedExerciseForProgress) { exercise in
            ExerciseProgressSheet(exercise: exercise)
        }
    }
}

struct FreeformExerciseSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store

    let onSave: (String, Int, Int, Int) -> Void

    @State private var name = ""
    @State private var targetSets = 3
    @State private var repMin = 8
    @State private var repMax = 12

    private var suggestions: [Exercise] {
        let query = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if query.isEmpty { return Array(store.exercises.prefix(6)) }
        return store.exercises.filter { $0.name.localizedCaseInsensitiveContains(query) }
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("Exercise Name") {
                    TextField("e.g. Cable Crossover", text: $name)
                        .autocorrectionDisabled()
                }

                if !suggestions.isEmpty {
                    Section("Previous Exercises") {
                        ForEach(suggestions.prefix(5)) { exercise in
                            Button(exercise.name) {
                                name = exercise.name
                            }
                            .foregroundStyle(.primary)
                        }
                    }
                }

                Section("Target") {
                    Stepper("Sets: \(targetSets)", value: $targetSets, in: 1...8)
                    Stepper("Min Reps: \(repMin)", value: $repMin, in: 1...repMax)
                    Stepper("Max Reps: \(repMax)", value: $repMax, in: repMin...30)
                }
            }
            .navigationTitle("Add Exercise")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Add") {
                        onSave(name, targetSets, repMin, repMax)
                        dismiss()
                    }
                    .fontWeight(.semibold)
                    .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
    }
}
