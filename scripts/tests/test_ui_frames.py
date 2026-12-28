"""Exercise the host/MIPS comparison without the SDK or Docker."""
import os
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class RoundFrames(unittest.TestCase):
    def setUp(self):
        self.script = Path(__file__).resolve().parents[1] / "check-ui-frames.py"
        self.compare = runpy.run_path(str(self.script))["compare"]
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.host, self.target = (Path(scratch.name) / name for name in ("host", "mips"))
        for root in (self.host, self.target):
            (root / "frames").mkdir(parents=True)
            (root / "geometry.log").write_text("scenes 3, checks 14, failures 0; summary\nPASS\n")
            for font in range(3):
                (root / f"points-{font}.json").write_text('{"back":[111,55]}')
                (root / "frames" / f"{font}-home.ppm").write_bytes(
                    b"P6\n360 360\n255\n" + bytes(360 * 360 * 3))

    def test_equal(self):
        self.assertEqual(self.compare(self.host, self.target), 3)

    def add_scene(self):
        (self.target / "geometry.log").write_text("scenes 6, checks 28, failures 0; summary\nPASS\n")
        for font in range(3):
            frames = self.target / "frames"
            (frames / f"{font}-query.ppm").write_bytes((frames / f"{font}-home.ppm").read_bytes())

    def test_revision_reports_stuck_control_even_with_new_scenes(self):
        self.add_scene()
        for font in (0, 2):
            with (self.target / "frames" / f"{font}-home.ppm").open("r+b") as f:
                f.seek(len(b"P6\n360 360\n255\n") + (192 * 360 + 26) * 3 + 1)
                f.write(b"\x01")
        with self.assertRaises(ValueError) as context:
            self.compare(self.host, self.target, expected=["query"])
        for name in ("0-home.ppm", "2-home.ppm", "(26,192)"):
            self.assertIn(name, str(context.exception))
        self.assertEqual(self.compare(self.host, self.target, expected=["home", "query"]), 6)
        with self.assertRaises(ValueError):
            self.compare(self.host, self.target)

    def test_revision_requires_the_named_change_and_intact_touch_maps(self):
        self.add_scene()
        self.assertEqual(self.compare(self.host, self.target, expected=["query"]), 6)
        with self.assertRaisesRegex(ValueError, "home"):
            self.compare(self.host, self.target, expected=["query", "home"])
        (self.target / "points-2.json").write_text('{"back":[100,55]}')
        with self.assertRaisesRegex(ValueError, "points-2.json"):
            self.compare(self.host, self.target, expected=["query"])

    def test_revision_cli_keeps_strict_default_and_requires_every_font(self):
        self.add_scene()
        command = [sys.executable, "-I", "-B", self.script, self.host, self.target]
        strict = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(strict.returncode, 1)
        self.assertIn("different scenes", strict.stderr)
        command += ["--expect-scenes", "query"]
        checked = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(checked.returncode, 0, checked.stderr)
        self.assertIn("6 frames", checked.stdout)
        (self.target / "frames" / "2-query.ppm").unlink()
        (self.target / "geometry.log").write_text("scenes 5, checks 23, failures 0; summary\nPASS\n")
        failed = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(failed.returncode, 1)
        self.assertIn("2-query.ppm", failed.stderr)

    def test_revision_rejects_removed_or_incomplete_frames_even_when_named(self):
        frames = self.target / "frames"
        (frames / "2-home.ppm").rename(frames / "2-query.ppm")
        with self.assertRaisesRegex(ValueError, "2-home.ppm"):
            self.compare(self.host, self.target, expected=["home", "query"])
        (frames / "2-query.ppm").rename(frames / "2-home.ppm")
        self.add_scene()
        (frames / "1-query.ppm").write_bytes(b"P6\n360 360\n255\n")
        with self.assertRaisesRegex(ValueError, "1-query.ppm"):
            self.compare(self.host, self.target, expected=["query"])

    def test_missing_font_in_baseline_is_not_a_scene_change(self):
        self.add_scene()
        for font in (0, 1):
            frames = self.host / "frames"
            (frames / f"{font}-query.ppm").write_bytes((frames / f"{font}-home.ppm").read_bytes())
        (self.host / "geometry.log").write_text("scenes 5, checks 20, failures 0; summary\nPASS\n")
        with self.assertRaisesRegex(ValueError, "2-query.ppm"):
            self.compare(self.host, self.target, expected=["query"])
        # The same incomplete set on both sides must also fail.
        (self.target / "frames" / "2-query.ppm").unlink()
        (self.target / "geometry.log").write_text("scenes 5, checks 20, failures 0; summary\nPASS\n")
        with self.assertRaisesRegex(ValueError, "2-query.ppm"):
            self.compare(self.host, self.target)

    def test_silent_write_failure_on_both_sides(self):
        # The geometry executable can still report all scenes and PASS.
        for root in (self.host, self.target):
            (root / "frames" / "0-home.ppm").unlink()
        with self.assertRaisesRegex(ValueError, "3.*2"):
            self.compare(self.host, self.target)

    def test_matching_truncated_outputs_are_incomplete(self):
        for root in (self.host, self.target):
            (root / "frames" / "2-home.ppm").write_bytes(b"P6\n360 360\n255\n")
        with self.assertRaisesRegex(ValueError, "2-home.ppm"):
            self.compare(self.host, self.target)

    def test_one_pixel(self):
        with (self.target / "frames" / "1-home.ppm").open("r+b") as f:
            f.seek(120000)
            f.write(b"\x01")
        with self.assertRaisesRegex(ValueError, "1-home.ppm"):
            self.compare(self.host, self.target)

    def test_matching_count_different_scene(self):
        file = self.target / "frames" / "2-home.ppm"
        file.rename(file.with_name("2-search.ppm"))
        with self.assertRaisesRegex(ValueError, "2-home.ppm"):
            self.compare(self.host, self.target)

    def test_shifted_touch(self):
        (self.target / "points-2.json").write_text('{"back":[112,55]}')
        with self.assertRaisesRegex(ValueError, "points-2.json"):
            self.compare(self.host, self.target)

    def test_matching_incomplete_touch_maps(self):
        for root in (self.host, self.target):
            (root / "points-1.json").write_text('{"back":[111]}')
        with self.assertRaisesRegex(ValueError, "points-1.json"):
            self.compare(self.host, self.target)


@unittest.skipUnless(os.environ.get("DISC_UI_TESTS"), "requires built geometry and showcase tests")
class OutputErrors(unittest.TestCase):
    def check_failure(self, program, name, *, full=False):
        binary = Path(os.environ["DISC_UI_TESTS"]).resolve() / program
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / name
            if full:
                path.symlink_to("/dev/full")
            elif name == "frames":
                path.touch()
            else:
                path.mkdir()
            proc = subprocess.run([binary], cwd=work, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, text=True, timeout=60)
            self.assertGreater(proc.returncode, 0)
            self.assertIn(name, proc.stdout)

    def test_frame_directory_unavailable(self):
        for program in ("geometry_test", "showcase/showcase"):
            with self.subTest(program=program):
                self.check_failure(program, "frames")

    def test_touch_map_unavailable(self):
        self.check_failure("geometry_test", "points-0.json")

    @unittest.skipUnless(Path("/dev/full").is_char_device(), "requires an output that fails writes")
    def test_buffered_write_error(self):
        self.check_failure("geometry_test", "points-0.json", full=True)
