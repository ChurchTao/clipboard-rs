# clipboard-rs 大版本审查与 API 草案

审查基线为 `0.3.6`、提交 `e055460`。覆盖公共类型、Windows、macOS、iOS、X11、Wayland、示例、测试和 CI。下文标有“实测”和“编译”的结论来自本次运行，其余现状均按源码调用路径判断。新版接口均为提案。

## 优先修复的实现问题

| 优先级 | 位置 | 调用者会遇到什么 | 修改方向 |
| --- | --- | --- | --- |
| P0 | [macOS watcher](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/macos.rs#L33)、[Windows watcher](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/win.rs#L65)、[iOS watcher](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/ios.rs#L41) | `Vec<T>` 持有用户回调，`unsafe impl Send` 却允许任意 `T: ClipboardHandler`。安全 Rust 就能把持有 `Rc` 的回调送到另一线程，即使原线程仍持有它的副本。Windows 还无条件声明了 `Sync`。 | 移除不成立的线程安全承诺。若保留跨线程回调就要求 `T: Send`。原生资源单独核对线程约束，公开句柄尽量依赖自动 trait。 |
| P1 | [Windows 批量写入](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/win.rs#L411)、[单独写图](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/win.rs#L379) | 批量写已经打开并清空剪贴板，遇图又调用会打开和清空的 `set_image`。图片前面写入的格式可能消失，各分支失败后仍继续，最终返回成功。获取剪贴板守卫的多处 `map_err` 也缺少 `?`。 | 提前完成可能失败的编码，一次打开、一次清空，在同一守卫下写全部格式。返回具体失败项和已经提交的格式。 |
| P1 | [macOS 写入](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/macos.rs#L167) | **macOS 实测。** 在剪贴板原有文本时，用批量 `set` 只写一个不存在的文件，调用返回 `Ok(())`，之后文本和文件均不可用。代码先清空，再丢弃文件写入错误。图片编码和若干设置表示的布尔结果也被忽略。 | 先构造并验证整批原生 item，再清空并提交。定义无效路径、编码失败和部分提交的语义。 |
| P1 | [iOS 写入](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/ios.rs#L105)、[单格式入口](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/ios.rs#L251) | 批量写把每种格式各做成一个字典。复制同一段文字的 HTML 和纯文本会生成两个 item。仅写 `Other` 时会被过滤成空数组，替换既有内容后仍报成功。单独 `set_buffer` 却支持它。单独 HTML、RTF 写入和批量读取返回不支持。 | 同一 item 的表示进同一个字典，单格式和批量入口共用实现，按读、写、监听分别公布能力。[Apple 对 items 的定义](https://developer.apple.com/documentation/uikit/uipasteboard/items) |
| P1 | [X11 服务线程](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L319)、[事件循环](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L396) | 每次创建上下文都打开两条 X 连接、建两个窗口，并启动持有强 `Arc` 的后台线程。丢弃上下文没有停止或唤醒路径。进程持续运行且 X 连接正常时，重复创建只读句柄也会累积这些资源。 | 明确 selection owner 的寿命，复用会话。句柄、待提供的数据和线程各有释放条件，最终关闭可以唤醒并回收线程。 |
| P1 | [X11 发送](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L149)、[读取](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L338) | owner 对整个数据只发一次 `change_property8`，超过单请求容量的图片无法按 INCR 交给其他进程。单次请求出错还可能沿 `?` 退出整个 owner 循环。读侧多次请求共用一个窗口、属性和事件队列，异步并发读容易互相取走应答。 | 实现发送侧 INCR 握手和分块上限。由一个事件循环收包，串行化读取或给传输分配独立属性并路由应答，隔离单请求失败。[ICCCM 大数据传输](https://www.x.org/releases/current/doc/xorg-docs/icccm/icccm.html#large_data_transfers) |
| P1 | [Wayland watcher](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/wayland.rs#L374)、[数据读取](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/wayland.rs#L22) | 用 MIME 集合及全文比较判断变化。连续复制两张仅提供 `image/png` 的不同图片会漏报。空闲时也会反复请求文本。同步管道读到 EOF 才检查停止信号，慢提供方会拖住监听退出。 | compositor 提供 data-control 时订阅 selection 事件，按需读取内容。对传输设置容量与等待上限，使停订可以独立完成。[Wayland selection 事件](https://wayland.app/protocols/ext-data-control-v1#ext_data_control_device_v1:event:selection) |
| P1 | [Windows HTML 读取](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/win.rs#L657) | 读取第三方 CF_HTML 时只检查偏移范围和顺序，之后直接切 UTF-8 字符串。字节偏移落在多字节字符中间会触发 panic。写端维护 fragment 范围，读端只使用 HTML 上下文范围，片段的往返语义也不明确。 | 先按字节校验范围和解码，用类型区分 fragment 与完整文档。无效载荷返回格式错误。 |
| P1 | [X11 文本读取](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L501)、[Windows 批量读](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/win.rs#L271) | X11 将超时和读取失败映射为成功的空串，批量读可以凭空产生一个空文本项。Windows 批量读遇到错误则跳过，结果也可能为空。调用者无法决定该重试、换格式还是接受空值。 | 统一缺失和失败契约。批量读取通过带格式的结果保留失败原因，只有真正的空文本才返回空字符串。 |
| P2 | [X11 watcher](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L765)、[读事件循环](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L219) | watcher 每次先等待停止通道超时，然后只取一个事件，默认每 500 ms 最多消费一个队列事件。积压越多，回调越迟。普通读取在没有立即拿到事件时也会停 50 ms。 | 同时等待 X 连接就绪、停止信号和截止时间，就绪后排空事件。 |
| P2 | [macOS 格式读取](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/macos.rs#L379)、[Windows 格式枚举](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/win.rs#L125) | macOS 批量读会为不同格式分别找首个匹配项，结果可能来自不同 item。Windows 枚举返回格式名，再交给 `get_buffer` 时一律注册名字，预定义的 `CF_UNICODETEXT` 等无法用这个流程还原原始 ID。 | 保留 item 边界。格式描述同时保留可读名称和后端原生标识，使枚举结果可以直接交还给同一后端。 |

### 影响 API 的跨平台差异

- **文件引用目前没有统一的返回值。** Windows、macOS 的常见结果是本地路径，X11 和 Wayland 返回带 `file://` 的 URI。简单拼接前缀无法正确处理空格、`#`、`%` 或非 UTF-8 的 Unix 路径。建议本地文件公开为 `PathBuf`，URI 列表单列。在边界做编码转换并保留文件顺序。若调用者要求本地文件，遇远程 URI 应给出明确结果。[X11](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L864) · [Wayland](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/wayland.rs#L129) · [macOS](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/macos.rs#L335)
- **通用转换会悄悄丢失数据。** `ContentData::as_bytes()` 遇图片返回空切片，遇文件列表只取第一个路径。`RustImageData::empty()` 又允许构造无法编码的图像。用变体匹配或有类型的访问器表达这些情况。提供拥有字节的 RTF 表示，避免把原始富文本强制解成 UTF-8。缩放、保存文件和滤镜交给可选图像适配层。[公共类型](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/common.rs#L44) · [图像 trait](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/common.rs#L106)
- **应当区分后端能力与当前内容。** 能否监听、能否写多个 item、是否支持 primary selection 属于会话能力。当前是否提供 HTML 属于一次读取。Wayland 现在读未指定 seat、清空所有 seat。读写与监听分别创建上下文，还会独立选择后端。新版 builder 应能选择 `Auto / X11 / Wayland`，明确 selection、seat、回退策略和实际选中的后端。[Linux 分派](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/mod.rs#L69) · [Wayland 清空](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/wayland.rs#L95)
- **监听缺少就绪和失败语义。** `start_watch` 阻塞且返回 `()`，X11 初始化和 Windows 创建 monitor 的失败会 panic。回调在监听循环内同步执行，一个慢回调就阻塞所有订阅者。macOS 和 iOS 把合法的初始计数 0 当作哨兵，会漏掉从 0 开始的首次变化。[公开 trait](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/lib.rs#L63) · [X11](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/x11.rs#L742) · [macOS](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/macos.rs#L79)

## 建议的公开 API

为常用操作提供具体的 `Clipboard` 句柄及固有方法。可移植的数据单元是 **一个 item，内含同一内容的多种表示**。例如，网页选区可以同时提供纯文本、HTML 片段和自定义字节。复制三个文件则可以由一个有序文件列表表示。在确实支持多个独立 item 的平台另行开放多 item 写入，不能无损映射时在修改前返回 `Unsupported`。

调用示例使用暂定名称。

```rust
let clipboard = Clipboard::open().await?;
clipboard.write_text("你好").await?;
let text: Option<String> = clipboard.read_text().await?;

let item = Item::new().text("Rust").html_fragment("<b>Rust</b>");
clipboard.write(item).await?;

let mut changes = clipboard.subscribe().await?; // 返回时订阅已就绪
while let Some(change) = changes.next().await {
    let change = change?;
    // 在这里按需读取。慢订阅者可以观察到合并或落后。
}
```

| 操作 | 建议契约 |
| --- | --- |
| 读取 | `Result<Option<T>, ClipboardError>`。缺失是 `Ok(None)`，空文本是 `Ok(Some(String::new()))`。枚举元数据不拉取内容。多格式读取保留 item 边界。支持代次检查的后端，在枚举与取数之间检测到变化时返回 `Changed`。保证不了稳定视图的后端明确标为尽力读取。 |
| 写入 | 单格式方法委托给同一套批量提交实现。先验证、编码，再进入原生提交阶段。重复表示、空批次、多 item 的降级都需明确。清空有独立操作。平台已接受部分格式时返回 `PartialWrite` 并带出已写项，避免承诺跨平台回滚。 |
| 所有权 | `write().await` 的完成点是系统接收或后端取得 selection 并已能服务读取。会话负责在需要时继续提供数据，直到被取代或会话关闭。另行描述进程退出及平台 clipboard manager 接管的条件。CLI 能据此决定是否继续驻留。 |
| 错误 | 建议使用 `#[non_exhaustive] ClipboardError`，至少区分 `Busy`、`Unsupported`、`PermissionDenied`、`Timeout`、`Changed`、`InvalidData`、`TooLarge`、`PartialWrite` 和后端错误，保留原生错误码及 `source()`。 |
| 字节与图像 | 内建文本、HTML、RTF、文件列表。同时允许用枚举取得的原生格式读写字节。区分已编码图像和带宽高、步长、像素格式的位图。仅需转发 PNG 的调用者可以直接交回原字节，只有请求像素时才解码。 |

### 异步实现

1. 共享一个后端会话。异步句柄通过有界请求队列和单次回复通道交互。同步入口如 `blocking::Clipboard` 复用同一个后端操作。核心层可以与 Tokio 解耦，用户无需为一次同步复制创建 runtime。后端协议无需暴露成调用者必须实现的公共 trait。
2. 按平台安排执行。Windows 在拥有窗口的线程处理消息，打开剪贴板后尽快提交并关闭。X11 事件循环同时处理 owner 请求、INCR 和待读回复。Wayland 监听 offer 更新并独立驱动传输 fd。Apple 后端按具体 API 的线程要求和应用生命周期调度，macOS 的计数轮询可保留。需要主线程的路径应提供可集成的调度方式，避免主线程同步等待自己。[Windows 剪贴板打开期](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-openclipboard)
3. 将订阅建模为有界的 `Stream<Item = Result<Change, ClipboardError>>`。变化事件只表示“有更新”，通过代次、合并或落后标记说明可观察精度。只让最后一个订阅关闭底层监听。单个消费者的读取、回调和退出均不拖住 owner。
4. 定义取消边界。排队中的操作可丢弃。大数据读取应能关闭管道或终止传输。已进入系统提交阶段的写操作必须完成收尾，即使等待它的 future 被丢弃。限制每次传输字节数、解码后像素和在途请求。CPU 密集的转码在取得系统写锁之前完成。

## 性能证据与验收

在 Apple M5、macOS 26.5.1 的独立命名粘贴板上，用 release 构建对同一张 1920 × 1080 合成 RGBA 图做一次读回再写入。像素的 RGB 依次取 x、y、x XOR y 的低 8 位，alpha 固定为 255。使用 image 0.25.10 编码后的 PNG 为 2,434,555 字节，每条路径预热一次，再采 11 次的中位数。现有 `get_buffer("public.png") → set_buffer` 为 **0.372 ms**，`get_image → set_image` 为 **21.222 ms**。两条路径均经过 NSPasteboard。这衡量本机同一应用复制已编码图片的成本，不能外推其他平台或所有图像。源码中像素路径包括解码、RGBA 转换和 PNG 重编码，`get_dynamic_image` 还会克隆整幅图。[macOS 读图](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/platform/macos.rs#L316) · [公共编码路径](https://github.com/ChurchTao/clipboard-rs/blob/e055460/src/common.rs#L245)

大版本应各自记录小文本读写延迟、4K 图像原字节转发与像素转换、跨进程大载荷的吞吐和峰值内存、空闲监听唤醒次数、突发监听延迟与取消耗时。桌面 IPC 测试报告 p50/p95、样本数和后端。纯编码用固定 fixture 单独测。同一用例中的直接路径和新版路径在同一台机器上比较，先建立基线，再制定发布门槛。

## 构建与测试

| 本次验证 | 结果 |
| --- | --- |
| macOS，Rust 1.97.1 | 原源码默认特性 `cargo test --no-run` 通过。临时副本只替换系统粘贴板名称与测试文件目录，串行执行现有用例，包括原先忽略的 macOS item 测试，6 项通过。另行实测了前述文件写入错误。 |
| Windows GNU x86-64 | 原源码 `cargo check --all-targets --all-features` 交叉检查通过。原生剪贴板运行行为仍需在 Windows 验证。 |
| Linux GNU arm64 | 同一检查编到 `examples/image.rs:25` 失败，公开的 `ClipboardContext` 只有 `new()`，文档和示例使用的 `new_with_options` 只存在于内部 X11 实现。 |
| iOS arm64 | 同一检查编到 `tests/watch_test.rs:30` 失败，iOS watcher 没有跨平台测试使用的 `new_with_interval`。 |
| Feature 与 MSRV | macOS 关闭默认特性后，用 `-D warnings` 跑 Clippy 遇到三个未使用导入诊断。Cargo 声明 Rust 1.67，但默认依赖 `image` 允许的起始版本 0.25.5 自身要求 1.70，本次解析的 0.25.10 要求 1.88。 |

当前 CI 只对 macOS 和 Windows 跑集成测试。Linux 的 Clippy 没有启用 Wayland 或覆盖所有 target。图片测试只比编码长度、文件列表测试只比数量，RTF 主测试使用 ANSI 终端转义串。这些断言都可能让错误的数据通过。[CI](https://github.com/ChurchTao/clipboard-rs/blob/e055460/.github/workflows/test.yml#L48) · [图片测试](https://github.com/ChurchTao/clipboard-rs/blob/e055460/tests/image_test.rs#L24) · [文件测试](https://github.com/ChurchTao/clipboard-rs/blob/e055460/tests/file_test.rs#L38) · [文本测试](https://github.com/ChurchTao/clipboard-rs/blob/e055460/tests/string_test.rs#L16)

### 建议的重构顺序

1. **先固定可观测行为。** 为当前可独立修复的问题补回归。统一验证空值、缺失、错误、部分写入、纯文本加 HTML 属于同一 item。测试隔离使用命名粘贴板或独立桌面会话。
2. **以两种不同的后端验证抽象。** 先用 Windows 的打开期提交和 X11 的持续 owner 实现同一份文本、原始字节、批量提交和订阅契约，再确定公开类型。验收包括跨进程粘贴、竞争写入、owner 替换、关闭回收和超时。
3. **接入 macOS、Wayland 和 iOS。** 将文件、富文本和图片作为表示适配器逐项验证。X11 使用 Xvfb 并测试超过单请求大小的传输。Wayland 使用明确支持 data-control 的 headless compositor。iOS 分开记录模拟器、真机以及前后台可用能力。为每个目标编译默认、无默认和相关 feature 的示例、测试，单独验证承诺的最低 Rust 版本。
4. **按行为写迁移文档并独立发版。** 列出 `get_text` 到可区分缺失的 `read_text`、`set(Vec<ClipboardContent>)` 到 item 与表示、回调和停止句柄到订阅、`get_image` 到原始图像或解码、Linux 路径返回值和 owner 寿命的变化。旧接口无需进入新核心。
