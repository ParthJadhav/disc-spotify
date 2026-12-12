"""Check the default service binary in the disposable, networkless test container."""
import argparse
from contextlib import ExitStack, contextmanager
import json
from pathlib import Path
import select
import signal
import socket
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


def request(path, command):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(path))
        client.sendall(json.dumps({"v": 8, "command": command}).encode() + b"\n")
        with client.makefile("rb") as stream:
            response = json.loads(stream.readline(8192))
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


def check_service(binary, root, pressure, logout_client):
    vault = root / "vault"
    scratch = root / "scratch"
    catalog = root / "catalog.sock"
    vault.mkdir(mode=0o700)
    scratch.mkdir(mode=0o700)
    args = ["--state-dir", root, "--vault-dir", vault, "--scratch-dir", scratch,
            "--catalog-socket", catalog, "--audio-socket", root / "audio.sock"]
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
    command = [*binary, "--resident-service", *args]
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
    parser.add_argument("--pressure", action="store_true")
    parser.add_argument("--logout-client")
    parser.add_argument("binary", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    if not options.binary:
        parser.error("missing service executable")
    binary, pressure = options.binary, options.pressure
    check_artifact(binary[-1])
    check_commands(binary)
    print("Default binary refused research modes and invalid arguments", flush=True)
    # Keep the allocation live during all launches, including crash recovery.
    if pressure:
        cgroup = Path("/sys/fs/cgroup")
        assert (cgroup / "memory.max").read_text().strip() == str(128 * 1024 * 1024)
        assert (cgroup / "memory.swap.max").read_text().strip() == "0"
        reserve = bytearray(88 * 1024 * 1024)
        for offset in range(0, len(reserve), 4096):
            reserve[offset] = 1
    with tempfile.TemporaryDirectory(prefix="disc-modes-", dir="/dev/shm") as directory:
        check_service(binary, Path(directory), pressure, options.logout_client)
    if pressure:
        events = (cgroup / "memory.events").read_text().splitlines()
        counters = dict(line.split() for line in events)
        print(f"Memory events: {counters}", flush=True)
        assert int(counters["oom"]) == 0 and int(counters["oom_kill"]) == 0
