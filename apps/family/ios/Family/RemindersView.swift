// 提醒和备忘：加、改、删。保存后屏一分钟内拿到。

import SwiftUI

struct RemindersView: View {
    @Environment(AppModel.self) private var model
    @State private var editing: Reminder?

    var body: some View {
        NavigationStack {
            List {
                let all = model.state?.reminders ?? []
                if all.isEmpty {
                    Text("还没有。右上角加一条，比如：每天 08:30 妈妈吃降压药。").foregroundStyle(Color.ink2)
                }
                ForEach(all) { r in
                    Button { editing = r } label: {
                        HStack(alignment: .firstTextBaseline) {
                            Text(r.at).font(.title3.monospacedDigit().weight(.semibold)).frame(width: 64, alignment: .leading)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(r.who) · \(r.what)").foregroundStyle(.primary)
                                Text([r.repeatText, r.remind ? nil : "备忘，不响", r.by.map { "\($0)设的" }].compactMap { $0 }.joined(separator: " · "))
                                    .font(.caption).foregroundStyle(Color.ink2)
                            }
                        }
                    }
                    .buttonStyle(.plain)
                    .swipeActions {
                        Button("删", role: .destructive) { Task { await model.delete(r) } }
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Color.paper)
            .safeAreaInset(edge: .top) { ErrorBanner() }
            .refreshable { await model.refresh() }
            .navigationTitle("提醒")
            .toolbar {
                Button { editing = .blank() } label: { Image(systemName: "plus") }
                    .accessibilityLabel("加一条")
            }
            .sheet(item: $editing) { r in ReminderEditor(reminder: r) }
        }
    }
}

struct ReminderEditor: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State var reminder: Reminder
    @State private var time = Date()
    @State private var day = Date()

    private static let hm: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "HH:mm"
        return f
    }()

    private static let ymd: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyy-MM-dd"
        return f
    }()

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker("给谁", selection: $reminder.who) {
                        ForEach(["妈妈", "爸爸", "两人"], id: \.self) { Text($0) }
                    }
                    .pickerStyle(.segmented)
                    TextField("做什么，比如：吃降压药", text: $reminder.what)
                    DatePicker("几点", selection: $time, displayedComponents: .hourAndMinute)
                }
                Section {
                    Picker("重复", selection: $reminder.repeat) {
                        Text("每天").tag("daily")
                        Text("每周").tag("weekly")
                        Text("某一天").tag("once")
                    }
                    .pickerStyle(.segmented)
                    if reminder.repeat == "weekly" {
                        HStack {
                            ForEach(1...7, id: \.self) { d in
                                let on = (reminder.days ?? []).contains(d)
                                Button(Weekday.short(d)) {
                                    var ds = Set(reminder.days ?? [])
                                    if on { ds.remove(d) } else { ds.insert(d) }
                                    reminder.days = ds.sorted()
                                }
                                .buttonStyle(.bordered)
                                .tint(on ? .brick : .gray)
                            }
                        }
                    }
                    if reminder.repeat == "once" {
                        DatePicker("哪天", selection: $day, displayedComponents: .date)
                    }
                }
                Section {
                    Toggle("到点提醒，要爸妈确认", isOn: $reminder.remind)
                    TextField("说明（可选）：饭后吃，一粒", text: $reminder.note, axis: .vertical)
                } footer: {
                    Text(reminder.remind ? "到点屏上弹大卡、念出来，爸妈点「已完成」或「稍后提醒」。" : "备忘只在「今天的事情」里显示，不响。")
                }
                if !reminder.id.isEmpty {
                    Section {
                        Button("删掉这条", role: .destructive) {
                            Task {
                                await model.delete(reminder)
                                dismiss()
                            }
                        }
                    }
                }
            }
            .navigationTitle(reminder.id.isEmpty ? "加一条" : "改一条")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("不改了") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("保存") {
                        var r = reminder
                        r.at = Self.hm.string(from: time)
                        r.date = r.repeat == "once" ? Self.ymd.string(from: day) : nil
                        Task {
                            await model.save(r)
                            dismiss()
                        }
                    }
                    .disabled(reminder.what.trimmingCharacters(in: .whitespaces).isEmpty || (reminder.repeat == "weekly" && (reminder.days ?? []).isEmpty))
                }
            }
            .onAppear {
                time = Self.hm.date(from: reminder.at).flatMap { t in
                    let c = Calendar.current.dateComponents([.hour, .minute], from: t)
                    return Calendar.current.date(bySettingHour: c.hour ?? 8, minute: c.minute ?? 0, second: 0, of: Date())
                } ?? Date()
                day = reminder.date.flatMap { Self.ymd.date(from: $0) } ?? Date()
            }
        }
    }
}
