import shutil, subprocess, sys, tempfile, unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "changelog.py"


class ChangelogTest(unittest.TestCase):
    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        (self.d / "scripts").mkdir()
        shutil.copy(SCRIPT, self.d / "scripts" / "changelog.py")
        (self.d / "changelog.d").mkdir()
        (self.d / "CHANGELOG.md").write_text(
            "# Changelog\n\n## [Unreleased]\n\n### Windows\n- Old win.\n\n## [0.1.0] - 2026-01-01\n\n### Mac\n- Ancient.\n")

    def tearDown(self):
        shutil.rmtree(self.d)

    def run_py(self, *args):
        return subprocess.run([sys.executable, "-I", str(self.d / "scripts" / "changelog.py"), *args],
                              capture_output=True, text=True)

    def test_release_merges_and_deletes(self):
        (self.d / "changelog.d" / "a.md").write_text("### Mac and Windows\n- New both.\n\n### Windows\n- New win.\n")
        (self.d / "changelog.d" / "README.md").write_text("ignored")
        r = self.run_py("release", "0.2.0", "--date", "2026-02-02")
        self.assertEqual(r.returncode, 0, r.stderr)
        out = (self.d / "CHANGELOG.md").read_text()
        self.assertIn("## [Unreleased]\n\n## [0.2.0] - 2026-02-02\n\n### Mac and Windows\n- New both.\n\n### Windows\n- Old win.\n- New win.\n\n## [0.1.0]", out)
        self.assertFalse((self.d / "changelog.d" / "a.md").exists())
        self.assertTrue((self.d / "changelog.d" / "README.md").exists())

    def test_check_rejects_bad_fragment(self):
        (self.d / "changelog.d" / "b.md").write_text("- no section\n")
        self.assertEqual(self.run_py("check").returncode, 1)
        (self.d / "changelog.d" / "b.md").write_text("### Nope\n- x\n")
        self.assertEqual(self.run_py("check").returncode, 1)
        (self.d / "changelog.d" / "b.md").write_text("### Mac\n- fine\n")
        self.assertEqual(self.run_py("check").returncode, 0)


if __name__ == "__main__":
    unittest.main()
