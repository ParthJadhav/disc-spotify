"""Exercise the host/MIPS comparison without the SDK or Docker."""
import os
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path


class RoundFrames(unittest.TestCase):
    def setUp(self):
        self.compare = runpy.run_path(str(Path(__file__).resolve().parents[1] /
                                          "check-ui-frames.py"))["compare"]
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
