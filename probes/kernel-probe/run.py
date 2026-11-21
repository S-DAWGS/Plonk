#!/usr/bin/env python3
"""Build and measure both probes on this Mac. Only Cargo installs build inputs."""
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parent
CARGO = str(Path.home() / ".cargo/bin/cargo")


def report(stage, passed, backend, detail, kind="ENV"):
    print(f"stage={stage} status={'pass' if passed else 'fail'} class={kind} "
          f"detail={backend} {detail}", flush=True)


def command(args, cwd, env, limit, output=None, live=False):
    started = time.monotonic()
    proc = subprocess.Popen(args, cwd=cwd, env=env, start_new_session=True,
                            stdout=subprocess.PIPE if live else output,
                            stderr=subprocess.STDOUT if output else None,
                            text=live, errors="replace" if live else None)

    def forward():
        with proc.stdout as stream:
            for line in stream:
                output.write(line)
                sys.stderr.write(line)

    reader = threading.Thread(target=forward) if live else None
    if reader:
        reader.start()
    try:
        proc.wait(timeout=limit)
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()
        raise
    finally:
        if reader:
            reader.join()
    return proc.returncode, time.monotonic() - started


def classify_build_failure(log):
    # Cargo exit 101 covers both system errors and errors in the probe sources.
    environment = (
        "could not resolve host", "couldn't resolve host", "no space left on device",
        "permission denied", "operation not permitted", "command not found",
        "no such command", "failed to download", "no matching package named",
        "compatibility with cmake < 3.5", "no c++ compiler could be found",
        "no cmake_cxx_compiler could be found", "linker `cc` not found",
    )
    lowered = log.lower()
    for marker in environment:
        if marker in lowered:
            return "ENV", marker
    compiler = re.search(r"error\[E\d+\]|[^\s:]+\.(?:cpp|cc|rs|hpp):\d+(?::\d+)?: (?:fatal )?error", log)
    if compiler:
        return "BINDING", compiler.group()
    # The reporting protocol allows ENV/BINDING/KERNEL. At build time the
    # adapter failed to build. Preserve uncertainty for an unfamiliar diagnostic.
    return "BINDING", "unclassified build diagnostic; inspect compiler output"


def build(args, env, backend, phase, seconds_left, binary=None):
    if seconds_left <= 0:
        raise subprocess.TimeoutExpired(args, 1800)
    print(f"Building {backend} ({phase})", flush=True)
    with tempfile.TemporaryFile(mode="w+", encoding="utf-8", errors="replace") as output:
        code, elapsed = command(args, ROOT, env, seconds_left, output, live=True)
        output.seek(0)
        log = output.read()
    kind, reason = classify_build_failure(log) if code else ("BINDING", "compiled")
    size = f" bytes={binary.stat().st_size}" if not code and binary else ""
    report("build", code == 0, backend,
           f"phase={phase} seconds={elapsed:.3f}{size} exit={code} reason={reason}", kind)
    return code


def main():
    env = dict(os.environ)
    # Cargo may call rustc from PATH. Keep the compiler matched to rustup Cargo.
    env["PATH"] = str(Path(CARGO).parent) + os.pathsep + env["PATH"]
    lock = ROOT / "Cargo.lock"
    if not lock.exists():
        code, elapsed = command([CARGO, "generate-lockfile"], ROOT, env, 1800)
        if code:
            for backend in ("occt-probe", "truck-probe"):
                report("fetch", False, backend, f"lock resolution exit={code} seconds={elapsed:.3f}")
            return 1
    code, elapsed = command([CARGO, "fetch", "--locked"], ROOT, env, 1800)
    report("fetch", code == 0, "workspace", f"exit={code} seconds={elapsed:.3f}")
    if code:
        return 1
    failed = False
    for backend in ("occt-probe", "truck-probe"):
        with tempfile.TemporaryDirectory(prefix=backend) as target:
            build_env = dict(env, CARGO_TARGET_DIR=target)
            deadline = time.monotonic() + 1800
            if backend == "occt-probe":
                args = [CARGO, "build", "--release", "--locked", "-p", "occt-prebuild"]
                if build(args, build_env, backend, "prebuild", deadline - time.monotonic()):
                    failed = True
                    continue
            args = [CARGO, "build", "--release", "--locked", "--features", backend, "--bin", backend]
            binary = Path(target) / "release" / backend
            if build(args, build_env, backend, "probe", deadline - time.monotonic(), binary):
                failed = True
                continue
            code, elapsed = command([str(binary)], ROOT, build_env, 1800)
            if code < 0:
                report("failure", False, backend, f"process terminated by signal {-code}", "KERNEL")
            print(f"backend={backend} runtime_seconds={elapsed:.6f} exit={code}", flush=True)
            failed |= code != 0
    return int(failed)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.TimeoutExpired as error:
        report("build", False, "timeout", f"exceeded 1800 seconds: {error.cmd}")
        sys.exit(1)
