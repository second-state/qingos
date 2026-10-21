// 设置：家庭（邀请码、家里人）、屏（配对码、在线、解除）、提醒的规矩（稍后几分钟、多久没确认推给我、时区）、我（称呼、推送）。

import SwiftUI

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var snooze = 20
    @State private var nag = 30
    @State private var timezone = "+08:00"
    @State private var name = ""
    @State private var bark = ""
    @State private var loaded = false

    var body: some View {
        NavigationStack {
            Form {
                if let s = model.state {
                    Section {
                        LabeledContent("邀请码") {
                            Text(s.family.inviteCode).font(.title3.monospaced().weight(.semibold)).foregroundStyle(Color.brick).textSelection(.enabled)
                        }
                        ShareLink(item: "加入「\(s.family.name)」的家庭时光屏：装好 app，填服务端 \(model.server)，邀请码 \(s.family.inviteCode)") {
                            Label("发给兄弟姐妹", systemImage: "square.and.arrow.up")
                        }
                        Text("家里人：" + s.family.members.map { $0.name + ($0.me ? "（我）" : "") }.joined(separator: "、"))
                            .font(.footnote).foregroundStyle(Color.ink2)
                    } header: { Text(s.family.name) }

                    Section {
                        ForEach(s.family.devices) { d in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(d.name)
                                Text("\(d.online ? "在线" : "离线") · \(d.lastSeen ?? "还没来同步过")").font(.caption).foregroundStyle(d.online ? Color.leaf : Color.brick)
                            }
                            .swipeActions {
                                Button("解除", role: .destructive) { Task { await model.unpair(d) } }
                            }
                        }
                        LabeledContent("配对码") {
                            Text(s.family.pairCode).font(.title3.monospaced().weight(.semibold)).foregroundStyle(Color.brick)
                        }
                        Button("换一个配对码") { Task { await model.newPairCode() } }
                    } header: {
                        Text("屏")
                    } footer: {
                        Text("在屏上：设置 → app → 家庭时光屏，填服务端地址 \(model.server) 和配对码。配对码用一次就换。左滑一台屏可以解除。")
                    }

                    Section {
                        Stepper("稍后提醒：\(snooze) 分钟后再响", value: $snooze, in: 5...120, step: 5)
                        Stepper(nag == 0 ? "没确认：不推给我" : "响了 \(nag) 分钟没确认就推给我", value: $nag, in: 0...240, step: 10)
                        LabeledContent("家里的时区") {
                            TextField("+08:00", text: $timezone).multilineTextAlignment(.trailing).keyboardType(.numbersAndPunctuation)
                        }
                        Button("保存") { Task { await model.saveSettings(snooze: snooze, nag: nag, timezone: timezone) } }
                    } header: { Text("提醒") } footer: {
                        Text("时间都按家里的时区算，你在哪儿都一样。")
                    }

                    Section {
                        TextField("爸妈怎么叫你", text: $name)
                        TextField("Bark 推送地址：https://api.day.app/…", text: $bark)
                            .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        Button("保存") { Task { await model.saveMe(name: name, bark: bark) } }
                        Button("试推一条") { Task { await model.testPush() } }.disabled((s.me.bark ?? "").isEmpty)
                    } header: { Text("我") } footer: {
                        Text("爸妈点了「已完成」、响了很久没确认、屏离线、爸妈捎话，都推到这个地址。手机上装 Bark，复制它给的地址。")
                    }
                }
                Section {
                    LabeledContent("服务端", value: model.server)
                    Button("退出", role: .destructive) { model.signOut() }
                } footer: {
                    Text("退出后要用邀请码重新加入。")
                }
            }
            .scrollContentBackground(.hidden)
            .background(Color.paper)
            .safeAreaInset(edge: .top) { ErrorBanner() }
            .navigationTitle("设置")
            .onAppear(perform: load)
            .onChange(of: model.state?.version) { _, _ in if !loaded { load() } }
        }
    }

    private func load() {
        guard let s = model.state else { return }
        snooze = s.settings.snoozeMinutes
        nag = s.settings.nagMinutes
        timezone = s.settings.timezone
        name = s.me.name
        bark = s.me.bark ?? ""
        loaded = true
    }
}
