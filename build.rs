use std::{env, fs, path::PathBuf, process::Command};

fn main() -> std::io::Result<()> {
	println!("cargo:rerun-if-changed=reader");
	println!("cargo:rerun-if-env-changed=CLIPBOARD_RS_READER_PATH");
	let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
	if os != "macos" && os != "windows" {
		return Ok(());
	}

	let target = env::var("TARGET").unwrap();
	let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
	let project = out.join("reader-project");
	let build_dir = out.join("reader-build");
	fs::create_dir_all(&project)?;
	// Cargo excludes nested packages from .crate files. Ship the manifest as
	// a template and assemble the helper project entirely inside OUT_DIR.
	for file in ["main.rs", "macos.rs", "windows.rs", "protocol.rs"] {
		fs::copy(PathBuf::from("reader").join(file), project.join(file))?;
	}
	fs::copy("reader/manifest.toml", project.join("Cargo.toml"))?;

	let mut cargo = Command::new(env::var_os("CARGO").unwrap());
	cargo
		.current_dir(&project)
		.args(["build", "--offline", "--release", "--target", &target])
		.arg("--target-dir")
		.arg(&build_dir)
		.env("CARGO_BUILD_BUILD_DIR", &build_dir);
	if let Some(linker) = env::var_os("RUSTC_LINKER") {
		let target_key = target.to_ascii_uppercase().replace('-', "_");
		cargo.env(format!("CARGO_TARGET_{target_key}_LINKER"), linker);
	}
	// Keep nested Cargo's stdout off the parent build-script directive stream.
	let built = cargo.output()?;
	if !built.status.success() {
		eprint!("{}", String::from_utf8_lossy(&built.stdout));
		eprint!("{}", String::from_utf8_lossy(&built.stderr));
		return Err(std::io::Error::other(
			"building the Rust clipboard reader failed",
		));
	}

	let name = if os == "windows" {
		"clipboard-rs-reader.exe"
	} else {
		"clipboard-rs-reader"
	};
	fs::copy(
		build_dir.join(&target).join("release").join(name),
		out.join(name),
	)?;
	Ok(())
}
