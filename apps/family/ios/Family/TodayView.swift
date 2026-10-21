// 今天：照设计稿子女端那一页。顶上「爸妈家 · 客厅」和大字「今天」，一张深色的屏状态卡，
// 下面一行一件事（左边砖红的时间或「明早」「照片」，右边谁、做什么、到了哪一步），底下一个「新建一条提醒」。

import SwiftUI

/// 每件事到了哪一步：说的话和颜色。颜色之外一定有字。
func stateText(_ state: String, at: String?) -> (String, Color) {
    let t = at.map { " \($0)" } ?? ""
    switch state {
    case "done": return ("已确认完成" + t, .leaf)
    case "snoozed": return ("稍后再提醒" + t, .gold)
    case "fired": return ("响了，还没确认" + t, .brick)
    case "unconfirmed": return ("没有确认", .brick)
    case "memo": return ("备忘，不响", .ink2)
    default: return ("等待提醒", .ink2)
    }
}

struct StateChip: View {
    var state: String
    var at: String?

    var body: some View {
        let (label, color) = stateText(state, at: at)
        Text(label)
            .font(.caption.weight(.semibold))
            .padding(.horizontal, 8).padding(.vertical, 3)
            .foregroundStyle(color)
            .background(color.opacity(0.12), in: Capsule())
    }
}

/// 一行：左边一个砖红的短标签，右边粗体的标题和一行小字。
struct DayRow: View {
    var label: String
    var title: String
    var sub: String
    var subColor: Color = .ink2

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text(label).font(.subheadline.weight(.bold).monospacedDigit()).foregroundStyle(Color.brick).frame(width: 52, alignment: .leading)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.body.weight(.semibold))
                    Text(sub).font(.footnote).foregroundStyle(subColor)
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 14)
            Divider()
        }
    }
}

/// 深色的屏状态卡：名字、在线、最后同步。「已保存」和「已同步到屏上」分开说。
struct DeviceCard: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let d = model.device
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(d?.name ?? "家庭时光屏").font(.headline).foregroundStyle(.white)
                Spacer()
                if let d {
                    Text(d.online ? "在线" : "离线").font(.subheadline.weight(.semibold))
                        .foregroundStyle(d.online ? Color(red: 0.55, green: 0.85, blue: 0.6) : Color(red: 0.95, green: 0.55, blue: 0.45))
                }
            }
            Text(line(d)).font(.subheadline).foregroundStyle(.white.opacity(0.65))
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(red: 0x16 / 255, green: 0x1A / 255, blue: 0x17 / 255), in: RoundedRectangle(cornerRadius: 14))
    }

    private func line(_ d: DeviceInfo?) -> String {
        guard let d else { return "还没配对。在屏上：设置 → app → 家庭时光屏，填配对码 \(model.state?.family.pairCode ?? "")" }
        guard let seen = d.lastSeen else { return "配对好了，还没来同步过" }
        let ago = model.minutesSince(seen)
        let when = ago.map { $0 < 2 ? "刚刚" : $0 < 60 ? "\($0) 分钟前" : String(seen.suffix(11)) } ?? seen
        if !d.synced { return "已保存，屏还没拿到 · 最后联网于\(when)" }
        return (d.online ? "屏幕正常" : "没联网") + " · 最后同步于\(when)"
    }
}

struct RowData: Hashable {
    var label: String
    var title: String
    var sub: String
    var color: Color
}

struct TodayView: View {
    @Environment(AppModel.self) private var model
    @State private var adding: Reminder?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    Text("\(model.state?.family.name ?? "爸妈家") · \(model.device?.name ?? "客厅")")
                        .font(.subheadline).foregroundStyle(Color.ink2)
                    Text("今天").font(.largeTitle.weight(.bold)).padding(.bottom, 16)
                    DeviceCard().padding(.bottom, 6)
                    let s = model.state
                    // 子女设的和爸妈在屏上自己加的，按钟点排在一起。
                    let rows = todayRows(s)
                    ForEach(rows, id: \.self) { r in
                        DayRow(label: r.label, title: r.title, sub: r.sub, subColor: r.color)
                    }
                    if rows.isEmpty {
                        DayRow(label: "今天", title: "没有要提醒的", sub: "点下面新建一条")
                    }
                    // 明天的：上午的叫「明早」。
                    ForEach(s?.tomorrow ?? []) { t in
                        DayRow(label: t.at < "12:00" ? "明早" : "明天", title: "\(t.who) · \(t.what)", sub: [t.at, t.note].filter { !$0.isEmpty }.joined(separator: " · "))
                    }
                    if let s {
                        DayRow(label: "照片", title: s.photosWeek > 0 ? "家庭相册已更新" : "家庭相册",
                               sub: s.photosWeek > 0 ? "本周新增 \(s.photosWeek) 张" : "共 \(s.photos.count) 张，到「照片」里传")
                    }
                    Button { adding = .blank() } label: {
                        Text("＋ 新建一条提醒").font(.headline).foregroundStyle(.white)
                            .frame(maxWidth: .infinity).padding(.vertical, 16)
                            .background(Color.brick, in: RoundedRectangle(cornerRadius: 14))
                    }
                    .padding(.vertical, 20)
                    let acts = Array(model.activity.prefix(10))
                    if !acts.isEmpty {
                        Text("最近").font(.subheadline.weight(.semibold)).foregroundStyle(Color.ink2).padding(.top, 8)
                        ForEach(acts, id: \.self) { o in
                            let r = model.reminder(o.id)
                            let (sub, color) = stateText(o.action == "snooze" ? "snoozed" : o.action, at: nil)
                            DayRow(label: String(o.at.suffix(5)), title: r.map { "\($0.who) · \($0.what)" } ?? "提醒", sub: "\(o.at.prefix(10)) \(sub)", subColor: color)
                        }
                    }
                }
                .padding(.horizontal, 20).padding(.top, 8).padding(.bottom, 24)
            }
            .background(Color.paper)
            .safeAreaInset(edge: .top) { ErrorBanner() }
            .refreshable { await model.refresh() }
            .toolbar(.hidden, for: .navigationBar)
            .sheet(item: $adding) { r in ReminderEditor(reminder: r) }
        }
    }

    private func todayRows(_ s: FamilyState?) -> [RowData] {
        var rows: [RowData] = (s?.today ?? []).map { t in
            let (sub, color) = stateText(t.state, at: t.stateAt)
            return RowData(label: t.at, title: "\(t.who) · \(t.what)", sub: t.note.isEmpty ? sub : "\(sub) · \(t.note)", color: color)
        }
        rows += (model.device?.local ?? []).map { RowData(label: $0.at, title: "\($0.who) · \($0.what)", sub: "爸妈在屏上自己加的", color: .ink2) }
        // 稳定排序：同一个钟点保持原来的先后。
        return rows.enumerated().sorted { ($0.element.label, $0.offset) < ($1.element.label, $1.offset) }.map(\.element)
    }
}
