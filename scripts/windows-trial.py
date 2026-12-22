"""Opt-in WSL trial; pass the Windows and Linux release examples, in that order.

Build from this workspace with Windows Rust + Git for Windows, and WSL Rust:
  cargo.exe +stable build --locked -p native-ops --release --example interop --target-dir 'C:\\path\\to\\scratch'
  cargo build --locked -p native-ops --release --example interop
  python3 scripts/windows-trial.py /mnt/c/path/to/scratch/release/examples/interop.exe "${CARGO_TARGET_DIR:-target}/release/examples/interop"
Only the mounted comparison and cleanup checks inspect Windows paths from WSL.
"""
import json
import os
from pathlib import Path
from statistics import median
import subprocess as sp
import sys
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from unittest.mock import patch


def receive(process):
    line = process.stdout.readline()
    assert line, f"{process.args} stopped before replying"
    return json.loads(line)


def send(process, op):
    process.stdin.write(op + "\n")
    process.stdin.flush()


def fixture_env():
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("GIT_")}
    return dict(env, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")


def launch(binary, system, mount=None, slow=False):
    env = fixture_env()
    if mount:
        # Warm a separate index. Reusing Windows stat data makes Linux Git
        # read every file on every diff, rather than measuring warm checks.
        env["GIT_INDEX_FILE"] = str(Path(mount) / ".git/linux-index")
        for args in (["read-tree", "HEAD"], ["update-index", "--refresh"]):
            sp.run(["git", *args], cwd=mount, env=env, check=True)
    started = monotonic()
    flags = ["--mounted"] if mount else ["--slow-test"] if slow else []
    # Do not let SIGPIPE kill WSL's relay before the Windows job can see
    # request EOF. Popen's context manager closes both pipes on exit.
    process = sp.Popen([binary, *flags], cwd=mount, env=env, restore_signals=False,
                       stdin=sp.PIPE, stdout=sp.PIPE, text=True)
    greeting = receive(process)
    assert greeting["version"] == 1 and greeting["os"] == system
    info = receive(process)
    print(system, info, f"ready {(monotonic()-started)*1000:.1f} ms", flush=True)
    return process, info["root"], greeting


def measure(process, op):
    started = monotonic()
    send(process, op)
    response = receive(process)
    elapsed = (monotonic() - started) * 1000
    assert response["op"] == op
    result = response["result"]
    if op == "search":
        assert result.startswith("src/lib.rs:2:") and "2 + 2" in result
    elif op == "git":
        assert result == ""
    else:
        assert result is True
    return response["us"] / 1000, elapsed


def compare(windows, linux):
    win, root, _ = launch(windows, "windows")
    with win:
        control, _, _ = launch(linux, "linux")
        with control:
            for process in (win, control):
                send(process, "prepare")
            for process in (control, win):
                prepared = receive(process)["result"]
                print(prepared, flush=True)
                assert prepared["exit"] == 37 and "3 + 1" in prepared["diff"]
        assert control.returncode == 0
        mount = sp.check_output(["wslpath", "-u", root], text=True).strip()
        via_mount, _, _ = launch(linux, "linux", mount)
        with via_mount:
            for op in ("search", "git", "build"):
                # Same tree, separate compiler output directories. One warmup.
                measure(win, op)
                measure(via_mount, op)
                samples = [(*measure(win, op), measure(via_mount, op)[0]) for _ in range(5)]
                native, total, mounted = map(median, zip(*samples))
                print(f"{op} x5 medians (ms): Windows {native:.1f}, round trip {total:.1f}, "
                      f"mounted {mounted:.1f}; overhead within budget: "
                      f"{total <= max(1.2 * native, native + 100)}", flush=True)
        assert via_mount.returncode == 0
    assert win.returncode == 0


def check_git_isolation(linux):
    with TemporaryDirectory() as other:
        env = fixture_env()

        def git(*args):
            return sp.check_output(["git", *args], cwd=other, env=env)

        git("init", "-q")
        git("-c", "user.name=Trial", "-c", "user.email=test@example.invalid",
            "commit", "--allow-empty", "-qm", "baseline")
        (Path(other) / "note").write_text("keep staged")
        git("add", "note")
        index = Path(other) / ".git/index"
        before = index.read_bytes(), git("rev-parse", "HEAD")
        # Bypass launch's environment filter to exercise direct use too.
        with sp.Popen([linux], stdin=sp.PIPE, stdout=sp.PIPE, text=True,
                      env=dict(env, GIT_INDEX_FILE=str(index))) as process:
            receive(process)
            root = receive(process)["root"]
            send(process, "prepare")
            assert receive(process)["result"]["exit"] == 37
            # The mounted warmup must not resolve Git through the caller either.
            with patch.dict(os.environ, GIT_DIR=str(index.parent), GIT_WORK_TREE=other,
                            GIT_INDEX_FILE=str(index)):
                mounted, _, _ = launch(linux, "linux", root)
                with mounted:
                    measure(mounted, "git")
                assert mounted.returncode == 0
        assert process.returncode == 0
        assert before == (index.read_bytes(), git("rev-parse", "HEAD"))
        print("separate Git index and HEAD unchanged", flush=True)


def check_closed_response(windows):
    process, root, _ = launch(windows, "windows")
    fixture = Path(sp.check_output(["wslpath", "-u", root], text=True).strip())
    process.stdout.close()
    send(process, "search")
    process.stdin.close()
    assert process.wait(timeout=8) == 0
    assert not fixture.parent.exists()
    print("closed response cleaned up", flush=True)


def check_job(windows, cancel):
    # The worker runs a normal prepare. Wait for the actual Rust test in its
    # worktree, not just the command's launch, before dropping the caller.
    reader, writer = os.pipe()
    parent = os.fork()
    if not parent:
        os.close(reader)
        process, root, greeting = launch(windows, "windows", slow=True)
        send(process, "prepare")
        fixture = Path(sp.check_output(["wslpath", "-u", root], text=True).strip())
        marker = fixture / ".kingdom/order one/running"
        deadline = monotonic() + 90
        while not marker.exists() or not marker.stat().st_size:
            assert process.poll() is None and monotonic() < deadline, "test did not start"
            sleep(0.05)
        ids = [greeting["pid"], greeting["worker"], int(marker.read_text())]
        os.write(writer, json.dumps([ids, str(fixture.parent)]).encode())
        if cancel:
            send(process, "cancel")
            assert process.wait(timeout=8) == 0
        os._exit(0)
    os.close(writer)
    with os.fdopen(reader) as pipe:
        ids, temp = json.load(pipe)
    deadline = monotonic() + 8
    assert os.waitpid(parent, 0)[1] == 0
    while Path(temp).exists():
        assert monotonic() < deadline, "fixture not removed after disconnect"
        sleep(0.05)
    pids = ",".join(str(int(pid)) for pid in ids)
    sp.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
            f"if (Get-Process -Id {pids} -ErrorAction SilentlyContinue) {{ exit 1 }}"],
           check=True, timeout=max(0.1, deadline - monotonic()))
    print("cancel" if cancel else "lost parent", ids, "and fixture gone", flush=True)


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Run without -O: this trial requires assertions.")
    win_exe, linux_exe = (Path(arg).absolute() for arg in sys.argv[1:])
    check_git_isolation(linux_exe)
    check_closed_response(win_exe)
    check_job(win_exe, True)
    check_job(win_exe, False)
    compare(win_exe, linux_exe)
