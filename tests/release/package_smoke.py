"""Validate a .crate with a fresh downstream app on a dedicated Windows or macOS desktop."""
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import uuid

import psutil

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent


def wait_for(predicate, description):
    deadline = time.monotonic() + 15
    while not predicate():
        if time.monotonic() >= deadline:
            raise TimeoutError(description)
        time.sleep(0.02)


def build_downstream(project, target, env, helper_name):
    lines = subprocess.check_output(
        ["cargo", "build", "--message-format=json-render-diagnostics"],
        cwd=project, env={**env, "CARGO_TARGET_DIR": str(target)}, encoding="utf-8",
    ).splitlines()
    messages = [json.loads(line) for line in lines]
    executables = [
        Path(message["executable"])
        for message in messages
        if message.get("executable") and message["target"]["name"] == "clipboard-package-probe"
    ]
    helpers = [
        Path(message["out_dir"]) / helper_name
        for message in messages
        if message["reason"] == "build-script-executed"
        and (Path(message["out_dir"]) / helper_name).is_file()
    ]
    executable, = executables
    helper, = helpers
    return executable, helper


def roundtrip(executable, built_helper, shipped_helper, directory):
    text = f"clipboard package probe {uuid.uuid4().hex}"
    subprocess.run([executable, "write", text], cwd=directory, check=True, timeout=20)

    # A fresh process cannot use the publisher's in-process macOS snapshot.
    reader = subprocess.Popen([executable, "read", text], cwd=directory, stdin=subprocess.PIPE)
    try:
        def read_completed():
            if (code := reader.poll()) is not None:
                raise RuntimeError(f"downstream reader exited with {code}")
            return (directory / "read-complete").exists()

        wait_for(read_completed, "read did not finish")
        parent = psutil.Process(reader.pid)
        child, = parent.children()
        path = Path(child.exe())
        if shipped_helper:
            assert path.samefile(shipped_helper), path
        else:
            assert path.parent.name.startswith("clipboard-rs-reader-"), path
            assert path.read_bytes() == built_helper.read_bytes(), path

        reader.stdin.write(b"close\n")
        reader.stdin.flush()
        wait_for(lambda: (directory / "session-closed").exists(), "session did not close")
        wait_for(lambda: not child.is_running() and not parent.children(), "helper was not reaped")
        reader.stdin.write(b"exit\n")
        reader.stdin.flush()
        assert reader.wait(timeout=15) == 0
        return {"child_pid": child.pid, "helper_executable": path.name, "helper_reaped": True}
    finally:
        if reader.poll() is None:
            reader.kill()
            reader.wait(timeout=15)
        reader.stdin.close()


def main():
    if sys.platform not in ("win32", "darwin"):
        raise SystemExit("Requires a dedicated Windows or macOS desktop")
    windows = sys.platform == "win32"
    helper_name = "clipboard-rs-reader.exe" if windows else "clipboard-rs-reader"
    env = os.environ.copy()
    env.pop("CLIPBOARD_RS_READER_PATH", None)
    with tempfile.TemporaryDirectory(prefix="clipboard-release-") as temp:
        work = Path(temp)
        package_target = work / "package-build"
        subprocess.run(
            ["cargo", "package", "--features", "image"],
            cwd=ROOT, env={**env, "CARGO_TARGET_DIR": str(package_target)}, check=True,
        )
        archive, = (package_target / "package").glob("clipboard-rs-*.crate")
        extracted = work / archive.stem
        with tarfile.open(archive, "r:gz") as tar:
            tar.extractall(work, filter="data")
        for name in ("Cargo.toml", "build.rs", "reader/manifest.toml", "reader/main.rs", "README.md",
                     "docs/migration-0.3-to-1.0.zh-CN.md"):
            assert (extracted / name).is_file(), f"not packaged: {name}"

        project = work / "downstream"
        (project / "src").mkdir(parents=True)
        shutil.copyfile(HERE / "downstream.rs", project / "src" / "main.rs")
        (project / "Cargo.toml").write_text(
            '[package]\nname = "clipboard-package-probe"\nversion = "0.0.0"\n'
            'edition = "2021"\npublish = false\n\n[dependencies]\n'
            f'clipboard-rs = {{ path = "../{extracted.name}", features = ["image"] }}\n',
            encoding="utf-8",
        )
        cases = {}
        for mode in ("embedded", "shipped"):
            case_env = env.copy()
            if mode == "shipped":
                case_env["CLIPBOARD_RS_READER_PATH"] = f"helpers/{helper_name}"
            exe, helper = build_downstream(project, work / mode, case_env, helper_name)
            shipped_helper = None
            if mode == "shipped":
                shipped_helper = exe.parent / case_env["CLIPBOARD_RS_READER_PATH"]
                shipped_helper.parent.mkdir()
                shutil.copy2(helper, shipped_helper)
                if not windows:
                    subprocess.run(["codesign", "--force", "--sign", "-", shipped_helper], check=True)
            directory = work / f"{mode}-run"
            directory.mkdir()
            cases[mode] = roundtrip(exe, helper, shipped_helper, directory)
            cases[mode]["built_helper_bytes"] = helper.stat().st_size
        print("PACKAGE_SMOKE " + json.dumps({
            "package": archive.name,
            "sha256": hashlib.sha256(archive.read_bytes()).hexdigest(),
            "platform": platform.platform(),
            "rust": subprocess.check_output(["rustc", "-V"], text=True).strip(),
            "cases": cases,
        }), flush=True)


if __name__ == "__main__":
    if os.environ.get("GITHUB_HEAD_REF") == "codex/clipboard-reader-release-size":
        from reader_size import main as compare_sizes

        compare_sizes()
    else:
        main()
