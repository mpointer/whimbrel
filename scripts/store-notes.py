#!/usr/bin/env python3
"""Phone release notes for Google Play and TestFlight (see store-notes/README.md).

  store-notes.py prepare X.Y.Z             create store-notes/X.Y.Z/ from CHANGELOG.md or the maintenance text
  store-notes.py check [X.Y.Z]             validate the notes of a release (default: VERSION)
  store-notes.py testflight X.Y.Z --build N [--wait MINUTES]
                                           set "What to Test" on an uploaded build, waiting for Apple to process it

testflight needs ASC_KEY_ID and ASC_ISSUER_ID (ASC_KEY_PATH if the key is not in ~/.appstoreconnect/private_keys),
as apps/mobile/ios/scripts/testflight-upload.sh does. Re-runnable: existing notes are replaced. Stdlib and openssl only.
"""
import argparse, base64, json, os, re, shutil, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
from pathlib import Path

ROOT = Path(os.environ.get("STORE_NOTES_ROOT") or Path(__file__).resolve().parent.parent)
NOTES = ROOT / "store-notes"
BUNDLE_ID = "com.mpointer.whimbrel.mobile"
API = os.environ.get("ASC_API_URL", "https://api.appstoreconnect.apple.com")
PLACEHOLDER = "TRANSLATE"
# languages: the listing's in Play Console, and Apple's codes for the iPhone app's own languages.
# limit: Google Play's; Apple documents none for What to Test, so 4000 is only a sanity bound.
STORES = {
    "play": {"languages": ["en-US", "es-ES", "es-419", "fr-FR", "fr-CA"], "limit": 500, "sections": ["Phones"]},
    "testflight": {"languages": ["en-US", "es-ES", "es-MX", "fr-FR", "fr-CA", "de-DE", "pt-BR"], "limit": 4000,
                   "sections": ["Phones", "iPhone"]},
}


def version_arg(value):
    if not re.fullmatch(r"\d+\.\d+\.\d+", value):
        raise argparse.ArgumentTypeError("version must look like 0.9.100")
    return value


def parse(text):
    """-> ({language: note}, [errors])"""
    notes, errs, lang, lines = {}, [], None, []
    for n, line in enumerate(text.splitlines(), 1):
        opening, closing = re.fullmatch(r"<([\w-]+)>\s*", line), re.fullmatch(r"</([\w-]+)>\s*", line)
        if closing:
            if closing[1] != lang:
                errs.append(f"line {n}: </{closing[1]}> closes nothing")
            else:
                notes[lang] = "\n".join(lines).strip()
            lang = None
        elif opening:
            if lang:
                errs.append(f"line {n}: <{lang}> is not closed")
            if opening[1] in notes:
                errs.append(f"line {n}: <{opening[1]}> appears twice")
            lang, lines = opening[1], []
        elif lang:
            lines.append(line)
        elif line.strip():
            errs.append(f"line {n}: text outside a language block")
    if lang:
        errs.append(f"<{lang}> is not closed")
    return notes, errs


def problems(store, path):
    spec = STORES[store]
    if not path.is_file():
        return [f"{path.relative_to(ROOT)} is missing (scripts/store-notes.py prepare writes it)"]
    notes, errs = parse(path.read_text(encoding="utf-8"))
    errs += [f"<{l}> is missing" for l in spec["languages"] if l not in notes]
    errs += [f"<{l}> is not a language of this store's notes" for l in notes if l not in spec["languages"]]
    for lang, note in notes.items():
        if not note:
            errs.append(f"<{lang}> is empty")
        if PLACEHOLDER in note:
            errs.append(f"<{lang}> still says {PLACEHOLDER}")
        if len(note) > spec["limit"]:
            errs.append(f"<{lang}> has {len(note)} characters; the limit is {spec['limit']}")
    return [f"{path.relative_to(ROOT)}: {e}" for e in errs]


def changelog_items(version, sections):
    md = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    release = re.search(rf"^## \[{re.escape(version)}\][^\n]*\n(.*?)(?=^## \[|\Z)", md, re.S | re.M)
    if not release:
        sys.exit(f"error: CHANGELOG.md has no [{version}] section")
    items = []
    for name, body in re.findall(r"^### ([^\n]+?)\s*\n(.*?)(?=^### |\Z)", release[1], re.S | re.M):
        if name in sections:
            items += [" ".join(i.split()).replace("`", "") for i in re.findall(r"^- (.*?)(?=^- |\Z)", body, re.S | re.M)]
    return items


def cmd_prepare(a):
    folder = NOTES / a.version
    folder.mkdir(parents=True, exist_ok=True)
    for store, spec in STORES.items():
        path = folder / f"{store}.txt"
        if path.exists():
            print(f"    {path.relative_to(ROOT)}: already there; kept")
            continue
        items = changelog_items(a.version, spec["sections"])
        if not items:
            shutil.copyfile(NOTES / "maintenance" / f"{store}.txt", path)
            print(f"    {path.relative_to(ROOT)}: the maintenance text (no phone changes in the changelog)")
            continue
        english = "\n".join(f"• {i}" for i in items)
        path.write_text("".join(f"<{l}>\n{english if l == 'en-US' else PLACEHOLDER}\n</{l}>\n" for l in spec["languages"]),
                        encoding="utf-8")
        print(f"    {path.relative_to(ROOT)}: English from the changelog; translate the rest before merging")


def cmd_check(a):
    version = a.version or (ROOT / "VERSION").read_text().strip()
    errs = [e for s in STORES for e in problems(s, NOTES / version / f"{s}.txt") + problems(s, NOTES / "maintenance" / f"{s}.txt")]
    for e in errs:
        print("error:", e, file=sys.stderr)
    if errs:
        sys.exit(1)
    print(f"store notes for {version}: ok")


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def raw_signature(der):
    """openssl's DER ECDSA signature -> the 64-byte r||s a JWT carries."""
    out, i = b"", 2
    for _ in range(2):
        size = der[i + 1]
        out += der[i + 2:i + 2 + size].lstrip(b"\0").rjust(32, b"\0")
        i += 2 + size
    return out


def token():
    key_id, issuer = os.environ.get("ASC_KEY_ID"), os.environ.get("ASC_ISSUER_ID")
    if not key_id or not issuer:
        sys.exit("error: set ASC_KEY_ID and ASC_ISSUER_ID (source ~/.config/whimbrel/release-env.sh)")
    key = os.environ.get("ASC_KEY_PATH") or os.path.expanduser(f"~/.appstoreconnect/private_keys/AuthKey_{key_id}.p8")
    now = int(time.time())
    parts = [{"alg": "ES256", "kid": key_id, "typ": "JWT"},
             {"iss": issuer, "iat": now, "exp": now + 600, "aud": "appstoreconnect-v1"}]
    head = ".".join(b64(json.dumps(p).encode()) for p in parts)
    signed = subprocess.run(["openssl", "dgst", "-sha256", "-sign", key], input=head.encode(), capture_output=True)
    if signed.returncode:
        sys.exit(f"error: openssl could not sign with the API key at {key}")
    return f"{head}.{b64(raw_signature(signed.stdout))}"


def call(method, path, query=None, body=None):
    url = API + path + ("?" + urllib.parse.urlencode(query) if query else "")
    request = urllib.request.Request(url, method=method, data=json.dumps(body).encode() if body else None,
                                     headers={"Authorization": f"Bearer {token()}", "Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def processed_build(version, build, minutes):
    app = call("GET", "/v1/apps", {"filter[bundleId]": BUNDLE_ID})["data"]
    if not app:
        sys.exit(f"error: App Store Connect has no app {BUNDLE_ID}")
    query = {"filter[app]": app[0]["id"], "filter[version]": build, "filter[preReleaseVersion.version]": version}
    deadline = time.monotonic() + minutes * 60
    while True:
        try:
            found = call("GET", "/v1/builds", query)["data"]
        except urllib.error.HTTPError as e:
            if e.code != 429 and e.code < 500:
                raise
            found = []
        except urllib.error.URLError:
            found = []
        state = found[0]["attributes"]["processingState"] if found else "not listed yet"
        if state == "VALID":
            return found[0]["id"]
        if state in ("FAILED", "INVALID"):
            sys.exit(f"error: Apple marked build {build} {state}")
        if time.monotonic() >= deadline:
            sys.exit(f"error: build {build} is still {state} after {minutes:g} minutes")
        time.sleep(float(os.environ.get("ASC_POLL_SECONDS", "30")))


def cmd_testflight(a):
    path = NOTES / a.version / "testflight.txt"
    errs = problems("testflight", path)
    if errs:
        sys.exit("\n".join(f"error: {e}" for e in errs))
    notes, _ = parse(path.read_text(encoding="utf-8"))
    try:
        build = processed_build(a.version, a.build, a.wait)
        existing = {l["attributes"]["locale"]: l["id"]
                    for l in call("GET", f"/v1/builds/{build}/betaBuildLocalizations", {"limit": 50})["data"]}
        for lang, note in notes.items():
            data = {"type": "betaBuildLocalizations", "attributes": {"whatsNew": note}}
            if lang in existing:
                call("PATCH", f"/v1/betaBuildLocalizations/{existing[lang]}", body={"data": {**data, "id": existing[lang]}})
            else:
                data["attributes"]["locale"] = lang
                data["relationships"] = {"build": {"data": {"type": "builds", "id": build}}}
                call("POST", "/v1/betaBuildLocalizations", body={"data": data})
            print(f"    {lang}: set")
    except urllib.error.HTTPError as e:
        sys.exit(f"error: App Store Connect answered {e.code}: {e.read().decode(errors='replace')[:600]}")
    except urllib.error.URLError as e:
        sys.exit(f"error: could not reach App Store Connect: {e.reason}")


ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
sub = ap.add_subparsers(dest="cmd", required=True)
p = sub.add_parser("prepare"); p.add_argument("version", type=version_arg); p.set_defaults(f=cmd_prepare)
p = sub.add_parser("check"); p.add_argument("version", type=version_arg, nargs="?"); p.set_defaults(f=cmd_check)
p = sub.add_parser("testflight"); p.add_argument("version", type=version_arg); p.add_argument("--build", required=True)
p.add_argument("--wait", type=float, default=45); p.set_defaults(f=cmd_testflight)
a = ap.parse_args()
a.f(a)
