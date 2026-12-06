import SwiftUI
import UIKit
import UserNotifications

struct ActiveWorkoutView: View {
    @Environment(GymStore.self) private var store
    let session: WorkoutSession

    @AppStorage("plainsets_default_rest_seconds") private var defaultRestSeconds = 90
    @AppStorage("plainsets_auto_rest") private var autoStartRest = true

    @State private var showingFinishSheet = false
    @State private var showingDiscardConfirm = false
    @State private var showingAddExercise = false
    @State private var selectedExerciseForProgress: Exercise?
    @State private var blockToSwap: SessionExerciseBlock?
    @State private var restEndDate: Date?
    @State private var didAlertRestComplete = false
    @State private var isKeyboardVisible = false

    private nonisolated static let restNotificationId = "plainsets.rest.timer"

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 16) {
                LiveWorkoutSummaryCard(
                    session: session,
                    defaultRestSeconds: defaultRestSeconds,
                    autoStartRest: $autoStartRest,
                    onSelectRestPreset: { seconds in
                        defaultRestSeconds = seconds
                        startRest(seconds: seconds)
                    }
                )

                ForEach(session.blocks) { block in
                    ExerciseWorkoutCard(
                        block: block,
                        lastSummary: store.lastSessionSummary(for: block.exercise.id),
                        bumpSuggestion: block.prescription.flatMap { store.weightBumpSuggestion(for: $0) },
                        onTapHistory: {
                            selectedExerciseForProgress = block.exercise
                        },
                        onTapSwap: {
                            blockToSwap = block
                        },
                        onSetCompleted: {
                            if autoStartRest {
                                startRest(seconds: defaultRestSeconds)
                            }
                        }
                    )
                }

                Button {
                    showingAddExercise = true
                } label: {
                    Label("Add Exercise", systemImage: "plus")
                        .font(.system(.subheadline, design: .rounded, weight: .semibold))
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 14)
                        .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
                }
                .buttonStyle(.plain)
                .foregroundStyle(AppTheme.accent)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
        }
        .scrollDismissesKeyboard(.immediately)
        .dismissKeyboardOnTapOutside()
        .background(AppTheme.canvas)
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
            isKeyboardVisible = true
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
            isKeyboardVisible = false
        }
        .safeAreaInset(edge: .bottom) {
            if let endDate = restEndDate {
                FloatingRestTimerBar(
                    endDate: endDate,
                    didAlertRestComplete: $didAlertRestComplete,
                    onAdjust: { delta in adjustRest(by: delta) },
                    onDismiss: { cancelRest() }
                )
                .padding(.horizontal, 16)
                .padding(.bottom, 8)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .navigationTitle(session.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Menu {
                    Button("Discard Workout", systemImage: "trash", role: .destructive) {
                        showingDiscardConfirm = true
                    }
                } label: {
                    Image(systemName: "ellipsis")
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                if isKeyboardVisible {
                    Button("Done") {
                        KeyboardDismissal.dismiss()
                    }
                    .fontWeight(.semibold)
                    .foregroundStyle(AppTheme.accent)
                } else {
                    Button("Finish") {
                        showingFinishSheet = true
                    }
                    .fontWeight(.semibold)
                    .foregroundStyle(AppTheme.accent)
                }
            }
        }
        .sheet(isPresented: $showingFinishSheet) {
            FinishWorkoutSheet(session: session)
        }
        .sheet(isPresented: $showingAddExercise) {
            FreeformExerciseSheet { name, sets, repMin, repMax in
                store.addFreeformExerciseToActiveSession(name: name, sets: sets, repMin: repMin, repMax: repMax)
            }
        }
        .confirmationDialog("Discard this workout?", isPresented: $showingDiscardConfirm, titleVisibility: .visible) {
            Button("Discard Workout", role: .destructive) {
                cancelRest()
                store.discardActiveSession()
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("All sets logged in this session will be lost.")
        }
        .onDisappear {
            if store.activeSession == nil {
                cancelRestNotification()
            }
        }
        .sheet(item: $selectedExerciseForProgress) { exercise in
            ExerciseProgressSheet(exercise: exercise)
        }
        .sheet(item: $blockToSwap) { block in
            SwapExerciseSheet(
                currentExerciseName: block.exercise.name,
                dayName: session.planDayId != nil ? session.title : nil,
                canUpdatePlan: session.planDayId != nil && block.prescription != nil
            ) { newName, updatePlanToo in
                store.swapExerciseInActiveSession(
                    blockId: block.id,
                    newExerciseName: newName,
                    updatePlanToo: updatePlanToo
                )
            }
        }
    }

    private func startRest(seconds: Int) {
        let end = Date().addingTimeInterval(TimeInterval(seconds))
        withAnimation(.snappy(duration: 0.2)) {
            didAlertRestComplete = false
            restEndDate = end
        }
        Self.scheduleRestNotification(seconds: TimeInterval(seconds))
    }

    private func adjustRest(by delta: TimeInterval) {
        guard let current = restEndDate else { return }
        let updated = current.addingTimeInterval(delta)
        let remaining = updated.timeIntervalSinceNow
        if remaining <= 0 {
            cancelRest()
        } else {
            withAnimation(.snappy(duration: 0.2)) {
                didAlertRestComplete = false
                restEndDate = updated
            }
            Self.scheduleRestNotification(seconds: remaining)
        }
    }

    private func cancelRest() {
        withAnimation(.snappy(duration: 0.2)) {
            restEndDate = nil
            didAlertRestComplete = false
        }
        cancelRestNotification()
    }

    private nonisolated static func scheduleRestNotification(seconds: TimeInterval) {
        let interval = max(1, seconds)
        let notifId = restNotificationId

        let enqueue: @Sendable () -> Void = {
            let center = UNUserNotificationCenter.current()
            center.removePendingNotificationRequests(withIdentifiers: [notifId])
            let content = UNMutableNotificationContent()
            content.title = "Rest Complete"
            content.body = "Time for your next set."
            content.sound = .default
            let trigger = UNTimeIntervalNotificationTrigger(timeInterval: interval, repeats: false)
            let request = UNNotificationRequest(identifier: notifId, content: content, trigger: trigger)
            center.add(request, withCompletionHandler: nil)
        }

        UNUserNotificationCenter.current().getNotificationSettings { settings in
            switch settings.authorizationStatus {
            case .notDetermined:
                UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, _ in
                    if granted {
                        enqueue()
                    }
                }
            case .authorized, .provisional, .ephemeral:
                enqueue()
            default:
                break
            }
        }
    }

    private func cancelRestNotification() {
        UNUserNotificationCenter.current()
            .removePendingNotificationRequests(withIdentifiers: [Self.restNotificationId])
    }
}

private struct LiveWorkoutSummaryCard: View {
    let session: WorkoutSession
    let defaultRestSeconds: Int
    @Binding var autoStartRest: Bool
    let onSelectRestPreset: (Int) -> Void

    private var progress: Double {
        guard session.totalPlannedSetCount > 0 else { return 0 }
        return Double(session.completedSetCount) / Double(session.totalPlannedSetCount)
    }

    var body: some View {
        VStack(spacing: 10) {
            HStack {
                HStack(spacing: 7) {
                    Circle()
                        .fill(AppTheme.accent)
                        .frame(width: 7, height: 7)
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        let elapsed = max(0, Int(context.date.timeIntervalSince(session.startedAt)))
                        Text(String(format: "%02d:%02d", elapsed / 60, elapsed % 60))
                            .font(.system(.subheadline, design: .rounded, weight: .semibold).monospacedDigit())
                    }
                }

                Spacer()

                Text("\(session.completedSetCount) of \(session.totalPlannedSetCount) sets")
                    .font(.system(.subheadline, design: .rounded, weight: .medium).monospacedDigit())
                    .foregroundStyle(.secondary)

                Spacer()

                Text("\(Int(session.totalVolumeLb).formatted()) lb")
                    .font(.system(.subheadline, design: .rounded, weight: .semibold).monospacedDigit())
            }

            ProgressView(value: progress)
                .tint(AppTheme.accent)

            Divider()

            HStack(spacing: 6) {
                Button {
                    withAnimation(.snappy(duration: 0.15)) {
                        autoStartRest.toggle()
                    }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "timer")
                        Text(autoStartRest ? "Auto" : "Manual")
                    }
                    .font(.caption.weight(.semibold))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 5)
                    .background(autoStartRest ? AppTheme.accentSoft : AppTheme.surfaceElevated, in: Capsule())
                    .foregroundStyle(autoStartRest ? AppTheme.accent : .secondary)
                }
                .buttonStyle(.plain)

                Spacer(minLength: 4)

                restPresetButton("60s", seconds: 60)
                restPresetButton("90s", seconds: 90)
                restPresetButton("2m", seconds: 120)
                restPresetButton("3m", seconds: 180)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
    }

    private func restPresetButton(_ title: String, seconds: Int) -> some View {
        let isDefault = defaultRestSeconds == seconds
        return Button {
            onSelectRestPreset(seconds)
        } label: {
            Text(title)
                .font(.system(.caption, design: .rounded, weight: .semibold).monospacedDigit())
                .padding(.horizontal, 9)
                .padding(.vertical, 5)
                .background(isDefault ? AppTheme.accentSoft : AppTheme.surfaceElevated, in: Capsule())
                .foregroundStyle(isDefault ? AppTheme.accent : .primary)
        }
        .buttonStyle(.plain)
    }
}

private struct FloatingRestTimerBar: View {
    let endDate: Date
    @Binding var didAlertRestComplete: Bool
    let onAdjust: (TimeInterval) -> Void
    let onDismiss: () -> Void

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let remaining = Int(ceil(endDate.timeIntervalSince(context.date)))
            let isFinished = remaining <= 0
            HStack(spacing: 10) {
                Image(systemName: isFinished ? "checkmark.circle.fill" : "timer")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(AppTheme.accent)

                if isFinished {
                    Text("Rest complete")
                        .font(.system(.subheadline, design: .rounded, weight: .semibold))
                        .foregroundStyle(AppTheme.accent)
                } else {
                    Text("Rest")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                    Text(String(format: "%02d:%02d", remaining / 60, remaining % 60))
                        .font(.system(.headline, design: .rounded, weight: .bold).monospacedDigit())
                        .foregroundStyle(.primary)
                }

                Spacer()

                if !isFinished {
                    adjustButton("-15s") { onAdjust(-15) }
                    adjustButton("+30s") { onAdjust(30) }
                }

                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.bold))
                        .foregroundStyle(.secondary)
                        .frame(width: 28, height: 28)
                        .background(AppTheme.surfaceElevated, in: Circle())
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(.ultraThinMaterial, in: Capsule())
            .overlay(Capsule().stroke(AppTheme.accent.opacity(0.45), lineWidth: 1))
            .shadow(color: .black.opacity(0.35), radius: 12, y: 4)
            .onChange(of: isFinished) { _, done in
                if done && !didAlertRestComplete {
                    didAlertRestComplete = true
                    UINotificationFeedbackGenerator().notificationOccurred(.success)
                }
            }
        }
    }

    private func adjustButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(.caption, design: .rounded, weight: .semibold).monospacedDigit())
                .padding(.horizontal, 9)
                .padding(.vertical, 5)
                .background(AppTheme.surfaceElevated, in: Capsule())
                .foregroundStyle(.primary)
        }
        .buttonStyle(.plain)
    }
}

private struct ExerciseWorkoutCard: View {
    @Environment(GymStore.self) private var store
    let block: SessionExerciseBlock
    let lastSummary: String?
    let bumpSuggestion: GymStore.WeightBumpSuggestion?
    let onTapHistory: () -> Void
    let onTapSwap: () -> Void
    let onSetCompleted: () -> Void

    private var unitLabel: String {
        (block.sets.first?.unit ?? block.exercise.defaultUnit).rawValue.uppercased()
    }

    private var hasAppliedBump: Bool {
        guard let bump = bumpSuggestion else { return false }
        return !block.sets.contains { !$0.isCompleted && $0.weight < bump.targetWeight }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // Card Header
            HStack(alignment: .top, spacing: 10) {
                Button(action: onTapHistory) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(block.exercise.name)
                            .font(.system(.headline, design: .rounded, weight: .semibold))
                            .foregroundStyle(.primary)
                            .multilineTextAlignment(.leading)

                        if let swappedFrom = block.swappedFromExerciseName {
                            Text("Swapped from \(swappedFrom)")
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(AppTheme.accent)
                        }

                        if let lastSummary {
                            Text(lastSummary)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                .buttonStyle(.plain)

                Spacer()

                HStack(spacing: 6) {
                    if let rx = block.prescription {
                        Text(rx.prescriptionText)
                            .font(.system(.caption, design: .rounded, weight: .semibold).monospacedDigit())
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 9)
                            .padding(.vertical, 4)
                            .background(AppTheme.surfaceElevated, in: Capsule())
                    }

                    Menu {
                        Button("Swap Exercise", systemImage: "arrow.triangle.2.circlepath") {
                            onTapSwap()
                        }
                        Button("Exercise Progress", systemImage: "chart.line.uptrend.xyaxis") {
                            onTapHistory()
                        }
                    } label: {
                        Image(systemName: "ellipsis")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 28, height: 24)
                            .contentShape(Rectangle())
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 16)
            .padding(.bottom, bumpSuggestion == nil ? 14 : 10)

            if let bump = bumpSuggestion {
                HStack(spacing: 10) {
                    Image(systemName: hasAppliedBump ? "checkmark.circle.fill" : "arrow.up.circle.fill")
                        .font(.subheadline)
                        .foregroundStyle(AppTheme.accent)

                    if hasAppliedBump {
                        Text("Bumped to \(bump.formattedTargetWeight) \(bump.unit.rawValue) · build \(bump.targetRepMin)–\(bump.targetRepMax) reps")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Spacer(minLength: 0)
                    } else {
                        Text("Ready to bump")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(AppTheme.accent)

                        Spacer(minLength: 4)

                        Button {
                            withAnimation(.snappy(duration: 0.2)) {
                                store.applyWeightBump(
                                    to: block.id,
                                    newWeight: bump.targetWeight,
                                    resetRepsTo: bump.targetRepMin
                                )
                            }
                        } label: {
                            Text("Use \(bump.formattedTargetWeight) \(bump.unit.rawValue) (+\(bump.formattedDelta))")
                                .font(.system(.caption, design: .rounded, weight: .semibold).monospacedDigit())
                                .padding(.horizontal, 10)
                                .padding(.vertical, 5)
                                .background(AppTheme.accent, in: Capsule())
                                .foregroundStyle(.white)
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(AppTheme.accentSoft, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .padding(.horizontal, 14)
                .padding(.bottom, 12)
            }

            // 3-Column Header: SET | LB | REPS
            HStack(spacing: 12) {
                Text("SET")
                    .frame(width: 28, alignment: .leading)
                Text(unitLabel)
                    .frame(maxWidth: .infinity, alignment: .center)
                Text("REPS")
                    .frame(width: 130, alignment: .center)
            }
            .font(.caption2.weight(.semibold))
            .tracking(0.6)
            .foregroundStyle(.tertiary)
            .padding(.horizontal, 16)
            .padding(.bottom, 6)

            // Flat Typographic Set Rows
            ForEach(Array(block.sets.enumerated()), id: \.element.id) { idx, entry in
                if idx > 0 {
                    Divider()
                        .padding(.leading, 56)
                }
                MinimalSetRow(
                    blockId: block.id,
                    entry: entry,
                    onSetCompleted: onSetCompleted
                )
                    .contextMenu {
                        if block.sets.count > 1 {
                            Button("Remove Set", systemImage: "trash", role: .destructive) {
                                removeSet(setId: entry.id)
                            }
                        }
                    }
            }

            Divider()

            Button {
                withAnimation(.snappy(duration: 0.2)) {
                    store.addSet(to: block.id)
                }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "plus")
                        .font(.caption.weight(.semibold))
                    Text("Add Set")
                        .font(.system(.subheadline, design: .rounded, weight: .medium))
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 12)
            }
            .buttonStyle(.plain)
            .foregroundStyle(AppTheme.accent)
        }
        .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
    }

    private func removeSet(setId: UUID) {
        guard var current = store.activeSession,
              let bIdx = current.blocks.firstIndex(where: { $0.id == block.id }) else { return }
        current.blocks[bIdx].sets.removeAll { $0.id == setId }
        for i in current.blocks[bIdx].sets.indices {
            current.blocks[bIdx].sets[i].setNumber = i + 1
        }
        store.activeSession = current
    }
}

private struct MinimalSetRow: View {
    @Environment(GymStore.self) private var store
    let blockId: UUID
    let entry: LoggedSet
    let onSetCompleted: () -> Void

    @State private var weightText: String
    @State private var repsText: String
    @FocusState private var focusedField: Field?

    private enum Field {
        case weight
        case reps
    }

    init(blockId: UUID, entry: LoggedSet, onSetCompleted: @escaping () -> Void) {
        self.blockId = blockId
        self.entry = entry
        self.onSetCompleted = onSetCompleted
        _weightText = State(initialValue: Self.formatWeight(entry.weight))
        _repsText = State(initialValue: "\(entry.reps)")
    }

    private static func formatWeight(_ weight: Double) -> String {
        if weight == 0 { return "" }
        return weight.truncatingRemainder(dividingBy: 1) == 0
            ? String(Int(weight))
            : String(format: "%.1f", weight)
    }

    private var valueForeground: Color {
        entry.isCompleted ? .primary : .secondary
    }

    var body: some View {
        HStack(spacing: 12) {
            // Set number (tap to toggle logged/unlogged)
            Button {
                focusedField = nil
                let becomingCompleted = !entry.isCompleted
                withAnimation(.snappy(duration: 0.15)) {
                    store.updateSet(blockId: blockId, setId: entry.id, isCompleted: becomingCompleted)
                }
                if becomingCompleted && !entry.isWarmup {
                    onSetCompleted()
                }
            } label: {
                Text("\(entry.setNumber)")
                    .font(.system(.subheadline, design: .rounded, weight: .bold).monospacedDigit())
                    .foregroundStyle(entry.isCompleted ? AppTheme.accent : Color(.tertiaryLabel))
                    .frame(width: 28, height: 40, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            // Flat typographic weight (highlight only while editing)
            TextField("0", text: $weightText)
                .keyboardType(.decimalPad)
                .multilineTextAlignment(.center)
                .focused($focusedField, equals: .weight)
                .font(.system(size: 20, weight: .semibold, design: .rounded).monospacedDigit())
                .foregroundStyle(valueForeground)
                .frame(maxWidth: .infinity)
                .frame(height: 38)
                .background(
                    focusedField == .weight ? AppTheme.accentSoft : Color.clear,
                    in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                )
                .onChange(of: weightText) { _, newValue in
                    if let parsed = Double(newValue) {
                        store.updateSet(
                            blockId: blockId,
                            setId: entry.id,
                            weight: parsed,
                            isCompleted: focusedField == .weight ? true : nil,
                            propagateWeightToUncompleted: entry.setNumber == 1
                        )
                    } else if newValue.isEmpty {
                        store.updateSet(blockId: blockId, setId: entry.id, weight: 0)
                    }
                }
                .onChange(of: entry.weight) { _, newWeight in
                    if focusedField != .weight {
                        weightText = Self.formatWeight(newWeight)
                    }
                }

            // Flat typographic reps with subtle - / + steppers
            HStack(spacing: 0) {
                Button {
                    focusedField = nil
                    let wasCompleted = entry.isCompleted
                    withAnimation(.snappy(duration: 0.15)) {
                        store.updateSet(
                            blockId: blockId,
                            setId: entry.id,
                            reps: max(0, entry.reps - 1),
                            isCompleted: true
                        )
                    }
                    if !wasCompleted && !entry.isWarmup {
                        onSetCompleted()
                    }
                } label: {
                    Image(systemName: "minus")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color(.tertiaryLabel))
                        .frame(width: 36, height: 38)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                TextField("0", text: $repsText)
                    .keyboardType(.numberPad)
                    .multilineTextAlignment(.center)
                    .focused($focusedField, equals: .reps)
                    .font(.system(size: 20, weight: .semibold, design: .rounded).monospacedDigit())
                    .foregroundStyle(valueForeground)
                    .frame(maxWidth: .infinity)
                    .frame(height: 38)
                    .background(
                        focusedField == .reps ? AppTheme.accentSoft : Color.clear,
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                    )
                    .onChange(of: repsText) { _, newValue in
                        if let parsed = Int(newValue) {
                            store.updateSet(
                                blockId: blockId,
                                setId: entry.id,
                                reps: parsed,
                                isCompleted: focusedField == .reps ? true : nil
                            )
                        }
                    }
                    .onChange(of: entry.reps) { _, newReps in
                        if focusedField != .reps {
                            repsText = "\(newReps)"
                        }
                    }

                Button {
                    focusedField = nil
                    let wasCompleted = entry.isCompleted
                    withAnimation(.snappy(duration: 0.15)) {
                        store.updateSet(
                            blockId: blockId,
                            setId: entry.id,
                            reps: entry.reps + 1,
                            isCompleted: true
                        )
                    }
                    if !wasCompleted && !entry.isWarmup {
                        onSetCompleted()
                    }
                } label: {
                    Image(systemName: "plus")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color(.tertiaryLabel))
                        .frame(width: 36, height: 38)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            .frame(width: 130, height: 38)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 3)
    }
}

private struct FinishWorkoutSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store
    let session: WorkoutSession

    @State private var notes = ""

    private var elapsedMinutes: Int {
        max(1, Int(Date.now.timeIntervalSince(session.startedAt) / 60))
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    UnifiedMetricsStrip(metrics: [
                        ("Duration", "\(elapsedMinutes) min"),
                        ("Sets", "\(session.completedSetCount)"),
                        ("Volume", "\(Int(session.totalVolumeLb).formatted()) lb"),
                    ])

                    VStack(alignment: .leading, spacing: 8) {
                        Text("SESSION NOTES")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 4)

                        TextField("How did today's lifts feel?", text: $notes, axis: .vertical)
                            .lineLimit(3...6)
                            .padding(14)
                            .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
                    }
                }
                .padding(16)
            }
            .background(AppTheme.canvas)
            .navigationTitle("Finish \(session.title)")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Back") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        if !notes.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                           var current = store.activeSession {
                            current.notes = notes.trimmingCharacters(in: .whitespacesAndNewlines)
                            store.activeSession = current
                        }
                        store.finishActiveSession()
                        dismiss()
                    }
                    .fontWeight(.semibold)
                    .foregroundStyle(AppTheme.accent)
                }
            }
        }
    }
}

private struct SwapExerciseSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store

    let currentExerciseName: String
    let dayName: String?
    let canUpdatePlan: Bool
    let onSwap: (String, Bool) -> Void

    @State private var query = ""
    @State private var updatePlanToo = false

    private var filteredExercises: [Exercise] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return store.exercises
            .filter { $0.name.compare(currentExerciseName, options: .caseInsensitive) != .orderedSame }
            .filter { trimmed.isEmpty || $0.name.localizedCaseInsensitiveContains(trimmed) }
            .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    private var trimmedQuery: String {
        query.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var canSubmitCustom: Bool {
        !trimmedQuery.isEmpty
            && trimmedQuery.compare(currentExerciseName, options: .caseInsensitive) != .orderedSame
    }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    TextField("Search or type new exercise", text: $query)
                        .autocorrectionDisabled()

                    if canUpdatePlan {
                        Toggle(isOn: $updatePlanToo) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Update \(dayName ?? "plan") permanently")
                                    .font(.subheadline)
                                Text("Off = swap for today's workout only")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .tint(AppTheme.accent)
                    }
                } header: {
                    Text("Replacing \(currentExerciseName)")
                }

                if canSubmitCustom && !filteredExercises.contains(where: { $0.name.compare(trimmedQuery, options: .caseInsensitive) == .orderedSame }) {
                    Section {
                        Button {
                            onSwap(trimmedQuery, updatePlanToo)
                            dismiss()
                        } label: {
                            Label("Use \"\(trimmedQuery)\"", systemImage: "plus.circle.fill")
                                .foregroundStyle(AppTheme.accent)
                                .fontWeight(.semibold)
                        }
                    }
                }

                Section("Your Exercises") {
                    ForEach(filteredExercises) { exercise in
                        Button {
                            onSwap(exercise.name, updatePlanToo)
                            dismiss()
                        } label: {
                            HStack {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(exercise.name)
                                        .foregroundStyle(.primary)
                                    if let summary = store.lastSessionSummary(for: exercise.id) {
                                        Text(summary)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                Spacer()
                                Image(systemName: "arrow.triangle.2.circlepath")
                                    .font(.caption)
                                    .foregroundStyle(.tertiary)
                            }
                        }
                    }
                }
            }
            .navigationTitle("Swap Exercise")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
            }
        }
    }
}
