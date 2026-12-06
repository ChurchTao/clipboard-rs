# iOS 真机跨应用粘贴授权

**状态：待维护者真机执行。** 这项验收观察真实授权选择，以及同一次读取在 Rust 调用端得到的结果。使用 iOS 16 或更高版本的 iPhone、备忘录和下方探针。探针只在点按钮后读写，显示已知测试标记、错误和耗时。每次点击只发起一次操作。系统编辑菜单和 `UIPasteControl` 有单独的用户意图路径，本用例使用普通按钮调用 Rust 的 `read_text()`。[Apple 对程序化粘贴的说明](https://developer.apple.com/documentation/uikit/uipastecontrol)

## 把探针装到手机

1. 在 PR 分支的仓库根目录运行以下命令，生成真机 arm64 静态库。

   ```sh
   rustup target add aarch64-apple-ios
   IPHONEOS_DEPLOYMENT_TARGET=16.0 cargo build \
     --manifest-path v1/tests/ios-app/Cargo.toml --target aarch64-apple-ios \
     --target-dir v1/target/ios-device --release
   ```

2. 用 Xcode 新建 **iOS → App**，选 SwiftUI、Swift，将最低系统版本设为 16.0 或与设备兼容的更高版本。给应用起一个容易辨认的名字（例如 PasteProbe），使用专用 Bundle ID，在 Signing & Capabilities 选自己的 Team。
3. 用仓库里的 [ContentView.swift](../tests/ios-app/device/ContentView.swift) 替换模板中的同名文件，保留模板的 App 入口。将 [Probe.h](../tests/ios-app/device/Probe.h) 复制到工程。在目标的 Build Settings → Objective-C Bridging Header 填入它相对于工程文件所在目录的路径，如 `PasteProbe/Probe.h`。
4. 在目标的 Build Phases → Link Binary With Libraries 中加入 `v1/target/ios-device/aarch64-apple-ios/release/libios_session_test.a`，以及 UIKit、Foundation、CoreFoundation。连接并信任手机，根据设备提示启用 Developer Mode，选该手机为运行目标后运行。首页应看到“读取剪贴板”和“写入本应用对照标记”。模拟器 CI 的 `main.m` 会自动写剪贴板，请给真机工程保留上述 SwiftUI 入口。[Apple 的真机运行说明](https://developer.apple.com/documentation/xcode/running-your-app-on-simulated-or-physical-devices)

## 依次执行并记录

每次都从备忘录**重新选中并复制标记本身**，避免带入换行或复制到剪贴板的是图片。立即返回前台的探针点“读取剪贴板”。出现询问时在 45 秒内完成选择。进设置更改策略后也要再次从备忘录复制。测试过程中只使用以下合成文本。

| 场景 | 操作 | 验收依据 |
| --- | --- | --- |
| 本应用对照 | 点“写入本应用对照标记”，再点“读取剪贴板” | 返回 `Ok(Some(RFC0001-SELF))` |
| 外部来源，允许 | 在备忘录复制 `RFC0001-ALLOW`。探针读时若弹出提示，记录来源、目的应用和按钮，点允许 | 返回 `Ok(Some(RFC0001-ALLOW))`。单独记录本次是否询问 |
| 外部来源，拒绝 | 若上一次选择已被系统记住，在系统设置的该应用页面寻找“从其他 App 粘贴 / Paste from Other Apps”。若提供“询问”就选它。复制 `RFC0001-DENY`，读时点不允许；若只能预设拒绝，单独标记为“设置拒绝” | 拒绝后不能得到该标记。记录实际错误变体、原生码或 `Ok(None)`，以及界面是否恢复可操作 |
| 策略保持与恢复 | 保持拒绝，再从备忘录复制并读一次。随后把设置改为询问或允许，再复制 `RFC0001-ALLOW` 并读取 | 记录再次读取是否提示、应用重新回到前台后的结果。恢复允许后应能读到新标记 |
| 对照复测 | 再点写本应用标记及读取 | 返回 SELF，确认先前拒绝或超时没有卡住后续调用 |

系统版本、语言和已有授权会影响设置入口及提示是否出现。找不到策略入口且无法重新触发询问时，可以用另一个专用 Bundle ID 安装测试实例，并记录变化。没有出现询问且无法设置拒绝时，将“用户点拒绝”记为**未测**。

可识别的拒绝应映射到 `PermissionDenied`。若 UIKit 隐去所有项或文本类型，库可能得到 `Ok(None)`；声明过的载荷取不到且未给出错误时可能返回 `Unavailable`。其他原生错误或等待超时也应原样记录。这些结果只能说明该次读取观察到了什么。已明确拒绝却仍读到外部标记、已允许却读不到标记、或下一次操作卡住，均请记录复现步骤。授权通过与拒绝的结果分别填写。

| 设备 / iOS 版本 | PR 提交 / Bundle ID | 来源应用 / 标记 | 初始策略 / 是否提示 / 实际选择 | 探针完整结果和耗时 | 符合预期 / 异常 / 未测 |
| --- | --- | --- | --- | --- | --- |
| | | | | | |
