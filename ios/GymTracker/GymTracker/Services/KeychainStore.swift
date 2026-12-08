import Foundation
import Security

enum KeychainStore {
    private static let service = "com.personal.BonsaiGymTracker"

    enum Key: String {
        case apiToken = "api_bearer_token"
        case mcpToken = "mcp_bearer_token"
    }

    static func save(_ value: String, for key: Key) {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8) else {
            delete(key)
            return
        }

        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key.rawValue,
        ]

        SecItemDelete(query as CFDictionary)

        var attributes = query
        attributes[kSecValueData as String] = data
        attributes[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(attributes as CFDictionary, nil)
    }

    static func read(_ key: Key) -> String? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key.rawValue,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]

        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        guard status == errSecSuccess,
              let data = result as? Data,
              let string = String(data: data, encoding: .utf8),
              !string.isEmpty
        else {
            return nil
        }
        return string
    }

    static func delete(_ key: Key) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key.rawValue,
        ]
        SecItemDelete(query as CFDictionary)
    }
}

enum BackendConfigStore {
    static let defaultBaseURLString = "https://api.plainsets.com"
    private static let legacyAzureBaseURLString = "https://gym-tracker-api.wittystone-b68641f1.westus2.azurecontainerapps.io"
    private static let baseURLKey = "gym_tracker_api_base_url"

    static var baseURLString: String {
        get {
            let stored = UserDefaults.standard.string(forKey: baseURLKey)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if let stored, !stored.isEmpty {
                if stored == legacyAzureBaseURLString {
                    UserDefaults.standard.set(defaultBaseURLString, forKey: baseURLKey)
                    return defaultBaseURLString
                }
                return stored
            }
            return defaultBaseURLString
        }
        set {
            let trimmed = newValue
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            UserDefaults.standard.set(trimmed.isEmpty ? defaultBaseURLString : trimmed, forKey: baseURLKey)
        }
    }

    static var baseURL: URL? {
        URL(string: baseURLString)
    }

    static var mcpEndpointURLString: String {
        if baseURLString == defaultBaseURLString {
            return "https://plainsets.com/mcp"
        }
        return "\(baseURLString)/mcp"
    }

    static var apiToken: String? {
        KeychainStore.read(.apiToken)
    }

    static var mcpToken: String? {
        KeychainStore.read(.mcpToken)
    }

    static var isConfigured: Bool {
        baseURL != nil && apiToken != nil
    }
}
