"""Self-test for scripts/store-notes.py, against a temporary tree and a local stand-in for App Store Connect."""
import base64
import http.server
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SCRIPT = REPO / "scripts/store-notes.py"
CHANGELOG = """# Changelog

## [Unreleased]

## [1.2.4] - 2027-01-05

### Mac
- A Mac change.

### Phones
- Ask is faster
  on `long` meetings.
- Second change.

### iPhone
- An iPhone change.

## [1.2.3] - 2027-01-01

### Windows
- A Windows change.
"""


class Base(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        shutil.copytree(REPO / "store-notes/maintenance", self.root / "store-notes/maintenance")
        (self.root / "CHANGELOG.md").write_text(CHANGELOG)
        (self.root / "VERSION").write_text("1.2.3\n")
        self.env = {**os.environ, "STORE_NOTES_ROOT": str(self.root)}

    def run_script(self, *args):
        return subprocess.run([sys.executable, "-I", str(SCRIPT), *args], env=self.env, capture_output=True, text=True)

    def ok(self, *args):
        result = self.run_script(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout

    def refused(self, message, *args):
        result = self.run_script(*args)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(message, result.stderr)

    def notes(self, version, store):
        return self.root / "store-notes" / version / f"{store}.txt"



class Notes(Base):
    def test_a_release_without_phone_changes_gets_the_maintenance_text(self):
        self.ok("prepare", "1.2.3")
        for store in ("play", "testflight"):
            self.assertEqual(self.notes("1.2.3", store).read_text(), self.notes("maintenance", store).read_text())
        self.ok("check")

    def test_phone_changes_fill_the_english_and_must_be_translated(self):
        self.ok("prepare", "1.2.4")
        play = self.notes("1.2.4", "play").read_text()
        self.assertTrue(play.startswith("<en-US>\n• Ask is faster on long meetings.\n• Second change.\n</en-US>\n<es-ES>\nTRANSLATE\n"))
        self.assertNotIn("iPhone", play)
        self.assertNotIn("Mac change", play)
        self.assertIn("• An iPhone change.", self.notes("1.2.4", "testflight").read_text())
        self.refused("<fr-CA> still says TRANSLATE", "check", "1.2.4")

    def test_prepare_keeps_notes_already_written(self):
        self.ok("prepare", "1.2.3")
        self.notes("1.2.3", "play").write_text("mine")
        self.ok("prepare", "1.2.3")
        self.assertEqual(self.notes("1.2.3", "play").read_text(), "mine")

    def test_check_refuses_a_version_without_notes(self):
        self.refused("store-notes/1.2.3/play.txt is missing", "check")

    def test_check_refuses_broken_notes(self):
        self.ok("prepare", "1.2.3")
        path = self.notes("1.2.3", "play")
        good = path.read_text()
        for bad, message in (
            (good.replace("<fr-CA>", "<fr-XX>").replace("</fr-CA>", "</fr-XX>"), "<fr-CA> is missing"),
            (good.replace("</es-ES>\n", ""), "<es-ES> is not closed"),
            (good + "stray\n", "text outside a language block"),
            (good + good, "appears twice"),
            (good.replace("Maintenance update.", "x" * 500), "the limit is 500"),
            ("<en-US>\n</en-US>\n", "<en-US> is empty"),
        ):
            path.write_text(bad)
            self.refused(message, "check")


class TestFlight(Base):
    """The upload step, against a local server."""

    def setUp(self):
        super().setUp()
        self.ok("prepare", "1.2.3")
        key = self.root / "key.p8"
        subprocess.run(["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(key)], check=True, capture_output=True)
        self.states, self.existing, self.calls, self.tokens = ["VALID"], [], [], []
        test = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def reply(self, code, data):
                body = json.dumps({"data": data}).encode()
                self.send_response(code)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                test.tokens.append(self.headers["Authorization"])
                if self.path.startswith("/v1/apps?"):
                    self.reply(200, [{"id": "app1"}])
                elif self.path.startswith("/v1/builds?"):
                    test.calls.append(("GET", self.path))
                    state = test.states.pop(0) if len(test.states) > 1 else test.states[0]
                    if state == 500:
                        self.reply(500, [])
                    else:
                        self.reply(200, [{"id": "b1", "attributes": {"processingState": state}}] if state else [])
                else:
                    self.reply(200, test.existing)

            def write(self):
                test.calls.append((self.command, self.path, json.loads(self.rfile.read(int(self.headers["Content-Length"])))["data"]))
                self.reply(200 if self.command == "PATCH" else 201, {})

            do_POST = do_PATCH = write

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.env.update(ASC_API_URL=f"http://127.0.0.1:{server.server_port}", ASC_KEY_ID="KEY", ASC_ISSUER_ID="ISSUER",
                        ASC_KEY_PATH=str(key), ASC_POLL_SECONDS="0.01")
        self.key = key

    def writes(self):
        return [c for c in self.calls if c[0] != "GET"]

    def upload(self, wait="1"):
        return ("testflight", "1.2.3", "--build", "20270101.900", "--wait", wait)

    def test_waits_for_processing_then_sets_every_language(self):
        self.states = [None, 500, "PROCESSING", "VALID"]
        self.ok(*self.upload())
        writes = self.writes()
        self.assertEqual([w[2]["attributes"]["locale"] for w in writes],
                         ["en-US", "es-ES", "es-MX", "fr-FR", "fr-CA", "de-DE", "pt-BR"])
        self.assertTrue(writes[0][2]["attributes"]["whatsNew"].startswith("Maintenance update."))
        self.assertEqual(writes[0][2]["relationships"]["build"]["data"], {"type": "builds", "id": "b1"})
        self.assertIn("filter%5Bversion%5D=20270101.900", self.calls[0][1])

    def test_replaces_notes_already_on_the_build(self):
        self.existing = [{"id": "loc1", "attributes": {"locale": "en-US"}}]
        self.ok(*self.upload())
        self.assertEqual(self.writes()[0][:2], ("PATCH", "/v1/betaBuildLocalizations/loc1"))
        self.assertEqual([w[0] for w in self.writes()[1:]], ["POST"] * 6)

    def test_stops_on_a_rejected_or_slow_build(self):
        self.states = ["INVALID"]
        self.refused("marked build 20270101.900 INVALID", *self.upload())
        self.states = ["PROCESSING"]
        self.refused("still PROCESSING", *self.upload("0"))
        self.assertEqual(self.writes(), [])

    def test_the_token_is_signed_with_the_key(self):
        self.ok(*self.upload())
        pub, der, data = self.root / "pub.pem", self.root / "sig.der", self.root / "data"
        subprocess.run(["openssl", "ec", "-in", str(self.key), "-pubout", "-out", str(pub)], check=True, capture_output=True)
        for bearer in self.tokens:
            head, claims, sig = bearer.removeprefix("Bearer ").split(".")
            raw = base64.urlsafe_b64decode(sig + "==")
            self.assertEqual(len(raw), 64)
            ints = b""
            for part in (raw[:32], raw[32:]):
                n = part.lstrip(b"\0")
                n = b"\0" + n if n[0] & 0x80 else n
                ints += bytes([2, len(n)]) + n
            der.write_bytes(bytes([0x30, len(ints)]) + ints)
            data.write_text(f"{head}.{claims}")
            subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(pub), "-signature", str(der), str(data)], check=True, capture_output=True)


if __name__ == "__main__":
    unittest.main()
