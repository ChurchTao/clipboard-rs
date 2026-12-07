# clipboard-rs 1.0 alpha

[简体中文](README_ZH.md) · [Changelog](CHANGELOG.md) · [0.3.6 source and documentation](https://github.com/ChurchTao/clipboard-rs/tree/v0.3.6)

`clipboard-rs` provides blocking and async access to the system clipboard on Windows, macOS, X11, Wayland, and iOS. The 1.0 alpha implements the [session API in RFC 0001](docs/rfcs/0001-clipboard-api.zh-CN.md). To try it with a local checkout alongside your application, depend on the repository root.

```toml
[dependencies]
clipboard-rs = { path = "../clipboard-rs" }
```

## Read and write an item

```rust
use clipboard_rs::{blocking::Clipboard, Format, Item, Result, Value};

fn copy_and_read(clipboard: &Clipboard) -> Result<Option<Value>> {
    clipboard.write(Item::new().text("Rust").html_fragment("<b>Rust</b>"))?;
    clipboard.read_preferred(&[Format::HtmlFragment, Format::Text])
}
```

An item can carry text, an HTML fragment, RTF, PNG, files, and platform-native bytes. `inspect()` lists items and their formats. `read_item()` reads a specific item. `read_preferred()` selects the first matching item and tries formats in the caller's order. Enable the `image` feature for straight-alpha RGBA8 conversion. Existing PNG bytes can be read without conversion.

Async callers use `clipboard_rs::Clipboard` and await the same I/O methods. Blocking subscriptions implement `Iterator`, and async subscriptions implement `Stream`. Call `subscription.cancel_handle().cancel()` to wake and end that subscription.

## Platform behavior

| Backend | Contents and ownership | Change notifications |
| --- | --- | --- |
| Windows | Single item, held by the system after publication | Native messages |
| macOS | Ordered items and formats on NSPasteboard | Polls the pasteboard change count |
| X11 | The session serves data for its selection while it owns it | XFixes events where available |
| Wayland | The session serves data for its seat and selection | Data-control events |
| iOS | Ordered UIPasteboard items, with async I/O available on the main thread | Polls the change count in the foreground |

Keep the publishing session alive on X11 and Wayland so other processes can paste. Linux builds enable both backends by default. iOS may prompt for permission when reading content copied by another application.

Windows and macOS use a helper process for reads that can stall on another application. Building the helper requires a C compiler and the Windows SDK on Windows, or Clang and the macOS SDK on macOS. Applications can ship a signed helper using the build-time `CLIPBOARD_RS_READER_PATH` setting. [Helper deployment details](README_ZH.md#windows-与-macos-的原生读取)

## Verify and migrate

The minimum supported Rust version for 1.0 is 1.88.0.

Run `cargo test --lib` from the repository root. The desktop integration and runtime tests replace the system clipboard and run on dedicated environments in CI. [Platform test commands](README_ZH.md#验证)

- [Migration guide from 0.3.x](docs/migration-0.3-to-1.0.zh-CN.md)
- [RFC acceptance record](docs/rfc-0001-acceptance.zh-CN.md)
- [iPhone cross-app paste permission test](docs/ios-device-paste-permission.zh-CN.md)

Licensed under the [MIT License](LICENSE).
