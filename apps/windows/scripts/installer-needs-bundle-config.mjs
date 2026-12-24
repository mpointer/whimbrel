// tauri.conf.json's `beforeBundleCommand`: stops an installer built without the bundle config, which would ship with no
// Gmail or Calendar connectors, Node, MCP server or local AI (issue 1399). The bundle configs
// (tauri.bundle.conf.json, tauri.bundle.arm64.conf.json) set the command to null, so a complete build never runs this.
// Tauri runs it only when it makes an installer: `tauri dev` and `tauri build --no-bundle` don't.
console.error(`
This installer would have no Gmail or Calendar connectors, so the build stopped before making it.

To build an installer, from apps\\windows:
  .\\scripts\\prepare-sidecar.ps1 -ForBundle
  .\\scripts\\prepare-bundle-resources.ps1
  npx tauri build --config src-tauri/tauri.bundle.conf.json

Already passed --config? PowerShell 7 can drop it after "npm run tauri build --". Use npx as above.
For the exe without an installer: npx tauri build --no-bundle
`);
process.exit(1);
