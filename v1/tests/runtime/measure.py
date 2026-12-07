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

    with process([client, "stall", backend], directory) as reader:
        wait_marker(reader, directory / "prepared", 20)
        client_process = psutil.Process(reader.pid)
        isolated = backend in ("macos", "windows")
        if isolated:
            original, = client_process.children()
        with process(owner, directory) as peer:
            wait_marker(peer, directory / "ready", 15)
            proceed(reader)
            wait_marker(reader, directory / "armed", 15)
            if backend in ("x11", "wayland"):
                os.kill(peer.pid, signal.SIGSTOP)
                _, status = os.waitpid(peer.pid, os.WUNTRACED)
                assert os.WIFSTOPPED(status)
            proceed(reader)
            watchdog = "none"
            try:
                wait_marker(reader, directory / "release-provider", 45)
            except TimeoutError:
                watchdog = next((phase for phase in ("followup-read", "followup-write")
                                 if (directory / phase).exists()), "read")
                print(f"45 s watchdog released the external provider during {watchdog}", flush=True)
            if isolated and watchdog == "none":
                assert not original.is_running(), "stalled reader was not reaped"
                if backend == "windows":
                    replacement, = client_process.children()
                    assert replacement != original
                else:
                    assert not client_process.children(), "local read unexpectedly launched a helper"
            assert peer.poll() is None, "provider exited before follow-up write and read"
            peer.kill()
            peer.wait(timeout=5)
            wait_marker(reader, directory / "release-provider", 15)
            proceed(reader)
            reader.wait(timeout=15)
            output = reader.stdout.read().strip()
            print(output, flush=True)
            if reader.returncode:
                raise RuntimeError(f"reader exit {reader.returncode}")
            assert watchdog == "none", f"operation needed provider termination during {watchdog}"
            return {"result": output.splitlines(), "deadline_ms": 250, "watchdog": watchdog}


def summarize_latency(values):
    values.sort()
    return {key: round(values[math.ceil(len(values)*p)-1] / 1e6, 3)
            for key, p in [("p50_ms", .5), ("p99_ms", .99), ("p999_ms", .999), ("max_ms", 1)]}


def child_rss(proc):
    # The native reader is shared by all sessions in this test process.
    sizes = []
    for child in proc.children():
        try:
            sizes.append(child.memory_info().rss)
        except psutil.NoSuchProcess:
            pass
    return sizes


def resources(proc):
    children = child_rss(proc)
    return {"rss": proc.memory_info().rss, "children": len(children), "child_rss": sum(children),
            "threads": proc.num_threads(),
            "handles_or_fds": proc.num_handles() if os.name == "nt" else proc.num_fds()}


def load(client, backend, directory, mode):
    directory.mkdir()
    with process([client, mode, backend], directory) as proc:
        wait_marker(proc, directory / "idle", 10)
        pid = psutil.Process(proc.pid)
        idle = resources(pid)
        proceed(proc)
        wait_marker(proc, directory / "warm", 30)
        rss = [pid.memory_info().rss]
        combined = [rss[0] + sum(child_rss(pid))]
        proceed(proc)
        started = time.monotonic()
        while not (directory / "done").exists():
            if time.monotonic() - started > 90 or proc.poll() is not None:
                raise RuntimeError(f"{mode} stalled or exited: {proc.poll()}")
            time.sleep(.2)
            rss.append(pid.memory_info().rss)
            combined.append(rss[-1] + sum(child_rss(pid)))
        live = resources(pid)
        rss.append(live["rss"])
        combined.append(live["rss"] + live["child_rss"])
        proceed(proc)
        wait_marker(proc, directory / "released", 10)
        time.sleep(2)
        released = resources(pid)
        assert released["children"] == 0, "native reader outlived the last session"
        proceed(proc)
        if proc.wait(timeout=5):
            raise RuntimeError("load probe failed")
    result = {"duration_s": 60 if mode == "load" else 30, "payload_bytes": 65536,
              "rss_samples": len(rss), "rss_bytes": {"start": rss[0], "peak": max(rss), "end": rss[-1]},
              "combined_rss_bytes": {"start": combined[0], "peak": max(combined), "end": combined[-1]},
              "idle": idle, "live": live, "released": released}
    if mode == "load":
        pairs = list(struct.iter_unpack("<QQ", (directory / "samples.bin").read_bytes()))
        assert len(pairs) >= 1000, "too few completed round trips for p99.9"
        result.update(round_trips=len(pairs), write=summarize_latency([w for w, _ in pairs]),
                      read=summarize_latency([r for _, r in pairs]))
    else:
        for name, lanes in [("write", [0]), ("read", [1, 2, 3])]:
            durations = []
            outcomes = dict.fromkeys(["ok", "missing", "changed", "busy", "timeout"], 0)
            for lane in lanes:
                for status, ns in struct.iter_unpack("<BQ", (directory / f"lane-{lane}").read_bytes()):
                    outcomes[list(outcomes)[status]] += 1
                    durations.append(ns)
            assert outcomes["ok"] > 0, f"no successful {name}"
            if backend == "macos" and name == "read":
                assert outcomes["missing"] == 0, "reader observed the gap inside a local text replacement"
            result[name] = {**summarize_latency(durations), "outcomes": outcomes}
    return result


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
                  "stall": stall(client, args.backend, directory),
                  **{mode: load(client, args.backend, directory / mode, mode) for mode in ["load", "contended"]}}
        print("RUNTIME_RESULT " + json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
