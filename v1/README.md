# clipboard-rs 1.0 alpha

本目录是 [RFC 0001](../docs/rfcs/0001-clipboard-api.zh-CN.md) 的桌面后端实现。它与仓库根目录的 0.3.x 独立构建。在下游项目的 Cargo.toml 中将 `clipboard-rs` 的 `path` 指向此目录即可使用。

Windows、macOS、X11 和 Wayland 共用同步与异步 API。单个 `Item` 可以同时提交文本、HTML 片段、RTF、PNG 和原生字节。`inspect()` 枚举项及其表示，`read_item()` 读取指定项，`read_preferred()` 先选首个匹配项，再按调用方偏好选格式。`read_files()`、`write_files(Vec<PathBuf>)` 按顺序读写本地绝对路径。macOS 将多个文件展开为多个项，单个文件也可以与文本和图像放在同一项。

启用可选的 `image` feature 后，通过 `Value::Rgba8(image::RgbaImage)` 写入紧密排列、非预乘 alpha 的 RGBA，通过 `Format::Rgba8` 读取像素。Windows 发布 DIBV5，macOS 发布 TIFF，X11 与 Wayland 发布 BMP。读取也支持从 PNG 转换，`Format::Png` 始终返回已有的 PNG 原字节。

| 后端 | 内容与所有权 | 监听与一致性 |
| --- | --- | --- |
| Windows | 单项，系统持有提交的数据 | 系统消息，有有效序列号时为 `Checked` |
| macOS | `write_items` 一次写入多项，系统保留各项的表示与顺序 | 按 `poll_interval` 观察 `changeCount`，默认 500 ms，offer 为 `Checked` |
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

应用私有格式使用平台原生名称。例如 macOS 上可用 UTI `org.example.clipboard`，Wayland 上可用 MIME 类型 `application/x-example`。

X11 和 Wayland 上要保留至少一个会话句柄，让其他进程可以粘贴。Linux 默认启用 `x11` 和 `wayland`，可分别关闭。在 Wayland 桌面优先使用 ext-data-control，也支持 wlr-data-control。使用 `Options::new().backend(Backend::Wayland).seat("seat0")` 可以绑定指定 seat，后续读、写、清空和监听都作用于该 seat。

## 验证

在本目录执行 `cargo test --lib` 检查平台无关契约。集成测试会替换剪贴板内容，Windows 和 macOS CI 使用专用 runner，Linux CI 分别启动独立的 Xvfb 和双 seat 的无头 Sway。

```sh
# Linux，需安装 Xvfb、xauth 与 xclip
xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test --no-default-features --features x11 -- --include-ignored --test-threads=1
# Linux，需安装 sway、swaymsg 与 wl-clipboard，以普通用户运行
tests/with-sway.sh cargo test --no-default-features --features wayland -- --include-ignored --test-threads=1
# Windows 或 macOS，在专用桌面运行
cargo test -- --include-ignored --test-threads=1
```
