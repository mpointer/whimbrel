"""Tests for scripts/check-proof-debug-only.py: it passes on the repository and fails on planted leaks."""
import importlib.util
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("check_proof", os.path.join(HERE, "check-proof-debug-only.py"))
check = importlib.util.module_from_spec(spec)
sys.modules["check_proof"] = check
spec.loader.exec_module(check)


class Guards(unittest.TestCase):
    def test_the_repository_is_clean(self):
        self.assertEqual(check.check(), [])

    def test_whole_file_guard(self):
        self.assertTrue(check.whole_file_guarded("// c\n#if DEBUG\nimport AppKit\n#if os(macOS)\nx\n#endif\n#endif\n"))
        self.assertFalse(check.whole_file_guarded("import AppKit\n#if DEBUG\nx\n#endif\n"))
        self.assertFalse(check.whole_file_guarded("#if DEBUG\nx\n#else\ny\n#endif\n"))
        self.assertFalse(check.whole_file_guarded("#if DEBUG\nx\n#endif\n#if os(macOS)\ny\n#endif\n"))

    def test_mentions(self):
        self.assertEqual(check.unguarded_mentions("#if DEBUG\nProofMode.begin()\n#endif\n"), [])
        self.assertEqual(check.unguarded_mentions("a\nProofMode.begin()\n"), [2])
        # The else branch of `#if DEBUG` is the Release branch.
        self.assertEqual(check.unguarded_mentions("#if DEBUG\nx\n#else\nProofMode.begin()\n#endif\n"), [4])
        self.assertEqual(check.unguarded_mentions("#if DEBUG || TEST\nProofMode.begin()\n#endif\n"), [2])
        self.assertEqual(check.unguarded_mentions("#if DEBUG && os(macOS)\nProofMode.begin()\n#endif\n"), [])
        self.assertEqual(check.unguarded_mentions("// ProofMode is DEBUG only\n"), [])


if __name__ == "__main__":
    unittest.main()
