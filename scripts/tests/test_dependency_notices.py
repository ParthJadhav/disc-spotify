# SPDX-License-Identifier: MIT
"""Focused failure and attribution checks; no Docker/network needed."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("notice_finish", ROOT / "scripts/notices/finish.py")
FINISH = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FINISH)


class NoticeTests(unittest.TestCase):
    def test_failed_preparation_invalidates_old_completion(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            (directory / "SHA256SUMS").write_text("old completion\n")
            (directory / "docker").write_text("#!/bin/sh\nexit 23\n")
            (directory / "docker").chmod(0o755)
            result = subprocess.run(
                ["bash", str(ROOT / "scripts/generate-dependency-notices.sh"), str(directory)],
                env={**os.environ, "PATH": f"{directory}:{os.environ['PATH']}"},
                capture_output=True, text=True,
            )
            self.assertEqual(result.returncode, 23, result.stderr)
            self.assertFalse((directory / "SHA256SUMS").exists())

    def fixture(self, directory):
        source = directory / "source"
        output = directory / "out"
        for name in (
            "LICENSE", "native/Cargo.lock", "helper/Cargo.lock", "helper/Cargo.toml",
            "native/third_party/librespot/LICENSE", "scripts/generate-dependency-notices.sh",
            "scripts/notices/about.toml", "scripts/notices/notices.hbs", "scripts/notices/finish.py",
        ):
            path = source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f"Original {name}\n")
        for component in ("native", "helper"):
            component_output = output / component
            component_output.mkdir(parents=True)
            names = ["openssl-src", "priority-queue"] if component == "native" else ["openssl-src", "libdbus-sys"]
            packages = []
            licenses = []
            for name in names:
                root = directory / "registry" / name
                root.mkdir(parents=True, exist_ok=True)
                (root / "Cargo.toml").write_text("")
                (root / "LICENSE").write_text(f"Original {name} copyright\n")
                for relative in (
                    ["openssl/LICENSE.txt"] if name == "openssl-src"
                    else ["vendor/dbus/COPYING", "vendor/dbus/AUTHORS"] if name == "libdbus-sys"
                    else []
                ):
                    file = root / relative
                    file.parent.mkdir(parents=True, exist_ok=True)
                    file.write_text(f"Original {relative}\n")
                package = {"name": name, "version": "1", "manifest_path": str(root / "Cargo.toml")}
                packages.append(package)
                licenses.append({
                    "id": "MPL-2.0" if name == "priority-queue" else "MIT",
                    "source_path": None,
                    "used_by": [{"crate": package}],
                })
            (component_output / "metadata.json").write_text(json.dumps({"packages": packages}))
            (component_output / "licenses.json").write_text(json.dumps({"licenses": licenses}))
            for name in ("THIRD_PARTY_NOTICES.txt", "generate-json.log", "generate-text.log"):
                (component_output / name).write_text("")
        return source, output

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_verbatim_notices_fallbacks_and_manifest(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            self.assertEqual(
                (output / "helper/supplemental/libdbus-sys-1-COPYING").read_text(),
                "Original vendor/dbus/COPYING\n",
            )
            self.assertEqual(
                (output / "native/supplemental/openssl-src-1/LICENSE").read_text(),
                "Original openssl-src copyright\n",
            )
            provenance = json.loads((output / "provenance.json").read_text())
            self.assertEqual(provenance["reported_package_counts"], {"native": 2, "helper": 2})
            self.assertEqual(len(provenance["generic_spdx_fallbacks_requiring_review"]["native"]), 2)
            for line in (output / "SHA256SUMS").read_text().splitlines():
                digest, relative = line.split("  ", 1)
                self.assertEqual(digest, FINISH.sha256(output / relative))

    def test_wrong_priority_queue_election_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            path = output / "native/licenses.json"
            report = json.loads(path.read_text())
            report["licenses"][1]["id"] = "LGPL-3.0-or-later"
            path.write_text(json.dumps(report))
            with self.assertRaisesRegex(ValueError, "MPL election missing"):
                FINISH.finish(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_interrupted_manifest_write_does_not_publish_completion(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            original_write = Path.write_text

            def interrupted_write(path, text, *args, **kwargs):
                if path.name == "SHA256SUMS.tmp":
                    original_write(path, text[:10], *args, **kwargs)
                    raise OSError("interrupted write")
                return original_write(path, text, *args, **kwargs)

            with patch.object(Path, "write_text", interrupted_write):
                with self.assertRaisesRegex(OSError, "interrupted write"):
                    FINISH.finish(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())
            self.assertTrue((output / "SHA256SUMS.tmp").exists())

    def test_missing_vendored_copying_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            (Path(temporary) / "registry/libdbus-sys/vendor/dbus/COPYING").unlink()
            with self.assertRaises(FileNotFoundError):
                FINISH.finish(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())


if __name__ == "__main__":
    unittest.main()
