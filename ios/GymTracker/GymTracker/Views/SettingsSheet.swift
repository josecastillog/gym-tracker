import AuthenticationServices
import SwiftUI
import UIKit

struct SettingsSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Environment(GymStore.self) private var store

    @State private var copiedMCPURL = false
    @State private var statusBanner: String?
    @State private var authError: String?
    @State private var isSigningIn = false
    @State private var isSigningOut = false
    @State private var isDeletingAccount = false
    @State private var showingDeleteAccountConfirm = false
    @State private var providers = AuthProvidersDTO(
        googleEnabled: true,
        appleNativeEnabled: false,
        appleWebEnabled: false
    )
    @State private var authService = AuthSessionService()

    private var baseURL: URL {
        BackendConfigStore.baseURL ?? URL(string: BackendConfigStore.defaultBaseURLString)!
    }

    private var mcpEndpoint: String {
        BackendConfigStore.mcpEndpointURLString
    }

    private var appVersion: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "1.0"
    }

    private var isBusy: Bool {
        store.isSyncing || isSigningIn || isSigningOut || isDeletingAccount
    }

    private var avatarInitial: String {
        let name = (store.connectedDisplayName ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return name.first.map { String($0).uppercased() } ?? "P"
    }

    var body: some View {
        NavigationStack {
            List {
                accountSection
                connectAISection
                aboutSection

                if store.isBackendConfigured {
                    Section {
                        Button(role: .destructive) {
                            showingDeleteAccountConfirm = true
                        } label: {
                            HStack {
                                Spacer()
                                Text(isDeletingAccount ? "Deleting Account…" : "Delete Account")
                                    .font(.body.weight(.medium))
                                Spacer()
                            }
                        }
                        .disabled(isBusy)
                    } footer: {
                        Text("Permanently removes your account, workout plans, and training history from PlainSets.")
                    }
                }
            }
            .listStyle(.insetGrouped)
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
                Text("This permanently deletes your PlainSets account, workout plans, training history, and connected AI sessions. This cannot be undone.")
            }
            .task {
                await loadProviders()
            }
        }
    }

    // MARK: - Sections

    @ViewBuilder
    private var accountSection: some View {
        if store.isBackendConfigured {
            Section {
                HStack(spacing: 14) {
                    ZStack {
                        Circle()
                            .fill(AppTheme.accentSoft)
                            .frame(width: 44, height: 44)
                        Text(avatarInitial)
                            .font(.headline.weight(.semibold))
                            .foregroundStyle(AppTheme.accent)
                    }

                    VStack(alignment: .leading, spacing: 3) {
                        Text(store.connectedDisplayName ?? "PlainSets Account")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(.primary)

                        syncSubtitleView
                    }

                    Spacer()

                    Button {
                        Task { await syncNow() }
                    } label: {
                        if store.isSyncing {
                            ProgressView()
                                .controlSize(.small)
                        } else {
                            Image(systemName: "arrow.triangle.2.circlepath")
                                .font(.body.weight(.medium))
                                .foregroundStyle(AppTheme.accent)
                        }
                    }
                    .buttonStyle(.plain)
                    .disabled(isBusy)
                    .accessibilityLabel("Sync now")
                }
                .padding(.vertical, 4)

                if let error = authError ?? store.lastSyncError {
                    Label(error, systemImage: "exclamationmark.circle")
                        .font(.footnote)
                        .foregroundStyle(.red)
                } else if let statusBanner {
                    Label(statusBanner, systemImage: "checkmark.circle.fill")
                        .font(.footnote)
                        .foregroundStyle(.green)
                }

                Button(role: .destructive) {
                    Task { await signOut() }
                } label: {
                    HStack {
                        Spacer()
                        Text(isSigningOut ? "Signing Out…" : "Sign Out")
                            .font(.body.weight(.medium))
                        Spacer()
                    }
                }
                .disabled(isBusy)
            } header: {
                Text("Account")
            }
        } else {
            Section {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 12) {
                        ZStack {
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(AppTheme.accentSoft)
                                .frame(width: 42, height: 42)
                            Image(systemName: "icloud.fill")
                                .font(.title3.weight(.semibold))
                                .foregroundStyle(AppTheme.accent)
                        }

                        VStack(alignment: .leading, spacing: 2) {
                            Text("Sync & AI Backup")
                                .font(.headline)
                            Text("Back up workouts, sync across devices, and connect AI coaches.")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                    }

                    VStack(spacing: 10) {
                        if providers.appleNativeEnabled {
                            SignInWithAppleButton(.continue) { request in
                                request.requestedScopes = [.fullName, .email]
                            } onCompletion: { result in
                                Task { await handleAppleSignIn(result) }
                            }
                            .signInWithAppleButtonStyle(colorScheme == .dark ? .white : .black)
                            .frame(height: 48)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .disabled(isBusy)
                        }

                        if providers.googleEnabled {
                            Button {
                                Task { await signInWithGoogle() }
                            } label: {
                                HStack(spacing: 8) {
                                    if isSigningIn {
                                        ProgressView()
                                            .tint(colorScheme == .dark ? .black : .white)
                                    } else {
                                        Image(systemName: "globe")
                                            .font(.body.weight(.semibold))
                                        Text("Continue with Google")
                                            .font(.body.weight(.semibold))
                                    }
                                }
                                .frame(maxWidth: .infinity)
                                .frame(height: 48)
                                .foregroundStyle(colorScheme == .dark ? .black : .white)
                                .background(
                                    colorScheme == .dark ? Color.white : Color.black,
                                    in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                                )
                            }
                            .buttonStyle(.plain)
                            .disabled(isBusy)
                        }
                    }

                    if let error = authError ?? store.lastSyncError {
                        Label(error, systemImage: "exclamationmark.circle")
                            .font(.footnote)
                            .foregroundStyle(.red)
                    } else if let statusBanner {
                        Label(statusBanner, systemImage: "checkmark.circle.fill")
                            .font(.footnote)
                            .foregroundStyle(.green)
                    }
                }
                .padding(.vertical, 6)
            } header: {
                Text("Account")
            } footer: {
                Text("Workouts always save locally first and sync automatically when you're online.")
            }
        }
    }

    @ViewBuilder
    private var syncSubtitleView: some View {
        if store.isSyncing {
            Text("Syncing…")
                .font(.footnote)
                .foregroundStyle(.secondary)
        } else if store.pendingChangeCount > 0 {
            Text("\(store.pendingChangeCount) change\(store.pendingChangeCount == 1 ? "" : "s") waiting to sync")
                .font(.footnote)
                .foregroundStyle(AppTheme.accent)
        } else if let lastSync = store.lastSyncedAt {
            HStack(spacing: 4) {
                Text("Synced")
                Text(lastSync, style: .relative)
                Text("ago")
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
        } else if !store.isOnline {
            Text("Offline · saves locally")
                .font(.footnote)
                .foregroundStyle(.secondary)
        } else {
            Text("Connected")
                .font(.footnote)
                .foregroundStyle(.secondary)
        }
    }

    private var connectAISection: some View {
        Section {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("MCP Server URL")
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(.secondary)
                    Text(mcpEndpoint)
                        .font(.subheadline)
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }

                Spacer()

                Button {
                    copyMCPURL()
                } label: {
                    Label(
                        copiedMCPURL ? "Copied" : "Copy",
                        systemImage: copiedMCPURL ? "checkmark" : "doc.on.doc"
                    )
                    .font(.footnote.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .tint(AppTheme.accent)
            }
            .padding(.vertical, 2)

            VStack(alignment: .leading, spacing: 6) {
                Text("How to connect Gemini, Claude, or ChatGPT")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(.primary)
                Text("1. Copy the MCP Server URL above.")
                Text("2. Add it as an MCP server in your AI assistant.")
                Text("3. Sign in with your PlainSets account when prompted.")
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            .padding(.vertical, 2)
        } header: {
            Text("Connect AI (MCP)")
        }
    }

    private var aboutSection: some View {
        Section {
            if let privacyURL = URL(string: "https://plainsets.com/privacy") {
                Link(destination: privacyURL) {
                    Label("Privacy Policy", systemImage: "hand.raised")
                        .foregroundStyle(.primary)
                }
            }
            if let supportURL = URL(string: "https://plainsets.com/support") {
                Link(destination: supportURL) {
                    Label("Support & Help", systemImage: "questionmark.circle")
                        .foregroundStyle(.primary)
                }
            }
            LabeledContent("Version", value: appVersion)
                .foregroundStyle(.secondary)
        } header: {
            Text("About")
        }
    }

    // MARK: - Actions

    private func loadProviders() async {
        if let loaded = try? await GymAPIClient.fetchAuthProviders(baseURL: baseURL) {
            providers = loaded
        }
    }

    private func syncNow() async {
        authError = nil
        statusBanner = nil
        await store.refreshFromServer()
        if store.lastSyncError == nil {
            statusBanner = "Up to date."
        }
    }

    private func signInWithGoogle() async {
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
        isSigningOut = true
        authError = nil
        statusBanner = nil
        defer { isSigningOut = false }

        await store.signOut()
        statusBanner = "Signed out."
    }

    private func deleteAccount() async {
        isDeletingAccount = true
        authError = nil
        statusBanner = nil
        defer { isDeletingAccount = false }

        do {
            try await store.deleteAccount()
            statusBanner = "Account deleted."
        } catch {
            authError = error.localizedDescription
        }
    }

    private func copyMCPURL() {
        UIPasteboard.general.string = mcpEndpoint
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        copiedMCPURL = true
        Task {
            try? await Task.sleep(for: .seconds(2))
            copiedMCPURL = false
        }
    }
}
