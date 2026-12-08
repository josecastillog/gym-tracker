import SwiftUI
import UIKit

enum AIAssistantOption: String, CaseIterable, Identifiable {
    case claude = "Claude"
    case chatGPT = "ChatGPT"
    case gemini = "Gemini"
    case grok = "Grok"
    case muse = "Muse"
    case other = "Other"

    var id: String { rawValue }

    var setupNote: String {
        switch self {
        case .claude:
            "Set up directly in the Claude app on your phone, at claude.ai, or in the Claude desktop app."
        case .chatGPT:
            "Set up in a browser at chatgpt.com. Once connected it also works in the ChatGPT app on your phone."
        case .gemini:
            "Set up in a browser at gemini.google.com. Custom apps are currently rolling out in the US in English on personal Google accounts with Keep Activity turned on."
        case .grok:
            "Set up in a browser at grok.com."
        case .muse:
            "Muse is Meta's assistant, available in the US for now. Set up directly from a Muse chat."
        case .other:
            "Works with any remote MCP client supporting OAuth 2.1 (Cursor, VS Code, Windsurf, Raycast, and more)."
        }
    }

    var privacyDisclosure: String {
        switch self {
        case .claude:
            "Claude is made by Anthropic. What it reads from PlainSets goes to Anthropic."
        case .chatGPT:
            "ChatGPT is made by OpenAI. What it reads from PlainSets goes to OpenAI."
        case .gemini:
            "Gemini is made by Google. What it reads from PlainSets goes to Google."
        case .grok:
            "Grok is made by xAI. What it reads from PlainSets goes to xAI."
        case .muse:
            "Muse is made by Meta. What it reads from PlainSets goes to Meta."
        case .other:
            "What your assistant reads from PlainSets is shared with that assistant's provider."
        }
    }

    var step1Title: String {
        switch self {
        case .claude: "Open Claude's connectors"
        case .chatGPT: "Open ChatGPT connectors"
        case .gemini: "Open Gemini in a browser"
        case .grok: "Open Grok's connectors"
        case .muse: "Open a Muse chat"
        case .other: "Open your client's MCP settings"
        }
    }

    var step1Detail: LocalizedStringKey {
        switch self {
        case .claude:
            "In the Claude app (or at **claude.ai**), go to **Settings → Connectors** (or **Customize → Connectors**)."
        case .chatGPT:
            "At **chatgpt.com**, open **Settings → Apps & Connectors** (or **Connectors**)."
        case .gemini:
            "In a browser at **gemini.google.com**, open **Settings**, then **Connected Apps**."
        case .grok:
            "In a browser, go to **grok.com/connectors**."
        case .muse:
            "Open **Muse** and start a new chat."
        case .other:
            "Open your assistant's **MCP Servers** or **Connectors** configuration."
        }
    }

    var step2Detail: LocalizedStringKey {
        switch self {
        case .claude:
            "Click **+**, then **Add custom connector**. Name it **PlainSets**, paste this address, and click **Add**."
        case .chatGPT:
            "Select **Create** (or **Add custom connector**). Name it **PlainSets**, paste this address as the MCP Server URL, and save."
        case .gemini:
            "Under Custom apps, click **Add a custom app**, paste this address, and click **Next**."
        case .grok:
            "Click **New Connector**, choose **Custom**, name it **PlainSets**, and paste this address."
        case .muse:
            "Copy and send this message in your Muse chat to register PlainSets."
        case .other:
            "Add a new remote **Streamable HTTP** MCP server with OAuth 2.1 enabled and paste this address."
        }
    }

    var step3Detail: LocalizedStringKey {
        switch self {
        case .claude:
            "Click **Connect**. Claude opens the PlainSets sign-in page. Sign in with the same account you use here, then approve."
        case .chatGPT:
            "ChatGPT opens the PlainSets sign-in page. Sign in with the same account you use here, then approve."
        case .gemini:
            "Gemini opens the PlainSets sign-in page. Sign in with the same account you use here, then approve."
        case .grok:
            "Grok opens the PlainSets sign-in page. Sign in with the same account you use here, then approve."
        case .muse:
            "Muse opens the PlainSets sign-in page. Sign in with the same account you use here, then approve."
        case .other:
            "Your client opens the PlainSets sign-in page. Sign in with the same account you use here, then approve."
        }
    }

    var step4Detail: LocalizedStringKey {
        switch self {
        case .claude:
            "Tap **+**, open **Connectors**, and switch **PlainSets** on."
        case .chatGPT:
            "In a new chat, open the **+** menu (or **Tools**) and enable **PlainSets**."
        case .gemini:
            "Type **@** and pick **PlainSets**, on the web or in the Gemini app on your phone."
        case .grok:
            "Ask about your training — Grok uses **PlainSets** whenever your question calls for it."
        case .muse:
            "Ask Muse to show your recent workouts or active split in **PlainSets**."
        case .other:
            "Ask your assistant about your workouts, progression, or split — PlainSets tools are ready to use."
        }
    }
}

struct ConnectAssistantView: View {
    @Environment(GymStore.self) private var store

    @State private var selectedAssistant: AIAssistantOption = .claude
    @State private var copiedAddress = false
    @State private var copiedPromptIndex: Int?

    private let columns = [
        GridItem(.flexible(), spacing: 8),
        GridItem(.flexible(), spacing: 8),
        GridItem(.flexible(), spacing: 8),
    ]

    private let examplePrompts: [String] = [
        "Build me a 4-day upper/lower split and import it into PlainSets.",
        "Review my recent workouts and tell me which exercises are ready to bump in weight.",
        "Show my estimated 1RM progression on Barbell Squat.",
        "Swap Seated Leg Curl for Romanian Deadlift on Day A in PlainSets.",
    ]

    private var mcpEndpoint: String {
        BackendConfigStore.mcpEndpointURLString
    }

    private var copyBoxText: String {
        if selectedAssistant == .muse {
            return "Add a custom MCP connector called PlainSets. Server URL: \(mcpEndpoint). It uses standard OAuth sign-in."
        }
        return mcpEndpoint
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                // Assistant Picker Grid
                VStack(alignment: .leading, spacing: 10) {
                    Text("Which assistant do you use?")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)

                    LazyVGrid(columns: columns, spacing: 8) {
                        ForEach(AIAssistantOption.allCases) { option in
                            let isSelected = option == selectedAssistant
                            Button {
                                withAnimation(.snappy(duration: 0.18)) {
                                    selectedAssistant = option
                                }
                            } label: {
                                Text(option.rawValue)
                                    .font(.subheadline.weight(.semibold))
                                    .frame(maxWidth: .infinity)
                                    .padding(.vertical, 11)
                                    .foregroundStyle(isSelected ? Color.black : Color.primary)
                                    .background(
                                        isSelected ? AppTheme.accent : AppTheme.surfaceElevated,
                                        in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }

                // Assistant Context & Privacy Disclosure
                VStack(alignment: .leading, spacing: 8) {
                    Text(selectedAssistant.setupNote)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)

                    Text(selectedAssistant.privacyDisclosure)
                        .font(.footnote)
                        .foregroundStyle(.secondary.opacity(0.85))
                }

                // Vertical Numbered Stepper
                VStack(alignment: .leading, spacing: 0) {
                    stepperRow(number: 1, isLast: false) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(selectedAssistant.step1Title)
                                .font(.headline)
                            Text(selectedAssistant.step1Detail)
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                        }
                    }

                    stepperRow(number: 2, isLast: false) {
                        VStack(alignment: .leading, spacing: 10) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Add PlainSets")
                                    .font(.headline)
                                Text(selectedAssistant.step2Detail)
                                    .font(.subheadline)
                                    .foregroundStyle(.secondary)
                            }

                            HStack(alignment: selectedAssistant == .muse ? .bottom : .center, spacing: 10) {
                                Text(copyBoxText)
                                    .font(.subheadline)
                                    .foregroundStyle(.primary)
                                    .lineLimit(selectedAssistant == .muse ? 4 : 1)
                                    .truncationMode(.middle)
                                Spacer(minLength: 4)
                                Button {
                                    copyAddress()
                                } label: {
                                    Text(copiedAddress ? "Copied" : "Copy")
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(AppTheme.accent)
                                        .padding(.horizontal, 12)
                                        .padding(.vertical, 6)
                                        .background(AppTheme.accentSoft, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                }
                                .buttonStyle(.plain)
                            }
                            .padding(.horizontal, 14)
                            .padding(.vertical, 12)
                            .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .stroke(AppTheme.hairline, lineWidth: 1)
                            )

                            Text("PlainSets' public address. It is the same for everyone and contains nothing private; access comes only from signing in.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }

                    stepperRow(number: 3, isLast: false) {
                        VStack(alignment: .leading, spacing: 10) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Sign in")
                                    .font(.headline)
                                Text(selectedAssistant.step3Detail)
                                    .font(.subheadline)
                                    .foregroundStyle(.secondary)
                            }

                            accountIdentityBanner
                        }
                    }

                    stepperRow(number: 4, isLast: true) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Use it in a chat")
                                .font(.headline)
                            Text(selectedAssistant.step4Detail)
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                        }
                    }
                }

                // Try Asking Section
                VStack(alignment: .leading, spacing: 10) {
                    Text("Try asking")
                        .font(.headline)
                    Text("Once connected, mention PlainSets so your assistant knows to check your log. Tap any prompt to copy it.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)

                    VStack(spacing: 8) {
                        ForEach(Array(examplePrompts.enumerated()), id: \.offset) { idx, prompt in
                            let isCopied = copiedPromptIndex == idx
                            Button {
                                copyPrompt(prompt, index: idx)
                            } label: {
                                HStack(alignment: .top, spacing: 10) {
                                    Text("\"\(prompt)\"")
                                        .font(.subheadline)
                                        .foregroundStyle(.primary)
                                        .multilineTextAlignment(.leading)
                                    Spacer(minLength: 4)
                                    Image(systemName: isCopied ? "checkmark.circle.fill" : "doc.on.doc")
                                        .font(.subheadline)
                                        .foregroundStyle(isCopied ? .green : AppTheme.accent)
                                }
                                .padding(14)
                                .background(AppTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .stroke(AppTheme.hairline, lineWidth: 1)
                                )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .padding(.top, 4)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 16)
        }
        .background(AppTheme.canvas)
        .navigationTitle("Connect an Assistant")
        .navigationBarTitleDisplayMode(.inline)
    }

    @ViewBuilder
    private var accountIdentityBanner: some View {
        HStack(spacing: 12) {
            Image(systemName: store.isBackendConfigured ? "person.crop.circle.fill" : "exclamationmark.circle.fill")
                .font(.title3)
                .foregroundStyle(AppTheme.accent)

            VStack(alignment: .leading, spacing: 2) {
                if store.isBackendConfigured {
                    Text("Signed in as \(store.connectedDisplayName ?? "PlainSets Account")")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                    if let email = store.connectedEmail, !email.isEmpty {
                        Text(email)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        Text("Use this same account when prompted")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                } else {
                    Text("Not signed in yet")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                    Text("Sign in under Settings first so your workouts sync to your assistant.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }

            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .background(AppTheme.accentSoft, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(AppTheme.accent.opacity(0.28), lineWidth: 1)
        )
    }

    private func stepperRow<Content: View>(
        number: Int,
        isLast: Bool,
        @ViewBuilder content: () -> Content
    ) -> some View {
        HStack(alignment: .top, spacing: 14) {
            VStack(spacing: 0) {
                Text("\(number)")
                    .font(.subheadline.weight(.bold))
                    .foregroundStyle(Color.black)
                    .frame(width: 28, height: 28)
                    .background(AppTheme.accent, in: Circle())

                if !isLast {
                    Rectangle()
                        .fill(AppTheme.hairline)
                        .frame(width: 1.5)
                        .frame(maxHeight: .infinity)
                        .padding(.vertical, 6)
                }
            }

            content()
                .padding(.bottom, isLast ? 4 : 24)
        }
    }

    private func copyAddress() {
        UIPasteboard.general.string = copyBoxText
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        copiedAddress = true
        Task {
            try? await Task.sleep(for: .seconds(2))
            copiedAddress = false
        }
    }

    private func copyPrompt(_ prompt: String, index: Int) {
        UIPasteboard.general.string = prompt
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        copiedPromptIndex = index
        Task {
            try? await Task.sleep(for: .seconds(2))
            if copiedPromptIndex == index {
                copiedPromptIndex = nil
            }
        }
    }
}
