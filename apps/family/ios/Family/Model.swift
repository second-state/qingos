// app 的状态：登录了没有、服务端给的全部状态、各种操作。界面只读它、调它。

import Foundation
import Observation
import Security
import UIKit

@MainActor
@Observable
final class AppModel {
    var server: String = UserDefaults.standard.string(forKey: "server") ?? "http://127.0.0.1:8768"
    var token: String? = Keychain.read()
    var state: FamilyState?
    var error: String?
    var loading = false
    /// 照片缩略图：名字@版本 → 图。
    var thumbs: [String: UIImage] = [:]

    var signedIn: Bool { token != nil }

    var api: API? {
        guard let url = URL(string: server.trimmingCharacters(in: .whitespaces)) else { return nil }
        return API(server: url, token: token)
    }

    func signIn(create: Bool, familyName: String, invite: String, me: String) async {
        error = nil
        guard var api else { error = "服务端地址不对"; return }
        api.token = nil
        do {
            let r = create
                ? try await api.post("/api/family", ["family_name": familyName, "me": me])
                : try await api.post("/api/join", ["invite_code": invite, "me": me])
            guard let t = r["token"] as? String else { error = "服务端没给口令"; return }
            UserDefaults.standard.set(server, forKey: "server")
            Keychain.save(t)
            token = t
            await refresh()
        } catch {
            self.error = error.localizedDescription
        }
    }

    func signOut() {
        Keychain.save(nil)
        token = nil
        state = nil
        thumbs = [:]
    }

    func refresh() async {
        guard let api, signedIn else { return }
        loading = true
        defer { loading = false }
        do {
            state = try await api.get("/api/state")
            error = nil
            await loadThumbs()
        } catch let e as APIError where e.status == 401 {
            signOut()
            error = "口令不认了，请重新加入"
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// 做一件事，做完刷新。出错放在 error 里，界面上方显示。
    func run(_ f: @escaping (API) async throws -> Void) async {
        guard let api else { return }
        do {
            try await f(api)
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
        await refresh()
    }

    func save(_ r: Reminder) async {
        await run { api in
            try await api.post("/api/reminder", [
                "id": r.id.isEmpty ? nil : r.id, "who": r.who, "what": r.what, "at": r.at, "repeat": r.repeat,
                "date": r.repeat == "once" ? r.date : nil, "days": r.repeat == "weekly" ? (r.days ?? []) : [],
                "remind": r.remind, "note": r.note,
            ])
        }
    }

    func delete(_ r: Reminder) async {
        await run { api in try await api.post("/api/reminder/delete", ["id": r.id]) }
    }

    func send(message: String) async {
        await run { api in try await api.post("/api/message", ["text": message]) }
    }

    func upload(_ image: UIImage, caption: String) async {
        guard let jpeg = image.forScreen() else { return }
        let c = caption.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? ""
        await run { api in try await api.postRaw("/api/photo?caption=\(c)", jpeg, type: "image/jpeg") }
    }

    func deletePhoto(_ p: Photo) async {
        await run { api in try await api.post("/api/photo/delete", ["name": p.name]) }
    }

    func caption(_ p: Photo, _ text: String) async {
        await run { api in try await api.post("/api/photo/caption", ["name": p.name, "caption": text]) }
    }

    func saveSettings(snooze: Int, nag: Int, timezone: String) async {
        await run { api in try await api.post("/api/settings", ["snooze_minutes": snooze, "nag_minutes": nag, "timezone": timezone]) }
    }

    func saveMe(name: String, bark: String) async {
        await run { api in try await api.post("/api/me", ["name": name, "bark": bark.isEmpty ? nil : bark]) }
    }

    func testPush() async {
        await run { api in try await api.post("/api/push-test", [:]) }
    }

    func newPairCode() async {
        await run { api in try await api.post("/api/pair-code", [:]) }
    }

    func unpair(_ d: DeviceInfo) async {
        await run { api in try await api.post("/api/device/delete", ["id": d.id]) }
    }

    private func loadThumbs() async {
        guard let api, let photos = state?.photos else { return }
        for p in photos where thumbs[p.id] == nil {
            let path = "/api/photo/" + (p.name.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? p.name)
            if let d = try? await api.data(path), let img = UIImage(data: d) {
                thumbs[p.id] = img
            }
        }
    }

    // ---------- 给界面用的 ----------

    var device: DeviceInfo? { state?.family.devices.first }

    /// 「YYYY-MM-DD HH:mm」（家庭时区）离服务端的现在过了几分钟。两边都是家庭时区，不用换算。
    func minutesSince(_ stamp: String) -> Int? {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.timeZone = TimeZone(identifier: "UTC")
        f.dateFormat = "yyyy-MM-dd HH:mm"
        guard let now = state.flatMap({ f.date(from: $0.now) }), let t = f.date(from: stamp) else { return nil }
        return max(0, Int(now.timeIntervalSince(t) / 60))
    }

    func reminder(_ id: String) -> Reminder? { state?.reminders.first { $0.id == id } }

    /// 捎话两边合在一起，按时间排：子女捎的、爸妈捎的。
    var conversation: [Line] {
        guard let s = state else { return [] }
        var out = s.messages.map { Line(id: $0.id, mine: true, who: $0.from, text: $0.text, at: $0.at, seen: $0.seenAt) }
        for (i, r) in s.results.enumerated() where r.action == "message" {
            out.append(Line(id: "p\(i)\(r.at)", mine: false, who: "爸妈", text: r.text ?? "", at: r.at, seen: nil))
        }
        return out.sorted { $0.at < $1.at }
    }

    /// 最近的动静：已完成、稍后、没确认，新的在前。
    var activity: [Outcome] {
        (state?.results ?? []).filter { ["done", "snooze", "unconfirmed"].contains($0.action) }.reversed()
    }
}

struct Line: Identifiable, Hashable {
    var id: String
    var mine: Bool
    var who: String
    var text: String
    var at: String
    var seen: String?
}

/// 口令放钥匙串，不放 UserDefaults。
enum Keychain {
    static let service = "dev.qing.family"

    static func read() -> String? {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecReturnData as String: true]
        var out: AnyObject?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let d = out as? Data else { return nil }
        return String(data: d, encoding: .utf8)
    }

    static func save(_ token: String?) {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service]
        SecItemDelete(q as CFDictionary)
        guard let token else { return }
        var add = q
        add[kSecValueData as String] = Data(token.utf8)
        add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
        SecItemAdd(add as CFDictionary, nil)
    }
}
