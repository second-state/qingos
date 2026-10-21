// 和服务端（apps/family/server）说话：数据的样子、请求。接口说明在 server/src/main.rs 开头。

import Foundation
import UIKit

struct FamilyState: Decodable {
    var family: FamilyInfo
    var me: Me
    var version: Int
    var savedAt: String?
    var reminders: [Reminder]
    var settings: Settings
    var photos: [Photo]
    var results: [Outcome]
    var messages: [Message]
    var today: [TodayItem]
    var tomorrow: [TodayItem]
    var photosWeek: Int
    var date: String
    var now: String
}

struct FamilyInfo: Decodable {
    var id: String
    var name: String
    var inviteCode: String
    var pairCode: String
    var members: [MemberInfo]
    var devices: [DeviceInfo]
}

struct MemberInfo: Decodable, Identifiable {
    var id: String
    var name: String
    var me: Bool
    var push: Bool
}

struct DeviceInfo: Decodable, Identifiable {
    var id: String
    var name: String
    var pairedAt: String
    var lastSeen: String?
    var online: Bool
    var version: Int
    var synced: Bool
    var local: [LocalItem]
}

/// 爸妈在屏上自己嘴上加的提醒：设备报上来，这边只看。
struct LocalItem: Decodable, Hashable {
    var who: String
    var what: String
    var at: String
}

struct Me: Decodable {
    var id: String
    var name: String
    var bark: String?
}

struct Reminder: Codable, Identifiable, Hashable {
    var id: String
    /// 爸爸 / 妈妈 / 两人。
    var who: String
    var what: String
    /// HH:mm。
    var at: String
    /// daily / weekly / once。
    var `repeat`: String
    var date: String?
    /// weekly 的星期几：1 是星期一，7 是星期日。
    var days: [Int]?
    var remind: Bool
    var note: String
    var by: String?

    static func blank() -> Reminder {
        Reminder(id: "", who: "妈妈", what: "", at: "08:00", repeat: "daily", date: nil, days: [], remind: true, note: "", by: nil)
    }

    var repeatText: String {
        switch self.repeat {
        case "once": return date ?? "某一天"
        case "weekly":
            let ds = Set(days ?? [])
            if ds.count == 7 { return "每天" }
            if ds == [1, 2, 3, 4, 5] { return "工作日" }
            if ds == [6, 7] { return "周末" }
            return "每周" + ds.sorted().map { Weekday.short($0) }.joined()
        default: return "每天"
        }
    }
}

struct Settings: Codable {
    var snoozeMinutes: Int
    var timezone: String
    var nagMinutes: Int
}

struct Photo: Decodable, Identifiable, Hashable {
    var name: String
    var tag: String
    var caption: String
    var by: String
    var id: String { name + "@" + tag }
}

/// 设备回传的一条。
struct Outcome: Decodable, Hashable {
    var id: String
    var occurrence: String?
    var action: String
    var at: String
    var text: String?
    var receivedAt: String
}

struct Message: Decodable, Identifiable, Hashable {
    var id: String
    var from: String
    var text: String
    var at: String
    var seenAt: String?
}

struct TodayItem: Decodable, Identifiable, Hashable {
    var id: String
    var who: String
    var what: String
    var at: String
    var note: String
    var remind: Bool
    /// memo / waiting / fired / snoozed / done / unconfirmed。
    var state: String
    var stateAt: String?
}

enum Weekday {
    static let names = ["一", "二", "三", "四", "五", "六", "日"]
    static func short(_ d: Int) -> String { (1...7).contains(d) ? names[d - 1] : "?" }
}

struct APIError: LocalizedError {
    var message: String
    var status: Int
    var errorDescription: String? { message }
}

/// 一个服务端、一个口令。
struct API {
    var server: URL
    var token: String?

    static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        return e
    }()

    private func request(_ path: String, method: String = "GET", body: Data? = nil, type: String = "application/json") -> URLRequest {
        var r = URLRequest(url: URL(string: path, relativeTo: server)!)
        r.httpMethod = method
        r.timeoutInterval = 20
        if let token { r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body {
            r.httpBody = body
            r.setValue(type, forHTTPHeaderField: "Content-Type")
        }
        return r
    }

    private func send(_ r: URLRequest) async throws -> Data {
        let (data, resp) = try await URLSession.shared.data(for: r)
        let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
        if !(200..<300).contains(status) {
            let msg = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
            throw APIError(message: msg ?? "服务端回了 \(status)", status: status)
        }
        return data
    }

    func get<T: Decodable>(_ path: String) async throws -> T {
        try API.decoder.decode(T.self, from: try await send(request(path)))
    }

    @discardableResult
    func post(_ path: String, _ body: [String: Any?]) async throws -> [String: Any] {
        let clean = body.mapValues { $0 ?? NSNull() }
        let data = try JSONSerialization.data(withJSONObject: clean)
        let out = try await send(request(path, method: "POST", body: data))
        return (try? JSONSerialization.jsonObject(with: out) as? [String: Any]) ?? [:]
    }

    func postRaw(_ path: String, _ body: Data, type: String) async throws {
        _ = try await send(request(path, method: "POST", body: body, type: type))
    }

    func data(_ path: String) async throws -> Data {
        try await send(request(path))
    }
}

extension UIImage {
    /// 缩到长边 1280、JPEG 85%：设备内存小，别传原图。
    func forScreen() -> Data? {
        let scale = min(1, 1280 / max(size.width, size.height))
        let target = CGSize(width: (size.width * scale).rounded(), height: (size.height * scale).rounded())
        let fmt = UIGraphicsImageRendererFormat()
        fmt.scale = 1
        let img = UIGraphicsImageRenderer(size: target, format: fmt).image { _ in draw(in: CGRect(origin: .zero, size: target)) }
        return img.jpegData(compressionQuality: 0.85)
    }
}
