use std::{env, path::PathBuf, process::Command};

fn main() {
	println!("cargo:rerun-if-changed=native/reader.c");
	println!("cargo:rerun-if-env-changed=CLIPBOARD_RS_READER_PATH");
	let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
	if os != "macos" && os != "windows" {
		return;
	}
	let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
	let source = "reader.c";
	std::fs::copy("native/reader.c", out.join(source)).unwrap();
	let exe = out.join("clipboard-rs-reader");
	let compiler = cc::Build::new().cargo_metadata(false).get_compiler();
	let mut cmd: Command = compiler.to_command();
	cmd.current_dir(&out);
	if compiler.is_like_msvc() {
		cmd.args(["/nologo", "/O2", "/MT"])
			.arg(source)
			.arg("/Fe:clipboard-rs-reader.exe")
			.args(["/link", "user32.lib"]);
	} else if os == "macos" {
		cmd.args(["-O2", "-x", "objective-c", "-fobjc-arc"])
			.arg(source)
			.args([
				"-framework",
				"AppKit",
				"-framework",
				"ApplicationServices",
				"-o",
			])
			.arg(exe);
	} else {
		cmd.arg("-O2")
			.arg(source)
			.args(["-luser32", "-o"])
			.arg(exe.with_extension("exe"));
	}
	assert!(
		cmd.status()
			.expect("compile clipboard read helper")
			.success(),
		"clipboard read helper build failed"
	);
}
