# 从 clipboard-rs 0.3.x 迁移到 1.0 会话 API

本指南对应仓库根目录的 `1.0.0-alpha.1`。下游应用可将依赖指向包含 1.0 的 checkout 根目录。以下示例假设两个项目互为同级目录。旧版源码和用法见 [v0.3.6](https://github.com/ChurchTao/clipboard-rs/tree/v0.3.6)。

```toml
[dependencies]
clipboard-rs = { path = "../clipboard-rs" }
```

0.3.x 根包声明的 Rust 1.67 最低版本不适用于此 alpha。当前 CI 使用 stable，项目尚未给 1.0 固定最低 Rust 版本。

Linux 默认编入 X11 和 Wayland。仅部署 X11 时可设 `default-features = false, features = ["x11"]`。原来依赖默认图片处理的应用若要操作像素，请显式加入 `image` feature。PNG 原字节读写可使用默认配置。支持的平台是 Windows、macOS、Linux 桌面的 X11 和 Wayland，以及 iOS。

## 先换句柄，再换返回值

0.3.x 需要引入 `Clipboard` trait，再调 `ClipboardContext::new()?.get_text()`。原来的同步代码可改为下例。异步应用使用 crate 根路径的 `Clipboard` 并在 I/O 方法后加 `.await`。两种句柄都可以克隆，克隆共享同一会话。

```rust,no_run
use clipboard_rs::{blocking, Clipboard, Result};

fn paste(cb: &blocking::Clipboard) -> Result<Option<String>> {
    cb.read_text()
}

async fn copy(cb: &Clipboard, text: String) -> Result<()> {
    cb.write_text(text).await
}

# fn main() -> Result<()> {
let cb = blocking::Clipboard::open()?;
match paste(&cb)? {
    Some(s) => println!("复制了 {} 字节的文本", s.len()),
    None => println!("当前内容没有文本表示"),
}
# Ok(()) }
```

`Some(String::new())` 是确实复制过的空串。旧代码若用 `unwrap_or_default()` 处理读取失败，迁移时应分别处理空串、格式缺失和系统错误。X11 和 Wayland 应由应用状态持有会话，直到允许其他程序停止粘贴为止。函数返回就销毁最后一个句柄的“一次性复制”需要调整生命周期。

## 把旧调用映射到项与表示

| 0.3.x | 1.0 | 迁移时要决定的事 |
| --- | --- | --- |
| `get_text / set_text` | `read_text / write_text` | 读返回 `Result<Option<String>>`，写替换整份剪贴板 |
| `available_formats / has` | `inspect()?.items()`，逐项看 `formats()` | 当前有哪些表示由 offer 描述。后端能否支持某种操作由 `capabilities()` 描述 |
| `set(Vec<ClipboardContent>)` | `write(Item)` 或 `write_items(Vec<Item>)` | 同一选区的文本、HTML、图像放进一个项。独立条目分别建项。Windows、X11、Wayland 遇到多项会返回 `Unsupported` |
| `get(&[ContentFormat])` | `read_preferred` 或 `inspect + read_item` | 只消费一种表示时用前者。归档同一项的多个表示时用后者 |
| `get_html / set_html` | `Format::HtmlFragment`、`Item::html_fragment` | 输入输出是 HTML 片段。Windows 的 CF_HTML 偏移和头由后端处理 |
| `get_rich_text / set_rich_text` | `Format::Rtf`、`Value::Rtf(Vec<u8>)` | 按原编码保存字节；已有 UTF-8 字符串可用 `into_bytes()` |
| `get_buffer / set_buffer` | `named_format`、`Format::Native`、`Value::Native` | 每个独立会话分别解析名称，或沿用该会话枚举出的标识。Apple 使用 UTI，Wayland 使用 MIME |
| `get_files / set_files` | `read_files / write_files` | 改用有序的绝对 `PathBuf`，交给库完成路径转义。清空用 `clear()`。Apple 可能把文件列表映射成多个原生项 |
| `get_image / set_image`、`RustImageData` | `Format::Png / Value::Png` 或 `Format::Rgba8 / Value::Rgba8` | 已编码 PNG 可直接保留原字节。像素转换需要 `image`，得到非预乘 alpha 的 RGBA8；编辑和缩放由应用处理 |
| `ClipboardWatcherContext`、handler、shutdown 通道 | `subscribe()`、`cancel_handle().cancel()` | 每个消费者单独订阅，取消只唤醒并终止该订阅 |

下面是一段复制网页选区的完整读写逻辑。连续调用两次 `write` 会让后一次替换前一次。读端先选第一个有交集的项，再按偏好选择其中的表示。如果第一个项只有纯文本，就读该项的文本，即使第二项提供 HTML。

```rust,no_run
use clipboard_rs::{Clipboard, Format, Item, Result, Value};

async fn copy_selection(cb: &Clipboard) -> Result<Option<Value>> {
    cb.write(Item::new().text("Rust").html_fragment("<b>Rust</b>")).await?;
    cb.read_preferred(&[Format::HtmlFragment, Format::Text]).await
}
```

历史记录工具可以显式保存同一项的所有目标表示。示例选择跳过损坏的单个表示；如果读取整组时发生 `Changed`，让调用方重新枚举。另开会话得到的 offer 和原生标识不可混用。

```rust,no_run
use clipboard_rs::{blocking::Clipboard, ClipboardError, Format, Result, Value};

fn first_item(cb: &Clipboard) -> Result<Vec<Value>> {
    let offer = cb.inspect()?;
    if offer.items().is_empty() { return Ok(vec![]); }
    let mut values = Vec::new();
    for slot in cb.read_item(&offer, 0, &[Format::HtmlFragment, Format::Text])? {
        match slot.value {
            Ok(Some(value)) => values.push(value),
            Ok(None) | Err(ClipboardError::InvalidData(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(values)
}
```

## 用订阅替换监听线程和停止通道

先订阅，再读取界面的初始状态。阻塞入口返回迭代器，异步入口返回 `Stream`，用应用已有的 `StreamExt::next().await` 消费即可。下面把取消句柄交给窗口或服务的关闭逻辑，工作线程在空闲时也可以被唤醒。

```rust,no_run
use clipboard_rs::{blocking::Clipboard, CancelHandle, Result};
use std::thread::{self, JoinHandle};

fn watch(cb: Clipboard) -> Result<(CancelHandle, JoinHandle<Result<()>>)> {
    let events = cb.subscribe()?;
    let cancel = events.cancel_handle();
    let task = thread::spawn(move || {
        for change in events {
            let change = change?;
            println!("更新 {}，当前文本为 {:?}", change.sequence, cb.read_text()?);
        }
        Ok(())
    });
    Ok((cancel, task))
}
# fn main() -> Result<()> {
let (cancel, task) = watch(Clipboard::open()?)?;
// 在窗口或服务关闭时执行
cancel.cancel();
task.join().expect("监听线程退出异常")?;
# Ok(()) }
```

慢消费者可能只收到最近的通知，`coalesced` 表示库观察到了合并。只丢弃取消句柄会保留订阅，丢弃订阅或显式取消会结束它。断连可能产生一次终止错误。读取到的载荷属于读取当时的剪贴板。

## 迁移错误处理和平台配置

- 按 `ClipboardError` 匹配，并为 `#[non_exhaustive]` 保留通配分支。`Busy` 或 `Timeout` 可由业务决定是否重试。`PartialWrite { committed, cause }` 表示发布已开始，旧内容可能已经消失，即使 `committed` 为空也先重新读取现状。
- 用 `Options::new().timeout(...).max_bytes(...).poll_interval(...)` 替换旧的平台专用配置。默认分别为 5 秒、每次调用合计 64 MiB、500 ms。像素按解码大小计，PNG 按编码长度计。
- 需要特定 Linux 后端时用 `backend(Backend::X11)` 或 `backend(Backend::Wayland)`。指定 Wayland seat 后，读、写、清空和监听作用于该 seat。X11 缺少 XFixes 时仍可读写，可用 `capabilities().watch()` 检查监听能力。
- Windows、macOS、iOS 由系统保管成功提交的内容。iOS 在主线程使用异步入口，阻塞式 I/O 会返回 `WouldBlock`。系统可能要求用户授权读取另一个应用复制的内容。[iOS 真机跨应用粘贴授权步骤](ios-device-paste-permission.zh-CN.md)
