import Foundation

enum GymAPIError: LocalizedError, Sendable {
    case invalidURL
    case unauthorized
    case forbidden
    case serverError(statusCode: Int, message: String)
    case decodingError(String)
    case network(String)

    var errorDescription: String? {
        switch self {
        case .invalidURL:
            "Invalid API base URL."
        case .unauthorized:
            "Unauthorized — check your iOS API Bearer token in Settings."
        case .forbidden:
            "Forbidden — make sure you pasted the iOS (`api` scope) token, not the MCP token."
        case let .serverError(statusCode, message):
            "Server error (\(statusCode)): \(message)"
        case let .decodingError(detail):
            "Response decode error: \(detail)"
        case let .network(detail):
            detail
        }
    }
}

struct GymAPIClient: Sendable {
    let baseURL: URL
    let apiToken: String

    init(baseURL: URL, apiToken: String) {
        self.baseURL = baseURL
        self.apiToken = apiToken
    }

    // MARK: - Endpoints

    func fetchMe() async throws -> MeResponseDTO {
        try await request(path: "/api/v1/me", method: "GET")
    }

    func fetchActivePlan() async throws -> WorkoutPlanDTO? {
        let response: ActivePlanResponseDTO = try await request(path: "/api/v1/plan", method: "GET")
        return response.plan
    }

    func fetchPlans() async throws -> [WorkoutPlanDTO] {
        let response: PlansResponseDTO = try await request(path: "/api/v1/plans", method: "GET")
        return response.plans
    }

    func activatePlan(planId: UUID) async throws -> WorkoutPlanDTO? {
        let response: ActivePlanResponseDTO = try await request(
            path: "/api/v1/plans/\(planId.uuidString.lowercased())/activate",
            method: "POST"
        )
        return response.plan
    }

    func deletePlan(planId: UUID) async throws {
        try await sendNoContent(
            path: "/api/v1/plans/\(planId.uuidString.lowercased())",
            method: "DELETE"
        )
    }

    func importPlan(text: String) async throws -> WorkoutPlanDTO? {
        let body = ImportPlanRequestDTO(text: text)
        let response: ActivePlanResponseDTO = try await request(
            path: "/api/v1/plans/import",
            method: "POST",
            body: body
        )
        return response.plan
    }

    func addExerciseToPlanDay(
        dayId: UUID,
        exerciseName: String,
        targetSets: Int,
        targetRepMin: Int,
        targetRepMax: Int
    ) async throws -> PlanDayDTO {
        let body = AddPlanDayExerciseRequestDTO(
            exerciseName: exerciseName,
            targetSets: targetSets,
            targetRepMin: targetRepMin,
            targetRepMax: targetRepMax,
            targetRir: nil,
            notes: nil
        )
        let response: PlanDayResponseDTO = try await request(
            path: "/api/v1/plans/days/\(dayId.uuidString.lowercased())/exercises",
            method: "POST",
            body: body
        )
        return response.day
    }

    func replacePlanDayExercise(
        dayId: UUID,
        prescribedId: UUID,
        newExerciseName: String
    ) async throws -> PlanDayDTO {
        let body = ReplacePlanDayExerciseRequestDTO(exerciseName: newExerciseName)
        let response: PlanDayResponseDTO = try await request(
            path: "/api/v1/plans/days/\(dayId.uuidString.lowercased())/exercises/\(prescribedId.uuidString.lowercased())",
            method: "PATCH",
            body: body
        )
        return response.day
    }

    func deletePlanDay(dayId: UUID) async throws {
        try await sendNoContent(
            path: "/api/v1/plans/days/\(dayId.uuidString.lowercased())",
            method: "DELETE"
        )
    }

    func fetchExercises() async throws -> [ExerciseDTO] {
        let response: ExercisesResponseDTO = try await request(path: "/api/v1/exercises", method: "GET")
        return response.exercises
    }

    func fetchSessions(limit: Int = 50) async throws -> [WorkoutSessionDTO] {
        let response: SessionsResponseDTO = try await request(
            path: "/api/v1/sessions?limit=\(limit)",
            method: "GET"
        )
        return response.sessions
    }

    func syncSessions(_ sessions: [SyncSessionDTO]) async throws -> SyncSessionsResultDTO {
        let body = SyncSessionsRequestDTO(sessions: sessions)
        return try await request(
            path: "/api/v1/sessions/sync",
            method: "POST",
            body: body
        )
    }

    func deleteSession(sessionId: UUID) async throws {
        try await sendNoContent(
            path: "/api/v1/sessions/\(sessionId.uuidString.lowercased())",
            method: "DELETE"
        )
    }

    func logout() async throws {
        try await sendNoContent(
            path: "/api/v1/auth/logout",
            method: "POST"
        )
    }

    func deleteAccount() async throws {
        try await sendNoContent(
            path: "/api/v1/account",
            method: "DELETE"
        )
    }

    // MARK: - Public OIDC / Sign-In Endpoints

    static func fetchAuthProviders(baseURL: URL) async throws -> AuthProvidersDTO {
        guard let url = URL(string: "/auth/providers", relativeTo: baseURL)?.absoluteURL else {
            throw GymAPIError.invalidURL
        }
        var req = URLRequest(url: url)
        req.httpMethod = "GET"
        req.timeoutInterval = 15
        req.setValue("application/json", forHTTPHeaderField: "Accept")

        let (data, httpResponse) = try await executeStaticWithRetry(urlRequest: req, allowRetry: true)
        guard (200 ..< 300).contains(httpResponse.statusCode) else {
            throw GymAPIError.serverError(statusCode: httpResponse.statusCode, message: "Could not load sign-in providers.")
        }
        return try makeDecoder().decode(AuthProvidersDTO.self, from: data)
    }

    static func exchangeMobileAuthCode(
        baseURL: URL,
        code: String,
        deviceName: String
    ) async throws -> AuthSessionResponseDTO {
        struct ExchangeBody: Encodable {
            let code: String
            let deviceName: String
        }
        return try await postPublicJSON(
            baseURL: baseURL,
            path: "/auth/exchange",
            body: ExchangeBody(code: code, deviceName: deviceName)
        )
    }

    static func authenticateWithApple(
        baseURL: URL,
        identityToken: String,
        displayName: String?,
        deviceName: String
    ) async throws -> AuthSessionResponseDTO {
        struct AppleBody: Encodable {
            let identityToken: String
            let displayName: String?
            let deviceName: String
        }
        return try await postPublicJSON(
            baseURL: baseURL,
            path: "/auth/apple",
            body: AppleBody(
                identityToken: identityToken,
                displayName: displayName,
                deviceName: deviceName
            )
        )
    }

    private static func postPublicJSON<Body: Encodable, Response: Decodable>(
        baseURL: URL,
        path: String,
        body: Body
    ) async throws -> Response {
        guard let url = URL(string: path, relativeTo: baseURL)?.absoluteURL else {
            throw GymAPIError.invalidURL
        }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.timeoutInterval = 30
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = try makeEncoder().encode(body)

        let (data, httpResponse) = try await executeStaticWithRetry(urlRequest: req, allowRetry: false)
        switch httpResponse.statusCode {
        case 200 ..< 300:
            do {
                return try makeDecoder().decode(Response.self, from: data)
            } catch {
                throw GymAPIError.decodingError(error.localizedDescription)
            }
        case 401:
            throw GymAPIError.unauthorized
        default:
            let serverMsg = (try? makeDecoder().decode(APIErrorEnvelopeDTO.self, from: data))?.error.message
                ?? String(data: data, encoding: .utf8)
                ?? "HTTP \(httpResponse.statusCode)"
            throw GymAPIError.serverError(statusCode: httpResponse.statusCode, message: serverMsg)
        }
    }

    private static func executeStaticWithRetry(
        urlRequest: URLRequest,
        allowRetry: Bool
    ) async throws -> (Data, HTTPURLResponse) {
        var attempt = 0
        while true {
            attempt += 1
            do {
                let (rawData, response) = try await URLSession.shared.data(for: urlRequest)
                guard let cast = response as? HTTPURLResponse else {
                    throw GymAPIError.network("Unexpected non-HTTP response.")
                }
                if allowRetry && attempt == 1 && (cast.statusCode == 502 || cast.statusCode == 503 || cast.statusCode == 504) {
                    try? await Task.sleep(for: .milliseconds(1500))
                    continue
                }
                return (rawData, cast)
            } catch let error as GymAPIError {
                throw error
            } catch let urlError as URLError {
                let isTransient = urlError.code == .timedOut
                    || urlError.code == .networkConnectionLost
                    || urlError.code == .cannotConnectToHost
                if allowRetry && attempt == 1 && isTransient {
                    try? await Task.sleep(for: .milliseconds(1500))
                    continue
                }
                throw GymAPIError.network(urlError.localizedDescription)
            } catch {
                throw GymAPIError.network(error.localizedDescription)
            }
        }
    }

    // MARK: - HTTP Core

    private func request<Response: Decodable>(
        path: String,
        method: String
    ) async throws -> Response {
        try await sendRequest(path: path, method: method, bodyData: nil)
    }

    private func request<Body: Encodable, Response: Decodable>(
        path: String,
        method: String,
        body: Body
    ) async throws -> Response {
        let data = try Self.makeEncoder().encode(body)
        return try await sendRequest(path: path, method: method, bodyData: data)
    }

    private func sendRequest<Response: Decodable>(
        path: String,
        method: String,
        bodyData: Data?
    ) async throws -> Response {
        let cleanBase = baseURL.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let url = URL(string: "\(cleanBase)\(path)") else {
            throw GymAPIError.invalidURL
        }

        var urlRequest = URLRequest(url: url)
        urlRequest.httpMethod = method
        urlRequest.timeoutInterval = 35
        urlRequest.setValue("Bearer \(apiToken)", forHTTPHeaderField: "Authorization")
        urlRequest.setValue("application/json", forHTTPHeaderField: "Accept")
        if let bodyData {
            urlRequest.httpBody = bodyData
            urlRequest.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }

        let (data, httpResponse) = try await executeWithColdStartRetry(
            urlRequest: urlRequest,
            allowRetry: method != "POST" || path == "/api/v1/sessions/sync"
        )

        switch httpResponse.statusCode {
        case 200 ..< 300:
            do {
                return try Self.makeDecoder().decode(Response.self, from: data)
            } catch {
                throw GymAPIError.decodingError(error.localizedDescription)
            }
        case 401:
            throw GymAPIError.unauthorized
        case 403:
            throw GymAPIError.forbidden
        default:
            let message = (try? JSONDecoder().decode(APIErrorEnvelopeDTO.self, from: data).error.message)
                ?? HTTPURLResponse.localizedString(forStatusCode: httpResponse.statusCode)
            throw GymAPIError.serverError(statusCode: httpResponse.statusCode, message: message)
        }
    }

    private func sendNoContent(path: String, method: String) async throws {
        let cleanBase = baseURL.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let url = URL(string: "\(cleanBase)\(path)") else {
            throw GymAPIError.invalidURL
        }

        var urlRequest = URLRequest(url: url)
        urlRequest.httpMethod = method
        urlRequest.timeoutInterval = 35
        urlRequest.setValue("Bearer \(apiToken)", forHTTPHeaderField: "Authorization")
        urlRequest.setValue("application/json", forHTTPHeaderField: "Accept")

        let (data, httpResponse) = try await executeWithColdStartRetry(
            urlRequest: urlRequest,
            allowRetry: method != "POST" || path == "/api/v1/sessions/sync"
        )

        switch httpResponse.statusCode {
        case 200 ..< 300, 404:
            return
        case 401:
            throw GymAPIError.unauthorized
        case 403:
            throw GymAPIError.forbidden
        default:
            let message = (try? JSONDecoder().decode(APIErrorEnvelopeDTO.self, from: data).error.message)
                ?? HTTPURLResponse.localizedString(forStatusCode: httpResponse.statusCode)
            throw GymAPIError.serverError(statusCode: httpResponse.statusCode, message: message)
        }
    }

    /// Retries once after 1.5s on transient wakeup errors (502/503/504 or timeout/connection drop)
    /// so Azure Container Apps scale-from-zero cold starts feel seamless.
    private func executeWithColdStartRetry(
        urlRequest: URLRequest,
        allowRetry: Bool
    ) async throws -> (Data, HTTPURLResponse) {
        var attempt = 0
        while true {
            attempt += 1
            do {
                let (rawData, response) = try await URLSession.shared.data(for: urlRequest)
                guard let cast = response as? HTTPURLResponse else {
                    throw GymAPIError.network("Unexpected non-HTTP response.")
                }
                if allowRetry && attempt == 1 && (cast.statusCode == 502 || cast.statusCode == 503 || cast.statusCode == 504) {
                    try? await Task.sleep(for: .milliseconds(1500))
                    continue
                }
                return (rawData, cast)
            } catch let error as GymAPIError {
                throw error
            } catch let urlError as URLError {
                let isTransient = urlError.code == .timedOut
                    || urlError.code == .networkConnectionLost
                    || urlError.code == .cannotConnectToHost
                if allowRetry && attempt == 1 && isTransient {
                    try? await Task.sleep(for: .milliseconds(1500))
                    continue
                }
                throw GymAPIError.network(urlError.localizedDescription)
            } catch {
                throw GymAPIError.network(error.localizedDescription)
            }
        }
    }

    private static func makeEncoder() -> JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }

    private static func makeDecoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            let container = try decoder.singleValueContainer()
            let raw = try container.decode(String.self)

            if let date = try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(raw) {
                return date
            }
            if let date = try? Date.ISO8601FormatStyle(includingFractionalSeconds: false).parse(raw) {
                return date
            }

            // Fallback for >6 fractional second digits (Rust chrono emits 9-digit nanoseconds)
            if let dotIndex = raw.firstIndex(of: "."),
               let tzIndex = raw[dotIndex...].firstIndex(where: { $0 == "Z" || $0 == "+" || $0 == "-" })
            {
                let fracStart = raw.index(after: dotIndex)
                let frac = raw[fracStart ..< tzIndex]
                let truncated = String(raw[..<fracStart]) + String(frac.prefix(6)) + String(raw[tzIndex...])
                if let date = try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(truncated) {
                    return date
                }
            }

            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unrecognized ISO-8601 date: \(raw)"
            )
        }
        return decoder
    }
}

// MARK: - Wire DTOs (1-to-1 with Rust `backend/src/api/dto.rs`)

private struct APIErrorEnvelopeDTO: Decodable, Sendable {
    struct Body: Decodable, Sendable {
        let code: String
        let message: String
    }

    let error: Body
}

struct MeResponseDTO: Decodable, Sendable {
    let userId: UUID
    let displayName: String
    let email: String?
    let scopes: [String]
    let serverTime: Date
}

struct ActivePlanResponseDTO: Decodable, Sendable {
    let plan: WorkoutPlanDTO?
}

struct PlansResponseDTO: Decodable, Sendable {
    let plans: [WorkoutPlanDTO]
}

struct PlanDayResponseDTO: Decodable, Sendable {
    let day: PlanDayDTO
}

struct ExercisesResponseDTO: Decodable, Sendable {
    let exercises: [ExerciseDTO]
}

struct SessionsResponseDTO: Decodable, Sendable {
    let sessions: [WorkoutSessionDTO]
}

struct ExerciseDTO: Decodable, Sendable {
    let id: UUID
    let ownerUserId: UUID?
    let name: String
    let muscleGroup: String
    let equipment: String?
    let defaultUnit: WeightUnit
    let notes: String?

    func toDomain() -> Exercise {
        Exercise(
            id: id,
            name: name,
            muscleGroup: muscleGroup,
            equipment: equipment ?? "Custom",
            defaultUnit: defaultUnit
        )
    }
}

struct PrescribedExerciseDTO: Decodable, Sendable {
    let id: UUID
    let exercise: ExerciseDTO
    let sortOrder: Int
    let targetSets: Int
    let targetRepMin: Int
    let targetRepMax: Int
    let targetRir: Double?
    let notes: String?

    func toDomain() -> PrescribedExercise {
        PrescribedExercise(
            id: id,
            exercise: exercise.toDomain(),
            sortOrder: sortOrder,
            targetSets: targetSets,
            targetRepMin: targetRepMin,
            targetRepMax: targetRepMax,
            targetRir: targetRir
        )
    }
}

struct PlanDayDTO: Decodable, Sendable {
    let id: UUID
    let planId: UUID
    let name: String
    let dayOrder: Int
    let focusSubtitle: String?
    let notes: String?
    let exercises: [PrescribedExerciseDTO]

    func toDomain() -> PlanDay {
        let domainExercises = exercises.map { $0.toDomain() }.sorted { $0.sortOrder < $1.sortOrder }
        let fallbackSubtitle = domainExercises.prefix(3).map(\.exercise.name).joined(separator: " · ")
        return PlanDay(
            id: id,
            name: name,
            dayOrder: dayOrder,
            focusSubtitle: focusSubtitle ?? fallbackSubtitle,
            exercises: domainExercises
        )
    }
}

struct WorkoutPlanDTO: Decodable, Sendable {
    let id: UUID
    let userId: UUID
    let name: String
    let description: String?
    let isActive: Bool
    let days: [PlanDayDTO]

    func toDomain() -> WorkoutPlan {
        WorkoutPlan(
            id: id,
            name: name,
            description: description ?? "",
            isActive: isActive,
            days: days.map { $0.toDomain() }.sorted { $0.dayOrder < $1.dayOrder }
        )
    }
}

struct SetEntryDTO: Decodable, Sendable {
    let id: UUID
    let sessionId: UUID
    let exerciseId: UUID
    let exerciseName: String
    let planDayExerciseId: UUID?
    let setNumber: Int
    let weight: Double
    let unit: WeightUnit
    let reps: Int
    let rir: Double?
    let isWarmup: Bool
    let notes: String?
    let loggedAt: Date
}

struct WorkoutSessionDTO: Decodable, Sendable {
    let id: UUID
    let userId: UUID
    let planDayId: UUID?
    let title: String
    let startedAt: Date
    let completedAt: Date?
    let bodyweight: Double?
    let bodyweightUnit: WeightUnit
    let notes: String?
    let sets: [SetEntryDTO]

    func toDomain(
        exercisesById: [UUID: Exercise],
        prescriptionsById: [UUID: PrescribedExercise]
    ) -> WorkoutSession {
        var orderedExerciseIds: [UUID] = []
        var groupedSets: [UUID: [SetEntryDTO]] = [:]

        for entry in sets {
            if groupedSets[entry.exerciseId] == nil {
                orderedExerciseIds.append(entry.exerciseId)
            }
            groupedSets[entry.exerciseId, default: []].append(entry)
        }

        let blocks: [SessionExerciseBlock] = orderedExerciseIds.compactMap { exId in
            guard let entries = groupedSets[exId], let first = entries.first else { return nil }
            let exercise = exercisesById[exId] ?? Exercise(
                id: exId,
                name: first.exerciseName,
                muscleGroup: "Custom",
                equipment: "Custom",
                defaultUnit: first.unit
            )
            let rx = first.planDayExerciseId.flatMap { prescriptionsById[$0] }
            let logged = entries
                .sorted { $0.setNumber < $1.setNumber }
                .map { set in
                    LoggedSet(
                        id: set.id,
                        setNumber: set.setNumber,
                        weight: set.weight,
                        unit: set.unit,
                        reps: set.reps,
                        rir: set.rir,
                        isWarmup: set.isWarmup,
                        isCompleted: set.reps > 0
                    )
                }
            return SessionExerciseBlock(exercise: exercise, prescription: rx, sets: logged)
        }

        return WorkoutSession(
            id: id,
            planDayId: planDayId,
            title: title,
            startedAt: startedAt,
            completedAt: completedAt,
            notes: notes ?? "",
            blocks: blocks
        )
    }
}

struct ImportPlanRequestDTO: Encodable, Sendable {
    let text: String
}

struct AddPlanDayExerciseRequestDTO: Encodable, Sendable {
    let exerciseName: String
    let targetSets: Int
    let targetRepMin: Int
    let targetRepMax: Int
    let targetRir: Double?
    let notes: String?
}

struct ReplacePlanDayExerciseRequestDTO: Encodable, Sendable {
    let exerciseName: String
}

struct SyncSetDTO: Encodable, Sendable {
    let id: UUID
    let exerciseId: UUID?
    let exerciseName: String
    let planDayExerciseId: UUID?
    let setNumber: Int
    let weight: Double
    let unit: WeightUnit
    let reps: Int
    let rir: Double?
    let isWarmup: Bool
    let notes: String?
    let loggedAt: Date?
}

struct SyncSessionDTO: Encodable, Sendable {
    let id: UUID
    let planDayId: UUID?
    let title: String
    let startedAt: Date
    let completedAt: Date?
    let bodyweight: Double?
    let bodyweightUnit: WeightUnit
    let notes: String?
    let sets: [SyncSetDTO]

    init(from session: WorkoutSession) {
        self.id = session.id
        self.planDayId = session.planDayId
        self.title = session.title
        self.startedAt = session.startedAt
        self.completedAt = session.completedAt
        self.bodyweight = nil
        self.bodyweightUnit = .lb
        self.notes = session.notes.isEmpty ? nil : session.notes

        let timestamp = session.completedAt ?? session.startedAt
        var flatSets: [SyncSetDTO] = []
        for block in session.blocks {
            let swapNote = block.swappedFromExerciseName.map { "Swapped from \($0)" }
            let setsToSync = block.sets.filter(\.isCompleted)
            for set in setsToSync {
                flatSets.append(
                    SyncSetDTO(
                        id: set.id,
                        exerciseId: block.exercise.id,
                        exerciseName: block.exercise.name,
                        planDayExerciseId: block.prescription?.id,
                        setNumber: set.setNumber,
                        weight: set.weight,
                        unit: set.unit,
                        reps: set.reps,
                        rir: set.rir,
                        isWarmup: set.isWarmup,
                        notes: swapNote,
                        loggedAt: timestamp
                    )
                )
            }
        }
        self.sets = flatSets
    }
}

struct SyncSessionsRequestDTO: Encodable, Sendable {
    let sessions: [SyncSessionDTO]
}

struct SyncSessionsResultDTO: Decodable, Sendable {
    let syncedSessionIds: [UUID]
    let exerciseIdMap: [String: UUID]
    let syncedSetCount: Int
}

struct AuthProvidersDTO: Decodable, Sendable {
    let googleEnabled: Bool
    let appleNativeEnabled: Bool
    let appleWebEnabled: Bool
}

struct AuthSessionUserDTO: Decodable, Sendable {
    let id: UUID
    let displayName: String
    let email: String?
}

struct AuthSessionResponseDTO: Decodable, Sendable {
    let token: String
    let user: AuthSessionUserDTO
}
