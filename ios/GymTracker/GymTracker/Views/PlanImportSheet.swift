import SwiftUI

struct PlanImportSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store

    @State private var isImporting = false
    @State private var showingImportConfirm = false
    @State private var planText = """
    Upper / Lower Split

    DAY A
    Barbell Squat (4x6-10)
    Incline Chest Press Machine (4x8-12)
    Lat Pulldown (4x8-12)
    Seated Leg Curl (3x10-15)

    DAY B
    Romanian Deadlift (3x6-10)
    Seated Cable Row (4x8-12)
    DB Shoulder Press (3x8-12)
    """

    private var parsedPreview: PlanTextParser.ParsedPlan? {
        PlanTextParser.parse(planText)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextEditor(text: $planText)
                        .font(.system(.footnote, design: .monospaced))
                        .frame(minHeight: 190)
                } header: {
                    Text("Plan Text")
                } footer: {
                    Text("Format: Plan title, then Day name, then Exercise (SetsxMin-Max).")
                }

                if let parsed = parsedPreview {
                    Section("Preview · \(parsed.planName)") {
                        ForEach(parsed.days, id: \.name) { day in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(day.name)
                                    .font(.subheadline.weight(.semibold))
                                Text(day.exercises.map { "\($0.name) (\($0.targetSets)×\($0.repMin)-\($0.repMax))" }.joined(separator: ", "))
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }
            }
            .navigationTitle("Import Plan")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                        .disabled(isImporting)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(isImporting ? "Importing..." : "Import") {
                        if store.activePlan != nil {
                            showingImportConfirm = true
                        } else {
                            Task { await performImport() }
                        }
                    }
                    .fontWeight(.semibold)
                    .disabled(parsedPreview == nil || isImporting)
                }
            }
            .alert("Import this plan?", isPresented: $showingImportConfirm) {
                Button("Import Plan", role: .destructive) {
                    Task { await performImport() }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                if let parsed = parsedPreview, let current = store.activePlan {
                    Text("This will replace your active \"\(current.name)\" plan with \"\(parsed.planName)\" (\(parsed.days.count) day\(parsed.days.count == 1 ? "" : "s")). Your workout history will stay safe.")
                } else {
                    Text("Are you sure you want to replace your current active workout plan?")
                }
            }
        }
    }

    private func performImport() async {
        isImporting = true
        let ok = await store.importPlanTextAsync(planText)
        isImporting = false
        if ok {
            dismiss()
        }
    }
}
