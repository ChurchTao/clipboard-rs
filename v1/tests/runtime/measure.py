"""Run on a dedicated desktop. Replaces the clipboard. Requires psutil."""
import argparse
from contextlib import contextmanager
import json
import math
import os
from pathlib import Path
import platform
import signal
import struct
import subprocess
import tempfile
import time

import psutil

HERE = Path(__file__).resolve().parent
CRATE = HERE.parent.parent


@contextmanager
def process(command, directory):
    proc = subprocess.Popen(command, cwd=directory, stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, text=True)
    try:
        yield proc
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait(timeout=10)
        proc.stdin.close()
        proc.stdout.close()


def wait_marker(proc, marker, seconds):
    deadline = time.monotonic() + seconds
    while not marker.exists():
        if proc.poll() is not None:
            raise RuntimeError(f"{marker.name} missing, exit {proc.returncode}: {proc.stdout.read()}")
        if time.monotonic() >= deadline:
            raise TimeoutError(marker.name)
        time.sleep(.02)


def proceed(proc):
    proc.stdin.write("go\n")
    proc.stdin.flush()


def stall(client, backend, directory):
    if backend == "windows":
        owner = [directory / "owner.exe"]
        subprocess.run(["clang", HERE / "promise.c", "-o", *owner, "-luser32"], check=True)
    elif backend == "macos":
        owner = [directory / "owner"]
        subprocess.run(["clang", "-fobjc-arc", HERE / "promise.m", "-framework", "AppKit",
                        "-o", *owner], check=True)
    else:
        owner = [client, "owner", backend]

    with process(owner, directory) as peer:
        wait_marker(peer, directory / "ready", 15)
        with process([client, "stall", backend], directory) as reader:
            wait_marker(reader, directory / "armed", 15)
            if backend in ("x11", "wayland"):
                os.kill(peer.pid, signal.SIGSTOP)
                _, status = os.waitpid(peer.pid, os.WUNTRACED)
                assert os.WIFSTOPPED(status)
            proceed(reader)
            watchdog = "none"
            try:
                reader.wait(timeout=45)
            except subprocess.TimeoutExpired:
                watchdog = "recovery" if (directory / "recovering").exists() else "read"
                print(f"45 s watchdog released the external provider during {watchdog}", flush=True)
                peer.kill()
                peer.wait(timeout=5)
                reader.wait(timeout=20)
            output = reader.stdout.read().strip()
            print(output, flush=True)
            if reader.returncode:
                raise RuntimeError(f"reader exit {reader.returncode}")
            if backend in ("macos", "windows"):
                assert (directory / "requested").exists(), "native render callback did not run"
            return {"result": output.splitlines(), "deadline_ms": 250, "watchdog": watchdog}


def summarize_latency(values):
    values.sort()
    return {key: round(values[math.ceil(len(values)*p)-1] / 1e6, 3)
            for key, p in [("p50_ms", .5), ("p99_ms", .99), ("p999_ms", .999), ("max_ms", 1)]}


def load(client, backend, directory):
    with process([client, "load", backend], directory) as proc:
        wait_marker(proc, directory / "warm", 30)
        pid = psutil.Process(proc.pid)
        rss = [pid.memory_info().rss]
        proceed(proc)
        started = time.monotonic()
        while not (directory / "done").exists():
            if time.monotonic() - started > 90 or proc.poll() is not None:
                raise RuntimeError(f"load probe stalled or exited: {proc.poll()}")
            time.sleep(.2)
            rss.append(pid.memory_info().rss)
        rss.append(pid.memory_info().rss)
        proceed(proc)
        if proc.wait(timeout=5):
            raise RuntimeError("load probe failed")
    pairs = list(struct.iter_unpack("<QQ", (directory / "samples.bin").read_bytes()))
    assert len(pairs) >= 1000, "too few completed round trips for p99.9"
    return {"round_trips": len(pairs), "duration_s": 60, "payload_bytes": 65536,
            "rss_samples": len(rss), "rss_bytes": {"start": rss[0], "peak": max(rss), "end": rss[-1]},
            "write": summarize_latency([w for w, _ in pairs]),
            "read": summarize_latency([r for _, r in pairs])}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("backend", choices=["x11", "wayland", "macos", "windows"])
    args = parser.parse_args()
    features = args.backend if args.backend in ("x11", "wayland") else ""
    cmd = ["cargo", "build", "--release", "--example", "runtime_acceptance",
           "--no-default-features", "--message-format=json"]
    if features:
        cmd.extend(["--features", features])
    build = subprocess.run(cmd, cwd=CRATE, check=True, stdout=subprocess.PIPE, text=True)
    client = next(Path(m["executable"]) for m in map(json.loads, build.stdout.splitlines())
                  if m.get("executable") and m["target"]["name"] == "runtime_acceptance")
    with tempfile.TemporaryDirectory() as path:
        directory = Path(path)
        result = {"backend": args.backend, "platform": platform.platform(),
                  "arch": platform.machine(), "rust": subprocess.check_output(["rustc", "-V"], text=True).strip(),
                  "stall": stall(client, args.backend, directory), "load": load(client, args.backend, directory)}
        print("RUNTIME_RESULT " + json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
