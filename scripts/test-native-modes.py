"""Check the default service binary in the disposable, networkless test container."""
import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
from pathlib import Path
import select
import signal
import socket
from statistics import median
import subprocess
import tempfile
import time


def check_artifact(path):
    # Also inspect stripped builds. Argument refusal alone would not detect
    # a dormant second dispatcher or synthetic data left in the executable.
    data = Path(path).read_bytes()
    for marker in (b"--resident-service", b"--check-service-config"):
        if marker not in data:
            raise AssertionError(f"missing service mode {marker!r}")
    for marker in (b"--fixture-", b"--qualification-", b"--benchmark-",
                   b"DISC_ENROLLMENT_FIXTURE_SCENARIO", b"/fixture/page/",
                   b"127.0.0.1:37383", b"SYNTHETIC-VAULT-"):
        if marker in data:
            raise AssertionError(f"host-only marker present in service: {marker!r}")


def exchange(path, wire):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(path))
        client.sendall(wire)
        with client.makefile("rb") as stream:
            return stream.readline(8192)


def request(path, command):
    response = json.loads(exchange(path, json.dumps({"v": 8, "command": command}).encode() + b"\n"))
    assert response["ok"]
    return response


def wait_ready(process, path, *, signed_out=True):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError("service exited before IPC readiness")
        try:
            if not signed_out or request(path, "status")["state"]["phase"] == "signed_out":
                return request(path, "info")["info"]["instance_id"]
        except (FileNotFoundError, ConnectionRefusedError):
            pass
        time.sleep(0.02)
    raise TimeoutError("service did not become ready")


def partial_requests(clients, catalog):
    partial = []
    for _ in range(4):
        client = clients.enter_context(socket.socket(socket.AF_UNIX))
        partial.append(client)
        client.settimeout(2)
        client.connect(str(catalog))
        client.sendall(b'{"v":8')
    return partial


def check_logout(command, client, vault, catalog):
    data = vault / "credentials.vault"

    @contextmanager
    def service():
        with subprocess.Popen(command, stdout=subprocess.DEVNULL) as process:
            try:
                wait_ready(process, catalog, signed_out=False)
                yield
                process.terminate()
                assert process.wait(timeout=10) == 0
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=10)

    def probe(*states):
        subprocess.run([*client, *states], cwd=catalog.parent, check=True, timeout=15)

    # Corrupt synthetic data must be removable without authorization or a network.
    data.write_bytes(b"broken")
    data.chmod(0o600)
    with service(), ExitStack() as clients:
        partial = partial_requests(clients, catalog)
        probe("vault_failed", "clean")
        assert not select.select(partial, [], [], 0)[0], "sign-out waited for a partial request to expire"
        assert not list(vault.iterdir())
    with service():
        probe("clean")
    assert (vault / "key.bin").is_file() and not data.exists()

    # A directory forces unlink to fail even when running as root. The service
    # must report the failure, then allow a retry without a restart.
    data.mkdir(mode=0o700)
    with service():
        probe("vault_failed", "logout_failed")
        data.rmdir()
        # Require a real second erase even if the first already removed the key.
        data.write_bytes(b"broken")
        data.chmod(0o600)
        probe("logout_failed", "clean")
        assert not list(vault.iterdir())
    with service():
        probe("clean")
    assert (vault / "key.bin").is_file() and not data.exists()
    print("Offline sign-out, failed erase, retry and restart passed", flush=True)


def service_config(root):
    vault = root / "vault"
    scratch = root / "scratch"
    catalog = root / "catalog.sock"
    vault.mkdir(mode=0o700)
    scratch.mkdir(mode=0o700)
    args = ["--state-dir", root, "--vault-dir", vault, "--scratch-dir", scratch,
            "--catalog-socket", catalog, "--audio-socket", root / "audio.sock"]
    return args, catalog, vault, scratch


def check_service(binary, root, pressure, logout_client):
    args, catalog, vault, scratch = service_config(root)
    command = [*binary, "--resident-service", *args]
    checked = subprocess.check_output([*binary, "--check-service-config", *args], timeout=10)
    summary = json.loads(checked)
    assert summary == {
        "event": "service_config_summary", "success": True, "checks": 0,
        "fixture_only": False, "authentication_attempted": False,
        "storage_mutated": False, "socket_created": False, "hardware_actions": 0,
    }
    assert not catalog.exists() and not list(vault.iterdir())
    # A crash between bind and chmod leaves mode 0700 under the boot umask.
    audio = root / "audio.sock"
    with socket.socket(socket.AF_UNIX) as orphan:
        orphan.bind(str(catalog))
        catalog.chmod(0o700)
    # The kernel table retains the original bind name across rename.
    # Refuse to remove either socket while the other one is still bound.
    original = root / "other.sock"
    with socket.socket(socket.AF_UNIX) as live:
        live.bind(str(original))
        original.chmod(0o700)
        original.rename(audio)
        duplicate = subprocess.run(command, timeout=10, capture_output=True)
        assert duplicate.returncode == 1
        assert catalog.is_socket() and audio.is_socket()
    # Occupy every normal handler. Complete UI requests must still get a
    # reply, and a crash must leave a real stale socket.
    cycles, polls = (40, 1000) if pressure else (3, 1)
    seen = set()
    for cycle in range(cycles):
        crash = cycle % 4 == 1
        with subprocess.Popen(command, stdout=subprocess.DEVNULL) as process, ExitStack() as clients:
            try:
                current = wait_ready(process, catalog)
                assert current and current not in seen
                assert catalog.stat().st_mode & 0o7777 == 0o600
                assert not audio.exists() and not audio.is_symlink()
                seen.add(current)
                if not pressure or cycle == 0:
                    duplicate = subprocess.run(command, timeout=10, capture_output=True)
                    assert duplicate.returncode == 1
                for _ in range(polls):
                    assert request(catalog, "status")["state"]["phase"] == "signed_out"
                partial = partial_requests(clients, catalog)
                assert request(catalog, "info")["info"]["instance_id"] == current
                # Readable covers a reply as well as EOF or a reset. A slow
                # INFO must not pass after all partial requests expired.
                assert not select.select(partial, [], [], 0)[0], "partial request already closed"
                if crash:
                    process.kill()
                    assert process.wait(timeout=10) == -signal.SIGKILL
                    assert catalog.is_socket()
                else:
                    process.terminate()
                    assert process.wait(timeout=10) == 0
                    assert not catalog.exists()
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=10)
            assert not list(scratch.iterdir())
    print(f"{cycles} signed-out launches, {cycles * polls} status polls, "
          "exclusive ownership, partial requests and crash recovery passed", flush=True)
    if logout_client:
        # Share the emulator and CPU options with the service on MIPS.
        check_logout(command, [*binary[:-1], logout_client], vault, catalog)


POLL_COMMANDS = {
    "status": b'{"v":8,"command":"status","auth_reason":1,"detail":1}\n',
    "queue_status": b'{"v":8,"command":"queue_status"}\n',
}
ROUNDS = 8
SAMPLES = 3000


def check_poll(name, wire, instance):
    assert wire.endswith(b"\n")
    reply = json.loads(wire)
    assert (type(reply["v"]) is int and reply["v"] == 8 and reply["ok"] is True and reply["accepted"] is False
            and reply["error"] is None)
    if name == "status":
        state = reply["state"]
        assert state["phase"] == "signed_out" and state["grant_present"] is False
        assert state["playback"]["phase"] == "idle"
        # run_epoch selects a fresh catalog generation and instance for
        # every launch. Both still have to match on every subsequent poll.
        epoch = state.pop("generation")
        assert type(epoch) is int and 2**52 <= epoch < 2**53
    else:
        queue = reply["queue"]
        assert queue["instance_id"] == instance and queue["kind"] == "none"
        assert queue["current"] is None and type(queue["generation"]) is int and queue["generation"] == 0
        del queue["instance_id"]
    # Comparing decoded dicts would treat False, 0 and 0.0 as equal.
    return json.dumps(reply, sort_keys=True, allow_nan=False)


def timed_polls(binary, reference):
    with tempfile.TemporaryDirectory(prefix="disc-polls-", dir="/dev/shm") as directory:
        root = Path(directory)
        args, catalog, _, scratch = service_config(root)
        command = [*binary, "--resident-service", *args]
        with subprocess.Popen(command, stdout=subprocess.DEVNULL) as process:
            try:
                instance = wait_ready(process, catalog)
                assert instance
                expected = {}
                for name, request_data in POLL_COMMANDS.items():
                    expected[name] = exchange(catalog, request_data)
                    normalized = check_poll(name, expected[name], instance)
                    assert reference.setdefault(name, normalized) == normalized, "service responses differ"
                # Alternate the two v8 requests. Parse the reference
                # once, then require every complete reply to match it exactly.
                samples = {name: [] for name in POLL_COMMANDS}
                for i in range(-64, SAMPLES):
                    for name, request_data in POLL_COMMANDS.items():
                        start = time.perf_counter_ns()
                        wire = exchange(catalog, request_data)
                        elapsed = time.perf_counter_ns() - start
                        assert wire == expected[name], "signed-out response changed during measurement"
                        if i >= 0:
                            samples[name].append(elapsed)
                process.terminate()
                assert process.wait(timeout=10) == 0
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=10)
        assert not catalog.exists() and not list(scratch.iterdir())
        # Nearest-rank p95 within a single run.
        return {name: (median(row) / 1000, sorted(row)[(95 * len(row) - 1) // 100] / 1000)
                for name, row in samples.items()}


def compare_polls(before, after, run=timed_polls):
    trials = []
    reference = {}
    for i in range(ROUNDS):
        order = (after, before) if i % 2 else (before, after)
        pair = [run(binary, reference) for binary in order]
        trials.append(pair[::-1] if i % 2 else pair)

    def summarize(rows):
        return dict(median_us=round(median(row[0] for row in rows), 3),
                    p95_us=round(median(row[1] for row in rows), 3),
                    max_run_median_us=round(max(row[0] for row in rows), 3))

    report = {}
    for name in POLL_COMMANDS:
        old = [pair[0][name] for pair in trials]
        new = [pair[1][name] for pair in trials]
        a, b = summarize(old), summarize(new)
        report[name] = dict(before=a, after=b, median_delta_us=round(b["median_us"] - a["median_us"], 3),
                            faster_runs=sum(right[0] < left[0] for left, right in zip(old, new)))
    return report


def compare_builds(previous, binary):
    def digest(build):
        return hashlib.sha256(Path(build[-1]).read_bytes()).hexdigest()

    def timeout(*_):
        raise TimeoutError("poll comparison exceeded three minutes")

    signal.signal(signal.SIGALRM, timeout)
    signal.alarm(180)
    hashes = [digest(previous), digest(binary)]
    for build in (previous, binary):
        check_artifact(build[-1])
        check_commands(build)
    results = compare_polls(previous, binary)
    assert hashes == [digest(previous), digest(binary)], "build changed during comparison"
    signal.alarm(0)
    return dict(event="disc_signed_out_polls_v1", before=hashes[0][:12], after=hashes[1][:12],
                pairs=ROUNDS, samples_per_command=SAMPLES, metrics=results)


def check_commands(binary):
    for args in (["--fixture-entropy-ready"], ["--fixture-catalog"], [], ["--unknown"],
                 ["--qualification-run"], ["--benchmark-pcm-conversion"], [b"\xff"],
                 ["--resident-service", b"\xff"]):
        result = subprocess.run([*binary, *args], capture_output=True, timeout=10)
        assert result.returncode == 1 and not result.stderr, args
        assert json.loads(result.stdout) == {
            "event": "resident_service_failed", "phase": "arguments", "kind": 3,
        }, args


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--pressure", action="store_true")
    mode.add_argument("--compare")
    parser.add_argument("--logout-client")
    parser.add_argument("binary", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    if not options.binary:
        parser.error("missing service executable")
    if options.compare and options.logout_client:
        parser.error("logout is separate from comparison")
    binary, pressure = options.binary, options.pressure
    if pressure or options.compare:
        cgroup = Path("/sys/fs/cgroup")
        assert (cgroup / "memory.max").read_text().strip() == str(128 * 1024 * 1024)
        assert (cgroup / "memory.swap.max").read_text().strip() == "0"
    if options.compare:
        report = compare_builds([*binary[:-1], options.compare], binary)
    else:
        check_artifact(binary[-1])
        check_commands(binary)
        print("Default binary refused research modes and invalid arguments", flush=True)
        if pressure:
            # Keep the allocation live through all launches and crash recovery.
            reserve = bytearray(88 * 1024 * 1024)
            for offset in range(0, len(reserve), 4096):
                reserve[offset] = 1
        with tempfile.TemporaryDirectory(prefix="disc-modes-", dir="/dev/shm") as directory:
            check_service(binary, Path(directory), pressure, options.logout_client)
    if pressure or options.compare:
        events = (cgroup / "memory.events").read_text().splitlines()
        counters = dict(line.split() for line in events)
        assert int(counters["oom"]) == 0 and int(counters["oom_kill"]) == 0
        if options.compare:
            print(json.dumps(report))
        else:
            print(f"Memory events: {counters}", flush=True)
