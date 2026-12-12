"""Check the default service binary in the disposable, networkless test container."""
import json
from pathlib import Path
import socket
import subprocess
import sys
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


def wait_ready(process, path):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError("service exited before signed-out readiness")
        try:
            if request(path, "status")["state"]["phase"] == "signed_out":
                return request(path, "info")["info"]["instance_id"]
        except (FileNotFoundError, ConnectionRefusedError):
            pass
        time.sleep(0.02)
    raise TimeoutError("no signed-out IPC response")


def check_service(binary, root):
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
    command = [*binary, "--resident-service", *args]
    # Reusing exactly the same state also checks signal cleanup and relaunch.
    previous = None
    for _ in range(2):
        with subprocess.Popen(command, stdout=subprocess.DEVNULL) as process:
            try:
                current = wait_ready(process, catalog)
                assert current and current != previous
                previous = current
                duplicate = subprocess.run(command, timeout=10, capture_output=True)
                assert duplicate.returncode == 1
                assert request(catalog, "info")["info"]["instance_id"] == current
            finally:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    raise
            assert process.returncode == 0 and not catalog.exists()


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
    check_artifact(sys.argv[-1])
    with tempfile.TemporaryDirectory(dir="/dev/shm") as directory:
        check_service(sys.argv[1:], Path(directory))
    print("Signed-out startup, exclusive ownership, shutdown and relaunch passed", flush=True)
    check_commands(sys.argv[1:])
    print("Default binary refused research modes and invalid arguments")
