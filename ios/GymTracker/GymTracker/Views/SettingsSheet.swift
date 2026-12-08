import AuthenticationServices
import SwiftUI
import UIKit

struct SettingsSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Environment(GymStore.self) private var store

    @State private var baseURLText: String = BackendConfigStore.baseURLString
    @State private var apiTokenText: String = BackendConfigStore.apiToken ?? ""
    @State private var mcpTokenText: String = BackendConfigStore.mcpToken ?? ""
    @State private var copiedField: String?
    @State private var statusBanner: String?
    @State private var authError: String?
    @State private var isTesting = false
    @State private var isSigningIn = false
    @State private var isDeletingAccount = false
    @State private var showingDeleteAccountConfirm = false
    @State private var providers = AuthProvidersDTO(
        googleEnabled: false,
        appleNativeEnabled: false,
        appleWebEnabled: false
    )
    @State private var showManualToken = false
    @State private var authService = AuthSessionService()

    private var resolvedBaseURL: URL? {
        let trimmed = baseURLText
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        return URL(string: trimmed.isEmpty ? BackendConfigStore.defaultBaseURLString : trimmed)
    }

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
                        if store.isSyncing || isTesting || isSigningIn || isDeletingAccount {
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

                    if store.pendingChangeCount > 0 {
                        LabeledContent("Pending offline sync") {
                            Text("\(store.pendingChangeCount) change\(store.pendingChangeCount == 1 ? "" : "s")")
                                .foregroundStyle(AppTheme.accent)
                                .fontWeight(.semibold)
                        }
                    }

                    if let error = authError ?? store.lastSyncError {
                        Text(error)
                            .font(.caption)
                            .foregroundStyle(.red)
                    } else if let statusBanner {
                        Text(statusBanner)
                            .font(.caption)
                            .foregroundStyle(.green)
                    }

                    if store.isBackendConfigured {
                        Button {
                            Task {
                                authError = nil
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
                        .disabled(store.isSyncing || isTesting || isSigningIn)
                    }
                } header: {
                    Text("Account & Sync")
                }

                Section {
                    if providers.googleEnabled {
                        Button {
                            Task { await signInWithGoogle() }
                        } label: {
                            HStack(spacing: 8) {
                                Spacer()
                                Image(systemName: "g.circle.fill")
                                Text(isSigningIn ? "Signing in..." : "Continue with Google")
                                    .fontWeight(.semibold)
                                Spacer()
                            }
                            .padding(.vertical, 4)
                        }
                        .disabled(isSigningIn || isTesting)
                    }

                    if providers.appleNativeEnabled {
                        SignInWithAppleButton(.continue) { request in
                            request.requestedScopes = [.fullName, .email]
                        } onCompletion: { result in
                            Task { await handleAppleSignIn(result) }
                        }
                        .signInWithAppleButtonStyle(colorScheme == .dark ? .white : .black)
                        .frame(height: 44)
                        .disabled(isSigningIn || isTesting)
                    }

                    if store.isBackendConfigured {
                        Button(role: .destructive) {
                            Task { await signOut() }
                        } label: {
                            HStack {
                                Spacer()
                                Text("Sign Out")
                                    .fontWeight(.medium)
                                Spacer()
                            }
                        }
                        .disabled(isSigningIn || isTesting || isDeletingAccount)

                        Button(role: .destructive) {
                            showingDeleteAccountConfirm = true
                        } label: {
                            HStack {
                                Spacer()
                                Text(isDeletingAccount ? "Deleting Account..." : "Delete Account")
                                    .font(.footnote.weight(.medium))
                                Spacer()
                            }
                        }
                        .disabled(isSigningIn || isTesting || isDeletingAccount)
                    }

                    DisclosureGroup("Personal Token & Server URL", isExpanded: $showManualToken) {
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
                        .disabled(isTesting || isSigningIn || apiTokenText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                } header: {
                    Text("Sign In")
                } footer: {
                    Text("Sessions and tokens are stored encrypted in Apple Keychain. Workouts always save locally first and sync automatically when online.")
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
                        Text("3. Sign in with your account (or personal MCP token) to authorize access.")
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.vertical, 2)
                } header: {
                    Text("Connect AI (MCP)")
                }

                Section {
                    if let privacyURL = URL(string: "https://plainsets.com/privacy") {
                        Link(destination: privacyURL) {
                            Label("Privacy Policy", systemImage: "hand.raised")
                        }
                    }
                    if let supportURL = URL(string: "https://plainsets.com/support") {
                        Link(destination: supportURL) {
                            Label("Support & Help", systemImage: "questionmark.circle")
                        }
                    }
                } header: {
                    Text("About & Legal")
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
            .alert("Delete Account Permanently?", isPresented: $showingDeleteAccountConfirm) {
                Button("Delete Account", role: .destructive) {
                    Task { await deleteAccount() }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("This permanently deletes your PlainSets account, workout plans, training history, and connected AI tokens. This action cannot be undone.")
            }
            .task {
                await loadProviders()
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

    private func loadProviders() async {
        guard let url = resolvedBaseURL else {
            showManualToken = true
            return
        }
        if let loaded = try? await GymAPIClient.fetchAuthProviders(baseURL: url) {
            providers = loaded
            showManualToken = !loaded.googleEnabled && !loaded.appleNativeEnabled
        } else {
            showManualToken = true
        }
    }

    private func signInWithGoogle() async {
        guard let baseURL = resolvedBaseURL else {
            authError = AuthFlowError.invalidBaseURL.localizedDescription
            return
        }
        isSigningIn = true
        authError = nil
        statusBanner = nil
        defer { isSigningIn = false }

        do {
            let deviceName = UIDevice.current.name
            let code = try await authService.startGoogleSignIn(baseURL: baseURL, deviceName: deviceName)
            let session = try await GymAPIClient.exchangeMobileAuthCode(
                baseURL: baseURL,
                code: code,
                deviceName: deviceName
            )
            apiTokenText = session.token
            let ok = await store.completeOAuthSignIn(
                baseURL: baseURL.absoluteString,
                token: session.token,
                displayName: session.user.displayName
            )
            if ok {
                statusBanner = "Signed in as \(session.user.displayName)."
            }
        } catch let error as AuthFlowError {
            if case .cancelled = error { return }
            authError = error.localizedDescription
        } catch {
            authError = error.localizedDescription
        }
    }

    private func handleAppleSignIn(_ result: Result<ASAuthorization, any Error>) async {
        guard let baseURL = resolvedBaseURL else {
            authError = AuthFlowError.invalidBaseURL.localizedDescription
            return
        }
        isSigningIn = true
        authError = nil
        statusBanner = nil
        defer { isSigningIn = false }

        do {
            let authorization = try result.get()
            let (identityToken, displayName) = try AuthSessionService.extractAppleIdentity(from: authorization)
            let session = try await GymAPIClient.authenticateWithApple(
                baseURL: baseURL,
                identityToken: identityToken,
                displayName: displayName,
                deviceName: UIDevice.current.name
            )
            apiTokenText = session.token
            let ok = await store.completeOAuthSignIn(
                baseURL: baseURL.absoluteString,
                token: session.token,
                displayName: session.user.displayName
            )
            if ok {
                statusBanner = "Signed in as \(session.user.displayName)."
            }
        } catch {
            let nsError = error as NSError
            if nsError.domain == ASAuthorizationError.errorDomain,
               nsError.code == ASAuthorizationError.canceled.rawValue
            {
                return
            }
            authError = error.localizedDescription
        }
    }

    private func signOut() async {
        isTesting = true
        authError = nil
        statusBanner = nil
        defer { isTesting = false }

        await store.signOut()
        apiTokenText = ""
        statusBanner = "Signed out."
    }

    private func deleteAccount() async {
        isDeletingAccount = true
        authError = nil
        statusBanner = nil
        defer { isDeletingAccount = false }

        do {
            try await store.deleteAccount()
            apiTokenText = ""
            mcpTokenText = ""
            statusBanner = "Account and all associated data deleted."
        } catch {
            authError = error.localizedDescription
        }
    }

    private func saveAndConnect() async {
        isTesting = true
        authError = nil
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
