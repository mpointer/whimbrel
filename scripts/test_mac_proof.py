"""Tests for scripts/mac-proof.py: the parsers on text the real tools print, and the summary on a made-up run."""
import importlib.util
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("mac_proof", os.path.join(HERE, "mac-proof.py"))
mac_proof = importlib.util.module_from_spec(spec)
sys.modules["mac_proof"] = mac_proof
spec.loader.exec_module(mac_proof)

VMMAP = """Physical footprint:         1104K
Physical footprint (peak):  2.5M
Idle exit:                  untracked

                                VIRTUAL RESIDENT    DIRTY  SWAPPED VOLATILE   NONVOL    EMPTY   REGION 
REGION TYPE                        SIZE     SIZE     SIZE     SIZE     SIZE     SIZE     SIZE    COUNT (non-coalesced) 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
Dyld Private Memory                172K      12K      12K       0K       0K       0K       0K        5 
Malloc Small                      4128K      48K      48K       0K       0K       0K       0K        3         see MALLOC ZONE table below
Malloc Small (empty)              8160K       0K       0K       0K       0K       0K       0K        2         see MALLOC ZONE table below
IOSurface                         1.5G     400.0M   300.0M     8.0M       0K       0K       0K       12 
__TEXT                            6412K    6044K       0K       0K       0K       0K       0K       83 
TOTAL                             2.0G     500.0M   301.0M     8.0M       0K       0K       0K      500 

MALLOC ZONE                         VIRTUAL
"""

FOOTPRINT = """======================================================================
Whimbrel [1234]: 64-bit    Footprint: 957 MB (16384 bytes per page)
======================================================================
"""


class Parsers(unittest.TestCase):
    def test_sizes(self):
        self.assertEqual(mac_proof.to_bytes("172K"), 172 * 1024)
        self.assertEqual(mac_proof.to_bytes("64.0M"), 64 * 1024 ** 2)
        self.assertEqual(mac_proof.to_bytes("1104 KB"), 1104 * 1024)
        self.assertEqual(mac_proof.to_bytes("8630 B"), 8630)
        self.assertIsNone(mac_proof.to_bytes("n/a"))

    def test_footprint_line(self):
        self.assertEqual(mac_proof.parse_footprint(FOOTPRINT), 957 * 1024 ** 2)
        self.assertIsNone(mac_proof.parse_footprint("no such process"))

    def test_vmmap_physical_and_regions(self):
        self.assertEqual(mac_proof.parse_vmmap_physical(VMMAP), (1104 * 1024, int(2.5 * 1024 ** 2)))
        regions = mac_proof.parse_vmmap_regions(VMMAP)
        self.assertEqual(regions["IOSurface"]["dirty"], 300 * 1024 ** 2)
        self.assertEqual(regions["Malloc Small (empty)"]["count"], 2)
        self.assertEqual(regions["Malloc Small"]["count"], 3)
        self.assertEqual(mac_proof.weight(regions["IOSurface"]), 308 * 1024 ** 2)

    def test_slope(self):
        points = [(0, 100 * 1024 ** 2), (60, 110 * 1024 ** 2), (120, 120 * 1024 ** 2)]
        self.assertAlmostEqual(mac_proof.slope_per_minute(points), 10 * 1024 ** 2, delta=1)
        self.assertIsNone(mac_proof.slope_per_minute(points[:2]))


class Summary(unittest.TestCase):
    def test_summary_of_a_small_run(self):
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "memory-app.csv"), "w") as f:
                f.write("elapsed_s,time_utc,phys_footprint_bytes,resident_bytes,virtual_bytes,screen\n")
                for i in range(5):
                    f.write("%d,t,%d,0,0,Today\n" % (i * 60, (200 + i * 5) * 1024 ** 2))
            for label in ("start", "end"):
                with open(os.path.join(d, "vmmap-%s.txt" % label), "w") as f:
                    f.write(VMMAP)
            with open(os.path.join(d, "heap-end.txt"), "w") as f:
                f.write("All zones: 179 nodes (9872 bytes)\n\n   COUNT      BYTES       AVG   CLASS_NAME   TYPE    BINARY\n   =====\n  68  2176  32.0  Foo  C  x\n")
            code = mac_proof.main(["summary", "--out", d, "--minutes", "5"])
            self.assertEqual(code, 0)
            text = open(os.path.join(d, "memory-summary.md")).read()
            self.assertIn("5.0 MB per minute", text)
            self.assertIn("IOSurface", text)
            self.assertIn("All zones: 179 nodes", text)

    def test_summary_with_nothing(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(mac_proof.main(["summary", "--out", d, "--minutes", "30"]), 0)
            self.assertIn("no memory log", open(os.path.join(d, "memory-summary.md")).read())


if __name__ == "__main__":
    unittest.main()
