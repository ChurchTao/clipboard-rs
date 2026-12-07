# clipboard-rs 1.0 alpha

[English](README.md) · [更新记录](CHANGELOG.md) · [0.3.6 源码与文档](https://github.com/ChurchTao/clipboard-rs/tree/v0.3.6)

仓库根目录是 [RFC 0001](docs/rfcs/0001-clipboard-api.zh-CN.md) 的 1.0 会话 API 实现。此 alpha 可从本地 checkout 试用。以下示例假设两个项目互为同级目录。

```toml
[dependencies]
clipboard-rs = { path = "../clipboard-rs" }
```

Windows、macOS、X11、Wayland 和 iOS 共用同步与异步 API。单个 `Item` 可以同时提交文本、HTML 片段、RTF、PNG 和原生字节。`inspect()` 枚举项及其表示，`read_item()` 读取指定项，`read_preferred()` 先选首个匹配项，再按调用方偏好选格式。`read_files()`、`write_files(Vec<PathBuf>)` 按顺序读写本地绝对路径。macOS 和 iOS 将多个文件展开为多个项，单个文件也可以与文本和图像放在同一项。

启用可选的 `image` feature 后，通过 `Value::Rgba8(image::RgbaImage)` 写入紧密排列、非预乘 alpha 的 RGBA，通过 `Format::Rgba8` 读取像素。Windows 发布 DIBV5，macOS 和 iOS 发布 TIFF，X11 与 Wayland 发布 BMP。读取也支持从 PNG 转换，`Format::Png` 始终返回已有的 PNG 原字节。

| 后端 | 内容与所有权 | 监听与一致性 |
| --- | --- | --- |
| Windows | 单项，系统持有提交的数据 | 系统消息，有有效序列号时为 `Checked` |
| macOS | `write_items` 一次写入多项，系统保留各项的表示与顺序 | 按 `poll_interval` 观察 `changeCount`，默认 500 ms，offer 为 `Checked` |
| iOS | UIPasteboard 一次提交有序的 items，各项保留独立表示 | 前台轮询 changeCount，offer 为 Checked。主线程上的同步 I/O 返回 WouldBlock |
| X11 | 每个 selection 单项，会话持续响应其他进程的请求 | 支持 XFixes 时使用事件，owner 窗口检查为 `BestEffort` |
| Wayland | 每个 seat 的 selection 单项，会话通过 data-control 提供数据 | selection 事件产生新修订，offer 为 `Checked`。Primary 在绑定时探测 |


```rust
use clipboard_rs::{blocking::Clipboard, Format, Item, Result, Value};

fn copy_and_read(clipboard: &Clipboard) -> Result<Option<Value>> {
    clipboard.write(Item::new().text("Rust").html_fragment("<b>Rust</b>"))?;
    clipboard.read_preferred(&[Format::HtmlFragment, Format::Text])
}
```

异步应用使用 `clipboard_rs::Clipboard`，在相同 I/O 方法后使用 `.await`。同步订阅实现 `Iterator`，异步订阅实现 `Stream`。二者均可用 `subscription.cancel_handle().cancel()` 从其他线程唤醒并终止单个订阅。

iOS 可在主线程使用异步接口，后台线程也可以使用同步接口。读取其他应用的内容时可能出现系统粘贴授权提示。UIKit 对已枚举的类型返回空数据对象且没有给出原因时，读取返回 Unavailable。

应用私有格式使用平台原生名称。例如 macOS 上可用 UTI `org.example.clipboard`，Wayland 上可用 MIME 类型 `application/x-example`。

X11 和 Wayland 上要保留至少一个会话句柄，让其他进程可以粘贴。Linux 默认启用 `x11` 和 `wayland`，可分别关闭。在 Wayland 桌面优先使用 ext-data-control，也支持 wlr-data-control。使用 `Options::new().backend(Backend::Wayland).seat("seat0")` 可以绑定指定 seat，后续读、写、清空和监听都作用于该 seat。

## Windows 与 macOS 的原生读取

可能触发外部延迟渲染的取数操作在辅助进程中执行。首次需要原生取数时按需启动，同一进程中的会话共享它。读取超时或调用方取消后，库会回收正在取数的辅助进程；后续读取可重新启动它。超时预算包含排队和冷启动。写入开始原生提交后会等待最终结果。Windows 的 `EmptyClipboard` 可能等待未响应的前一所有者，实测见[验收记录](docs/rfc-0001-acceptance.zh-CN.md)。

macOS 对本进程刚发布的表示保留一份不可变快照。只有系统 `changeCount` 仍与该次发布一致时才从快照复制载荷，并照常在读取后核对代次。其他进程的数据由辅助进程读取。

Windows 辅助程序复用 `clipboard-win`，macOS 辅助程序复用 `objc2` 和 `objc2-app-kit`。Cargo 使用应用目标的 Rust 工具链以及该目标常规的系统链接器和 SDK，将生成的辅助程序嵌入库，运行时解包到临时目录执行。辅助程序源码随 crate 分发，构建时复用已下载的 Rust 依赖。需要签名或限制临时目录执行的应用，可在**构建库时**设置 `CLIPBOARD_RS_READER_PATH`，从该 crate 的 Cargo `OUT_DIR` 取出 `clipboard-rs-reader.exe`（Windows）或 `clipboard-rs-reader`（macOS），随应用一起签名、分发。相对路径以应用主程序所在目录为起点，例如 macOS 可用 `../Helpers/clipboard-rs-reader`。辅助程序需要同一用户和图形会话的剪贴板访问权限。

Windows x64 和 macOS arm64 已用 Rust 1.88.0 从 `.crate` 验证两种部署方式，均能跨进程读回文本和 HTML，关闭会话后回收辅助进程。 [打包与超时复验](docs/rfc-0001-acceptance.zh-CN.md#rust-辅助程序复验)

## 验证

1.0 最低支持 Rust 1.88.0。

在本目录执行 `cargo test --lib` 检查平台无关契约。集成测试会替换剪贴板内容，Windows 和 macOS CI 使用专用 runner，Linux CI 分别启动独立的 Xvfb 和双 seat 的无头 Sway。

```sh
# Linux，需安装 Xvfb、xauth 与 xclip
xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test --no-default-features --features x11,image -- --include-ignored --test-threads=1
# Linux，需安装 sway、swaymsg 与 wl-clipboard，以普通用户运行
tests/with-sway.sh cargo test --no-default-features --features wayland,image -- --include-ignored --test-threads=1
# iOS，需 Apple Silicon、Xcode 和已安装的 iPhone 模拟器运行时
tests/ios-app/run.sh
# Windows 或 macOS，在专用桌面运行
cargo test --features image -- --include-ignored --test-threads=1
```

## 验收与迁移

- [RFC 0001 验收记录与剩余覆盖](docs/rfc-0001-acceptance.zh-CN.md)
- [从 0.3.x 迁移到 1.0](docs/migration-0.3-to-1.0.zh-CN.md)
- [iOS 真机跨应用粘贴授权操作和记录表](docs/ios-device-paste-permission.zh-CN.md)
