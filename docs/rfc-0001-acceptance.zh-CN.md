# RFC 0001 验收记录

本记录适用于 PR #93 的 1.0 alpha。以 [已接受 RFC](rfcs/0001-clipboard-api.zh-CN.md) 第 8 节的六组用例为主线。原生桌面测试使用专用 Windows、macOS、Xvfb 和双 seat 无头 Sway。iOS 自动化运行于 UIKit 模拟器应用，授权另列真机用例。[CI 工作流](../.github/workflows/test.yml)

## 冻结的行为与测试

| RFC §8 | 自动化检查及判定 | 证据范围 |
| --- | --- | --- |
| 1　同步、异步及值的边界 | `native_session_contract` 及子进程区分缺失与空串，跨入口读写文本、私有字节和 PNG；`file_pixel_multiformat_contract` 校验文件、非预乘 RGBA 和 PNG 原字节；`invalid_html_isolated_to_its_slot_and_batches_preflight` 校验非 UTF-8 RTF 字节 | 四个桌面后端运行共享用例。UIKit 应用单独验证空串、无效 HTML、RTF、文件和像素；其自动化读写发生在同一应用 |
| 2　先选项，再选表示 | macOS 和 UIKit 写入两项，验证首项文本胜过次项 HTML，定向读不会串项。写入原生损坏 HTML 与有效文本，按请求顺序返回独立槽；优先读遇到解码错误即停止 | 桌面用同一测试触发四种后端的真实编码路径，iOS 通过 `background_contract` 验证损坏槽 |
| 3　预检与部分写入 | 空项、空批次、相互冲突的原生表示、合计超预算均在提交前拒绝；单项后端拒绝多项，随后仍能读到旧内容。`publication_reports_only_confirmed_inputs_in_original_order` 注入清空失败、清空后首次和中途失败 | 注入发生在 Windows 后端实际调用的发布函数。多种表示映射到同一原生 ID 时，已确认输入按调用方顺序返回。成功写入由真实 Win32 剪贴板测试覆盖 |
| 4　监听与取消 | 两个订阅独立，空闲等待可跨线程唤醒。hub 测试覆盖慢消费者、丢弃待完成的 `next()` 后继续收事件、取消抛弃待交付事件、旧监视器事件隔离与释放。`disconnected_wayland_subscription_ends_after_one_error` 主动退出私有 compositor，检查终止错误仅一次 | 共享订阅状态机有确定性测试；原生断连另在 Wayland 上实际发生。Apple 的轮询只保证观察到的变化 |
| 5　后端选择、所有权与传输 | 严格 Wayland 连接失败、Auto 在无指定 seat 时回退 X11、指定 seat 或收到权限拒绝后禁止回退、两种候选均失败时保留各自原因；两个 seat 的读取、清空和订阅隔离；无 XFixes 的 X11 可读写，订阅失败。`interoperates_with_xclip_in_both_directions` 验证跨进程大载荷；丢弃读取后，迟到的回复发往已销毁的请求窗口，新请求可继续 | Xvfb 在有、无 XFixes 两种配置下分别运行。Sway 工作流有独立的断连实例。X11 和 Wayland 都验证最后一个 owner 句柄退出后的 selection 生命周期 |
| 6　快照、会话退出与主线程 | 修改内容后旧 offer 的读取返回 `Changed`，最后一个会话句柄退出使存活订阅终止。Windows 和 macOS 验证发布者退出后可读；UIKit 主线程同步打开返回 `WouldBlock`，后台同步与异步可完成读写 | X11 的一致性为 `BestEffort`，可检测 owner 更换，同一个 owner 内的更改未必可检测。真实系统是否另有剪贴板管理器接管取决于运行环境 |

具体断言见[桌面集成测试](../tests/session.rs)、[订阅状态机测试](../src/watch.rs)、[Windows 发布测试](../src/win.rs)和 [UIKit 契约测试](../tests/ios-app/src/lib.rs)。

## 其他可自动验证的约束

- `options_and_session_type_contract` 检验两个句柄的 `Clone + Send + Sync`、I/O future 的 `Send`、默认值和三个零值。Linux 关闭全部后端后打开返回 `Unsupported`。迁移指南中的 Rust 示例由 doctest 编译。
- `cancelled_and_expired_queued_writes_preserve_contents` 在原生会话的工作队列设置关卡，分别丢弃待处理写入和等待另一次写入过期，释放关卡后验证旧文本仍在。Windows 另用真实的 OpenClipboard 锁制造争用，检查写入失败时的旧内容及解锁后的读写。
- 文件测试覆盖顺序、路径转义、相对路径和空列表、按系统项读取及不可转换的远程 URI。macOS 另外用独立进程读回含中文和特殊字符的真实文件路径。本进程发布的文件 URL 按系统代次保留，以支持指向尚未创建的文件。像素测试检查原生表示、像素往返和预算；PNG 字节透传与解码可分别选择。读取多种表示时共用预算，单个表示可以读出而总量超限时整次调用失败。
- 定向读取检查索引、会话归属、重复和空列表。空偏好列表报错，合法索引上的空槽列表返回空向量。通过记录 driver 调用验证枚举只取元数据、重复的原生格式只列一次。读取第二个槽期间更新修订号时，整次调用返回 Changed。

## 外部提供方停止响应

测试只在专用系统剪贴板上运行。读者先取得有效 offer，再以 **250 ms** 截止时间调用 `read_item(Text)`。Windows 的独立窗口在 `WM_RENDERFORMAT` 中停止响应；macOS 的独立 `NSPasteboardItemDataProvider` 进入回调后不提供数据。探针验证两个原生回调确实被调用。X11 和 Wayland 的独立 owner 在枚举后由测试进程暂停，selection 仍由它持有。

修复前，Windows 的读取在 **30.001 秒**后返回 `InvalidData`，macOS 超过 **45 秒**仍未返回；测试终止提供方后，macOS 的读者得到 `Ok(None)`。X11 和 Wayland 分别在 250.087 和 250.152 ms 返回 `Timeout`。这些结果来自真正的外部进程。[修复前的原生运行](https://github.com/ChurchTao/clipboard-rs/actions/runs/47637108019)

第一轮加入公开读截止时间后，Windows 和 macOS 分别在 251.495 和 317.564 ms 返回 `Timeout`，但提供方仍存活时，紧接着的写和读也超时。只有提供方退出后原会话才能继续使用。X11 和 Wayland 当时已经能立即恢复。[第一轮原生记录](https://github.com/ChurchTao/clipboard-rs/actions/runs/47637791077)

第一轮隔离改动让 Windows 和 macOS 会话共享一个按需启动的原生读进程。读取超时后库终止并回收自己的读进程，让原会话的工作线程继续处理请求。macOS 在等待外部取数时释放宿主内的 AppKit 锁。Windows 在原生访问前让本进程的会话公平排队，复制载荷后再解码文本。

该轮测试先做一次正常文本往返以预热读服务，再启用外部提供方。计时会话的超时保持为 250 ms。Windows 和 macOS 要求读返回时外部渲染回调已进入。之后同一会话必须写入 `recovered` 并逐字读回；控制进程确认提供方仍存活，才终止它。Windows 和 macOS 还按 PID 检查原读进程已经退出，且只有一个新读进程。45 秒看门狗介入或读回内容不符都会使测试失败。

| 后端 | 读到 `Timeout`（ms） | 原会话写成功（ms） | 原会话读回新值（ms） | 提供方退出后写 / 读（ms） |
| --- | ---: | ---: | ---: | ---: |
| [Windows](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649963243/job/146083499486) | 251.346 | 5002.286 | 20.539 | 0.246 / 0.568 |
| [macOS](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649963243/job/146083499500) | 265.689 | 0.336 | 13.423 | 0.383 / 0.665 |
| [X11](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649963243/job/146083499503) | 250.125 | 0.167 | 0.414 | 0.109 / 0.423 |
| [Wayland](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649963243/job/146083499477) | 250.093 | 0.119 | 0.235 | 0.089 / 0.225 |

Windows 在前一所有者卡死时完成首次覆盖用了 **5.00 秒**。后续读回与原写入属于同一会话。250 ms 限制读取等待；写入进入不可逆的原生提交后，调用方会等待提交结果。四个后端均在看门狗介入前完成读回。

## iOS 挂起与恢复

同一个 UIKit 进程持有一个订阅，轮询间隔为 100 ms。测试切换到“设置”，等待场景进入后台，用宿主机查询该进程的 Mach suspend count。若观察窗口内未检测到系统挂起，脚本会明确记录 `controlled` 并用 SIGSTOP 暂停测试进程。在挂起期间连续写入两个合成标记，确认未交付事件，再将同一 PID 带回前台。订阅必须交付更新后的代次、序列号递增，末轮取消后必须返回 `None`。此用例不读取其他应用的文本载荷。

iPhone 模拟器连续两轮通过。两轮均记录为 `controlled`，即 UIKit 完成真实的前后台切换，测试用受控进程暂停验证挂起期间发生变更的情形。第一轮代次从 6 变为 8，原订阅收到序列号 1；第二轮从 8 变为 10，收到序列号 2。从 `sceneWillEnterForeground` 到消费端确认通知分别为 **514.7 ms** 和 **524.3 ms**。模拟器此轮未观察到由系统自行触发的挂起，真机调度时序仍待单独验证。[UIKit 恢复事件及挂起方式日志](https://github.com/ChurchTao/clipboard-rs/actions/runs/47637553678/job/146044123372)

## 四个桌面后端的持续读写（读进程隔离前的基线）

每个后端运行 release 构建。一个负载用两个独立会话，交替写入两种 **64 KiB** 文本并逐字节读回；预热 5 秒后连续测 60 秒。第二个负载用四个会话，一名写者每轮写完停 2 ms，三名读者同时持续读取并检查内容，预热 5 秒后测 30 秒。两个负载各用新进程。延迟覆盖完整的公共 API 调用，成功与 `Changed` 等结果都计入并发延迟分位数；写后的 2 ms 间隔和数据比对在计时之外。

独立采样器每约 200 ms 读取进程 RSS（Windows 为工作集）。表中 RSS 为预热结束 / 采样峰值 / 测量结束，单位 MiB。它包含该进程中所有会话、Rust 运行库和原生库，不包含 pasteboard 服务、X server 或 compositor。采样峰值可能漏掉短暂尖峰。P99 和 P99.9 采用所有实测操作的最近秩，表中单位均为 ms。

本次使用 rustc 1.100.1。Windows runner 为 Server 2025 x64（build 26100），macOS 为 26.7.2 arm64。X11 和 Wayland 各用一台 x86_64 Linux runner，内核分别为 7.0.0-1018-aws 和 7.0.0-1020-azure。[测量提交 `2659845` 的五平台 CI](https://github.com/ChurchTao/clipboard-rs/actions/runs/47637791077)

**连续写后读，60 秒**

| 后端 | 完整往返数 | 往返/秒 | 写 P99 / P99.9 | 读 P99 / P99.9 | RSS 起 / 峰 / 末 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Windows | 60,568 | 1,009 | 0.722 / 1.223 | 0.841 / 1.660 | 7.22 / 7.62 / 7.57 |
| macOS | 148,268 | 2,471 | 1.081 / 2.891 | 0.465 / 1.247 | 16.50 / 16.61 / 16.55 |
| X11 | 134,943 | 2,249 | 0.150 / 0.166 | 0.605 / 0.637 | 3.36 / 3.37 / 3.37 |
| Wayland | 172,497 | 2,875 | 0.108 / 0.240 | 0.324 / 0.684 | 3.35 / 3.36 / 3.36 |

**一写三读，30 秒**

| 后端 | 成功写 / 秒 | 成功读 / 秒 | 写 P99 / P99.9 | 读 P99 / P99.9 | RSS 起 / 峰 / 末 | 读结果分布（次数） |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Windows | 23 | 2,602 | 235.991 / 347.073 | 25.969 / 110.859 | 7.57 / 8.08 / 7.77 | ok 78,060，changed 1,339 |
| macOS | 93 | 11,139 | 30.469 / 42.708 | 1.689 / 20.115 | 16.84 / 17.09 / 16.97 | ok 334,172，changed 2,996 |
| X11 | 468 | 10,804 | 0.137 / 0.219 | 0.385 / 0.481 | 4.17 / 4.30 / 4.30 | ok 324,125 |
| Wayland | 456 | 8,277 | 0.199 / 0.356 | 0.419 / 0.543 | 4.14 / 4.16 / 4.16 | ok 248,315，changed 33,464 |

并发时 Windows 写延迟上升最明显，P99 从 0.722 ms 升至 235.991 ms。30 秒内共完成 695 次 Windows 写入，最近秩的写 P99.9 因此等于本轮最大值。所有平台均无写失败。X11 的 `BestEffort` 一致性可能看不到同一 owner 内的替换，读结果中的 `Changed` 次数不能用于跨后端比较漏读率。

**释放四个会话后的进程资源**

下表依次为打开会话前、并发负载结束且会话仍在、丢弃会话 2 秒后三次采样。FD 为 Unix 文件描述符，Windows 记录进程句柄总数。

| 后端 | 线程数 | FD 或句柄 | RSS（MiB） |
| --- | ---: | ---: | ---: |
| Windows | 4 / 11 / 3 | 65 / 105 / 89 | 5.41 / 7.77 / 7.05 |
| macOS | 1 / 9 / 5 | 3 / 3 / 3 | 8.16 / 16.97 / 16.84 |
| X11 | 1 / 10 / 2 | 3 / 19 / 3 | 2.36 / 4.30 / 4.21 |
| Wayland | 1 / 10 / 2 | 3 / 15 / 3 | 2.46 / 4.16 / 4.16 |

两种 Linux 后端释放会话后 FD 都回到 3。Windows 关闭后句柄从 105 降至 89，仍比打开前多 24；单轮冷启动和 2 秒观察窗口无法区分一次性运行库初始化、延迟释放和持续增长。RSS 同样是进程整体读数。

一写三读最初在 macOS runner 上触发了进程崩溃。本机使用私有命名粘贴板独立复现，崩溃栈经过 `NSPasteboardItem.types` 和 `NSPasteboard` 的类型缓存更新。macOS 后端现在协调多个会话和轮询器对 AppKit 粘贴板的访问，等待访问时也检查截止时间。[首次并发运行](https://github.com/ChurchTao/clipboard-rs/actions/runs/47637249604)

## Windows 并发写尾延迟与首次隔离后的复测

基线的一写三读负载中，三个读者为枚举格式和获取内容反复打开系统剪贴板，写者遇到占用后休眠 2 ms 再试。诊断构建把写入拆成获取剪贴板之前的等待和持有剪贴板的时间。在 860 次写入里，670 次至少重试一次，最多重试 141 次。完整写 P99 为 198.924 ms，等待 P99 为 **197.837 ms**，持有 P99 为 **0.355 ms**。这复现了基线 235.991 ms 尾延迟的来源。各列是独立分位数。[修复前的锁计时](https://github.com/ChurchTao/clipboard-rs/actions/runs/47647340891/job/146075187853)

加入公平排队并缩短原生临界区后，带相同诊断的 8,344 次写入中没有一次因 `OpenClipboard` 被占用而重试。排队加获取的 P99 为 0.501 ms，持有 P99 为 0.389 ms，完整写 P99 为 1.886 ms。其他进程仍可持有系统剪贴板。[修复后的锁计时](https://github.com/ChurchTao/clipboard-rs/actions/runs/47648053144/job/146077478556)

复测也检出了 macOS 同进程覆盖文本时的短暂空读。隔离读取后，一写三读曾出现 158 次 `None`；独立命名粘贴板也能复现。后端现在让已知属于本进程的读取避开 `clearContents` 到 `writeObjects` 之间的窗口，对外部提供方的取数继续释放宿主锁。本进程的读写之间采用公平排队，相同负载现要求空读次数为零。[修复前的 macOS 并发读分布](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649144675/job/146080932063)

以下 release 构建移除了写路径的诊断计时和逐次落盘。文本大小、线程数、预热、测量时长、写者间隔及分位数算法与基线相同。并发读计时包含修订变化返回的 `Changed`。RSS 按约 200 ms 采样，列出宿主与辅助进程 RSS 之和的起始值、峰值与末值；该加总可能重复计算共享页。

| 后端与负载 | 成功写 / 成功读 | 写 P99 / P99.9（ms） | 读 P99 / P99.9（ms） | 合计 RSS 起 / 峰 / 末（MiB） |
| --- | ---: | ---: | ---: | ---: |
| Windows 串行 60 s | 47,755 / 47,755 | 1.014 / 1.149 | 0.879 / 1.092 | 13.69 / 13.87 / 13.78 |
| Windows 并发 30 s | 8,765 / 60,808 | 1.712 / 3.464 | 1.724 / 3.145 | 13.64 / 14.54 / 14.05 |
| macOS 串行 60 s | 63,750 / 63,750 | 1.008 / 3.137 | 2.010 / 5.991 | 31.67 / 32.08 / 31.97 |
| macOS 并发 30 s | 2,501 / 148,731 | 71.046 / 183.103 | 3.420 / 40.349 | 32.11 / 32.41 / 32.28 |

Windows 一写三读的完整写 P99 从 **235.991 ms** 降到 **1.712 ms**，成功写从约 23 次/秒增至 292 次/秒。本轮有 60,808 次成功读和 26,704 次 `Changed`，没有写失败或读超时。串行负载从基线的 1,009 次往返/秒变为 796 次/秒。跨进程读取有内存与传输成本，表中给出相同负载下的实测值。

并发负载结束时，Windows 与 macOS 各有一个读进程，其 RSS 分别为 5.43 和 15.52 MiB。两个平台释放全部会话 2 秒后均观测到零个子进程。以上结果来自单次 hosted runner 测量。[Windows 原始数据](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649963243/job/146083499486) · [macOS 原始数据](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649963243/job/146083499500)

macOS 并发读取的完整分布为 148,731 次 ok、5,451 次 changed。宿主和取数进程对同一代次的观察短暂不一致时，后端在原截止时间内重新核对；宿主已观察到替换时返回 `Changed`。

同一 Windows 负载在前四次移除诊断后的原生运行中分别得到 1.112、1.687、1.714 和 1.208 ms 的完整写 P99。每个分位数均独立计算。[第一次](https://github.com/ChurchTao/clipboard-rs/actions/runs/47648555725/job/146079094244) · [第二次](https://github.com/ChurchTao/clipboard-rs/actions/runs/47648721745/job/146079605453) · [第三次](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649144675/job/146080931917) · [第四次](https://github.com/ChurchTao/clipboard-rs/actions/runs/47649542584/job/146082203985)

## Windows 覆盖无响应所有者的首次写入

这与一写三读的锁争用是两种负载。诊断提交 `5525cd8` 使用同一个卡在 `WM_RENDERFORMAT` 的独立提供方，分别计时进程内排队、打开剪贴板、清空并转移所有权、写入格式和关闭剪贴板。第一行是读超时后的首次覆盖，第二行是提供方退出后同一会话的写入。两次写入均读回新值。

各列单位为 ms。

| 场景 | 进程内排队 | OpenClipboard | EmptyClipboard | SetClipboardData（含分配与复制） | CloseClipboard |
| --- | ---: | ---: | ---: | ---: | ---: |
| 提供方仍卡住 | 0.0004 | 0.0090 | 5002.7994 | 0.0463 | 0.1079 |
| 提供方退出后 | 0.0005 | 0.0089 | 0.0630 | 0.0248 | 0.0796 |

约 5 秒发生在 `EmptyClipboard`。上一所有者卡在渲染回调时无法正常处理窗口消息。Win32 在清空时向上一所有者发送 `WM_DESTROYCLIPBOARD`，清理旧数据并转移所有权。`EmptyClipboard` 没有调用方可配置的超时，5 秒是本次系统与用例的实测值。[Windows 原生分段日志](https://github.com/ChurchTao/clipboard-rs/actions/runs/47735490639/job/146354431963) · [Win32 剪贴板所有权](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-operations) · [EmptyClipboard](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-emptyclipboard)

现有公开 Win32 接口下，未找到既缩短这段等待又保留写入结果语义的路径。`SetClipboardData` 要求调用方持有剪贴板并拥有它，替换仍需先清除旧表示。若在原生提交未结束时就返回超时，调用者仍可能在之后看到剪贴板变更，也无法知道哪些格式实际提交。仅调用 `OleSetClipboard` 会发布延迟渲染的数据对象，仍需 `OleFlushClipboard` 才能将数据独立留在系统里。Windows 保留原生提交结束后再返回的行为。[SetClipboardData](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setclipboarddata) · [OleSetClipboard](https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-olesetclipboard) · [OleFlushClipboard](https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-oleflushclipboard)

## macOS 并发写尾延迟与零空读复测

上一版为了避免辅助进程在 `clearContents` 与 `writeObjects` 之间读到空内容，本进程发布的载荷在取数时也持有宿主的粘贴板锁。写者因此要等正在进行的辅助进程往返。诊断提交复现了 **76.337 ms** 的完整写 P99。预热与测量共 2,670 次写入，等待宿主锁 P99 为 **83.398 ms**，持锁执行原生写入 P99 为 **1.181 ms**。锁内辅助进程往返有 108 次超过 2 ms，最长 29.235 ms。阶段计时包含预热，完整 API 分位数取测量窗口，各列独立计算。[macOS 锁诊断日志](https://github.com/ChurchTao/clipboard-rs/actions/runs/47735490639/job/146354432073)

优化后，同一进程已完成发布的载荷只保留一份按项、格式和系统代次索引的不可变快照。读取在宿主锁内核对代次并取得载荷引用，释放锁后复制。既有的读取完成后代次核对仍然生效，发现覆盖返回 `Changed`。外部载荷继续由辅助进程读取，写入继续通过 AppKit 发布。最后一个会话关闭时释放新增缓存，文件 URL 保留先前按代次回读的行为。[Apple changeCount](https://developer.apple.com/documentation/appkit/nspasteboard/changecount?language=objc)

同样使用 macOS 26.7.2 arm64 runner 和 release 构建。仍是 64 KiB 文本、5 秒预热，并发测 30 秒，串行测 60 秒。[优化后原生复测](https://github.com/ChurchTao/clipboard-rs/actions/runs/47735634213/job/146354898568)

| 负载 | 成功写 / 成功读 | 写 P99 / P99.9（ms） | 读 P99 / P99.9（ms） | RSS 起 / 峰 / 末（MiB） |
| --- | ---: | ---: | ---: | ---: | ---: |
| 串行 60 s | 177,182 / 177,182 | 0.958 / 2.545 | 0.283 / 0.708 | 16.50 / 16.64 / 16.58 |
| 一写三读 30 s | 3,212 / 876,443 | 20.402 / 38.501 | 0.567 / 8.262 | 16.83 / 17.03 / 16.91 |

并发写 P99 从 **71.046 ms 降至 20.402 ms**。读者成功 876,443 次，返回 `Changed` 4,752 次，**空读、读超时和写失败均为 0**。该负载只读本进程发布的数据，未启动辅助进程，表中 RSS 即宿主 RSS。

无响应提供方用例先由另一个进程写入预热文本，确保真的启动了原生读辅助进程。试验读取在 272.838 ms 返回 `Timeout`，原会话写入用时 2.012 ms，读回用时 0.444 ms。控制进程确认旧辅助进程已退出，且独立的读取进程从系统粘贴板读到了新值，此时外部提供方仍卡在回调里。

## 发布前打包验收

### 最低 Rust 版本

`Cargo.toml` 声明 `rust-version = "1.88"`。这个下限覆盖默认配置和可选的 `image` 特性。Windows 与 X11 用到 Rust 1.88 稳定的 `slice::as_chunks`。`image 0.25.10` 也声明需要 1.88.0。[Rust 1.88 发布说明](https://blog.rust-lang.org/2025/06/26/Rust-1.88.0/) · [image 0.25.10 的 Cargo.toml](https://docs.rs/crate/image/0.25.10/source/Cargo.toml)

Rust 1.88.0 在 Linux 通过 `cargo check --all-features --all-targets`，覆盖 X11、Wayland 和图像功能。Windows x64 与 macOS arm64 使用同一版本构建并运行下游打包用例。iOS arm64 真机目标通过 `cargo check --all-features`，真机跨应用授权仍由维护者单独验收。[Linux 1.88](https://github.com/ChurchTao/clipboard-rs/actions/runs/47739896137/job/146368451309) · [iOS 1.88 编译与 macOS 打包](https://github.com/ChurchTao/clipboard-rs/actions/runs/47739896137/job/146368451672)

用 Rust 1.87.0 在独立副本移除清单版本门槛，运行 `cargo check --lib --no-default-features --features x11`。编译实际在 `src/x11.rs:489` 的 `as_chunks` 处报 `E0658`。这验证了即使关闭图像特性，X11 本身也需要 1.88.0。[Rust 1.87 负面对照日志](https://github.com/ChurchTao/clipboard-rs/actions/runs/47740483001/job/146370294295)

### 打包产物的 Windows 与 macOS 下游验收

每个平台在 Rust 1.88.0 上用 `cargo package --features image` 生成并验证 `.crate`。测试再次解包到独立临时目录，新建只有一个库依赖的 Rust 应用，依赖路径指向解包目录。测试检查包内包含构建脚本、辅助程序源码和文档。验收只在本地和 CI 生成包，`publish = false`。

每种部署方式都由写入进程一次提交同一项的文本与 HTML 片段，进程退出后由另一进程逐项比对两种表示。独立读取进程会走真实原生取数，包括 macOS。测试读取实际辅助进程的可执行文件路径，验证默认解包的程序与构建产物相同，指定路径的程序从应用侧 `helpers/` 启动，并确认释放最后一个会话后子进程退出。

以下是 C/Objective-C 辅助程序的首次打包基线。

| 原生 runner | 辅助程序大小 | 默认内嵌 | 随应用分发 | 会话释放 |
| --- | ---: | --- | --- | --- |
| [Windows Server 2025 x64](https://github.com/ChurchTao/clipboard-rs/actions/runs/47739896137/job/146368451533) | 119,296 B | 通过 · `reader.exe` | 通过 · `clipboard-rs-reader.exe` | 两种方式均退出 |
| [macOS 26.7.2 arm64](https://github.com/ChurchTao/clipboard-rs/actions/runs/47739896137/job/146368451672) | 52,160 B | 通过 · `reader` | 通过 · `clipboard-rs-reader` | 两种方式均退出 |

macOS 的随应用分发用例对复制出的辅助程序执行了 ad hoc 签名。Windows 用 runner 的普通桌面权限运行分发的 EXE。两项任务日志都记录了各自 `.crate` 的 SHA-256、子进程 PID 和实际可执行文件名。

在专用 Windows 或 macOS 桌面，用 Rust 1.88.0、Python 3.12 和 `psutil==7.0.0` 从仓库根目录运行。测试会替换该桌面的剪贴板内容。

```sh
python tests/release/package_smoke.py
```

## Rust 辅助程序复验

Windows 读取辅助程序使用 `clipboard-win` 获取剪贴板锁、序列号及载荷句柄。macOS 使用 `objc2-app-kit` 和 `objc2-foundation` 读取 NSPasteboard 的指定项，并将不可变 `NSData` 的字节写入管道。构建脚本在 `OUT_DIR` 生成独立的 Cargo 项目，按应用目标编译辅助程序，并复用已下载的 Rust 依赖。默认内嵌及 `CLIPBOARD_RS_READER_PATH` 随应用分发两种入口使用同一个构建产物。以下结果来自 `d6067b3`。 [原生 CI](https://github.com/ChurchTao/clipboard-rs/actions/runs/47745980200)

同会话恢复沿用原有无响应提供方用例。测试设置 250 ms 读取截止时间，确认旧提供方已进入渲染回调，并在它仍存活时检查旧读进程已经退出、原会话成功写入和读回。macOS 另用独立进程读回系统剪贴板上的新值。

| 后端 | 返回 Timeout（ms） | 同会话写入（ms） | 同会话读回（ms） |
| --- | ---: | ---: | ---: |
| [Windows](https://github.com/ChurchTao/clipboard-rs/actions/runs/47745980200/job/146387763668) | 265.042 | 5001.954 | 23.088 |
| [macOS](https://github.com/ChurchTao/clipboard-rs/actions/runs/47745980200/job/146387763593) | 265.697 | 10.156 | 0.239 |

两平台均未触发 45 秒看门狗。Windows 覆盖卡死所有者的首次写入仍需约 5 秒，见前文的 `EmptyClipboard` 分段计时。macOS 表内统计原会话读回的时间，独立进程核验系统内容也通过。同轮持续读写和并发用例通过，macOS 并发空读为零。

打包复验使用 Rust 1.88.0，从 `.crate` 解包的源码编译独立下游应用。两种部署方式均由另一个进程写入文本与 HTML，再由读取进程通过实际启动的辅助程序读回，并在关闭会话后观察辅助程序退出。

| 后端 | 默认内嵌 | 随应用分发 | Rust 辅助程序大小 |
| --- | --- | --- | ---: |
| [Windows x64](https://github.com/ChurchTao/clipboard-rs/actions/runs/47745980200/job/146387763689) | 通过 | 通过 | 173,056 B |
| [macOS arm64](https://github.com/ChurchTao/clipboard-rs/actions/runs/47745980200/job/146387763832) | 通过 | 通过 | 381,360 B |

Rust 版 Windows EXE 从 C 基线的 119,296 B 增至 173,056 B，macOS 可执行文件从 52,160 B 增至 381,360 B。

## 复现

在仓库根目录使用 Python 3 和 `psutil==7.0.0`；Windows、macOS 还需要 clang 和平台 SDK。下列运行会替换剪贴板内容，使用专用桌面。桌面脚本输出 `RUNTIME_RESULT` JSON，包含请求结果、原始字节单位的 RSS、线程及 FD / 句柄数和各类延迟分位数。iOS 应用将恢复事件写入日志。

```sh
python tests/runtime/measure.py windows
python tests/runtime/measure.py macos
xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" python tests/runtime/measure.py x11
tests/with-sway.sh python tests/runtime/measure.py wayland
tests/ios-app/run.sh
```

## 剩余范围与判定

| 行为或缺口 | 本轮覆盖边界 / 后续判定 |
| --- | --- |
| iOS 真机跨应用粘贴授权 | **待维护者执行。** 记录实际弹窗、允许、拒绝、策略保持和恢复；拒绝后获取到外部测试标记应单独报错。按[真机操作及记录表](ios-device-paste-permission.zh-CN.md)执行。模拟器同应用往返不能判定授权结果 |
| 不可中断的系统调用与外部服务失效 | 已测延迟渲染、暂停及终止提供方和随后同会话的读写。Windows 和 macOS 已覆盖外部渲染回调持续不返回时的读超时和同会话恢复。已开始的原生写提交仍可能长于配置的超时。系统服务进程本身异常退出或被强制回收仍未逐一验证 |
| 原生故障种类 | Windows 分步发布有确定性故障注入。macOS `writeObjects` 失败、Wayland 发布后同步失败，以及不同系统版本的句柄和 provider 错误，尚未逐种在真实 OS 服务上诱发。Apple 跨应用提供不同 UTI/编码的互操作仍需扩充样本 |
| 生命周期与运行环境 | 已在 UIKit 模拟器验证两轮后台挂起及前台恢复。真机锁屏、被系统终止后重新启动仍属不同的生命周期。Wayland CI 只覆盖 runner 上协商出的协议和 compositor，未把 ext 与 wlr 分别固定为 CI 矩阵 |
| 负载与性能 | 已记录串行和并发读写的吞吐、采样 RSS、线程与句柄、P99 与 P99.9。结果是固定文本大小与 hosted runner 上的基线。小时级内存趋势、大型图像、多文件及不同硬件的性能门槛仍需单独测量 |

运行命令见 [验证说明](../README_ZH.md#验证)。桌面集成测试会替换系统剪贴板，请在独立桌面运行。
