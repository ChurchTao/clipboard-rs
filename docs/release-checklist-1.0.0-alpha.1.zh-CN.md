# clipboard-rs 1.0.0-alpha.1 最终发布清单

**当前阶段为发布准备。** [PR #93](https://github.com/ChurchTao/clipboard-rs/pull/93) 保持 draft。当前 `Cargo.toml` 使用 `publish = false`。正式发布步骤留待维护者确认发布时执行。

## 已完成的验收

- [x] 根 crate 版本为 `1.0.0-alpha.1`，最低 Rust 版本为 **1.88.0**。1.88.0 通过 Linux 全特性构建和 iOS arm64 编译。1.87.0 的 X11 对照在 `slice::as_chunks` 处失败。 [最低版本证据](rfc-0001-acceptance.zh-CN.md#最低-rust-版本)
- [x] Windows、macOS、X11、Wayland 的原生用例和 iOS 模拟器契约均已通过。打包验收基线为 `85d2b24`，12 项 CI 检查通过。 [基线 CI](https://github.com/ChurchTao/clipboard-rs/actions/runs/47740643136)
- [x] Windows x64 和 macOS arm64 用 Rust 1.88.0 从解包后的 `.crate` 构建独立下游项目。确认默认内嵌和随应用分发的 Rust 辅助进程均能启动，能跨进程读回文本与 HTML，关闭最后一个会话后子进程退出。 [打包复验记录](rfc-0001-acceptance.zh-CN.md#rust-辅助程序复验)
- [x] 迁移文档指向仓库根目录的新 API，旧版入口可从 `v0.3.6` 查阅。发布说明已列明最低 Rust 版本、辅助进程部署方式及已知限制。 [迁移指南](migration-0.3-to-1.0.zh-CN.md) · [发布说明](release-notes-1.0.0-alpha.1.zh-CN.md)

## 待验收

- [ ] **iOS 真机跨应用粘贴授权。** 由维护者使用真机探针，记录授权提示、允许、拒绝、策略保持和恢复，以及拒绝后同应用读写是否还能完成。记录设备、系统版本、测试提交和实际返回值。发布说明随结果更新，尚未验收时保留当前标记。 [真机用例和记录表](ios-device-paste-permission.zh-CN.md)

## 获准发布后执行

- [ ] 核对 crates.io 的 crate 名和版本、Git 标签及 GitHub Release，确认 `clipboard-rs 1.0.0-alpha.1` 和 `v1.0.0-alpha.1` 对应同一个发布版本。更新 changelog 的发布日期和发布说明。 [Changelog](../CHANGELOG.md)
- [ ] 在准备正式发布的提交中将 `package.publish` 设为 `["crates-io"]`。PR 审查通过并合并后，记录最终发布提交，在该提交上确认完整 CI 通过。Windows 与 macOS 的打包任务应验证该提交的 `.crate`，保留日志中的 SHA-256 和辅助进程启动结果。 [CI 工作流](../.github/workflows/test.yml)
- [ ] 在最终发布提交上，从仓库根目录运行 `cargo +1.88.0 publish --dry-run --registry crates-io --features image`。确认包验证通过，并检查源码、构建脚本、`reader/` 下的 Rust 辅助程序源码及 Cargo 模板、许可证、README 和迁移文档均在包中。 [Cargo 发布命令](https://doc.rust-lang.org/cargo/commands/cargo-publish.html)
- [ ] 维护者在最终提交上执行 `cargo +1.88.0 publish --registry crates-io --features image`。上传后查询注册表，确认预发行版本可见。若 Cargo 等待索引时超时，先查版本状态再决定是否重试。 [Cargo 发布命令](https://doc.rust-lang.org/cargo/commands/cargo-publish.html)
- [ ] 在同一个发布提交创建并推送标签 `v1.0.0-alpha.1`，用准备好的说明创建 GitHub **pre-release**。添加已验证的 crates.io 版本链接。 [GitHub 发布说明](https://docs.github.com/en/repositories/releasing-projects-on-github/managing-releases-in-a-repository)
- [ ] 用新建下游项目从 crates.io 安装 `clipboard-rs = "=1.0.0-alpha.1"`，确认文档链接和注册表依赖解析正常，将最终提交、CI、crate 和 GitHub Release 链接回填到 PR。
