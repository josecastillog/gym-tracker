import SwiftUI
import UIKit

struct PlanImportSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store

    @State private var isImporting = false
    @State private var showingImportConfirm = false
    @State private var copiedField: String?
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

    private static let exampleAIPrompt = "Design a 3-day hypertrophy workout split tailored to my goals and import it directly into PlainSets."

    private var mcpEndpoint: String {
        BackendConfigStore.mcpEndpointURLString
    }

    private var parsedPreview: PlanTextParser.ParsedPlan? {
        PlanTextParser.parse(planText)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    VStack(alignment: .leading, spacing: 6) {
                        Label("Import directly from Claude, ChatGPT, or Gemini", systemImage: "sparkles")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(AppTheme.accent)
                        Text("Connect PlainSets to your AI assistant, sign in, and ask it to design or import a split — it syncs here automatically.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .padding(.vertical, 2)

                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Connector URL")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            Text(mcpEndpoint)
                                .font(.subheadline)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                        Spacer()
                        Button {
                            copyValue(mcpEndpoint, field: "mcp-url")
                        } label: {
                            Label(
                                copiedField == "mcp-url" ? "Copied" : "Copy URL",
                                systemImage: copiedField == "mcp-url" ? "checkmark" : "doc.on.doc"
                            )
                            .font(.caption.weight(.semibold))
                        }
                        .buttonStyle(.bordered)
                        .tint(AppTheme.accent)
                    }

                    NavigationLink {
                        ConnectAssistantView()
                    } label: {
                        Label("Setup Guide (Claude, ChatGPT, Gemini & more)", systemImage: "sparkles")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(AppTheme.accent)
                    }

                    Button {
                        copyValue(Self.exampleAIPrompt, field: "ai-prompt")
                    } label: {
                        HStack {
                            Label(
                                copiedField == "ai-prompt" ? "Prompt Copied" : "Copy Example AI Prompt",
                                systemImage: copiedField == "ai-prompt" ? "checkmark.circle.fill" : "text.bubble"
                            )
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(AppTheme.accent)
                            Spacer()
                        }
                    }
                } header: {
                    Text("Import with AI")
                }

                Section {
                    TextEditor(text: $planText)
                        .font(.system(.footnote, design: .monospaced))
                        .frame(minHeight: 190)
                } header: {
                    Text("Or Paste Plan Text")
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

    private func copyValue(_ value: String, field: String) {
        UIPasteboard.general.string = value
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        copiedField = field
        Task {
            try? await Task.sleep(for: .seconds(2))
            if copiedField == field {
                copiedField = nil
            }
        }
    }
}
