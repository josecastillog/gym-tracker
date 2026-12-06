import SwiftUI

enum AppTab: Hashable {
    case plan
    case workout
    case history
}

struct ContentView: View {
    @Environment(GymStore.self) private var store
    @State private var selectedTab: AppTab

    init(initialTab: AppTab = .plan) {
        _selectedTab = State(initialValue: initialTab)
    }

    var body: some View {
        TabView(selection: $selectedTab) {
            Tab("Plan", systemImage: "list.bullet.clipboard", value: AppTab.plan) {
                PlanHomeView(onStartedWorkout: {
                    selectedTab = .workout
                })
            }

            Tab("Workout", systemImage: "figure.strengthtraining.traditional", value: AppTab.workout) {
                ActiveWorkoutTabRoot()
            }
            .badge(store.activeSession == nil ? 0 : store.activeSession?.completedSetCount ?? 0)

            Tab("History", systemImage: "clock.arrow.circlepath", value: AppTab.history) {
                HistoryView()
            }
        }
    }
}

private struct ActiveWorkoutTabRoot: View {
    @Environment(GymStore.self) private var store

    var body: some View {
        NavigationStack {
            if let session = store.activeSession {
                ActiveWorkoutView(session: session)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 20) {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Ready to Train")
                                .font(.system(.title2, design: .rounded, weight: .bold))
                            Text("Pick a day to pre-load target sets and last working weights.")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                        }
                        .padding(.top, 8)

                        if let plan = store.activePlan {
                            let sortedDays = plan.days.sorted { $0.dayOrder < $1.dayOrder }
                            if let heroDay = sortedDays.first {
                                HeroDayCard(day: heroDay, badgeText: "UP NEXT") {
                                    store.startSession(for: heroDay)
                                }
                            }

                            if sortedDays.count > 1 {
                                VStack(alignment: .leading, spacing: 10) {
                                    Text("OTHER DAYS")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 4)

                                    VStack(spacing: 0) {
                                        ForEach(Array(sortedDays.dropFirst().enumerated()), id: \.element.id) { idx, day in
                                            if idx > 0 { Divider().padding(.leading, 16) }
                                            Button {
                                                store.startSession(for: day)
                                            } label: {
                                                HStack {
                                                    VStack(alignment: .leading, spacing: 3) {
                                                        Text(day.name)
                                                            .font(.system(.headline, design: .rounded))
                                                            .foregroundStyle(.primary)
                                                        Text("\(day.exercises.count) exercises · \(day.focusSubtitle)")
                                                            .font(.caption)
                                                            .foregroundStyle(.secondary)
                                                            .lineLimit(1)
                                                    }
                                                    Spacer()
                                                    Image(systemName: "play.fill")
                                                        .font(.subheadline)
                                                        .foregroundStyle(AppTheme.accent)
                                                }
                                                .padding(16)
                                                .contentShape(Rectangle())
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
                    .padding(.bottom, 24)
                }
                .background(AppTheme.canvas)
                .navigationTitle("Workout")
            }
        }
    }
}
