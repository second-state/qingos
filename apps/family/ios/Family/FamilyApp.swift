// 家庭时光屏的子女端：给爸妈的屏设提醒、传照片、捎话，看爸妈确认了没有。

import SwiftUI

extension Color {
    static let paper = Color(red: 0xF4 / 255, green: 0xF1 / 255, blue: 0xE9 / 255)
    static let card = Color(red: 0xFF / 255, green: 0xFD / 255, blue: 0xF8 / 255)
    static let ink2 = Color(red: 0x62 / 255, green: 0x69 / 255, blue: 0x5F / 255)
    static let brick = Color(red: 0xAD / 255, green: 0x4D / 255, blue: 0x34 / 255)
    static let leaf = Color(red: 0x38 / 255, green: 0x67 / 255, blue: 0x48 / 255)
    static let gold = Color(red: 0xD0 / 255, green: 0xA5 / 255, blue: 0x5F / 255)
}

@main
struct FamilyApp: App {
    @State private var model = AppModel()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if model.signedIn {
                    RootView()
                } else {
                    OnboardingView()
                }
            }
            .environment(model)
            .tint(.brick)
            // 在前台时每十秒刷一次：爸妈点了「已完成」，这边很快就看到。
            .task(id: phase) {
                guard phase == .active else { return }
                while !Task.isCancelled {
                    await model.refresh()
                    try? await Task.sleep(for: .seconds(10))
                }
            }
        }
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        TabView {
            TodayView().tabItem { Label("今天", systemImage: "sun.max") }
            RemindersView().tabItem { Label("提醒", systemImage: "bell") }
            PhotosView().tabItem { Label("照片", systemImage: "photo.on.rectangle") }
            MessagesView().tabItem { Label("捎话", systemImage: "bubble.left.and.bubble.right") }
            SettingsView().tabItem { Label("设置", systemImage: "gearshape") }
        }
    }
}

/// 出错时页面顶上一行红字。
struct ErrorBanner: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let e = model.error {
            Text(e).font(.footnote).foregroundStyle(.white).padding(.horizontal, 12).padding(.vertical, 6)
                .frame(maxWidth: .infinity).background(Color.brick)
        }
    }
}

struct OnboardingView: View {
    @Environment(AppModel.self) private var model
    @State private var create = true
    @State private var familyName = ""
    @State private var invite = ""
    @State private var me = ""
    @State private var busy = false

    var body: some View {
        @Bindable var model = model
        NavigationStack {
            Form {
                Section {
                    Text("给爸妈家里的屏设提醒、传照片、捎话。爸妈点了「已完成」，这边就能看到。")
                        .foregroundStyle(Color.ink2)
                }
                Section("服务端") {
                    TextField("http://…", text: $model.server)
                        .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                }
                Section {
                    Picker("", selection: $create) {
                        Text("建一个家庭").tag(true)
                        Text("加入家里人建的").tag(false)
                    }
                    .pickerStyle(.segmented)
                    if create {
                        TextField("家庭名，比如：我们家", text: $familyName)
                    } else {
                        TextField("邀请码（六位）", text: $invite).textInputAutocapitalization(.characters).autocorrectionDisabled()
                    }
                    TextField("我是（爸妈怎么叫你）", text: $me)
                }
                if let e = model.error {
                    Section { Text(e).foregroundStyle(Color.brick) }
                }
                Section {
                    Button {
                        busy = true
                        Task {
                            await model.signIn(create: create, familyName: familyName, invite: invite, me: me)
                            busy = false
                        }
                    } label: {
                        HStack { Spacer(); Text(create ? "建好" : "加入").bold(); Spacer() }
                    }
                    .disabled(busy || me.trimmingCharacters(in: .whitespaces).isEmpty || (!create && invite.count < 6))
                }
            }
            .navigationTitle("家庭时光屏")
        }
    }
}
