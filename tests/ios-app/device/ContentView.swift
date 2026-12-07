import SwiftUI

struct ContentView: View {
    @State private var result = "从另一个应用复制测试标记，再点读取。"
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            Button("读取剪贴板") { run(writeControl: false) }
            Button("写入本应用对照标记") { run(writeControl: true) }
            Text(result).textSelection(.enabled)
        }
        .padding()
        .disabled(busy)
    }

    @MainActor private func run(writeControl: Bool) {
        busy = true
        result = "等待系统返回…"
        Task {
            result = await Task.detached {
                guard let value = clipboard_probe(writeControl) else { return "探针未返回结果" }
                defer { clipboard_probe_free(value) }
                return String(cString: value)
            }.value
            busy = false
        }
    }
}
