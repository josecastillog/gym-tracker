import SwiftUI

struct HistoryView: View {
    @Environment(GymStore.self) private var store

    private var totalVolumeLb: Int {
        Int(store.sessions.reduce(0) { $0 + $1.totalVolumeLb })
    }

    private var averageMinutes: Int {
        let durations = store.sessions.compactMap(\.durationMinutes)
        guard !durations.isEmpty else { return 0 }
        return durations.reduce(0, +) / durations.count
    }

    private var groupedByMonth: [(monthTitle: String, sessions: [WorkoutSession])] {
        let formatter = DateFormatter()
        formatter.dateFormat = "LLLL yyyy"
        let grouped = Dictionary(grouping: store.sessions) { session in
            formatter.string(from: session.startedAt)
        }
        return grouped
            .map { (monthTitle: $0.key, sessions: $0.value.sorted { $0.startedAt > $1.startedAt }) }
            .sorted { ($0.sessions.first?.startedAt ?? .distantPast) > ($1.sessions.first?.startedAt ?? .distantPast) }
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    if store.sessions.isEmpty {
                        ContentUnavailableView(
                            "No Workouts Yet",
                            systemImage: "figure.run",
                            description: Text("Finish a session to see your training log.")
                        )
                        .padding(.top, 40)
                    } else {
                        // Single unified editorial summary card (no rainbow boxes)
                        UnifiedMetricsStrip(metrics: [
                            ("Workouts", "\(store.sessions.count)"),
                            ("Total Volume", "\(totalVolumeLb.formatted()) lb"),
                            ("Avg Time", "\(averageMinutes) min"),
                        ])

                        ForEach(groupedByMonth, id: \.monthTitle) { group in
                            VStack(alignment: .leading, spacing: 10) {
                                Text(group.monthTitle.uppercased())
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 4)

                                VStack(spacing: 0) {
                                    ForEach(Array(group.sessions.enumerated()), id: \.element.id) { idx, session in
                                        if idx > 0 { Divider().padding(.leading, 16) }
                                        NavigationLink {
                                            SessionDetailView(session: session)
                                        } label: {
                                            HistorySessionRow(
                                                session: session,
                                                isPendingSync: store.pendingSyncSessionIds.contains(session.id)
                                            )
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                                .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
                            }
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .padding(.bottom, 28)
            }
            .refreshable {
                await store.refreshFromServer()
            }
            .background(AppTheme.canvas)
            .navigationTitle("History")
        }
    }
}

struct UnifiedMetricsStrip: View {
    let metrics: [(label: String, value: String)]

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Array(metrics.enumerated()), id: \.offset) { idx, item in
                if idx > 0 {
                    Divider()
                        .frame(height: 30)
                }
                VStack(spacing: 3) {
                    Text(item.value)
                        .font(.system(.title3, design: .rounded, weight: .bold).monospacedDigit())
                        .foregroundStyle(.primary)
                    Text(item.label)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
            }
        }
        .padding(.vertical, 14)
        .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
    }
}

private struct HistorySessionRow: View {
    let session: WorkoutSession
    var isPendingSync: Bool = false

    private var completedExerciseNames: [String] {
        session.blocks
            .filter { !$0.completedWorkingSets.isEmpty }
            .map(\.exercise.name)
    }

    private var exerciseSummaryLine: String {
        let names = completedExerciseNames
        if names.isEmpty { return "No working sets logged" }
        if names.count <= 2 { return names.joined(separator: " · ") }
        return "\(names[0]) · \(names[1]) +\(names.count - 2)"
    }

    var body: some View {
        HStack(spacing: 14) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(session.title)
                        .font(.system(.headline, design: .rounded))
                        .foregroundStyle(.primary)
                    if isPendingSync {
                        Image(systemName: "icloud.and.arrow.up")
                            .font(.caption2)
                            .foregroundStyle(AppTheme.accent)
                            .accessibilityLabel("Pending sync")
                    }
                    Spacer()
                    Text("\(Int(session.totalVolumeLb).formatted()) lb")
                        .font(.system(.subheadline, design: .rounded, weight: .semibold).monospacedDigit())
                        .foregroundStyle(AppTheme.accent)
                }

                Text(exerciseSummaryLine)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)

                HStack(spacing: 6) {
                    Text(session.startedAt.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day()))
                    if let mins = session.durationMinutes {
                        Text("·")
                        Text("\(mins) min")
                    }
                    Text("·")
                    Text("\(session.completedSetCount) sets")
                }
                .font(.caption2)
                .foregroundStyle(.tertiary)
            }

            Image(systemName: "chevron.right")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(.tertiary)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .contentShape(Rectangle())
    }
}

private struct SessionDetailView: View {
    let session: WorkoutSession
    @State private var selectedExercise: Exercise?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                UnifiedMetricsStrip(metrics: [
                    ("Duration", session.durationMinutes.map { "\($0) min" } ?? "—"),
                    ("Sets", "\(session.completedSetCount)"),
                    ("Volume", "\(Int(session.totalVolumeLb).formatted()) lb"),
                ])

                if !session.notes.isEmpty {
                    Text(session.notes)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .padding(14)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
                }

                VStack(spacing: 0) {
                    ForEach(Array(session.blocks.enumerated()), id: \.element.id) { idx, block in
                        if idx > 0 { Divider().padding(.leading, 16) }
                        Button {
                            selectedExercise = block.exercise
                        } label: {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack(alignment: .firstTextBaseline) {
                                    Text(block.exercise.name)
                                        .font(.body.weight(.semibold))
                                        .foregroundStyle(.primary)
                                    Spacer()
                                    if let rx = block.prescription {
                                        Text(rx.prescriptionText)
                                            .font(.system(.caption, design: .rounded).monospacedDigit())
                                            .foregroundStyle(.secondary)
                                    }
                                }

                                let working = block.completedWorkingSets
                                if working.isEmpty {
                                    Text("Skipped")
                                        .font(.caption)
                                        .foregroundStyle(.tertiary)
                                } else {
                                    ScrollView(.horizontal, showsIndicators: false) {
                                        HStack(spacing: 6) {
                                            ForEach(working) { entry in
                                                SetChip(entry: entry)
                                            }
                                        }
                                    }
                                }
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
            }
            .padding(16)
        }
        .background(AppTheme.canvas)
        .navigationTitle(session.title)
        .navigationBarTitleDisplayMode(.inline)
        .sheet(item: $selectedExercise) { exercise in
            ExerciseProgressSheet(exercise: exercise)
        }
    }
}

private struct SetChip: View {
    let entry: LoggedSet

    private var weightLabel: String {
        entry.weight.truncatingRemainder(dividingBy: 1) == 0
            ? "\(Int(entry.weight))"
            : String(format: "%.1f", entry.weight)
    }

    var body: some View {
        HStack(spacing: 3) {
            Text("\(weightLabel)\(entry.unit.rawValue)")
                .foregroundStyle(.secondary)
            Text("×")
                .foregroundStyle(.tertiary)
            Text("\(entry.reps)")
                .fontWeight(.semibold)
                .foregroundStyle(.primary)
        }
        .font(.system(.caption, design: .rounded).monospacedDigit())
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(AppTheme.surfaceElevated, in: Capsule())
    }
}
