# RFC 0001 验收记录

本记录适用于 PR #93 的 1.0 alpha。以 [已接受 RFC](../../docs/rfcs/0001-clipboard-api.zh-CN.md) 第 8 节的六组用例为主线。原生桌面测试使用专用 Windows、macOS、Xvfb 和双 seat 无头 Sway。iOS 自动化运行于 UIKit 模拟器应用，授权另列真机用例。[CI 工作流](../../.github/workflows/session.yml)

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
- 文件测试覆盖顺序、路径转义、相对路径和空列表、按系统项读取及不可转换的远程 URI。像素测试检查原生表示、像素往返和预算；PNG 字节透传与解码可分别选择。读取多种表示时共用预算，单个表示可以读出而总量超限时整次调用失败。
- 定向读取检查索引、会话归属、重复和空列表。空偏好列表报错，合法索引上的空槽列表返回空向量。通过记录 driver 调用验证枚举只取元数据、重复的原生格式只列一次。读取第二个槽期间更新修订号时，整次调用返回 Changed。

## 外部提供方停止响应

测试只在专用系统剪贴板上运行。读者先取得有效 offer，再以 **250 ms** 截止时间调用 `read_item(Text)`。Windows 的独立窗口在 `WM_RENDERFORMAT` 中停止响应；macOS 的独立 `NSPasteboardItemDataProvider` 进入回调后不提供数据。探针验证两个原生回调确实被调用。X11 和 Wayland 的独立 owner 在枚举后由测试进程暂停，selection 仍由它持有。

修复前，Windows 的读取在 **30.001 秒**后返回 `InvalidData`，macOS 超过 **45 秒**仍未返回；测试终止提供方后，macOS 的读者得到 `Ok(None)`。X11 和 Wayland 分别在 250.087 和 250.152 ms 返回 `Timeout`。这些结果来自真正的外部进程。[修复前的原生运行](https://github.com/ChurchTao/clipboard-rs/actions/runs/47637108019)

修复后，公开读接口在截止时间结束等待，丢弃迟到的结果。读者在原会话上先写一个新标记并读回，然后测试终止外部提供方，再在**同一会话**上写、读第二个标记。写操作一旦开始提交，仍会等待原生提交结束。下表的写、读各自独立计时。

| 后端 | 首次读（ms） | 提供方仍在时写（ms） | 紧接着读（ms） | 提供方退出后写 / 读（ms） |
| --- | ---: | ---: | ---: | ---: |
| Windows | 251.495 · Timeout | 251.047 · Timeout | 251.584 · Timeout | 0.193 / 1.544 |
| macOS | 317.564 · Timeout | 272.991 · Timeout | 321.172 · Timeout | 1.390 / 3.713 |
| X11 | 250.159 · Timeout | 0.207 · 成功 | 0.466 · 成功 | 0.144 / 0.448 |
| Wayland | 250.127 · Timeout | 0.209 · 成功 | 0.315 · 成功 | 0.120 / 0.270 |

四个平台的超时读取都在提供方仍存活时返回。X11 和 Wayland 随即可覆盖 selection 并读回新值。Windows 和 macOS 的原生取数仍占用会话工作线程，此时再提交的写和读均超时。提供方退出后，四个原会话都能写入并读回新标记，无需重新打开。本轮均未触发 45 秒的看门狗。250 ms 是等待截止时间；包含唤醒调度的墙钟耗时可能更长，本轮 macOS 首次读为 317.564 ms。

## iOS 挂起与恢复

同一个 UIKit 进程持有一个订阅，轮询间隔为 100 ms。测试切换到“设置”，等待场景进入后台，用宿主机查询该进程的 Mach suspend count。若观察窗口内未检测到系统挂起，脚本会明确记录 `controlled` 并用 SIGSTOP 暂停测试进程。在挂起期间连续写入两个合成标记，确认未交付事件，再将同一 PID 带回前台。订阅必须交付更新后的代次、序列号递增，末轮取消后必须返回 `None`。此用例不读取其他应用的文本载荷。

iPhone 模拟器连续两轮通过。两轮均记录为 `controlled`，即 UIKit 完成真实的前后台切换，测试用受控进程暂停验证挂起期间发生变更的情形。第一轮代次从 6 变为 8，原订阅收到序列号 1；第二轮从 8 变为 10，收到序列号 2。从 `sceneWillEnterForeground` 到消费端确认通知分别为 **514.7 ms** 和 **524.3 ms**。模拟器此轮未观察到由系统自行触发的挂起，真机调度时序仍待单独验证。[UIKit 恢复事件及挂起方式日志](https://github.com/ChurchTao/clipboard-rs/actions/runs/47637553678/job/146044123372)

## 四个桌面后端的持续读写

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

## 复现

在 `v1/` 下使用 Python 3 和 `psutil==7.0.0`；Windows、macOS 还需要 clang 和平台 SDK。下列运行会替换剪贴板内容，使用专用桌面。桌面脚本输出 `RUNTIME_RESULT` JSON，包含请求结果、原始字节单位的 RSS、线程及 FD / 句柄数和各类延迟分位数。iOS 应用将恢复事件写入日志。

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
| 不可中断的系统调用与外部服务失效 | 已测延迟渲染、暂停及终止提供方和随后同会话的读写。Windows 和 macOS 的系统调用可能继续占用工作线程；原生调用无法被读 future 强行中断。系统服务进程本身异常退出或被强制回收仍未逐一验证 |
| 原生故障种类 | Windows 分步发布有确定性故障注入。macOS `writeObjects` 失败、Wayland 发布后同步失败，以及不同系统版本的句柄和 provider 错误，尚未逐种在真实 OS 服务上诱发。Apple 跨应用提供不同 UTI/编码的互操作仍需扩充样本 |
| 生命周期与运行环境 | 已在 UIKit 模拟器验证两轮后台挂起及前台恢复。真机锁屏、被系统终止后重新启动仍属不同的生命周期。Wayland CI 只覆盖 runner 上协商出的协议和 compositor，未把 ext 与 wlr 分别固定为 CI 矩阵 |
| 负载与性能 | 已记录串行和并发读写的吞吐、采样 RSS、线程与句柄、P99 与 P99.9。结果是固定文本大小与 hosted runner 上的基线。小时级内存趋势、大型图像、多文件及不同硬件的性能门槛仍需单独测量 |

运行命令见 [v1 验证说明](../README.md#验证)。桌面集成测试会替换系统剪贴板，请在独立桌面运行。
