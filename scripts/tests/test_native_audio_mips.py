"""Replay the MIPS seek runner's output offline with synthetic observations."""
from pathlib import Path
import subprocess
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parents[1] / "test-native-audio-mips.sh"
CHECKS = [
    "native_repeated_reverse_seeks_match_replay_and_bound_io",
    "checkpoint_skips_split_packets_and_resumes_before_another_split",
    "reverse_seek_preserves_limits_and_checks_the_unseen_suffix",
]
GUARDS = ["test demuxer::strict::native_envelope_tests::" + name + " ... ok" for name in CHECKS]
ROWS = [
    f"seek_fixture profile={profile} index={i} percent={percent} total_bytes=28247382 "
    "read_bytes=64512 elapsed_us=300"
    for profile in ("Exact", "SpotifyZeroAlign4V1")
    for i, percent in enumerate((90, 80, 90, 80, 90, 80, 90))
]


class SeekReports(unittest.TestCase):
    def run_check(self, local, remote=None):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "runner").write_bytes(RUNNER.read_bytes())
            # Replace the shared build entry points and both transports. No
            # container or SSH session is created, including in --device mode.
            (root / "rust-build-common.sh").write_text("""
ROOT=$PWD
DOCKER_CONTEXT=test
IMAGE=test
DISC_SKIP_FETCH=1
DISC_HOST=root@fixture.invalid
DISC_CONTROL=unused
run_mips_builder() { printf fixture > "$2/disc-seek-fixtures"; }
docker() { cat local; }
ssh() {
    if [[ $* == *"-O check"* ]]; then return 0; fi
    cat >/dev/null
    cat remote
}
""")
            (root / "local").write_text("\n".join(local) + "\n")
            args = ["bash", "runner", "--seek"]
            if remote is not None:
                args.append("--device")
                (root / "remote").write_text("\n".join(remote))
            return subprocess.run(args, cwd=root, capture_output=True, text=True, timeout=8)

    def test_offline_checks_are_required_before_upload(self):
        valid = GUARDS + ROWS
        self.assertEqual(self.run_check(valid).returncode, 0)
        self.assertEqual(self.run_check(valid, ROWS).returncode, 0)
        for i in range(len(GUARDS)):
            result = self.run_check(valid[:i] + valid[i + 1:], ROWS)
            self.assertEqual(result.returncode, 1)
            self.assertIn("Missing MIPS seek check", result.stderr)

    def test_both_passes_reject_bad_measurements(self):
        for invalid in [
            ROWS[:-1],
            [ROWS[0]] + ROWS[:-1],
            [ROWS[1], ROWS[0]] + ROWS[2:],
            [ROWS[0].replace("percent=90", "percent=80")] + ROWS[1:],
            [ROWS[0].replace("elapsed_us=300", "elapsed_us=-2")] + ROWS[1:],
            ROWS[:-1] + [ROWS[-1].replace("28247382", "30000000")],
            ROWS[:-1] + [ROWS[-1].split("read_bytes=")[0]],
        ]:
            for result in (self.run_check(GUARDS + invalid), self.run_check(GUARDS + ROWS, invalid)):
                self.assertEqual(result.returncode, 1)
                self.assertIn("Invalid or incomplete seek measurements", result.stderr)
