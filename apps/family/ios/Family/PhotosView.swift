// 照片：从相册选几张传上去，屏上两分钟换一张。能写一句说明，屏上照片底下显示。

import PhotosUI
import SwiftUI

struct PhotosView: View {
    @Environment(AppModel.self) private var model
    @State private var picks: [PhotosPickerItem] = []
    @State private var uploading = 0
    @State private var captioning: Photo?
    @State private var captionText = ""

    private let cols = [GridItem(.adaptive(minimum: 150), spacing: 10)]

    var body: some View {
        NavigationStack {
            ScrollView {
                if uploading > 0 {
                    ProgressView("正在传 \(uploading) 张…").padding()
                }
                let photos = model.state?.photos ?? []
                if photos.isEmpty && uploading == 0 {
                    Text("还没有照片。右上角从相册选几张。").foregroundStyle(Color.ink2).padding(.top, 40)
                }
                LazyVGrid(columns: cols, spacing: 10) {
                    ForEach(photos) { p in
                        VStack(alignment: .leading, spacing: 4) {
                            // 格子先定大小，图在里面铺满再裁：不然横图会把格子撑宽。
                            Color.card
                                .frame(height: 110).frame(maxWidth: .infinity)
                                .overlay {
                                    if let img = model.thumbs[p.id] {
                                        Image(uiImage: img).resizable().scaledToFill()
                                    } else {
                                        ProgressView()
                                    }
                                }
                                .clipShape(RoundedRectangle(cornerRadius: 12))
                            Text(p.caption.isEmpty ? "没写说明" : p.caption).font(.caption).foregroundStyle(p.caption.isEmpty ? Color.ink2 : .primary).lineLimit(1)
                        }
                        .contextMenu {
                            Button("写说明") {
                                captionText = p.caption
                                captioning = p
                            }
                            Button("删掉", role: .destructive) { Task { await model.deletePhoto(p) } }
                        }
                    }
                }
                .padding()
            }
            .background(Color.paper)
            .safeAreaInset(edge: .top) { ErrorBanner() }
            .refreshable { await model.refresh() }
            .navigationTitle("照片")
            .toolbar {
                PhotosPicker(selection: $picks, maxSelectionCount: 20, matching: .images) {
                    Image(systemName: "plus")
                }
            }
            .onChange(of: picks) { _, items in
                guard !items.isEmpty else { return }
                uploading = items.count
                Task {
                    for it in items {
                        if let d = try? await it.loadTransferable(type: Data.self), let img = UIImage(data: d) {
                            await model.upload(img, caption: "")
                        }
                        uploading -= 1
                    }
                    picks = []
                }
            }
            .alert("照片说明", isPresented: Binding(get: { captioning != nil }, set: { if !$0 { captioning = nil } })) {
                TextField("比如：国庆在西湖", text: $captionText)
                Button("保存") {
                    if let p = captioning { Task { await model.caption(p, captionText) } }
                    captioning = nil
                }
                Button("不改了", role: .cancel) { captioning = nil }
            }
        }
    }
}
