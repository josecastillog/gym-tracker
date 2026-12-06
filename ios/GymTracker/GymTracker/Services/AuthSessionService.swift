import AuthenticationServices
import Foundation
import UIKit

enum AuthFlowError: LocalizedError, Sendable {
    case invalidBaseURL
    case cancelled
    case missingCallbackCode
    case missingAppleIdentityToken
    case failed(String)

    var errorDescription: String? {
        switch self {
        case .invalidBaseURL:
            "Invalid server URL."
        case .cancelled:
            "Sign-in was cancelled."
        case .missingCallbackCode:
            "Sign-in completed without an authorization code."
        case .missingAppleIdentityToken:
            "Apple did not return an identity token."
        case let .failed(message):
            message
        }
    }
}

@MainActor
final class AuthSessionService: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var activeSession: ASWebAuthenticationSession?

    nonisolated func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        MainActor.assumeIsolated {
            let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            if let keyWindow = scenes.flatMap(\.windows).first(where: \.isKeyWindow) {
                return keyWindow
            }
            if let firstWindow = scenes.flatMap(\.windows).first {
                return firstWindow
            }
            return ASPresentationAnchor()
        }
    }

    func startGoogleSignIn(baseURL: URL, deviceName: String) async throws -> String {
        guard var components = URLComponents(
            url: baseURL.appendingPathComponent("auth/mobile/google/start"),
            resolvingAgainstBaseURL: false
        ) else {
            throw AuthFlowError.invalidBaseURL
        }

        components.queryItems = [
            URLQueryItem(name: "redirect_uri", value: "plainsets://auth/callback"),
            URLQueryItem(name: "device_name", value: deviceName),
        ]

        guard let startURL = components.url else {
            throw AuthFlowError.invalidBaseURL
        }

        defer { activeSession = nil }

        let callbackURL: URL = try await withCheckedThrowingContinuation { continuation in
            let session = ASWebAuthenticationSession(
                url: startURL,
                callbackURLScheme: "plainsets"
            ) { url, error in
                if let error {
                    let nsError = error as NSError
                    if nsError.domain == ASWebAuthenticationSessionErrorDomain,
                       nsError.code == ASWebAuthenticationSessionError.canceledLogin.rawValue
                    {
                        continuation.resume(throwing: AuthFlowError.cancelled)
                    } else {
                        continuation.resume(throwing: AuthFlowError.failed(error.localizedDescription))
                    }
                    return
                }
                guard let url else {
                    continuation.resume(throwing: AuthFlowError.missingCallbackCode)
                    return
                }
                continuation.resume(returning: url)
            }
            session.presentationContextProvider = self
            session.prefersEphemeralWebBrowserSession = false
            self.activeSession = session
            if !session.start() {
                self.activeSession = nil
                continuation.resume(throwing: AuthFlowError.failed("Unable to start sign-in session."))
            }
        }

        guard let callbackComponents = URLComponents(url: callbackURL, resolvingAgainstBaseURL: false),
              let code = callbackComponents.queryItems?.first(where: { $0.name == "code" })?.value,
              !code.isEmpty
        else {
            throw AuthFlowError.missingCallbackCode
        }

        return code
    }

    static func extractAppleIdentity(from authorization: ASAuthorization) throws -> (identityToken: String, displayName: String?) {
        guard let credential = authorization.credential as? ASAuthorizationAppleIDCredential,
              let tokenData = credential.identityToken,
              let tokenString = String(data: tokenData, encoding: .utf8),
              !tokenString.isEmpty
        else {
            throw AuthFlowError.missingAppleIdentityToken
        }

        let nameParts = [credential.fullName?.givenName, credential.fullName?.familyName]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        let displayName = nameParts.isEmpty ? nil : nameParts.joined(separator: " ")

        return (tokenString, displayName)
    }
}
