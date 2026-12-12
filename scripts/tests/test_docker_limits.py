"""The Docker daemon may expose fewer CPUs than the machine running the CLI."""
import os
from pathlib import Path
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[2]


class DockerLimits(unittest.TestCase):
    def test_native_container_uses_selected_daemon_capacity(self):
        for count, expected in [(1, 1), (2, 2), (3, 3), (4, 4), (16, 4)]:
            with self.subTest(count=count):
                script = r"""
                    source scripts/rust-build-common.sh
                    docker() {
                        [[ $1 == --context && $2 == test-runner ]] || return 1
                        case $3 in
                          info) [[ $4 == --format && $5 == '{{.NCPU}}' ]] || return 1
                                echo "$RUNNER_CPUS" ;;
                          run) printf '%s\n' "$@" ;;
                          *) return 1 ;;
                        esac
                    }
                    docker_run --network none example true
                """
                args = subprocess.check_output(
                    ["bash", "-c", script], cwd=ROOT, text=True,
                    env=dict(os.environ, DOCKER_CONTEXT="test-runner", RUNNER_CPUS=str(count)),
                ).splitlines()
                self.assertEqual(args[args.index("--cpus") + 1], str(expected))
