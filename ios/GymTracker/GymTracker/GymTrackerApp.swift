import SwiftUI

@main
struct GymTrackerApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @AppStorage(AppAppearance.storageKey) private var appearanceRaw = AppAppearance.system.rawValue
    @State private var store: GymStore
    private let initialTab: AppTab

    init() {
        let args = ProcessInfo.processInfo.arguments
        let gymStore = GymStore()

        if args.contains("-startDayA"), let dayA = gymStore.activePlan?.days.first {
            gymStore.startSession(for: dayA)
            if args.contains("-completeFirstSet"),
               let block = gymStore.activeSession?.blocks.first,
               let firstSet = block.sets.first {
                gymStore.updateSet(blockId: block.id, setId: firstSet.id, rir: .some(0.5), isCompleted: true)
            }
        }

        if let tabIdx = args.firstIndex(of: "-tab"), args.indices.contains(tabIdx + 1) {
            switch args[tabIdx + 1].lowercased() {
            case "workout": initialTab = .workout
            case "history": initialTab = .history
            default: initialTab = .plan
            }
        } else {
            initialTab = .plan
        }

        _store = State(initialValue: gymStore)
    }

    var body: some Scene {
        WindowGroup {
            ContentView(initialTab: initialTab)
                .environment(store)
                .tint(AppTheme.accent)
                .preferredColorScheme((AppAppearance(rawValue: appearanceRaw) ?? .system).colorScheme)
                .task {
                    await store.refreshFromServer()
                }
                .onChange(of: scenePhase) { _, newPhase in
                    if newPhase == .active {
                        Task { await store.refreshFromServer() }
                    }
                }
        }
    }
}
