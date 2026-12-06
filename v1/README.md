# clipboard-rs 1.0 alpha

本目录是 [RFC 0001](../docs/rfcs/0001-clipboard-api.zh-CN.md) 的第一阶段实现。它与仓库根目录的 0.3.x 独立构建。在下游项目的 Cargo.toml 中将 `clipboard-rs` 的 `path` 指向此目录即可使用。

Windows 和 Linux X11 已实现同步、异步文本、HTML 片段、RTF、PNG 字节及原生字节格式的读写。用 `Item` 一次提交同一内容的不同表示，使用 `inspect` 和 `read_item` 获取逐格式结果。当前后端都只支持单项。文件列表、像素转换、Apple 和 Wayland 后端属于后续阶段。

```rust
use clipboard_rs::{blocking::Clipboard, Format, Item, Result, Value};

fn copy_and_read(clipboard: &Clipboard) -> Result<Option<Value>> {
    clipboard.write(Item::new().text("Rust").html_fragment("<b>Rust</b>"))?;
    clipboard.read_preferred(&[Format::HtmlFragment, Format::Text])
}
```

异步应用使用 `clipboard_rs::Clipboard`，在相同 I/O 方法后使用 `.await`。同步订阅实现 `Iterator`，异步订阅实现 `Stream`。二者均可用 `subscription.cancel_handle().cancel()` 从其他线程唤醒并终止单个订阅。

在 X11 上，保留至少一个会话句柄以供其他程序粘贴。最后一个句柄释放后，selection owner 退出。Windows 提交的数据由系统持有。X11 的 offer 以所有者窗口检查已知变化，一律标记为 `BestEffort`，同一 owner 的连续更新可能无法据此区分。Windows 允许获取有效序列号时标记为 `Checked`。

## 验证

在本目录执行 `cargo test --lib` 检查平台无关契约。集成测试会替换剪贴板内容，Windows CI 使用专用桌面，Linux CI 使用独立的 Xvfb。

```sh
# Linux，需安装 Xvfb、xauth 与 xclip
xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test -- --include-ignored --test-threads=1
# Windows，在专用桌面运行
cargo test -- --include-ignored --test-threads=1
```
