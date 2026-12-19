//
//  CloudAPI.swift
//  audexis
//
//  Created by Kp on 10/21/26.
//

import Foundation

enum CloudAPIConfiguration {
    static var origin: String {
        #if DEBUG
            Bundle.main.object(forInfoDictionaryKey: "AudexisAPIOrigin") as? String
                ?? "http://localhost:3000"
        #else
            "https://api.audexis.app"
        #endif
    }
}

actor CloudAPI {
    private let origin: String
    private let credential: String
    private let session: URLSession
    private final class NoRedirect: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
        nonisolated func urlSession(
            _ session: URLSession, task: URLSessionTask,
            willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest,
            completionHandler: @escaping (URLRequest?) -> Void,
        ) {
            completionHandler(nil)
        }
    }
    init(origin: String, credential: String, configuration: URLSessionConfiguration = .ephemeral) {
        self.origin = origin.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        self.credential = credential
        let config = configuration
        config.timeoutIntervalForRequest = 30
        self.session = URLSession(
            configuration: config, delegate: NoRedirect(), delegateQueue: nil, )
    }
    func get<T: Decodable & Sendable>(_ path: String, as type: T.Type = T.self) async throws -> T {
        try await send(path, method: "GET", body: nil)
    }
    func post<T: Decodable & Sendable, Body: Encodable & Sendable>(
        _ path: String, body: Body, as type: T.Type = T.self,
    ) async throws -> T {
        try await send(path, method: "POST", body: JSONEncoder().encode(body))
    }
    private func send<T: Decodable & Sendable>(
        _ path: String, method: String, body: Data?,
    ) async throws -> T {
        guard path.hasPrefix("/api/"), let url = URL(string: origin + path) else {
            throw CloudError.message("The music server address is invalid.")
        }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.httpBody = body
        if body != nil { request.setValue("application/json", forHTTPHeaderField: "Content-Type") }
        request.setValue("Bearer \(credential)", forHTTPHeaderField: "Authorization")
        let (data, response) = try await session.data(for: request)
        guard let response = response as? HTTPURLResponse else {
            throw CloudError.message("The server did not respond.")
        }
        guard (200..<300).contains(response.statusCode) else {
            let message: String
            switch response.statusCode {
            case 401: message = "Your session expired. Sign out and sign in again."
            case 403: message = "Your account does not have access to this library."
            case 409:
                message = "This song changed on another device. Refresh your library and try again."
            case 429, 503:
                message =
                    "Cloud transfers are temporarily unavailable. Try again later; downloaded music is still available."
            default: message = "The music server returned an error (\(response.statusCode))."
            }
            throw CloudError.message(message)
        }
        guard data.count <= 8 * 1024 * 1024 else {
            throw CloudError.message("The cloud response is too large.")
        }
        return try JSONDecoder().decode(T.self, from: data)
    }
    func playableMedia(_ plan: MediaPlan) async throws -> CloudMedia {
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        var delay = 250
        while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            let media: CloudMedia = try await get(plan.path)
            guard let url = URL(string: media.url), ["http", "https"].contains(url.scheme),
                url.user == nil, url.password == nil, media.size > 0
            else {
                throw CloudError.message("The server returned invalid audio information.")
            }
            if media.quality == plan.quality
                || (!media.preparing && media.quality == "original")
            {
                return media
            }
            guard media.preparing else {
                throw CloudError.message(
                    "The server could not provide the selected audio quality. Choose Original or try a different quality."
                )
            }
            try await Task.sleep(for: .milliseconds(delay))
            delay = min(delay * 2, 1000)
        }
        throw CloudError.message("The server is still preparing this song. Try again later.")
    }
}
