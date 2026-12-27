"""Check the UI handoff arguments with synthetic SSH and launcher commands."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / "tools/device/deploy-ui.sh"
INSTALLED = "/tmp/disc-spotify-app/disc-audio"
RAM = "/tmp/disc-dev/test/disc-audio"
SSH = r"""#!/bin/sh
for cmd do :; done
case "$cmd" in
    *--audio-helper*) echo "$ACTIVE";;
    *fiio_init.sh*)
        case "$cmd" in *"sha256sum $ACTIVE "*) :;; *) exit 3;; esac
        echo "120 500 mq_ui old 121 501 active_sha art_sha";;
    *'echo ${h:--}'*) echo "$PRIOR prior_sha /tmp/disc-spotify-app/diskos-artdec prior_art_sha";;
    *'printf '*settings*) exit 1;;
    *"cp "*diskos-artdec*) if [ "$RESTORE" = 1 ]; then echo /tmp/dev-old/diskos-artdec; fi;;
    *"cp "*) if [ "$RESTORE" = 1 ]; then echo /tmp/disc-dev/old; fi;;
    *"cd /usr/data"*) :;;
    *"rm -"*) echo "$cmd" >>cleanup;;
    *) exit 2;;
esac
"""


class DeployUI(unittest.TestCase):
    def invoke(self, active, prior, run="/tmp/disc-spotify-app", reject=False, restore=False, status=0):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            ssh = base / "ssh"
            ssh.write_text(SSH)
            launcher = base / "python3"
            launcher.write_text("#!" + sys.executable + "\nimport json,sys\n"
                                "with open('args','w') as f: json.dump(sys.argv, f)\n"
                                f"sys.exit({status})\n")
            for tool in [ssh, launcher]:
                tool.chmod(0o700)
            result = subprocess.run(["bash", SCRIPT, "fixture", ssh], cwd=base,
                                    env=dict(os.environ, ACTIVE=active, PRIOR=prior,
                                             PATH=directory + os.pathsep + os.environ["PATH"],
                                             DISC_HOST="root@fixture", DISC_CONTROL="/tmp/test-master",
                                             DISC_RUN=run, RESTORE=str(int(restore))),
                                    capture_output=True, text=True, timeout=5)
            if reject:
                self.assertEqual(result.returncode, 2, result)
                self.assertFalse((base / "args").exists())
                return
            self.assertEqual(result.returncode, status, result)
            if restore:
                log = base / "cleanup"
                return log.read_text() if log.exists() else ""
            return json.loads((base / "args").read_text())

    def test_cleanup_preserves_rollback_bindings_and_unrelated_stage_files(self):
        old = "/tmp/disc-dev/old/disc-audio"
        self.assertEqual(self.invoke(RAM, old, restore=True, status=1), "")
        cleanup = self.invoke(RAM, old, restore=True)
        self.assertIn(old, cleanup)
        self.assertIn("/tmp/dev-old/diskos-artdec", cleanup)
        self.assertNotIn("rm -rf", cleanup)

    def test_candidate_follows_running_service_and_rollback_keeps_its_own_binding(self):
        for active, prior, candidate in [(RAM, INSTALLED, RAM),
                                         ("/opt/diskos/bin/disc-audio", RAM, INSTALLED),
                                         ("/opt/diskos/bin/disc-audio", INSTALLED, INSTALLED)]:
            with self.subTest(active=active, prior=prior):
                args = self.invoke(active, prior)
                for option, value in [("--audio-helper", candidate), ("--audio-helper-sha256", "active_sha"),
                                      ("--old-audio-helper", prior), ("--old-audio-helper-sha256", "prior_sha")]:
                    self.assertEqual(args[args.index(option) + 1], value)

    def test_internal_dots_in_a_label_are_not_traversal_components(self):
        stage = "/tmp/disc-dev/loop..base"
        self.invoke(stage + "/disc-audio", INSTALLED, run=stage)
        for invalid in ["/tmp/disc-dev/../other", "/tmp/disc-dev/.", "/tmp/./stage", "/tmp/stage//other"]:
            with self.subTest(path=invalid):
                self.invoke(RAM, INSTALLED, run=invalid, reject=True)
                self.invoke(invalid + "/disc-audio", INSTALLED, reject=True)
