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
        mapping = {"schema": 1, "components": {}}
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
            (component_output / "licenses.json").write_text(json.dumps({
                "licenses": licenses, "crates": [{"package": package} for package in packages],
            }))
            mapping["components"][component] = [{
                "package": f"{package['name']}@{package['version']}",
                "license": license["id"],
                "evidence": [{
                    "origin": "source", "path": "LICENSE",
                    "sha256": FINISH.sha256(source / "LICENSE"),
                }],
            } for package, license in zip(packages, licenses)]
            for name in ("THIRD_PARTY_NOTICES.txt", "generate-json.log", "generate-text.log"):
                (component_output / name).write_text("")
        (source / "scripts/notices/fallback-notices.json").write_text(json.dumps(mapping))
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
            self.assertEqual(len(provenance["reviewed_fallback_notice_coverage"]["native"]), 2)
            for line in (output / "SHA256SUMS").read_text().splitlines():
                digest, relative = line.split("  ", 1)
                self.assertEqual(digest, FINISH.sha256(output / relative))

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_release_copies_only_completed_reports_and_rejects_stale_inputs(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            marker = (output / "SHA256SUMS").read_bytes()
            (output / "unrelated").write_text("ignore")
            destination = Path(temporary) / "release"
            FINISH.stage_notices(source, output, destination)
            self.assertEqual((destination / "SHA256SUMS").read_bytes(), marker)
            self.assertFalse((destination / "unrelated").exists())
            for line in marker.decode().splitlines():
                digest, relative = line.split("  ", 1)
                self.assertEqual(FINISH.sha256(destination / relative), digest)
            (source / "helper/Cargo.lock").write_text("updated")
            with self.assertRaisesRegex(ValueError, "inputs"):
                FINISH.stage_notices(source, output, Path(temporary) / "stale")
            self.assertEqual((output / "SHA256SUMS").read_bytes(), marker)

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_release_rejects_local_notices_changed_or_added_after_generation(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            original = source / "helper/COPYING"
            original.write_text("original")
            FINISH.finish(source, output)
            original.write_text("changed")
            with self.assertRaisesRegex(ValueError, "inputs"):
                FINISH.stage_notices(source, output, Path(temporary) / "changed")
            original.write_text("original")
            (source / "helper/NOTICE").write_text("new attribution")
            with self.assertRaisesRegex(ValueError, "inputs"):
                FINISH.stage_notices(source, output, Path(temporary) / "added")

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_release_refuses_incomplete_changed_or_linked_notices(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            marker = output / "SHA256SUMS"
            lines = marker.read_text().splitlines(keepends=True)
            for index, invalid in enumerate([
                [line for line in lines if "supplemental/reviewed/" not in line],
                [line for line in lines if "helper/supplemental/" not in line],
                [line for line in lines if "native/licenses.json" not in line],
                lines + [lines[0]], lines + ["0" * 64 + "  ../escape\n"],
            ]):
                marker.write_text("".join(invalid))
                with self.subTest(index=index), self.assertRaises(ValueError):
                    FINISH.stage_notices(source, output, Path(temporary) / str(index))
            marker.write_text("".join(lines))
            report = output / "native/licenses.json"
            other = output / "other"
            report.rename(other)
            report.symlink_to(other)
            with self.assertRaisesRegex(ValueError, "regular"):
                FINISH.stage_notices(source, output, Path(temporary) / "linked")
            report.unlink()
            report.write_text("truncated")
            with self.assertRaisesRegex(ValueError, "changed"):
                FINISH.stage_notices(source, output, Path(temporary) / "truncated")
            marker.unlink()
            with self.assertRaisesRegex(ValueError, "regular"):
                FINISH.stage_notices(source, output, Path(temporary) / "unfinished")

    def test_missing_fallback_mapping_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            path = source / "scripts/notices/fallback-notices.json"
            mapping = json.loads(path.read_text())
            mapping["components"]["native"].pop()
            path.write_text(json.dumps(mapping))
            with self.assertRaisesRegex(ValueError, "mapping does not match"):
                FINISH.finish(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())

    def test_changed_notice_invalidates_prior_completion(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            (output / "SHA256SUMS").write_text("previous completion\n")
            (source / "LICENSE").write_text("Changed attribution\n")
            with self.assertRaisesRegex(ValueError, "notice source changed"):
                FINISH.finish(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())

    def test_added_source_file_requires_review(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            tree = Path(temporary) / "registry/priority-queue/src"
            tree.mkdir()
            (tree / "lib.rs").write_text("// Original copyright\n")
            path = source / "scripts/notices/fallback-notices.json"
            mapping = json.loads(path.read_text())
            mapping["components"]["native"][1]["source_tree_sha256"] = FINISH.source_tree_sha256(tree)
            path.write_text(json.dumps(mapping))
            (tree / "new.rs").write_text("// Newly imported copyright\n")
            with self.assertRaisesRegex(ValueError, "reviewed source tree changed"):
                FINISH.finish(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_reuse_preserves_report_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            before = (output / "native/licenses.json").read_bytes()
            completion = (output / "SHA256SUMS").read_bytes()
            reused = FINISH.reuse_report_environment(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())
            FINISH.finish(source, output, reused)
            self.assertEqual((output / "native/licenses.json").read_bytes(), before)
            self.assertEqual((output / "SHA256SUMS").read_bytes(), completion)

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_reuse_rejects_missing_cached_notice(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            original_copy = (output / "native/supplemental/openssl-src-1/LICENSE").read_bytes()
            (Path(temporary) / "registry/openssl-src/LICENSE").unlink()
            with self.assertRaisesRegex(ValueError, "source inventory changed"):
                FINISH.reuse_report_environment(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())
            self.assertEqual((output / "native/supplemental/openssl-src-1/LICENSE").read_bytes(), original_copy)

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_reuse_rejects_changed_cached_notice(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            (Path(temporary) / "registry/openssl-src/LICENSE").write_text("Lost attribution\n")
            with self.assertRaisesRegex(ValueError, "original supplemental source changed"):
                FINISH.reuse_report_environment(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_reuse_rejects_added_cached_notice(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            (Path(temporary) / "registry/openssl-src/NOTICE").write_text("New upstream terms\n")
            with self.assertRaisesRegex(ValueError, "source inventory changed"):
                FINISH.reuse_report_environment(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_reuse_rechecks_cached_notice_before_copy(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            reused = FINISH.reuse_report_environment(source, output)
            (Path(temporary) / "registry/openssl-src/LICENSE").write_text("Changed after validation\n")
            with self.assertRaisesRegex(ValueError, "original supplemental source changed"):
                FINISH.finish(source, output, reused)
            self.assertFalse((output / "SHA256SUMS").exists())

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_reuse_rejects_report_tampering(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            (output / "native/licenses.json").write_text("{}")
            with self.assertRaisesRegex(ValueError, "previous output changed"):
                FINISH.reuse_report_environment(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())

    @patch.dict(os.environ, {"NOTICE_TOOL_ARCHIVE": "test", "NOTICE_TOOL_SHA256": "test", "NOTICE_BUILD_IMAGE": "test"})
    def test_reuse_rejects_changed_generation_input(self):
        with tempfile.TemporaryDirectory() as temporary:
            source, output = self.fixture(Path(temporary))
            FINISH.finish(source, output)
            (source / "scripts/notices/about.toml").write_text("changed policy")
            with self.assertRaisesRegex(ValueError, "report generation input changed"):
                FINISH.reuse_report_environment(source, output)
            self.assertFalse((output / "SHA256SUMS").exists())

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
