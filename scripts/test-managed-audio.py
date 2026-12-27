"""Exercise helper startup in private Linux and MIPS test containers."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import runpy
import select
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time


KEEPALIVE_CASES = ("keepalive", "slow_reply", "stalled_reply", "resend_stop", "resend_flush", "cancel_stop")
OPTIONS_OK = b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Length: 0\r\n\r\n"


def read_options(connection):
    connection.settimeout(2)
    request = b""
    while not request.endswith(b"\r\n\r\n"):
        chunk = connection.recv(4096)
        assert chunk and len(request) + len(chunk) <= 4096
        request += chunk
    assert request.startswith(b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n")


@contextmanager
def helper_fd(process, pid):
    fd = os.pidfd_open(pid)
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
        assert stat.rsplit(") ", 1)[1].split()[1] == str(process.pid)
        assert not select.select([fd], [], [], 0)[0], "helper already exited"
        yield fd
    finally:
        os.close(fd)


def crash_service(process, pid, *, activation_deadline=None):
    # After LISTENING use S99's first one-second respawn delay.
    deadline = activation_deadline or time.monotonic() + 1
    with helper_fd(process, pid) as fd:
        process.kill()
        assert process.wait(timeout=5) == -signal.SIGKILL
        remaining = deadline - time.monotonic()
        assert remaining > 0 and select.select([fd], [], [], remaining)[0], (
            "helper waited for OPTIONS timeout" if activation_deadline else "helper outlived first respawn delay"
        )
    # The container's init reaps the orphan asynchronously.
    deadline = time.monotonic() + 2
    while Path(f"/proc/{pid}").exists():
        assert time.monotonic() < deadline, "orphan not reaped"
        time.sleep(0.01)


def event(process, name):
    # The container's outer timeout bounds a missing report. Wait for the
    # supervisor to see LISTENING before crashing its child, not just bind().
    for line in process.stderr:
        report = json.loads(line)
        if report["event"] == name:
            return report
    raise AssertionError(f"service exited before {name}")


def run_case(case, process, receiver, child, catalog, audio, modes, launched):
    connection, _ = receiver.accept()
    with connection:
        read_options(connection)
        pid = int(child.read_text())
        if case == "activating":
            assert not audio.exists()
            # Even a queued OPTIONS must not be able to reach its 750 ms
            # timeout. Bound total time from before exec as well as cancellation.
            deadline = min(launched + 0.65, time.monotonic() + 0.35)
            crash_service(process, pid, activation_deadline=deadline)
            return pid
        connection.sendall(OPTIONS_OK)

    ready = event(process, "disc_managed_helper_report_v1")
    assert ready["state"] == 1 and ready["kind"] == 0 and audio.is_socket()
    if case == "listening":
        crash_service(process, pid)
        return pid
    if case == "helper":
        with helper_fd(process, pid) as fd:
            signal.pidfd_send_signal(fd, signal.SIGKILL)
        retired = event(process, "disc_audio_retirement_v1")
        assert retired["child_joined"] and retired["both_eof"] and retired["socket_absent"]
        assert not audio.exists()
    assert modes["request"](catalog, "status")["state"]["phase"] == "signed_out"
    process.terminate()
    if case == "clean":
        final = event(process, "disc_managed_helper_report_v1")
        assert final["state"] == 6 and final["cleanup_confirmed"]
    assert process.wait(timeout=10) == int(case == "helper")
    return pid


# The phase numbers come from the helper's StartupTrace.
HANDSHAKE = ((2, b"OPTIONS"), (3, b"ANNOUNCE"), (4, b"SETUP"),
             (5, b"RECORD"), (8, b"SET_PARAMETER"))


def rtsp_request(reader, method, sequence):
    assert reader.readline(4096).startswith(method + b" ")
    headers = {}
    for _ in range(32):
        line = reader.readline(4096)
        if line == b"\r\n":
            break
        name, value = line.split(b":", 1)
        headers[name.lower()] = value.strip()
    else:
        raise AssertionError("missing RTSP header terminator")
    assert int(headers[b"cseq"]) == sequence
    size = int(headers.get(b"content-length", b"0"))
    assert 0 <= size <= 4096
    body = reader.read(size)
    assert len(body) == size
    if method == b"SET_PARAMETER":
        assert headers[b"content-type"] == b"text/parameters"
        assert body == b"volume: -24.000000\r\n"
    return headers


def rtsp_ok(connection, sequence):
    extra = b""
    if sequence == 3:
        extra = (b"Session: 1\r\nTransport: RTP/AVP/UDP;unicast;mode=record;"
                 b"server_port=61001;control_port=61002;timing_port=61003\r\n")
    connection.sendall(b"RTSP/1.0 200 OK\r\nCSeq: %d\r\n" % sequence
                       + extra + b"Content-Length: 0\r\n\r\n")


def abandon(client, receiver, helper, phase):
    # Match native IoCancellation. The receiver stays open without a reply.
    client.shutdown(socket.SHUT_RDWR)
    assert helper.wait(timeout=0.35) == 1
    assert receiver.recv(1) == b""
    failed = json.loads(helper.stdout.readline())
    assert failed["state"] == 5 and failed["kind"] == 7
    assert failed["peer_matched"] and failed["cleanup_confirmed"]
    assert failed["start_phase"] == phase and failed["wire_packets"] == 0


def keepalive_case(client, connection, reader, acks, helper, cancel_at, port):
    # Keepalive runs after the first DATA ACK past five seconds.
    time.sleep(5.2)
    client.sendall(b"DSCP\x02\x02\0\0" + struct.pack("<I", 4) + bytes(4))
    assert acks.read(12) == b"DSCP\x02\x82" + bytes(6)
    rtsp_request(reader, b"OPTIONS", len(HANDSHAKE) + 1)
    if cancel_at in ("resend_stop", "resend_flush", "cancel_stop"):
        # Leave one pending frame, then request STOP or FLUSH during OPTIONS.
        connection.sendall(b"RTSP/1.0 200 OK\r\nCSe")
        client.sendall(b"DSCP\x02" + bytes([3 if cancel_at == "resend_flush" else 4]) + bytes(6))
        assert not select.select([connection, client], [], [], 0.06)[0]
        if cancel_at != "cancel_stop":
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
                udp.bind(("127.0.0.1", 61002))
                udp.sendto(b"\x80\xd5\0\x01\0\x01\0\x01", ("127.0.0.1", port))
            connection.sendall(b"q: 6\r\nContent-Length: 0\r\n\r\n")
        else:
            helper.terminate()
        assert helper.wait(timeout=2) == 1
        failed = json.loads(helper.stdout.readline())
        # START, DATA, then STOP/FLUSH must already have been admitted. A
        # refusal while still waiting for that command tests the wrong path.
        assert failed["requests"] == 3
        assert failed["sender"]["keepalive_error"] == (3 if cancel_at == "cancel_stop" else 0)
        assert failed["wire_packets"] == 0, failed["wire_packets"]
        assert (failed["state"], failed["kind"]) == (5, 7 if cancel_at == "cancel_stop" else 13), failed["kind"]
        assert not failed["stop_acks"] and not failed["flush_acks"] and failed["cleanup_confirmed"]
        return
    if cancel_at == "slow_reply":
        # Require audio progress while a legal reply is incomplete.
        # Only finish it after the packet AND the DATA ACK arrive.
        connection.sendall(b"RTSP/1.0 200 OK\r\nCSe")
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sink:
            sink.bind(("127.0.0.1", 61001))
            sink.settimeout(0.4)
            n = 351 * 4  # complete the outstanding 352-frame packet
            client.sendall(b"DSCP\x02\x02\0\0" + struct.pack("<I", n) + bytes(n))
            assert len(sink.recv(2048)) > 1400
            assert acks.read(12) == b"DSCP\x02\x82" + bytes(6)
        # No overlapping control exchanges, even on immediate Stop.
        client.sendall(b"DSCP\x02\x04" + bytes(6))
        assert not select.select([connection, client], [], [], 0.06)[0]
        connection.sendall(b"q: 6\r\nContent-Length: 0\r\n\r\n")
        rtsp_request(reader, b"TEARDOWN", 7)
        rtsp_ok(connection, 7)
        assert acks.read(12) == b"DSCP\x02\x84" + bytes(6)
        stopped = json.loads(helper.stdout.readline())
        assert stopped["state"] == 4 and stopped["wire_packets"] == 1
        assert stopped["sender"]["keepalives"] == 1
        assert stopped["sender"]["keepalive_error"] == 0
        assert stopped["sender"]["max_keepalive_us"] >= 55_000
        return retire_idle(helper)
    if cancel_at == "keepalive":
        connection.sendall(b"RTSP/1.0 503 Unavailable\r\nCSeq: 6\r\n\r\n")
    else:
        # No more DATA. The original OPTIONS deadline still applies.
        connection.sendall(b"RTSP/1.0 200 OK\r\nCSe")
    assert helper.wait(timeout=2) == 1
    failed = json.loads(helper.stdout.readline())
    assert (failed["state"], failed["kind"]) == (5, 9)
    assert failed["sender"]["keepalives"] == 1
    assert failed["sender"]["keepalive_error"] == (10 if cancel_at == "keepalive" else 4)
    assert failed["sender"]["packets"] == 0
    assert not failed["stop_acks"] and failed["cleanup_confirmed"]
    return


def handshake(client, receiver, helper, cancel_at):
    if cancel_at == "stream":
        # The previous session closes the first readiness connection
        # without replying. No SETUP or media has been sent on it.
        with receiver.accept()[0] as stale:
            read_options(stale)
    with receiver.accept()[0] as connection:
        read_options(connection)
        if cancel_at == 7:
            return abandon(client, connection, helper, 7)
        connection.sendall(OPTIONS_OK)
    with receiver.accept()[0] as connection, connection.makefile("rb") as reader:
        connection.settimeout(2)
        for sequence, (phase, method) in enumerate(HANDSHAKE, 1):
            headers = rtsp_request(reader, method, sequence)
            if method == b"SETUP":
                port = int(headers[b"transport"].split(b"control_port=")[1].split(b";")[0])
            if cancel_at == phase:
                return abandon(client, connection, helper, phase)
            rtsp_ok(connection, sequence)
        with client.makefile("rb") as acks:
            assert acks.read(12) == b"DSCP\x02\x81" + bytes(6)
            assert json.loads(helper.stdout.readline())["state"] == 2
            if cancel_at in KEEPALIVE_CASES:
                return keepalive_case(client, connection, reader, acks, helper, cancel_at, port)
            if cancel_at == "stream":
                # A cancelled helper must close the native end without a
                # fabricated STOP acknowledgement or another DATA request.
                client.sendall(b"DSCP\x02\x02\0\0" + struct.pack("<I", 4) + bytes(4))
                assert acks.read(12) == b"DSCP\x02\x82" + bytes(6)
                helper.terminate()
                client.settimeout(0.35)
                assert acks.read(1) == b""
                assert helper.wait(timeout=1) == 1
                failed = json.loads(helper.stdout.readline())
                assert failed["state"] == 5 and failed["kind"] == 7
                # Cancellation may race the post-send counter, even after we read the ACK.
                assert failed["valid_input_frames"] == 1 and failed["abort_discard_frames"] == 1
                assert failed["cleanup_confirmed"] and not failed["stop_acks"]
                return
            # A live client must still reach STOP and a new idle epoch.
            assert cancel_at is None
            client.sendall(b"DSCP\x02\x04" + bytes(6))
            rtsp_request(reader, b"TEARDOWN", 6)
            rtsp_ok(connection, 6)
            assert acks.read(12) == b"DSCP\x02\x84" + bytes(6)
            stopped = json.loads(helper.stdout.readline())
            assert stopped["state"] == 4 and stopped["wire_packets"] == 0
    retire_idle(helper)


def retire_idle(helper):
    assert json.loads(helper.stdout.readline())["state"] == 1
    helper.terminate()
    assert json.loads(helper.stdout.readline())["state"] == 6
    assert helper.wait(timeout=5) == 0


def exercise_start(audio, receiver, cancel_at, *, host_helper=None):
    # Take the native end of DSCP in the helper's actual parent process.
    if host_helper is None:
        command = ["qemu-mipsel", "-cpu", "P5600", "/helper"]
        pem = Path("/receiver.pem").read_bytes()
    else:
        command = [host_helper]
        pem = Path("/source/native/service/src/receiver-public.pem").read_bytes()
    config = b"DABR\x01\0\0\0" + struct.pack(
        ">IIQIIIHxx", os.getpid(), os.geteuid(), 1, 5000, 5000, len(pem), len(bytes(audio))
    )
    start = b"DSCP\x02\x01\0\0" + struct.pack("<IIHH", 8, 44100, 2, 1)
    observe = cancel_at in KEEPALIVE_CASES
    env = dict(os.environ, DISC_PLAYBACK_DIAGNOSTIC="1" if observe else "0")
    with subprocess.Popen(command, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as helper:
        try:
            helper.stdin.write(config + pem + bytes(audio))
            helper.stdin.close()
            if host_helper is not None:
                # The port was reserved without listening. Only the first
                # mode switch starts the synthetic stock receiver.
                try:
                    subprocess.run(["/tmp/launch", "mode10"], check=True, timeout=3)
                except subprocess.TimeoutExpired:
                    if helper.poll() is not None:
                        failed = json.loads(helper.stdout.readline())
                        raise AssertionError(("cold activation failed", failed["kind"], failed["stream_epoch"]))
                    raise
                receiver.listen()
            with receiver.accept()[0] as connection:
                read_options(connection)
                if cancel_at == "silent":
                    # Missing readiness must still fail before any media
                    # handshake, with no extra connection or mode change.
                    assert helper.wait(timeout=2.5) == 1
                    failed = json.loads(helper.stdout.readline())
                    assert (failed["state"], failed["kind"]) == (5, 6)
                    assert (failed["start_phase"], failed["start_error"]) == (7, 4)
                    assert 1450 <= failed["start_elapsed_ms"] < 2400
                    assert not audio.exists() and not select.select([receiver], [], [], 0)[0]
                    subprocess.run(["/tmp/launch", "empty"], check=True)
                    return
                if cancel_at is None:
                    # A receiver can still be unwinding a previous session.
                    # One reply inside the original 1.5 s activation budget.
                    time.sleep(0.9)
                connection.sendall(OPTIONS_OK)
            assert json.loads(helper.stdout.readline())["state"] == 1
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(2)
                client.connect(str(audio))
                client.sendall(start)
                handshake(client, receiver, helper, cancel_at)
            assert not audio.exists()
            assert not select.select([receiver], [], [], 0)[0]
            subprocess.run(["/tmp/launch", "empty"], check=True)
        finally:
            if helper.poll() is None:
                helper.kill()
                helper.wait(timeout=5)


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
        for phase in (7, 2, 3, 4, 5, 8, "stream", "silent", *KEEPALIVE_CASES, None):
            exercise_start(audio, receiver, phase)
        seen = set()
        for case in ("activating", "clean", "listening", "helper", "clean"):
            child.unlink(missing_ok=True)
            launched = time.monotonic()
            with subprocess.Popen(command, env=dict(os.environ, DISC_PLAYBACK_DIAGNOSTIC="1"),
                                  stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as process:
                try:
                    instance = modes["wait_ready"](process, catalog)
                    assert instance and instance not in seen
                    seen.add(instance)
                    pid = run_case(case, process, receiver, child, catalog, audio, modes, launched)
                    subprocess.run(["/tmp/launch", "empty"], check=True)
                    if case in ("activating", "listening"):
                        assert catalog.is_socket()  # The next service must reclaim it.
                    else:
                        assert not catalog.exists()
                    assert not audio.exists() and not any(scratch.iterdir())
                    assert not Path(f"/proc/{pid}").exists()
                finally:
                    if process.poll() is None:
                        process.kill()
                        process.wait(timeout=10)
    print("MIPS service and helper startup cancellation, clean shutdown, parent and child crash recovery passed")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    if len(sys.argv) == 3 and sys.argv[1] == "--cold":
        # QEMU user mode can return the host SO_ERROR for a refused
        # connection. Test the real mode switch with native errno values.
        subprocess.run(["/tmp/launch", "init"], check=True)
        with tempfile.TemporaryDirectory(dir="/emu") as directory, socket.socket() as receiver:
            receiver.bind(("127.0.0.1", 5000))
            receiver.settimeout(8)
            exercise_start(Path(directory) / "audio.sock", receiver, None, host_helper=sys.argv[2])
        print("Linux helper cold launch, one mode switch and warm START passed")
        sys.exit(0)
    if len(sys.argv) != 1:
        raise SystemExit("usage: test-managed-audio.py [--cold HOST_HELPER]")
    # Hold half of the 128 MiB container for the duration of all five
    # launches. The remainder includes QEMU and this driver.
    reserve = bytearray(64 * 1024 * 1024)
    for offset in range(0, len(reserve), 4096):
        reserve[offset] = 1
    with tempfile.TemporaryDirectory(dir="/emu") as directory:
        exercise(Path(directory))
