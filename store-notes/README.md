# Store notes

Release notes for the phone apps, one folder per release: `<version>/play.txt` (Google Play) and
`<version>/testflight.txt` (TestFlight, "What to Test"). Each language is a block:

```
<en-US>
What changed, in plain words.
</en-US>
```

- `apps/macos/scripts/release-prepare.sh X` creates the folder. With no `Phones` item in the release's
  changelog (`Phones` or `iPhone` for TestFlight), it copies the text in `maintenance/`. Otherwise it fills in the English
  from those items and leaves `TRANSLATE` in the other languages.
- Translate and shorten in the release PR. CI (`scripts/store-notes.py check`) fails while the folder for `VERSION`
  is missing, a language is missing, a block still says `TRANSLATE`, or a block is too long (500 characters on Google Play).
- `scripts/release-phones.sh` puts the Google Play file on the Desktop beside the bundle, to paste in Play Console,
  and sets the TestFlight notes on the build once Apple has processed it.
