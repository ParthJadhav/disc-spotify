"""Run the real resume guard and catalog client against a private synthetic socket."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[3]
INSTANCE = "a" * 32
GENERATION = 2**42 + 9


class Exercise(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory(dir="/tmp")
        cls.addClassCleanup(tmp.cleanup)
        cls.path = tmp.name + "/catalog.sock"
        cls.binary = tmp.name + "/exercise"
        cls.proc = Path(tmp.name)
        subprocess.run(["cc", "-std=c11", "-D_GNU_SOURCE", "-Wall", "-Wextra", "-Werror",
                        "-Os", "-Iui", f'-DPLAYER_SOCKET="{cls.path}"',
                        f'-DPROFILE_PROC="{tmp.name}"',
                        "tools/device/exercise_player.c", "ui/catalog_ipc.c", "-o", cls.binary],
                       cwd=ROOT, check=True)

    def profile_sample(self, ticks, replaced=False):
        for pid in range(101, 105):
            folder = self.proc / str(pid)
            folder.mkdir(exist_ok=True)
            # stat fields 14, 15, 22 and 24. A comm can contain spaces and ')'.
            start = 77777 if replaced and pid == 103 else 12345
            (folder / "stat").write_text(f"{pid} (PRIVATE ) name) S " + "0 " * 10 +
                f"{400 + ticks} {6 + ticks} " + "0 " * 6 + f"{start} 0 {pid} 0\n")
        (self.proc / "meminfo").write_text("MemFree: 100 kB\nMemAvailable: 43210 kB\n")

    def run_case(self, case, advance=False):
        with ExitStack() as cleanup, socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
            server.bind(self.path)
            cleanup.callback(Path(self.path).unlink)
            Path(self.path).chmod(0o600)
            server.listen()
            server.settimeout(0.04)
            mode = "--advance-paused" if advance else "--resume-paused"
            args = [mode, "3"]
            if case.startswith(("start ", "qualify ")):
                mode = "--qualify-row" if case.startswith("qualify ") else "--select-row"
                length = {"start short": "20000", "qualify short": "45000"}.get(case, "180000")
                args = [mode, "3", INSTANCE, "5", "0" if case == "start cold" else str(GENERATION), "0", length]
            if case.startswith("qualify profile"):
                self.profile_sample(0)
                args[0] = "--profile-row"
                args.extend(value for pid in range(101, 105) for value in (str(pid), "12345"))
                if case == "qualify profile stale":
                    args[-1] = "43210"
                if case == "qualify profile duplicate":
                    args[-2] = "101"
            with subprocess.Popen([self.binary, *args],
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
                try:
                    actions = self.serve(server, child, case)
                    out, err = child.communicate(timeout=1)
                finally:
                    if child.poll() is None:
                        child.kill()
        self.assertNotIn(b"PRIVATE", out + err)
        self.assertNotIn(INSTANCE.encode(), out + err)
        return child.returncode, out, actions

    def serve(self, server, child, case):
        actions = []
        selecting = case.startswith(("start ", "qualify "))
        sample_base = 88200
        stopped = False
        playing = case == "already playing"
        gen = 0 if case == "start cold" else GENERATION
        elapsed = 0
        near_end = case.startswith("end ")
        target = 175500 if near_end else 1000
        start = time.monotonic()
        while child.poll() is None:
            self.assertLess(time.monotonic() - start, 18, (case, actions))
            try:
                conn, _ = server.accept()
            except socket.timeout:
                continue
            with conn:
                conn.settimeout(1)
                with conn.makefile("rb") as stream:
                    request = json.loads(stream.readline(1024))
                cmd = request["command"]
                result = dict(v=request["v"], ok=True, error=None, accepted=False)
                if cmd == "info":
                    instance = "b" * 32 if actions and case == "restart" else INSTANCE
                    result["info"] = dict(client_id="65b708073fc0480ea92a077233ca87bd", instance_id=instance, backend="native",
                                          pairing_url="https://accounts.spotify.com/pair",
                                          capabilities=dict(page=20, position=1, queue=1))
                    if case != "qualify unsupported":
                        result["info"]["capabilities"]["seek"] = 1
                elif cmd == "queue_status":
                    replacement = gen != GENERATION and case == "end new queue"
                    committing = gen != GENERATION and (
                        (case == "end pending" and elapsed < 950) or
                        (case == "end signal" and elapsed < 9300))
                    result["queue"] = dict(schema=1, instance_id=INSTANCE, epoch=4 if replacement else 3,
                                           generation=GENERATION if committing else gen,
                                           enabled=True, kind="album", error=None,
                                           pending=case == "queue pending" or committing, auto_enabled=case != "end disarmed",
                                           can_next=True, can_previous=gen != GENERATION,
                                           current=dict(title="PRIVATE", artist="PRIVATE", duration_ms=180000))
                    if selecting and actions:
                        result["queue"].update(epoch=1 if case == "start cold" else 5 if case == "start replacement" else 4,
                                               kind="radio", can_previous=False)
                        if case == "start different":
                            result["queue"]["current"]["title"] = "OTHER"
                        if case == "qualify changed queue" and "seek" in actions:
                            result["queue"]["epoch"] += 1
                        if stopped and case != "qualify armed":
                            result["queue"]["auto_enabled"] = False
                    elif case == "start cold":
                        result["queue"].update(epoch=0, kind="none", can_next=False, auto_enabled=False,
                                               can_previous=False, current=None)
                else:
                    if cmd == "select":
                        self.assertTrue(selecting)
                        self.assertEqual((request["generation"], request["index"]), (5, 0))
                        actions.append(cmd)
                        result["accepted"] = case != "start refused"
                        if result["accepted"]:
                            gen += 2 if case == "start cold" else 1
                            playing = True
                            start = time.monotonic()
                            if case == "start signal":
                                child.send_signal(signal.SIGHUP)
                            if case == "start lost":
                                continue
                    elif cmd != "status":
                        self.assertIn(cmd, ("resume", "pause", "seek", "stop"))
                        self.assertEqual(request["instance_id"], INSTANCE)
                        self.assertEqual(request["generation"], gen)
                        actions.append(cmd)
                        result["accepted"] = True
                        if cmd == "resume":
                            playing = case != "qualify resume refused"
                            start = time.monotonic()
                            if case in ("concurrent resume", "qualify resume refused"):
                                result.update(accepted=False, ok=False, error="playback_state")
                            if case == "signal":
                                child.send_signal(signal.SIGHUP)
                            if case in ("qualify signal", "delayed signal"):
                                child.send_signal(signal.SIGHUP)
                            if case in ("lost resume", "restart", "qualify lost resume", "delayed lost resume"):
                                continue
                        elif cmd == "seek":
                            self.assertFalse(playing)
                            self.assertEqual(request["position_ms"], target + elapsed + 10000)
                            target = request["position_ms"] + (1000 if case == "qualify inaccurate" else 7)
                            sample_base += elapsed * 88
                            elapsed = 0
                            if case == "qualify changed track":
                                gen += 1
                            if case == "qualify seek signal":
                                child.send_signal(signal.SIGHUP)
                            if case == "qualify lost seek":
                                continue
                        elif cmd == "stop":
                            self.assertFalse(playing)
                            stopped = True
                            if case == "qualify lost stop":
                                continue
                        else:
                            if case == "end signal":
                                self.assertGreaterEqual(elapsed, 9300)
                            playing = False
                            if case == "lost pause":
                                continue
                    if playing:
                        if case == "replacement" and cmd == "status":
                            gen += 1
                        if case != "frozen":
                            elapsed = int(1000 * (time.monotonic() - start))
                        if case.startswith("qualify profile") and cmd == "status" and elapsed > 1500:
                            self.profile_sample(40 if "resume" in actions else 10,
                                                case == "qualify profile replaced")
                        if near_end and gen == GENERATION and elapsed >= 4500:
                            gen += 2 if case == "end jump" else 1
                            target = elapsed = 0
                            start = time.monotonic()
                            if case == "end signal":
                                child.send_signal(signal.SIGHUP)
                    samples = sample_base + elapsed * 88
                    loading = gen != GENERATION and case == "end signal" and elapsed < 8800
                    player = dict(phase="loading" if loading else "playing" if playing else "paused", generation=gen,
                                  pcm_samples=samples, pcm_nonzero=samples - 1, failed=False,
                                  sink_running=playing and not loading, control_pending=False, load_pending=loading,
                                  join_complete=False, position_ms=target + elapsed,
                                  duration_ms=3000 if case == "short" else 180000)
                    if stopped:
                        player["phase"] = "stopped"
                    if case.startswith("delayed ") and playing and elapsed < 9000:
                        player.update(phase="paused", control_pending=True, sink_running=False,
                                      pcm_samples=sample_base, pcm_nonzero=sample_base - 1)
                    result["state"] = dict(phase="signed_in", generation=5, grant_present=True, busy=False,
                                           query="", tracks=[], offset=0, error=None, has_more=False,
                                           paging_qualified=False, native_next_link_body_validated=False,
                                           load_queued=False, playback=player, authorization=dict(
                                               phase="complete", phone_url="", id=0, remaining_ms=0,
                                               cancelable=False, step="playback"))
                    if selecting:
                        result["state"].update(
                            phase="ready", generation=6 if case == "start stale" else 5,
                            tracks=[dict(uri="spotify:track:" + "0" * 21 + "1", title="PRIVATE", artist="PRIVATE")],
                            library=dict(view="tracks", title="PRIVATE", entries=[], can_previous=False,
                                         can_back=True, scanning=False))
                        if not actions and case != "start paused":
                            player.update(phase="stopped")
                        if not actions and case == "qualify profile before select" and cmd == "status":
                            self.profile_sample(0, replaced=True)
                        if not actions and case == "start cold":
                            player.update(phase="idle", position_ms=0, duration_ms=None, pcm_samples=0, pcm_nonzero=0)
                        if case == "start signal" and playing and elapsed < 700:
                            # First samples can precede the queue commit.
                            result["state"]["busy"] = True
                conn.sendall((json.dumps(result) + "\n").encode())
        return actions

    def test_delayed_resume_is_paused_even_if_the_host_lost_the_reply(self):
        for case in ("delayed lost resume", "delayed signal"):
            with self.subTest(case=case):
                self.assertEqual(self.run_case(case), (1, b"paused\n", ["resume", "pause"]))

    def test_qualify_complete_playback_and_disarm(self):
        code, out, actions = self.run_case("qualify normal")
        self.assertEqual((code, actions), (0, ["select", "pause", "seek", "resume", "pause", "stop"]), out)
        self.assertRegex(out, rb"^qualified \d+ \d+ \d+ \d+ 7 \d+ \d+ \d+ \d+ \d+ 4\n$")
        self.assertEqual(int(out.split()[-2]), GENERATION + 1)

    def test_profile_fences_process_replacement_during_selection(self):
        self.assertEqual(self.run_case("qualify profile before select"), (1, b"refused\n", []))

    def test_profile_samples_only_playing_windows_and_still_stops_on_identity_loss(self):
        code, out, actions = self.run_case("qualify profile")
        self.assertEqual((code, actions), (0, ["select", "pause", "seek", "resume", "pause", "stop"]), out)
        receipt, usage = out.splitlines()
        self.assertTrue(receipt.startswith(b"qualified "))
        fields = usage.split()
        self.assertEqual(fields[0], b"usage")
        self.assertGreater(int(fields[1]), 0)
        values = list(map(int, fields[2:]))
        self.assertEqual(len(values), 18)
        self.assertEqual(values[::9], [43210, 43210])
        self.assertEqual(values[1:9:2], [20] * 4)
        self.assertEqual(values[10::2], [60] * 4)
        self.assertEqual(values[2:9:2], [pid * (os.sysconf("SC_PAGE_SIZE") // 1024) for pid in range(101, 105)])
        self.assertNotIn(b"12345", out)
        self.assertEqual(self.run_case("qualify profile replaced"), (1, b"profile_unavailable\n", actions))
        for case in ("qualify profile stale", "qualify profile duplicate"):
            self.assertEqual(self.run_case(case), (1, b"refused\n", []))

    def test_qualify_refuses_unsafe_row_before_select(self):
        for case in ("qualify unsupported", "qualify short"):
            with self.subTest(case=case):
                self.assertEqual(self.run_case(case), (1, b"refused\n", []))

    def test_qualify_never_resumes_after_an_uncertain_seek(self):
        for cause in ("lost seek", "seek signal", "changed track", "changed queue", "inaccurate"):
            with self.subTest(cause=cause):
                code, out, actions = self.run_case("qualify " + cause)
                self.assertEqual((code, actions), (1, ["select", "pause", "seek"]), out)

    def test_qualify_hangup_or_lost_resume_still_pauses(self):
        for cause in ("signal", "lost resume"):
            with self.subTest(cause=cause):
                code, out, actions = self.run_case("qualify " + cause)
                self.assertEqual((code, out, actions), (1, b"paused\n", ["select", "pause", "seek", "resume", "pause"]))

    def test_refused_resume_does_not_disown_a_completed_selection(self):
        result = self.run_case("qualify resume refused")
        self.assertEqual(result, (1, b"resume_refused\n", ["select", "pause", "seek", "resume"]))

    def test_qualify_requires_confirmed_stop_and_disarmed_queue(self):
        for cause in ("armed", "lost stop"):
            with self.subTest(cause=cause):
                code, out, actions = self.run_case("qualify " + cause)
                self.assertEqual((code, actions), (1, ["select", "pause", "seek", "resume", "pause", "stop"]), out)

    def test_start_pauses_only_the_selected_search_row(self):
        for case in ("start retained", "start cold"):
            with self.subTest(case=case):
                code, out, actions = self.run_case(case)
                self.assertEqual((code, actions), (0, ["select", "pause"]), out)
                self.assertRegex(out, rb"^ok \d+ \d+\n$")

    def test_start_rejects_changed_state_before_playing(self):
        for case in ("start stale", "start short", "start paused"):
            with self.subTest(case=case):
                self.assertEqual(self.run_case(case), (1, b"refused\n", []))

    def test_start_failure_after_send_is_fenced(self):
        for case in ("start lost", "start signal", "start replacement", "start different", "start refused"):
            with self.subTest(case=case):
                code, out, actions = self.run_case(case)
                owns = case in ("start lost", "start signal")
                self.assertEqual((code, actions), (1, ["select", "pause"] if owns else ["select"]), out)
                self.assertEqual(out, b"paused\n" if owns else
                                 b"refused\n" if case == "start refused" else b"unconfirmed\n")

    def test_play_then_pause(self):
        code, out, actions = self.run_case("normal")
        self.assertEqual((code, actions), (0, ["resume", "pause"]), out)
        self.assertGreaterEqual(int(out.split()[1]), 3000)

    def test_advance_measures_only_the_next_track(self):
        code, out, actions = self.run_case("end success", advance=True)
        self.assertEqual((code, actions), (0, ["resume", "pause"]), out)
        self.assertTrue(3000 <= int(out.split()[1]) < 5000)

    def test_advance_waits_for_queue_commit_after_the_new_sink_starts(self):
        code, out, actions = self.run_case("end pending", advance=True)
        self.assertEqual((code, actions), (0, ["resume", "pause"]), out)

    def test_advance_requires_an_armed_queue_and_short_tail(self):
        for case in ("normal", "end disarmed"):
            self.assertEqual(self.run_case(case, advance=True), (1, b"refused\n", []))
        self.assertEqual(self.run_case("end success"), (1, b"refused\n", []))

    def test_advance_refuses_replacement_queue_or_second_successor(self):
        for case in ("end new queue", "end jump"):
            with self.subTest(case=case):
                self.assertEqual(self.run_case(case, advance=True), (1, b"unconfirmed\n", ["resume"]))

    def test_advance_pauses_on_hangup_during_the_transition(self):
        self.assertEqual(self.run_case("end signal", advance=True), (1, b"paused\n", ["resume", "pause"]))

    def test_reject_unsafe_initial_state(self):
        for case in ("already playing", "short", "queue pending"):
            with self.subTest(case=case):
                code, _, actions = self.run_case(case)
                self.assertNotEqual(code, 0)
                self.assertEqual(actions, [])

    def test_no_cleanup_after_definite_resume_refusal(self):
        code, out, actions = self.run_case("concurrent resume")
        self.assertNotEqual(code, 0)
        self.assertEqual(actions, ["resume"])
        self.assertEqual(out.strip(), b"refused")

    def test_interrupt_or_error_pauses_original_only(self):
        for case in ("lost resume", "signal", "frozen", "replacement", "restart", "lost pause"):
            with self.subTest(case=case):
                code, out, actions = self.run_case(case)
                self.assertNotEqual(code, 0)
                changed = case in ("replacement", "restart")
                self.assertEqual(actions, ["resume"] if changed else ["resume", "pause"], out)
                self.assertEqual(out.strip(), b"unconfirmed" if changed else b"paused")
