# RFC 0001 · 剪贴板会话、内容表示与变更订阅

**状态**　已接受（2026-12-06）。**范围**　下一破坏性版本的 Rust 公共接口。第一阶段从 Windows 与 X11 开始。1.0 实现在仓库根目录。现状与测量见[大版本审查报告](../major-version-review.zh-CN.md)。

**决议**　普通复制粘贴只需一个句柄。复制网页选区时，把文本和 HTML 放进同一个 `Item`。粘贴方先查看有哪些项，再从选定的项读取需要的表示。监听返回可独立取消的订阅。平台负责映射系统格式，不能无损完成的操作通过类型化错误交还调用者。

维护者确认先选内容项，再按同一项内的格式偏好读取。X11 和 Wayland 由会话在持有 selection 期间持续提供数据。

## 1. 同步和异步复制文本

命令行程序可以直接使用阻塞入口。下面的函数在同一会话中读回刚写入的文本。两次调用之间若有其他应用复制内容，读到的是当时的剪贴板。

```rust
use clipboard_rs::{blocking::Clipboard, Result};

fn copy_then_read() -> Result<Option<String>> {
    let clipboard = Clipboard::open()?;
    clipboard.write_text("你好，Rust")?;
    clipboard.read_text()
}
```

异步应用使用 crate 根路径的句柄。在应用已有的 executor 中运行这个函数即可。

```rust
use clipboard_rs::{Clipboard, Result};

async fn copy_then_read() -> Result<Option<String>> {
    let clipboard = Clipboard::open().await?;
    clipboard.write_text("你好，Rust").await?;
    clipboard.read_text().await
}
```

两个入口默认均可用，方法、错误和完成条件一致。异步入口返回的 future 在等待系统响应时让出执行线程。核心 API 使用标准 `Future` 和 `futures_core::Stream`，同步调用无需创建异步 runtime。两种 `Clipboard` 都是 `Clone + Send + Sync`，克隆共享已打开的会话。独立调用 `open` 得到独立的会话身份，但访问同一系统剪贴板时仍会相互影响。会话 I/O 返回的 future 实现 `Send`，可随任务在线程间迁移。借用句柄的 future 受借用期限约束，需要跨任务长期持有时，将克隆的句柄移入任务。原生对象的线程亲和性由实现维护。

`read_text()` 按系统项顺序返回第一个提供文本表示的项。`Ok(None)` 表示没有文本，`Ok(Some(String::new()))` 表示确实复制了空串。若已经选中的表示读取失败，返回对应错误。调用者无需先做一次 `has` 查询。

## 2. 用多个表示复制同一段网页选区

```rust
use clipboard_rs::{Clipboard, Item, Result};

async fn copy_selection(clipboard: &Clipboard) -> Result<()> {
    let item = Item::new()
        .text("Rust 文档")
        .html_fragment(r#"<a href="https://doc.rust-lang.org/">Rust 文档</a>"#);
    clipboard.write(item).await
}
```

`write` 替换整个剪贴板。在这次复制之后，粘贴到文本框可得到“Rust 文档”，支持 HTML 的编辑器可选择链接表示。若分两次调用 `write`，第二次会替换第一次的内容。`write_text` 等价于提交一个只有文本的 item。Windows 的 CF_HTML 头由后端生成。读取 `HtmlFragment` 返回片段，有完整文档且没有明确片段边界时返回完整 HTML 内容。需要保留封装、来源地址或原始偏移的工具可读原生格式。

复制两条互相独立的内容使用 `write_items`，系统项顺序与输入顺序一致。

```rust
use clipboard_rs::{blocking::Clipboard, Item, Result};

fn copy_two_entries(clipboard: &Clipboard) -> Result<()> {
    let first = Item::new().text("第一条");
    let second = Item::new().text("第二条");
    clipboard.write_items(vec![first, second])
}
```

后端无法保留两项边界时，在修改前返回 `Unsupported`。调用者可自行决定是否改成一段换行文本。空批次或无表示的 item 返回 `InvalidInput`。清空使用 `clear()`。同一 item 重复设置同一逻辑格式，以最后一次为准。两个不同格式若最终争用同一原生格式且载荷冲突，在提交前返回 `InvalidInput`。

## 3. 粘贴时优先 HTML，并保留同一项的文本回退

普通编辑器通常只消费一种表示，用 `read_preferred` 就够了。

```rust
use clipboard_rs::{blocking::Clipboard, Format, Result, Value};

fn paste_selection(clipboard: &Clipboard) -> Result<Option<Value>> {
    clipboard.read_preferred(&[Format::HtmlFragment, Format::Text])
}
```

先取系统顺序中第一个与请求有交集的 item，再按调用者列出的格式优先级读取，成功后立刻停止。格式缺失可继续尝试同项的下一种表示，解码失败、超时或已知的内容变化直接返回错误。所有项都没有候选格式时返回 `Ok(None)`。空或重复的偏好列表返回 `InvalidInput`。`read_text` 等价于只请求 `Format::Text` 并取出字符串。

`inspect()` 返回 `Offer`，记录当时的项顺序、每项提供的格式和可用的变化标识。只枚举元数据。`read_item(&offer, index, formats)` 在同一项上读取请求的多个表示。这能让历史记录工具把 HTML 和纯文本归到正确的条目下。

```rust
use clipboard_rs::{Clipboard, Format, Result, Value};

async fn preferred_content(clipboard: &Clipboard) -> Result<Option<Value>> {
    let offer = clipboard.inspect().await?;
    let Some(index) = offer.items().iter().position(|item|
        item.formats().contains(&Format::HtmlFragment)
            || item.formats().contains(&Format::Text)
    ) else {
        return Ok(None);
    };

    let formats = [Format::HtmlFragment, Format::Text];
    for slot in clipboard.read_item(&offer, index, &formats).await? {
        if let Some(value) = slot.value? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}
```

返回的每个 `ReadSlot` 都包含 `format` 和 `value: Result<Option<Value>>`，顺序与请求一致。上例仅在格式缺失时回退，遇到损坏的 HTML 则报告错误。若产品愿意在 HTML 损坏时用纯文本，可以单独匹配该槽的 `InvalidData`。API 会读全部指定表示。仅需一种时可根据 `formats()` 传入单元素切片。同步调用是 `clipboard.read_item(&offer, index, &formats)?`。

- 外层错误表示整次读取不可用，例如会话失效或已检测到 `Changed`。此时丢弃当次读取，重新 `inspect`。单个表示的解码失败放在对应槽内，同项的其他格式仍可用。
- 索引越界、重复请求格式、使用其他会话的 offer 返回外层 `InvalidInput`。空格式切片在通过会话与索引检查后返回空向量。
- `offer.consistency()` 为 `Checked` 时，后端能绑定仍然有效的原生 offer，或核实读取前后的代次与枚举时一致。发现变化即整体返回 `Changed`。为 `BestEffort` 时只能检测已知变化，调用者可拒绝这种精度。一次 `inspect` 不会复制全部载荷，也不会锁住系统剪贴板直到 `Offer` 被释放。

### 文件、图片和原生格式

| 需求 | 调用及返回约定 |
| --- | --- |
| 本地文件 | `write_files(Vec<PathBuf>)`、`read_files() -> Result<Option<Vec<PathBuf>>>`。这两个便利方法显式投影为一张有序文件列表，允许后端映射为多个原生文件项。逐项读取用 `Format::Files` 保留原生项边界。相对路径或空输入返回 `InvalidInput`。本地路径保持操作系统编码，URI 的转义由后端处理。远程 URI 不可转换为本地路径时，整个文件表示返回 `InvalidData`，原始 URI 列表可通过对应原生格式读取。 |
| 已编码图像 | `Value::Png(Vec<u8>)` 和 `Format::Png` 表示已编码的 PNG 字节。PNG 透传路径不要求解码器。只有位图可用时，不将它枚举为已有的 PNG。可选 `image` feature 增加 `Format::Rgba8` 与 `Value::Rgba8(RgbaImage)`，用于显式像素转换。 |
| 富文本 | `Value::Rtf(Vec<u8>)` 保留 RTF 的字节编码。纯文本和 HTML 片段是 Rust `String`。 |
| 应用私有数据 | `clipboard.named_format(name)?` 创建当前后端命名空间中的格式标识。相同名称在不同平台需要由应用约定映射。`Format::Native(id)` 用于精确读取，`Value::Native(id, bytes)` 用于提交。枚举得到的标识可直接在本会话使用，包括 Windows 的预定义格式。不能安全导出为字节的原生对象返回 `Unsupported`。 |

```rust
use clipboard_rs::{blocking::Clipboard, Item, Result, Value};

fn copy_png(clipboard: &Clipboard, png: Vec<u8>) -> Result<()> {
    clipboard.write(Item::new().with(Value::Png(png)))
}
```

`Item::with(Value::Files(paths))` 要求这些路径作为**同一个 item 的一种表示**发布。若某后端只能把多个路径展开为多个项，则拒绝该组合。只需复制一组文件的应用使用上表的 `write_files`。这样同一项内的文本、HTML 和文件不会在隐式展开后被配错。

## 4. 监听变化与取消

`subscribe()` 成功返回时监听已就绪。此后观察变化，初始内容通过 `inspect` 或 `read_text` 主动获取。需要“初始状态加后续更新”的界面先订阅，再读取当前状态，并允许首次通知触发重复刷新。事件含会话内递增的 `sequence` 和 `coalesced` 标志。读载荷时得到当时的系统内容。

### 从另一线程取消阻塞监听

```rust
use clipboard_rs::{blocking::Clipboard, Result};
use std::{io, thread};

fn watch_until_enter() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let clipboard = Clipboard::open()?;
    let events = clipboard.subscribe()?;
    let cancel = events.cancel_handle();
    let worker = thread::spawn(move || -> Result<()> {
        for event in events {
            println!("剪贴板变化 {}", event?.sequence);
        }
        Ok(())
    });

    let input = io::stdin().read_line(&mut String::new());
    cancel.cancel(); // 即使剪贴板一直没变，也会唤醒迭代器
    worker.join().expect("监听线程意外退出")?;
    input?;
    Ok(())
}
```

### 异步等待事件或应用的关闭信号

```rust
use clipboard_rs::{Clipboard, Result};
use futures_util::StreamExt;
use std::future::Future;

async fn watch_until(clipboard: &Clipboard, stop: impl Future<Output = ()>) -> Result<()> {
    let mut events = clipboard.subscribe().await?;
    let cancel = events.cancel_handle();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => {
                cancel.cancel();
                break;
            }
            event = events.next() => match event {
                Some(event) => println!("剪贴板变化 {}", event?.sequence),
                None => break,
            }
        }
    }
    Ok(())
}
```

示例使用 Tokio 的宏和 `futures-util`，它们是示例应用的依赖。其他 executor 可通过同一个 `Stream` 消费事件，也可以由另一任务直接调用 `cancel()`。

| 动作 | 调用者可以依赖的结果 |
| --- | --- |
| `cancel_handle().cancel()` | 可跨线程、可重复调用，立即标记该订阅终止并唤醒等待者，丢弃未交付事件。下一次取事件得到 `None`。已交付的事件仍归消费者所有。其他订阅和读写继续工作。 |
| 丢弃 `Subscription` | 与显式取消拥有相同的退订效果。`Drop` 不阻塞等待原生资源回收。最后一个订阅结束后，后端撤销对应监听。只丢弃 `CancelHandle` 不影响订阅。 |
| 丢弃一个待完成的 `next()` future | 保留订阅和未交付事件，可在下一次 `next()` 继续等待，适用于 `select!`。 |
| 消费速度落后 | 每个订阅最多保留一条待交付通知。新通知覆盖待交付通知时标记 `coalesced = true`。系统自身可能合并事件，轮询也可能跨过多次复制。该标志只说明库观察到的合并。 |
| 后端断开 | 向仍存活的订阅交付一次终止错误，随后持续返回 `None`。取消已生效时直接结束。同一进程自己写入的变更也在监听范围内。 |

## 5. 平台差异如何进入调用代码

下表是**目标支持契约**。实际能力由已打开的会话报告，取决于编译后端、桌面协议和应用状态。`capabilities()` 描述操作能力。`inspect()` 描述此刻剪贴板上有什么。

| 后端 | item 与表示 | 监听与使用条件 | 成功写入后的责任 |
| --- | --- | --- | --- |
| Windows | 一个逻辑项可有多个格式，多个独立项返回 `Unsupported`。区分预定义 ID、注册格式及需要专门转换的句柄。 | 计划使用系统变化消息。打开剪贴板发生争用时可返回 `Busy`。 | 首版采用预先提交的数据，提交成功后由系统持有。[Win32 剪贴板格式](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats) |
| macOS | 保留 NSPasteboard 的项顺序，每项可有多种表示。 | 计划以 `changeCount` 轮询，运行时报告 `Polling`。 | 首版将准备好的内容写入系统粘贴板。[NSPasteboard 的项](https://developer.apple.com/documentation/appkit/nspasteboard/pasteboarditems) |
| iOS | 保留 UIPasteboard 的项及每项的表示。具体格式按操作查询。 | 按应用生命周期提供前台观察。读取受系统粘贴授权约束，可识别的拒绝通过 `PermissionDenied` 返回。 | 使用立即提交的 items。同步操作若必须回调当前被阻塞的 UI 线程，立即返回 `WouldBlock`，应用可转用异步入口。[UIPasteboard 的项](https://developer.apple.com/documentation/uikit/uipasteboard/items) |
| X11 | 每个 selection 是一个逻辑项，提供多个 target。支持选择 Clipboard 或 Primary。 | 使用 XFixes 的会话可报告 `Events`。读写与监听能力独立。 | 取得所有权并能服务请求即算成功。进程或会话退出后的可粘贴性取决于其他管理器是否接管。[ICCCM selections](https://www.x.org/releases/current/doc/xorg-docs/icccm/icccm.html) |
| Wayland | 每个选定 seat 的 selection 提供一个逻辑项及多个 MIME 类型。Primary 按协议探测。 | compositor 提供所需 data-control 能力时可观察 selection 事件。缺少能力时报告不可用。 | 会话在收到请求时提供数据，直到被取代或关闭。读、写、清空、监听始终作用于同一 seat。[data-control 协议](https://wayland.app/protocols/ext-data-control-v1) |

例如，Linux 桌面工具可以指定 Wayland、seat 与 selection，并分别判断能否监听、能否写 HTML。

```rust
use clipboard_rs::{Backend, Clipboard, Format, Options, Result, Selection, WatchSupport};

async fn open_wayland() -> Result<Clipboard> {
    let clipboard = Options::new()
        .backend(Backend::Wayland)
        .seat("seat0")
        .selection(Selection::Clipboard)
        .open()
        .await?;
    let caps = clipboard.capabilities();
    println!("后端 {:?}，可写 HTML {}", caps.backend(), caps.can_write(&Format::HtmlFragment));
    if caps.watch() == WatchSupport::Unavailable {
        println!("此会话只能手动刷新");
    }
    Ok(clipboard)
}
```

- 默认 `Options::new()` 使用自动后端和普通剪贴板。Linux 在可用的 Wayland 后端与 X11 间选择，优先探测当前 Wayland 会话。仅在打开阶段、候选后端未提供所需能力或无法连接时尝试下一候选。明确的授权拒绝直接返回。默认打开只要求所选剪贴板可用，监听能力单独查询。显式指定后端时严格使用该后端。打开后始终保持选定后端。所有候选均失败时，错误保留逐个候选的原因。
- 指定 seat 只适用于 Wayland。未指定时绑定一个 seat 并保持到会话结束。显式指定的平台或 selection 未编译或不受支持时返回 `Unsupported`，指定的 seat 在当前会话中不存在时返回 `Unavailable`。平台枚举值可在所有编译目标上引用，应用可共享配置文件。
- `caps.can_read/can_write` 表示后端具备格式转换能力。它们不保证该格式当前存在、系统已授权或此次提交必定成功。复杂组合仍由写入前验证。后台暂停后恢复的订阅只承诺刷新到可见的最新状态。
- 成功写入的内容至少由相应平台或会话接手。依赖 owner 的后端上，应用应保留一个 `Clipboard` 句柄，直到允许失去内容。最后一个句柄释放后，后端在结束在途操作后释放所有权、连接和工作线程。会话内的订阅随之结束并唤醒等待者。`Offer`、`CancelHandle` 和闲置订阅自身不延长 owner 的寿命。

## 6. 公开签名索引

表中的 `Result<T>` 是 `std::result::Result<T, ClipboardError>`。I/O 方法均借用 `&self`，构造函数除外。异步列给出实际签名形状，阻塞入口放在 `clipboard_rs::blocking`。数据类型、选项、能力和错误由两个入口共用。Linux 默认启用 `x11`、`wayland` 两个可独立关闭的后端 feature，全部关闭时打开会话返回 `Unsupported`。像素适配 `image` 为 opt-in，原始字节和 PNG 透传始终可用。

| 异步接口 | 同步接口与返回值 |
| --- | --- |
| `Clipboard::open() -> impl Future<Output = Result<Clipboard>>` | `blocking::Clipboard::open() -> Result<blocking::Clipboard>` |
| `Options::open(self)` 与上行相同 | `Options::open_blocking(self) -> Result<blocking::Clipboard>` |
| `async fn read_text(&self) -> Result<Option<String>>`，`async fn write_text(&self, text: impl Into<String> + Send) -> Result<()>` | 同名、同参数和结果，去掉 `async` |
| `async fn read_preferred(&self, formats: &[Format]) -> Result<Option<Value>>` | 同名同步方法，按需读取第一个可用表示 |
| `async fn inspect(&self) -> Result<Offer>`，`async fn read_item(&self, offer: &Offer, index: usize, formats: &[Format]) -> Result<Vec<ReadSlot>>` | 同上 |
| `async fn write(&self, item: Item) -> Result<()>`，`async fn write_items(&self, items: Vec<Item>) -> Result<()>`，`async fn clear(&self) -> Result<()>` | 同上 |
| `async fn read_files(&self) -> Result<Option<Vec<PathBuf>>>`，`async fn write_files(&self, paths: Vec<PathBuf>) -> Result<()>` | 同上 |
| `async fn subscribe(&self) -> Result<Subscription>` | `fn subscribe(&self) -> Result<blocking::Subscription>` |
| `fn capabilities(&self) -> &Capabilities`，`fn named_format(&self, name: &str) -> Result<NativeFormat>` | 同签名，两者只查会话元数据或构造标识。原生注册推迟到 I/O 阶段。 |

| 公共类型 | 成员与约束 |
| --- | --- |
| `Item` | `new() -> Self`，`with(self, value: Value) -> Self`，`text(self, impl Into<String>) -> Self`，`html_fragment(self, impl Into<String>) -> Self`。builder 只移动或收集数据，提交时统一验证。 |
| `Format`、`Value` | 成对变体为 `Text/String`、`HtmlFragment/String`、`Rtf/Vec<u8>`、`Png/Vec<u8>`、`Files/Vec<PathBuf>`。例如无载荷的 `Format::Text` 对应 `Value::Text(String)`。`Format::Native(NativeFormat)` 对应 `Value::Native(NativeFormat, Vec<u8>)`。启用像素支持时 `Format::Rgba8` 对应 `Value::Rgba8(image::RgbaImage)`，每通道 8 位、非预乘 alpha、每行紧密排列的 RGBA。 |
| `NativeFormat` | 不透明、可克隆、可比较，`name(&self) -> &str` 提供展示名。身份包含会话和后端原生标识。传错会话返回 `InvalidInput`，标准数字 ID 保持原身份。 |
| `Offer`、`ItemInfo`、`ReadSlot` | `Offer::items(&self) -> &[ItemInfo]`，`Offer::consistency(&self) -> Consistency`，`ItemInfo::formats(&self) -> &[Format]`。可用的规范格式与原生标识同时列出，各格式去重。`ReadSlot { pub format: Format, pub value: Result<Option<Value>> }`。 |
| `Options` | `new()` 与 `default()` 等价。消费 self 的 builder 包括 `backend(Backend)`、`selection(Selection)`、`seat(impl Into<String>)`、`timeout(Duration)`、`max_bytes(usize)`、`poll_interval(Duration)`，均返回 `Self`。 |
| `Backend`、`Selection` | `Backend::{Auto, Windows, MacOs, Ios, X11, Wayland}`，`Selection::{Clipboard, Primary}`。`Capabilities::backend()` 始终返回实际后端。 |
| `Capabilities` | `backend() -> Backend`、`can_read(&Format) -> bool`、`can_write(&Format) -> bool`、`multiple_items() -> bool`（可提交多个独立项）、`watch() -> WatchSupport`。均借用 `&self`。`WatchSupport::{Events, Polling, Unavailable}`，`Consistency::{Checked, BestEffort}`。 |
| `Subscription`、`Change`、`CancelHandle` | 异步订阅为 `Send + Unpin + Stream<Item = Result<Change>>`，同步订阅为 `Send + Iterator<Item = Result<Change>>`。两者均有 `cancel_handle(&self) -> CancelHandle`，单消费者。`CancelHandle: Clone + Send + Sync`，有 `cancel(&self)`。`Change { pub sequence: u64, pub coalesced: bool }`。 |

## 7. 失败、超时和写入边界

`ClipboardError` 是实现 `std::error::Error + Send + Sync + 'static` 的 `#[non_exhaustive]` 枚举。调用者可匹配以下变体，并保留通配分支。除下表的 `PartialWrite` 外，各变体统一携带一个不透明的 `ErrorContext`，匹配写法如 `ClipboardError::Busy(_)`。`ErrorContext::backend(&self) -> Option<Backend>` 和 `native_code(&self) -> Option<i64>` 提供结构化诊断。有底层错误时通过 `source()` 暴露，`PartialWrite` 的直接来源是 `cause`。

| 变体 | 调用者的处理依据 |
| --- | --- |
| `InvalidInput`、`Unsupported` | 输入有误，或目标平台不能表示该操作。预检失败保留原内容。 |
| `Busy`、`Timeout`、`WouldBlock` | 系统正被占用、操作超过截止时间、或同步等待会阻塞所需的 UI 调度。 |
| `PermissionDenied`、`Unavailable` | 系统拒绝访问，或后端、seat、连接不可用。 |
| `Changed`、`InvalidData`、`TooLarge` | 重新枚举、处理该表示的格式错误、或根据应用预算调整上限。 |
| `PartialWrite { committed: Vec<WrittenFormat>, cause: Box<ClipboardError> }` | 原内容已被清空或发布已开始，随后失败。`WrittenFormat { pub item_index: usize, pub format: Format }` 按输入顺序只列确认已提交的输入表示。列表可为空，此时旧内容也可能已消失。读取现状后再决定是否重试。 |
| `Backend` | 其余原生故障。 |

先完成可预检的格式映射、限制检查及编码，再进入原生提交阶段。独立会话和外部进程可竞争。单会话对写入串行提交，读操作按可用一致性执行。写入返回成功表示全部输入项和表示已发布，或后端已取得所有权且能响应请求。取消一个排队写入的 future 可撤销尚未开始的请求。进入不可撤销阶段后，即使等待方退出，后端仍须结束提交并释放锁。丢弃读 future 会清理传输，后续请求不会消费其迟到的响应。

默认等待上限为 **5 秒**，单次读写调用的载荷预算为 **64 MiB**，轮询间隔为 **500 ms**。三项均可覆盖，零值在打开时返回 `InvalidInput`。等待上限覆盖排队、系统争用及等待提供方，监听的空闲等待不受此上限影响。无法中断的原生提交须先收尾才能报告最终结果。字节预算按本次调用请求的表示合计，像素表示按解码后的字节数预检，已编码 PNG 按编码长度计。超出预算时停止继续拉取数据，整次调用返回 `TooLarge`。原生事件后端忽略轮询间隔。队列和分块传输按上限施加背压。

## 8. 接受接口时一并冻结的验收用例

1. 同步和异步客户端交叉读写空文本、普通文本及自定义字节，验证缺失、空值和错误可以区分。已编码 PNG 原字节往返保持一致。
2. 文本与 HTML 一次写入后属于同一项。模拟两个独立项分别只含 HTML 和文本，`read_item` 不串项。模拟同项 HTML 损坏时文本槽仍可用。
3. 不支持多 item 的后端拒绝 `write_items` 并保留旧内容。注入清空后的首次和中途提交失败，分别验证空和非空的 `PartialWrite.committed`。
4. 两个订阅并存，在系统没有任何复制事件时从其他线程取消其中一个，等待者醒来，另一个仍能收到变化。另测等待前取消、重复取消、慢消费者、断连以及丢弃待完成的 `next()`。
5. 严格指定 Wayland 时连接失败即返回错误。用两个 seat 验证读取、清空和监听只影响已选 seat。用 X11 跨进程读取超过单请求容量的数据，并验证取消后下一次读取不受残留事件影响。
6. 对 Checked offer，在枚举和读取之间替换内容后返回 `Changed`。验证最后一个句柄关闭后订阅终止、owner 和传输资源最终回收。对依赖 UI 调度的后端验证受限线程上的同步调用可以退出。

迁移时，旧 `get/set(Vec<ClipboardContent>)` 调用需要先判定业务操作包含一个还是多个 item。旧的 handler、监听线程和 shutdown 通道可迁移至订阅和取消句柄。第一阶段用 Windows 与 X11 分别验证立即提交和持续提供数据两种生命周期，再按上表验证 Apple 与 Wayland 后端。
