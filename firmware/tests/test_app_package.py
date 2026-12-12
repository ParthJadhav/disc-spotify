"""Portable firmware build inputs; no device or proprietary firmware required."""
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

from mips_fixture import hard_elf

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("app_package", ROOT / "firmware/app/package.py")
app = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(app)


class AppPackage(unittest.TestCase):
    def test_source_archive_requires_committed_packager_and_contract(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            def git(*args):
                return subprocess.check_output(["git", "-C", str(root), *args],
                                               stderr=subprocess.DEVNULL)
            git("init")
            git("config", "user.name", "Fixture")
            git("config", "user.email", "fixture@example.invalid")
            # Ignored inputs are invisible even with --untracked-files=all.
            (root / ".gitignore").write_text("firmware/app/package.py\n")
            paths = ("firmware/app/package.py", "firmware/image/mips_elf.py",
                     "firmware/init/S99disc_spotify", "LICENSE", "THIRD_PARTY.md",
                     "firmware/app/host.json")
            for name in paths:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("fixture\n")
            (root / "LICENSE").write_text("fixture $Format:%H$\n")
            git("add", ".")
            git("commit", "-m", "incomplete")
            with self.assertRaisesRegex(ValueError, "must be committed"):
                app.source_archive(root, (root / "firmware/app/host.json",))
            git("add", "-f", "firmware/app/package.py")
            git("commit", "-m", "complete")
            commit, raw = app.source_archive(root, (root / "firmware/app/host.json",))
            self.assertEqual(commit, git("rev-parse", "HEAD").decode().strip())
            with tarfile.open(fileobj=io.BytesIO(raw)) as archive:
                self.assertEqual(archive.extractfile("firmware/app/package.py").read(), b"fixture\n")
            attributes = root / ".git/info/attributes"
            for rule in ("LICENSE export-ignore\n",
                         "firmware/app/host.json export-ignore\n",
                         "LICENSE export-subst\n"):
                with self.subTest(rule=rule):
                    attributes.write_text(rule)
                    with self.assertRaisesRegex(ValueError, "source archive (omits|changes)"):
                        app.source_archive(root, (root / "firmware/app/host.json",))
            attributes.unlink()
            untracked = root / "firmware/app/new-host.json"
            untracked.write_text("new\n")
            with self.assertRaisesRegex(ValueError, "commit source changes"):
                app.source_archive(root, (untracked,))
            untracked.unlink()
            # Also catch worktree differences hidden by assume-unchanged.
            git("update-index", "--assume-unchanged", "firmware/app/package.py")
            (root / "firmware/app/package.py").write_text("changed\n")
            with self.assertRaisesRegex(ValueError, "differs from source commit"):
                app.source_archive(root)

    def test_both_hosts_share_runtime_but_identify_their_contract(self):
        hosts = [app.contract(ROOT / f"firmware/app/{name}.json") for name in ("diskos", "disco")]
        self.assertNotEqual(hosts[0]["id"], hosts[1]["id"])
        for host in hosts:
            text = app.startup((ROOT / "firmware/init/S99disc_spotify").read_text(), host)
            subprocess.run(["sh", "-n"], input=text.encode(), check=True)
            result = subprocess.run(["sh", "-s", "capabilities"], input=text.encode(),
                                    check=True, capture_output=True)
            self.assertEqual(result.stdout, b"restart\n")
            self.assertNotIn(".disc_spotify_selection", text)
            self.assertNotIn("/opt/diskos/bin/disc-update ", text)
            for guard in ("RUNTIME_TMPFS_REQUIRED", "OWNER_REFUSED", "queue_view",
                          "CONTROL_BUSY", "STOP_PENDING"):
                self.assertIn(guard, text)

    def test_contract_rejects_injection_traversal_unknown_base_and_fields(self):
        good = app.contract(ROOT / "firmware/app/diskos.json")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "host.json"
            for field, value in [
                ("bin_dir", "/opt/foo;id"), ("bin_dir", "/opt/foo/../bin"),
                ("bin_dir", "/usr/data/bin"), ("bin_dir", "/opt//foo"),
                ("ready", "/etc/ready"), ("ready", "/tmp/./ready"),
                ("selected", "$(id)"), ("base", "fiio-disc-v2.40"),
                ("id", "x\nid"), ("id", "../bad"), ("unknown", True),
            ]:
                with self.subTest(field=field, value=value):
                    path.write_text(json.dumps(dict(good, **{field: value})))
                    with self.assertRaises(ValueError):
                        app.contract(path)

    def test_changed_supervisor_template_requires_port_review(self):
        host = app.contract(ROOT / "firmware/app/diskos.json")
        text = (ROOT / "firmware/init/S99disc_spotify").read_text()
        with self.assertRaises(ValueError):
            app.startup(text.replace("DAEMON=/opt/diskos/bin/disc-resident-service",
                                     "DAEMON=/new/location"), host)

    def test_package_contains_only_components_source_and_build_contract(self):
        host = app.contract(ROOT / "firmware/app/disco.json")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binaries = {}
            for name in ("disc-resident-service", "disc-audio", "disc-spotify-artdec"):
                data = hard_elf()
                if name == "disc-spotify-artdec":
                    data[121], data[123] = 0, 3  # soft-float cpr1/fp_abi
                path = root / name
                path.write_bytes(data)
                binaries[name] = path
            files = app.assemble(ROOT, host, binaries, "a" * 40, b"fixture-source-archive")
            manifest = json.loads(files["manifest.json"][0])
            self.assertEqual(manifest["kind"], "unsigned-firmware-build-input")
            self.assertFalse(manifest["includes_ui"])
            self.assertFalse(manifest["includes_updater"])
            self.assertFalse(manifest["includes_fiio_firmware"])
            self.assertNotIn("mq_ui", " ".join(files))
            self.assertNotIn("rootfs/opt/diskos/bin/diskos-artdec", files)
            self.assertNotIn("S98disc_dev_ssh", " ".join(files))
            target = root / "app.tar"
            app.write_bundle(target, files)
            original = target.read_bytes()
            with tarfile.open(target) as archive:
                self.assertTrue(all(m.isfile() and m.uid == m.gid == 0 for m in archive))
                self.assertEqual(archive.extractfile("spotidisc-app/corresponding-source.tar").read(),
                                 b"fixture-source-archive")
            with self.assertRaises(FileExistsError):
                app.write_bundle(target, files)
            self.assertEqual(target.read_bytes(), original)
            native = binaries["disc-resident-service"]
            native.write_bytes(b"not a MIPS executable")
            with self.assertRaises(ValueError):
                app.assemble(ROOT, host, binaries, "a" * 40, b"source")

    def test_component_symlinks_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "binary"
            path.symlink_to(ROOT / "README.md")
            with self.assertRaises(ValueError):
                app.regular_bytes(path)


if __name__ == "__main__":
    unittest.main()
