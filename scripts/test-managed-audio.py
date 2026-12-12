"""Run both shipping MIPS processes in an isolated container with synthetic stock services."""
import json
import os
from pathlib import Path
import runpy
import signal
import socket
import subprocess
import tempfile


def answer_options(receiver):
    connection, _ = receiver.accept()
    with connection:
        connection.settimeout(2)
        request = b""
        while not request.endswith(b"\r\n\r\n"):
            chunk = connection.recv(4096)
            assert chunk and len(request) + len(chunk) <= 4096
            request += chunk
        assert request.startswith(b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n")
        connection.sendall(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Length: 0\r\n\r\n")


def event(process, name):
    # The container's outer timeout bounds a missing report. Wait for the
    # supervisor to see LISTENING before crashing its child, not just bind().
    for line in process.stderr:
        report = json.loads(line)
        if report["event"] == name:
            return report
    raise AssertionError(f"service exited before {name}")


def exercise(root):
    modes = runpy.run_path("/modes.py")
    catalog, audio = root / "catalog.sock", root / "audio.sock"
    vault, scratch = root / "vault", root / "scratch"
    vault.mkdir(mode=0o700)
    scratch.mkdir(mode=0o700)
    command = ["qemu-mipsel", "-cpu", "P5600", "/service", "--resident-service",
               "--state-dir", root, "--vault-dir", vault, "--scratch-dir", scratch,
               "--catalog-socket", catalog, "--audio-socket", audio,
               "--manage-audio-helper", "--audio-helper", "/tmp/launch"]
    child = Path("/emu/child")
    subprocess.run(["/tmp/launch", "init"], check=True)
    with socket.socket() as receiver:
        receiver.bind(("127.0.0.1", 5000))
        receiver.listen()
        receiver.settimeout(8)
        for crash in (False, True, False):
            child.unlink(missing_ok=True)
            with subprocess.Popen(command, env=dict(os.environ, DISC_PLAYBACK_DIAGNOSTIC="1"),
                                  stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as process:
                try:
                    modes["wait_ready"](process, catalog)
                    answer_options(receiver)
                    ready = event(process, "disc_managed_helper_report_v1")
                    assert ready["state"] == 1 and ready["kind"] == 0 and audio.is_socket()
                    pid = int(child.read_text())
                    if crash:
                        fd = os.pidfd_open(pid)
                        try:
                            assert Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()[1] == str(process.pid)
                            signal.pidfd_send_signal(fd, signal.SIGKILL)
                        finally:
                            os.close(fd)
                        retired = event(process, "disc_audio_retirement_v1")
                        assert retired["child_joined"] and retired["both_eof"] and retired["socket_absent"]
                        assert not audio.exists()
                    assert modes["request"](catalog, "status")["state"]["phase"] == "signed_out"
                    process.terminate()
                    if not crash:
                        final = event(process, "disc_managed_helper_report_v1")
                        assert final["state"] == 6 and final["cleanup_confirmed"]
                    assert process.wait(timeout=10) == int(crash)
                    subprocess.run(["/tmp/launch", "check"], check=True)
                    assert not audio.exists() and not catalog.exists() and not any(scratch.iterdir())
                    assert not Path(f"/proc/{pid}").exists()
                finally:
                    if process.poll() is None:
                        process.kill()
                        process.wait(timeout=10)
    print("MIPS service and helper startup, clean shutdown, crash containment and relaunch passed")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    with tempfile.TemporaryDirectory(dir="/emu") as directory:
        exercise(Path(directory))
