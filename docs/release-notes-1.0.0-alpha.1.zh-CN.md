# clipboard-rs 1.0.0-alpha.1 发布说明

clipboard-rs 1.0 引入新的剪贴板会话 API，覆盖 Windows、macOS、X11、Wayland 和 iOS。同步与异步入口共享读写、内容格式及错误语义。升级自 0.3.x 时需要调整调用代码。最低 Rust 版本为 **1.88.0**。

## 主要变化

- 用 `Item` 提交同一内容的多种表示。读取时先选内容项，再按格式偏好读取该项。现有表示包括文本、HTML 片段、RTF、PNG、文件列表及平台原生字节。
- 同步入口为 `clipboard_rs::blocking::Clipboard`，异步入口为 `clipboard_rs::Clipboard`。监听分别提供 `Iterator` 和 `Stream`，每个订阅可从其他线程独立取消。
- 可选的 `image` 特性支持非预乘 alpha 的 RGBA8 像素转换。PNG 原字节可直接读取。
- Linux 默认启用 X11 和 Wayland。Wayland 可指定 seat，后端通过 compositor 提供的 data-control 协议读写和监听。

## 从 0.3.x 升级

当前可使用本地 checkout 试用，依赖路径指向包含 1.0 的仓库根目录。发布后可将版本固定为 `clipboard-rs = "=1.0.0-alpha.1"`。0.3.x 的源码和用法仍可在旧版标签查阅。 [v0.3.6](https://github.com/ChurchTao/clipboard-rs/tree/v0.3.6)

| 0.3.x 用法 | 1.0 用法 |
| --- | --- |
| `ClipboardContext::new()` 配合 `Clipboard` trait | 同步调用用 `blocking::Clipboard::open()`，异步调用用 `Clipboard::open().await` |
| `get_text()`、`set_text()` | `read_text()`、`write_text()`。读取返回 `Result<Option<String>>`，可区分缺失与空串 |
| `get()`、`set(Vec<ClipboardContent>)` | `inspect()` 配合 `read_item()`，或用 `read_preferred()`。用 `Item` 和 `write()` 提交同一项的多种表示 |
| watcher 回调和停止句柄 | 用 `subscribe()` 取得订阅，用 `cancel_handle().cancel()` 结束该订阅 |
| 默认使用图像类型 | 需要读取或写入 RGBA8 像素时，显式启用 `image` |

处理 `Changed` 时可重新枚举剪贴板。收到 `PartialWrite { committed, cause }` 时应核对当前内容，旧内容可能已被清空。迁移指南包含同步、异步和监听示例。 [0.3.x 迁移指南](migration-0.3-to-1.0.zh-CN.md)

## Windows 和 macOS 辅助进程

读取外部应用提供的载荷可能卡在系统调用里。Windows 和 macOS 用独立辅助进程隔离这部分取数，同一进程中的会话共享它。读取超时后，库回收自己的辅助进程，后续读取可以重新启动它。写入仍由应用进程提交。

Cargo 用应用目标的 Rust 工具链和常规系统链接器、SDK 构建辅助程序。Windows 复用 `clipboard-win`，macOS 复用 `objc2` 和 `objc2-app-kit`。默认构建将辅助程序嵌入库，运行时将它解包到临时目录并按需启动。发布的 crate 包含辅助程序的 Rust 源码和构建模板。

若应用需要签名或运行环境限制从临时目录执行，可将辅助程序随应用一起分发。

1. 构建应用时设置 `CLIPBOARD_RS_READER_PATH`，路径以应用主程序所在目录为起点。Windows 示例为 `helpers/clipboard-rs-reader.exe`，macOS 应用包示例为 `../Helpers/clipboard-rs-reader`，对应 `Contents/Helpers/`。
2. 从**同一次应用构建**中 `clipboard-rs` 的 Cargo `OUT_DIR` 复制辅助程序到指定位置。Windows 文件名为 `clipboard-rs-reader.exe`，macOS 文件名为 `clipboard-rs-reader`。分发时保留文件的执行权限，并按应用的签名流程处理辅助程序。
3. 在应用的实际运行用户和图形会话中测试跨进程粘贴。辅助程序需要在该环境中执行并访问剪贴板。

Rust 1.88.0 打包复验覆盖 Windows x64 和 macOS arm64 的默认内嵌与随应用分发模式，两种模式均通过跨进程读写和辅助进程回收检查。macOS 分发用例使用 ad hoc 签名。 [打包复验记录](rfc-0001-acceptance.zh-CN.md#rust-辅助程序复验)

## 已知限制

- **Windows** 覆盖卡死的上一所有者时，系统的 `EmptyClipboard` 可能阻塞。无响应提供方用例中实测约 5 秒。已进入原生提交阶段的写入会等待最终结果，耗时可能超过 `Options::timeout`。 [Windows 分段计时](rfc-0001-acceptance.zh-CN.md#windows-覆盖无响应所有者的首次写入)
- **X11 和 Wayland** 需要保留发布内容的会话，其他应用才能继续粘贴。X11 的 offer 一致性为 `BestEffort`，监听依赖 XFixes。Wayland 需要 compositor 支持 ext-data-control 或 wlr-data-control。
- **macOS 和 iOS** 以轮询观察变化，两个采样点之间的多次修改可能只产生一次观察结果。iOS 在应用前台轮询，主线程使用异步接口，同步 I/O 在主线程返回 `WouldBlock`。
- **iOS 真机跨应用粘贴授权待验收。** arm64 构建和 UIKit 模拟器测试已通过。真实授权弹窗、允许、拒绝和策略恢复的结果将单独记录。 [真机验收步骤](ios-device-paste-permission.zh-CN.md)
