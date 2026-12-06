import SwiftUI
import UIKit

struct SettingsSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(GymStore.self) private var store

    @State private var baseURLText: String = BackendConfigStore.baseURLString
    @State private var apiTokenText: String = BackendConfigStore.apiToken ?? ""
    @State private var mcpTokenText: String = BackendConfigStore.mcpToken ?? ""
    @State private var copiedField: String?
    @State private var statusBanner: String?
    @State private var isTesting = false

    private var mcpEndpoint: String {
        let trimmed = baseURLText
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let base = trimmed.isEmpty ? BackendConfigStore.defaultBaseURLString : trimmed
        return "\(base)/mcp"
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    HStack {
                        Label(connectionTitle, systemImage: connectionIcon)
                            .foregroundStyle(connectionColor)
                            .font(.subheadline.weight(.semibold))
                        Spacer()
                        if store.isSyncing || isTesting {
                            ProgressView()
                                .controlSize(.small)
                        }
                    }

                    if let lastSync = store.lastSyncedAt {
                        LabeledContent("Last synced") {
                            Text(lastSync, style: .relative)
                                .foregroundStyle(.secondary)
                        }
                    }

                    if !store.pendingSyncSessionIds.isEmpty {
                        LabeledContent("Pending offline sync") {
                            Text("\(store.pendingSyncSessionIds.count) workout\(store.pendingSyncSessionIds.count == 1 ? "" : "s")")
                                .foregroundStyle(AppTheme.accent)
                                .fontWeight(.semibold)
                        }
                    }

                    if let error = store.lastSyncError {
                        Text(error)
                            .font(.caption)
                            .foregroundStyle(.red)
                    } else if let statusBanner {
                        Text(statusBanner)
                            .font(.caption)
                            .foregroundStyle(.green)
                    }
                } header: {
                    Text("Sync Status")
                }

                Section {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("API Base URL")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        TextField("https://...", text: $baseURLText)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .keyboardType(.URL)
                            .font(.system(.footnote, design: .monospaced))
                    }

                    VStack(alignment: .leading, spacing: 4) {
                        Text("iOS API Bearer Token (`api` scope)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        SecureField("gt_live_...", text: $apiTokenText)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .font(.system(.footnote, design: .monospaced))
                    }

                    Button {
                        Task { await saveAndConnect() }
                    } label: {
                        HStack {
                            Spacer()
                            Text(isTesting ? "Connecting..." : "Save & Connect")
                                .fontWeight(.semibold)
                            Spacer()
                        }
                    }
                    .disabled(isTesting || apiTokenText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)

                    if store.isBackendConfigured {
                        Button {
                            Task {
                                statusBanner = nil
                                await store.refreshFromServer()
                                if store.lastSyncError == nil {
                                    statusBanner = "Synced with server."
                                }
                            }
                        } label: {
                            HStack {
                                Spacer()
                                Label("Sync Now", systemImage: "arrow.triangle.2.circlepath")
                                Spacer()
                            }
                        }
                        .disabled(store.isSyncing || isTesting)
                    }
                } header: {
                    Text("Backend Connection")
                } footer: {
                    Text("Tokens are stored encrypted in Apple Keychain. Workouts always save locally first and sync automatically when online.")
                }

                Section {
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text("MCP Endpoint")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            Text(mcpEndpoint)
                                .font(.system(.caption2, design: .monospaced))
                                .lineLimit(2)
                        }
                        Spacer()
                        Button {
                            copyValue(mcpEndpoint, field: "mcp-url")
                        } label: {
                            Label(copiedField == "mcp-url" ? "Copied" : "Copy", systemImage: copiedField == "mcp-url" ? "checkmark" : "doc.on.doc")
                                .font(.caption.weight(.semibold))
                        }
                        .buttonStyle(.bordered)
                        .tint(AppTheme.accent)
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        Text("MCP Bearer Token (`mcp` scope, optional)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        HStack(spacing: 8) {
                            SecureField("gt_live_...", text: $mcpTokenText)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .font(.system(.footnote, design: .monospaced))
                            if !mcpTokenText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                Button {
                                    KeychainStore.save(mcpTokenText, for: .mcpToken)
                                    copyValue(mcpTokenText.trimmingCharacters(in: .whitespacesAndNewlines), field: "mcp-token")
                                } label: {
                                    Image(systemName: copiedField == "mcp-token" ? "checkmark" : "doc.on.doc")
                                }
                                .buttonStyle(.bordered)
                                .tint(AppTheme.accent)
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 4) {
                        Text("AI Setup (PlainSets MCP)")
                            .font(.caption.weight(.semibold))
                        Text("1. Copy the MCP Endpoint URL above.")
                        Text("2. Add it as a remote MCP server in Gemini or any OAuth 2.1 MCP client.")
                        Text("3. Approve access with your MCP Bearer token to query logs or update plans.")
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.vertical, 2)
                } header: {
                    Text("Connect AI (MCP)")
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                        .fontWeight(.semibold)
                }
            }
        }
    }

    private var connectionTitle: String {
        if let user = store.connectedDisplayName {
            return "Connected · \(user)"
        }
        if store.isBackendConfigured {
            return "Configured (Offline)"
        }
        return "Local Sample Mode"
    }

    private var connectionIcon: String {
        if store.connectedDisplayName != nil {
            return "checkmark.icloud.fill"
        }
        if store.isBackendConfigured {
            return "icloud.slash"
        }
        return "iphone"
    }

    private var connectionColor: Color {
        if store.connectedDisplayName != nil {
            return .green
        }
        if store.isBackendConfigured {
            return AppTheme.accent
        }
        return .secondary
    }

    private func saveAndConnect() async {
        isTesting = true
        statusBanner = nil
        defer { isTesting = false }

        let ok = await store.saveAndTestConnection(
            baseURL: baseURLText,
            apiToken: apiTokenText,
            mcpToken: mcpTokenText
        )
        if ok {
            statusBanner = "Connected and synced with Azure API."
        }
    }

    private func copyValue(_ value: String, field: String) {
        UIPasteboard.general.string = value
        copiedField = field
        Task {
            try? await Task.sleep(for: .seconds(2))
            if copiedField == field {
                copiedField = nil
            }
        }
    }
}
