import Charts
import SwiftUI

struct ExerciseProgressSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store
    let exercise: Exercise

    private var entries: [(session: WorkoutSession, block: SessionExerciseBlock)] {
        store.exerciseHistory(for: exercise.id)
    }

    private struct ChartPoint: Identifiable {
        let id = UUID()
        let date: Date
        let e1rm: Double
    }

    private var chartPoints: [ChartPoint] {
        entries
            .reversed()
            .compactMap { item in
                let working = item.block.completedWorkingSets
                guard !working.isEmpty else { return nil }
                let bestE1RM = working.map { s in
                    let lb = s.unit == .kg ? s.weight * 2.20462 : s.weight
                    return s.reps <= 1 ? lb : lb * (1.0 + Double(s.reps) / 30.0)
                }.max() ?? 0
                return ChartPoint(date: item.session.startedAt, e1rm: bestE1RM)
            }
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if !chartPoints.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            Text("ESTIMATED 1RM (LB)")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)

                            Chart(chartPoints) { point in
                                AreaMark(
                                    x: .value("Date", point.date),
                                    y: .value("e1RM", point.e1rm)
                                )
                                .foregroundStyle(AppTheme.accent.opacity(0.18).gradient)

                                LineMark(
                                    x: .value("Date", point.date),
                                    y: .value("e1RM", point.e1rm)
                                )
                                .foregroundStyle(AppTheme.accent)
                                .interpolationMethod(.catmullRom)

                                PointMark(
                                    x: .value("Date", point.date),
                                    y: .value("e1RM", point.e1rm)
                                )
                                .foregroundStyle(AppTheme.accent)
                            }
                            .frame(height: 180)
                        }
                        .padding(16)
                        .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
                    }

                    VStack(alignment: .leading, spacing: 10) {
                        Text("SESSION HISTORY")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 4)

                        if entries.isEmpty {
                            Text("No completed working sets logged yet.")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                                .padding(16)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        } else {
                            VStack(spacing: 0) {
                                ForEach(Array(entries.enumerated()), id: \.element.session.id) { idx, item in
                                    if idx > 0 { Divider().padding(.leading, 16) }
                                    VStack(alignment: .leading, spacing: 4) {
                                        HStack {
                                            Text(item.session.title)
                                                .font(.system(.subheadline, design: .rounded, weight: .semibold))
                                            Spacer()
                                            Text(item.session.startedAt.formatted(date: .abbreviated, time: .omitted))
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                        }
                                        let working = item.block.completedWorkingSets
                                        if let first = working.first {
                                            let reps = working.map { String($0.reps) }.joined(separator: "  ")
                                            Text("\(Int(first.weight)) \(first.unit.rawValue) · \(reps)")
                                                .font(.system(.subheadline, design: .rounded).monospacedDigit())
                                                .foregroundStyle(.secondary)
                                        }
                                    }
                                    .padding(.horizontal, 16)
                                    .padding(.vertical, 12)
                                }
                            }
                            .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(AppTheme.hairline, lineWidth: 1))
                        }
                    }
                }
                .padding(16)
            }
            .background(AppTheme.canvas)
            .navigationTitle(exercise.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }
}
