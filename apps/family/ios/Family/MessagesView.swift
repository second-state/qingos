// 捎话：子女捎给爸妈的，屏上弹大卡、念出来，爸妈点「看到了」；爸妈在屏上点一句或说一句，这边收到。

import SwiftUI

struct MessagesView: View {
    @Environment(AppModel.self) private var model
    @State private var text = ""
    @FocusState private var typing: Bool

    var body: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(spacing: 10) {
                        let lines = model.conversation
                        if lines.isEmpty {
                            Text("还没捎过话。捎一句，屏上会弹出来。").foregroundStyle(Color.ink2).padding(.top, 40)
                        }
                        ForEach(lines) { l in
                            Bubble(line: l).id(l.id)
                        }
                    }
                    .padding()
                }
                .background(Color.paper)
                .onChange(of: model.conversation.count) { _, _ in
                    if let last = model.conversation.last { proxy.scrollTo(last.id, anchor: .bottom) }
                }
            }
            .safeAreaInset(edge: .top) { ErrorBanner() }
            .safeAreaInset(edge: .bottom) {
                HStack {
                    TextField("周五我回来吃饭，别做太多菜", text: $text, axis: .vertical)
                        .lineLimit(1...4).focused($typing)
                        .padding(10).background(Color.card, in: RoundedRectangle(cornerRadius: 12))
                    Button {
                        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
                        text = ""
                        typing = false
                        Task { await model.send(message: t) }
                    } label: {
                        Image(systemName: "paperplane.fill").font(.title2)
                    }
                    .disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityLabel("发到屏上")
                }
                .padding()
                .background(.bar)
            }
            .navigationTitle("捎话")
        }
    }
}

struct Bubble: View {
    var line: Line

    var body: some View {
        HStack {
            if line.mine { Spacer(minLength: 40) }
            VStack(alignment: line.mine ? .trailing : .leading, spacing: 4) {
                Text(line.text)
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .foregroundStyle(line.mine ? .white : .primary)
                    .background(line.mine ? Color.brick : Color.card, in: RoundedRectangle(cornerRadius: 14))
                HStack(spacing: 6) {
                    Text("\(line.who) · \(line.at)")
                    if line.mine {
                        Text(line.seen.map { "爸妈看到了 \($0.suffix(5))" } ?? "还没看").foregroundStyle(line.seen == nil ? Color.ink2 : Color.leaf)
                    }
                }
                .font(.caption2).foregroundStyle(Color.ink2)
            }
            if !line.mine { Spacer(minLength: 40) }
        }
    }
}
