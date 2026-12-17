# kestrel-updates-worker

Serves the auto-update manifests and release files straight out of an R2 bucket — no
database, no KV. Mac: `/version.json` and `/Whimbrel-<version>.zip`, written by
`apps/macos/scripts/release-publish.sh`. Windows: `/windows/latest.json` (Tauri updater
format) and `/windows/Whimbrel_<version>_x64-setup.exe` (and `_arm64-setup.exe` for Windows on Arm), written by
`.github/workflows/release-windows.yml`. Writers use `wrangler r2 object put`; this
Worker only ever reads.

## Deploy

```bash
npm install
npx wrangler deploy
```

## Test

```bash
npm test
```

## Model defaults

`models/defaults.json` holds the default AI model per hosted provider. Every app reads it daily from `https://updates.whimbrelapp.com/models/defaults.json`, and core's built-in table is the fallback when it can't be fetched. `previous` lists every default the file has ever named for that provider; when the default changes, add the old one there, so a stored copy of it is treated as never chosen and moves to the new default. `family` must be a hyphen-separated part of model ids, and `version` must be 1. Publishing it is a live change, so it needs Mike's OK each time:

    npx wrangler r2 object put kestrel-updates/models/defaults.json --file models/defaults.json --content-type application/json --remote

The route ships with a Worker deploy (`npm run deploy`), which also needs Mike's OK.

## Hosted model files

`models/files/*.onnx` are model files we serve ourselves instead of from upstream, so an upstream re-upload can't break new installs (the apps check each file's SHA-256, pinned in `core/api/src/models.rs`). The first is the speaker embedding model: sherpa-onnx replaced its copy on 2026-12-07 with one whose voice embeddings differ, and voice prints sync between devices. Uploading one is a live change, so it needs Mike's OK, and the file's hash must match its pin:

    shasum -a 256 wespeaker_en_voxceleb_resnet34_LM.onnx   # e9848563…c39012
    npx wrangler r2 object put kestrel-updates/models/files/wespeaker_en_voxceleb_resnet34_LM.onnx --file wespeaker_en_voxceleb_resnet34_LM.onnx --content-type application/octet-stream --remote

The weekly `model-files-check` workflow downloads every pinned file, ours and the upstream ones we watch, and opens an issue when one no longer matches.
