"""Compare the released downstream executable layouts on native desktop runners."""
from collections import Counter
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib

from package_smoke import ROOT, HERE, roundtrip

REVISIONS = {"C": "89ce677fc2b411362ad593e37081e68b1f5afe0a", "Rust": "480970bc390cf6ba9b91cc0c16a1a2a358e87d97"}


def run(args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def output(args, **kwargs):
    return subprocess.check_output(args, encoding="utf-8", **kwargs)


def unpack_package(revision, project, work, env):
    source = work / "source"
    source.mkdir()
    archive = work / "source.tar"
    if subprocess.run(["git", "cat-file", "-e", f"{revision}^{{commit}}"], cwd=ROOT,
                      capture_output=True).returncode:
        run(["git", "fetch", "--no-tags", "--depth=1", "origin", revision], cwd=ROOT)
    run(["git", "archive", "--format=tar", f"--output={archive}", revision], cwd=ROOT)
    with tarfile.open(archive) as tar:
        tar.extractall(source, filter="data")
    target = work / "package"
    run(["cargo", "package", "--no-verify", "--features", "image"], cwd=source,
        env={**env, "CARGO_TARGET_DIR": str(target)})
    artifact, = (target / "package").glob("clipboard-rs-*.crate")
    extracted = project / artifact.stem
    if extracted.exists():
        shutil.rmtree(extracted)
    with tarfile.open(artifact) as tar:
        tar.extractall(project, filter="data")
    return artifact


def compile_app(project, target, helper_name, env):
    lines = output(["cargo", "build", "--release", "--message-format=json-render-diagnostics"],
                   cwd=project, env={**env, "CARGO_TARGET_DIR": str(target)}).splitlines()
    messages = [json.loads(line) for line in lines]
    executable, = (Path(message["executable"]) for message in messages
                   if message.get("executable") and message["target"]["name"] == "clipboard-package-probe")
    helper, = (Path(message["out_dir"]) / helper_name for message in messages
               if message["reason"] == "build-script-executed"
               and (Path(message["out_dir"]) / helper_name).is_file())
    return executable, helper


def inspect_macho(binary):
    segments, sections = {}, {}
    load_commands = output(["xcrun", "otool", "-l", str(binary)])
    for command in re.split(r"^Load command \d+\s*$", load_commands, flags=re.M):
        if "cmd LC_SEGMENT_64" not in command:
            continue
        header, *entries = re.split(r"^Section\s*$", command, flags=re.M)
        segment = re.search(r"^\s*segname\s+(\S+)", header, re.M)[1]
        segments[segment] = int(re.search(r"^\s*filesize\s+(\d+)", header, re.M)[1])
        for entry in entries:
            section = re.search(r"^\s*sectname\s+(\S+)", entry, re.M)[1]
            sections[f"{segment},{section}"] = int(re.search(r"^\s*size\s+(0x[\da-f]+)", entry, re.M)[1], 16)
    assert segments and sum(segments.values()) == binary.stat().st_size, binary
    dylibs = output(["xcrun", "otool", "-L", str(binary)]).splitlines()[1:]
    return {"segments": segments, "sections": sections, "dylibs": [line.strip() for line in dylibs]}


def inspect_link_map(helper, work, host, env):
    project = helper.parent / "reader-project"
    target = work / "linked"
    link_map = work / "reader.ldmap"
    run(["cargo", "rustc", "--offline", "--release", "--target", host, "--target-dir", str(target),
         "--", "-C", f"link-arg=-Wl,-map,{link_map}"], cwd=project, env=env)
    relinked = target / host / "release" / helper.name
    data = link_map.read_text(encoding="utf-8", errors="replace")
    objects = data.split("# Object files:\n", 1)[1].split("# Sections:", 1)[0]
    labels = {}
    for number, name in re.findall(r"^\[\s*(\d+)\]\s+(.*)$", objects, re.M):
        library = re.search(r"[/\\]lib([\w_]+)-[0-9a-f]+\.rlib\(", name)
        labels[number] = library[1] if library else "reader_or_linker"
    symbols = data.split("# Symbols:", 1)[1].split("# Dead Stripped Symbols:", 1)[0]
    totals = Counter()
    for size, number in re.findall(r"^0x[\da-fA-F]+\s+(0x[\da-fA-F]+)\s+\[\s*(\d+)\]", symbols, re.M):
        totals[labels[number]] += int(size, 16)
    assert totals.get("std"), labels
    return {"live_symbol_bytes": dict(totals.most_common()),
            "original_bytes": helper.stat().st_size, "relinked_bytes": relinked.stat().st_size}


def main():
    assert sys.platform in ("darwin", "win32")
    windows = sys.platform == "win32"
    helper_name = "clipboard-rs-reader.exe" if windows else "clipboard-rs-reader"
    env = os.environ.copy()
    env.pop("CLIPBOARD_RS_READER_PATH", None)
    rustc = output(["rustc", "-vV"], env=env)
    host = re.search(r"^host: (.*)$", rustc, re.M)[1]
    results = {}
    with tempfile.TemporaryDirectory(prefix="cbs-") as temp:
        work = Path(temp)
        project = work / "app"
        (project / "src").mkdir(parents=True)
        shutil.copyfile(HERE / "downstream.rs", project / "src" / "main.rs")
        (project / "Cargo.toml").write_text(
            '[package]\nname = "clipboard-package-probe"\nversion = "0.0.0"\n'
            'edition = "2021"\npublish = false\n\n[dependencies]\n'
            'clipboard-rs = { path = "clipboard-rs-1.0.0-alpha.1", features = ["image"] }\n',
            encoding="utf-8",
        )
        baseline = None
        for implementation, revision in REVISIONS.items():
            variant = work / implementation
            variant.mkdir()
            unpack_package(revision, project, variant, env)
            modes = {}
            for mode in ("embedded", "shipped"):
                case_env = env.copy()
                if mode == "shipped":
                    case_env["CLIPBOARD_RS_READER_PATH"] = f"helpers/{helper_name}"
                app, helper = compile_app(project, variant / mode, helper_name, case_env)
                app_size = app.stat().st_size
                contains_helper = app.read_bytes().find(helper.read_bytes()) >= 0
                copied = None
                if mode == "shipped":
                    copied = app.parent / case_env["CLIPBOARD_RS_READER_PATH"]
                    copied.parent.mkdir()
                    shutil.copy2(helper, copied)
                    if not windows:
                        run(["codesign", "--force", "--sign", "-", str(copied)])
                helper_disk = copied.stat().st_size if copied else 0
                directory = variant / f"{mode}-run"
                directory.mkdir()
                verified = None if "--build-only" in sys.argv else roundtrip(app, helper, copied, directory)
                modes[mode] = {"main_bytes": app_size, "built_helper_bytes": helper.stat().st_size,
                               "distributed_helper_bytes": helper_disk, "total_bytes": app_size + helper_disk,
                               "contains_helper": contains_helper,
                               "roundtrip": verified}
                print("SIZE_ROW " + json.dumps({"implementation": implementation, "mode": mode, **modes[mode]}), flush=True)
                if mode == "embedded" and not windows:
                    print("MACH_O " + json.dumps({"implementation": implementation, **inspect_macho(helper)}), flush=True)
                    if implementation == "Rust":
                        print("LINK_MAP " + json.dumps(inspect_link_map(helper, variant, host, env)), flush=True)
            versions = {(p["name"], p["version"]) for p in tomllib.loads((project / "Cargo.lock").read_text())["package"]}
            if baseline is None:
                baseline = versions
            else:
                assert not versions - baseline, versions - baseline
                print("LOCK_DIFF " + json.dumps(sorted(baseline - versions)), flush=True)
            results[implementation] = modes
    print("SIZE_COMPARISON " + json.dumps({"host": host, "platform": platform.platform(),
                                          "rust": rustc.splitlines()[0], "revisions": REVISIONS,
                                          "results": results}), flush=True)


if __name__ == "__main__":
    main()
