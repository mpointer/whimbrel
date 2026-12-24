"""Self-test for scripts/release-homebrew.sh, against a local tap and local files (no network)."""
import hashlib
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "release-homebrew.sh"
CASK = '''cask "whimbrel" do
  version "0.9.99"
  sha256 "%s"

  url "https://example.test/v#{version}/Whimbrel-#{version}-mac.zip"
  depends_on macos: :sonoma
end
''' % ("a" * 64)


class ReleaseHomebrew(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = {
            **os.environ,
            "HOMEBREW_TAP_URL": (self.root / "tap.git").as_uri(),
            "UPDATES_URL": (self.root / "feed").as_uri(),
            "DOWNLOAD_URL": (self.root / "downloads").as_uri(),
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
            **{f"GIT_{who}_{what}": value for who in ("AUTHOR", "COMMITTER")
               for what, value in (("NAME", "Test"), ("EMAIL", "test@example.test"))},
        }
        self.git("init", "-q", "--bare", "-b", "main", "tap.git")
        self.git("init", "-q", "-b", "main", "seed")
        self.set_cask(CASK)
        zip_bytes = b"the mac build"
        self.sha = hashlib.sha256(zip_bytes).hexdigest()
        folder = self.root / "downloads/v0.9.100"
        folder.mkdir(parents=True)
        (folder / "Whimbrel-0.9.100-mac.zip").write_bytes(zip_bytes)
        self.feed("0.9.100", self.sha)

    def git(self, *args, cwd="."):
        return subprocess.run(["git", *args], cwd=self.root / cwd, env=self.env, check=True,
                              capture_output=True, text=True).stdout

    def set_cask(self, text):
        path = self.root / "seed/Casks/whimbrel.rb"
        path.parent.mkdir(exist_ok=True)
        path.write_text(text)
        self.git("add", "-A", cwd="seed")
        self.git("commit", "-q", "-m", "seed", cwd="seed")
        self.git("push", "-q", str(self.root / "tap.git"), "main", cwd="seed")

    def feed(self, version, sha):
        (self.root / "feed").mkdir(exist_ok=True)
        (self.root / "feed/version.json").write_text(json.dumps({"version": version, "sha256": sha}))

    def run_script(self, *args):
        return subprocess.run(["bash", str(SCRIPT), *args], env=self.env, capture_output=True, text=True)

    def cask(self):
        return self.git("show", "main:Casks/whimbrel.rb", cwd="tap.git")

    def commits(self):
        return self.git("log", "--format=%s", "main", cwd="tap.git").split("\n")[:-1]

    def assert_refused(self, result, message):
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(message, result.stderr)
        self.assertEqual(self.commits()[0], "seed")

    def test_changes_only_the_version_and_checksum(self):
        result = self.run_script("v0.9.100")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.cask(), CASK.replace("0.9.99", "0.9.100").replace("a" * 64, self.sha))
        self.assertEqual(self.commits(), ["Whimbrel 0.9.100 cask", "seed"])

    def test_a_second_run_changes_nothing(self):
        self.run_script("v0.9.100")
        result = self.run_script("v0.9.100")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("left alone", result.stdout)
        self.assertEqual(len(self.commits()), 2)

    def test_refuses_a_version_the_feed_does_not_serve(self):
        self.feed("0.9.101", self.sha)
        self.assert_refused(self.run_script("v0.9.100"), "the Mac feed serves 0.9.101")

    def test_refuses_a_download_that_does_not_match_the_feed(self):
        self.feed("0.9.100", "b" * 64)
        self.assert_refused(self.run_script("v0.9.100"), "does not match version.json")

    def test_refuses_when_the_mac_zip_is_not_on_the_release(self):
        (self.root / "downloads/v0.9.100/Whimbrel-0.9.100-mac.zip").unlink()
        self.assert_refused(self.run_script("v0.9.100"), "is not on the public release")

    def test_refuses_a_cask_it_does_not_recognise(self):
        self.set_cask(CASK.replace('  sha256 "', '  sha256 arm: "'))
        self.assert_refused(self.run_script("v0.9.100"), "expected one sha256 line")

    def test_needs_a_plain_version_tag(self):
        for args in ([], ["0.9.100"], ["v0.9"], ["v0.9.100", "extra"]):
            self.assertEqual(self.run_script(*args).returncode, 2, args)


if __name__ == "__main__":
    unittest.main()
