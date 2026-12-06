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

## 剩余范围与判定

| 行为或缺口 | 本轮覆盖边界 / 后续判定 |
| --- | --- |
| iOS 真机跨应用粘贴授权 | **待维护者执行。** 记录实际弹窗、允许、拒绝、策略保持和恢复；拒绝后获取到外部测试标记应单独报错。按[真机操作及记录表](ios-device-paste-permission.zh-CN.md)执行。模拟器同应用往返不能判定授权结果 |
| 不可中断的系统调用与外部服务失效 | 队列超时、X11 取消与 Wayland 断连可复现。macOS 的同步 `dataForType` 及 Windows 的同步原生调用可能等待外部提供方；当前实现无法给每种原生阻塞施加强制墙钟上限。尚缺延迟渲染提供方、进程异常退出和 OS 强制回收的独立测试 |
| 原生故障种类 | Windows 分步发布有确定性故障注入。macOS `writeObjects` 失败、Wayland 发布后同步失败，以及不同系统版本的句柄和 provider 错误，尚未逐种在真实 OS 服务上诱发。Apple 跨应用提供不同 UTI/编码的互操作仍需扩充样本 |
| 生命周期与运行环境 | UIKit 模拟器验证前台事件和主线程保护；锁屏、应用挂起与多次前后台切换的观察时序尚无自动化断言。Wayland CI 只覆盖 runner 上协商出的协议和 compositor，未把 ext 与 wlr 分别固定为 CI 矩阵 |
| 负载与性能 | 已有 INCR 大传输、输入预算和排队取消的功能断言。持续高并发下的峰值内存、线程/FD 基线恢复、吞吐量和尾延迟尚无量化门槛，不能从功能 CI 推导性能结论 |

运行命令见 [v1 验证说明](../README.md#验证)。桌面集成测试会替换系统剪贴板，请在独立桌面运行。
