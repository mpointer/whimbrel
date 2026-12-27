# Whimbrel

**Open source meeting notes for Mac and Windows, with no bot in the call.**

Whimbrel records your meetings on your own computer, transcribes them on-device with Whisper, and writes the notes, decisions and action items afterward. It works with Zoom, Teams, Google Meet, Slack huddles and in-person conversations. No bot joins the call.

Licensed under [Apache 2.0](LICENSE). Every feature in the app is free. Website: [whimbrelapp.com](https://whimbrelapp.com).

If Whimbrel is useful to you, a star on this repository helps other people find it.

## Install

| Platform | Requirements | Get it |
|---|---|---|
| macOS | macOS 14 or later, Apple silicon | [Download for Mac](https://whimbrelapp.com/download/mac/) (signed and notarized, no registration), or `brew install --cask futuremeanswered/whimbrel/whimbrel` |
| Windows | Windows 11, x64 or Arm | [Download for Windows](https://whimbrelapp.com/download/windows/) (early access, no registration) |
| Linux | | Coming soon |
| Android (beta) | companion app | APK on the [Releases page](https://github.com/mpointer/whimbrel/releases) |
| iPhone (beta) | companion app | [Ask to join](https://whimbrelapp.com/mobile-beta/) |

You can also build from source: see [Building from source](#building-from-source).

## What it does

- **Meeting notes without a bot.** Captures system audio and your microphone, started by a calendar entry or by detecting meeting audio.
- **Transcription on your computer.** A Whisper model runs locally; the audio does not have to leave your machine.
- **Your choice of model for notes and chat.** Run a local model through [Ollama](https://ollama.com), or use your own Anthropic, OpenAI, Google Gemini or OpenRouter key. If you choose the optional Whimbrel AI credit instead, requests pass through Whimbrel's server to Anthropic.
- **Memory of your screen, as text.** Reads the text of the active window through the operating system's accessibility interfaces (no screenshots, no video) and builds a searchable timeline. Ask questions and get answers with citations.
- **Routines that ask first.** Scheduled daily briefs and drafts for email and calendar through Gmail, Google Calendar and Outlook 365 connectors. Nothing is sent until you approve it.
- **End-to-end encrypted sync** between your computers and phone. Run your own relay for no device limit ([self-hosting guide](docs/self-hosting.md)), or use the hosted one.
- **A local MCP server** so other AI tools you use can read your memory, if you turn it on.
- **No analytics or tracking.** The app's update check sends a random identifier that changes every week, the platform and the app version, so installs can be counted. Nothing else leaves your computer unless you turn on sync, a connector or a hosted AI model ([privacy](https://whimbrelapp.com/privacy/)).

## How it compares

Whimbrel covers bot-free meeting capture (like [Granola](https://granola.ai)) and a searchable memory of your work (like [Littlebird](https://littlebird.ai)) in one app. Side-by-side comparisons, including other open-source and local AI apps: [whimbrelapp.com/compare](https://whimbrelapp.com/compare/).

## Status and license

Early access, version 0.9.x. The app is free; an optional paid Plus plan ($15/month) covers hosted sync on unlimited devices and AI included. Apache 2.0, see [LICENSE](LICENSE) and [NOTICE](NOTICE). Contributions: [CONTRIBUTING.md](CONTRIBUTING.md). Questions and bug reports: [Discord](https://discord.gg/fetZZA8Ax) or hello@whimbrelapp.com.

The roadmap's per-milestone notes in [docs/05-roadmap.md](docs/05-roadmap.md) were written as the work happened and some status lines lag the tree; the platform table below is current.

Not built yet: computer-use automation (roadmap M2.3), connectors beyond Outlook 365, Gmail and Google Calendar.

## Platform strategy

| Phase | Target | Status |
|-------|--------|--------|
| 1 | macOS desktop (capture, meetings, memory, chat) | Shipped: signed, notarized builds with verified auto-update |
| 2 | Routines, MCP suite, multi-device sync | Shipped: routines, three connectors, E2E-encrypted sync via the relay in `server/`. Agentic automation (M2.3) not started |
| 3 | Windows desktop client | Shipped: Tauri shell, NSIS installer, signed updater ([12](docs/12-windows-app-design.md)) |
| 4 | iOS and Android companion apps | Beta: iPhone through TestFlight, Android APK on the releases page ([15](docs/15-mobile-app-design.md)) |

## Documentation

| Doc | Contents |
|-----|----------|
| [01 – Product Vision](docs/01-product-vision.md) | Problem, personas, competitive landscape, differentiation |
| [02 – Functional Requirements](docs/02-functional-requirements.md) | Numbered, testable requirements by subsystem |
| [03 – Non-Functional Requirements](docs/03-non-functional-requirements.md) | Privacy, performance, security, compliance |
| [04 – Architecture](docs/04-architecture.md) | Component design: Swift shell + Rust core, data model, LLM strategy |
| [05 – Roadmap](docs/05-roadmap.md) | Phased milestones with acceptance criteria |
| [06 – Risks & Open Questions](docs/06-risks-open-questions.md) | Legal, platform, and product risks |
| [07 – Sync & Web Viewer](docs/07-sync-and-web-viewer.md) | Superseded design — shipped sync uses Cloudflare Worker + per-account Turso (see 04/05) |
| [08 – Littlebird Parity & Beyond](docs/08-littlebird-parity-spec.md) | Phased requirements to match, then surpass, Littlebird's feature set |
| [12 – Windows Desktop Client](docs/12-windows-app-design.md) | Phase 3 design: Tauri/Rust shell, UIA + WASAPI capture layer, the core consolidation it depends on |
| [15 – Mobile App Design](docs/15-mobile-app-design.md) | Phone app vs. Littlebird's and Granola's: brief, ask, approve, record; phone as a sync peer, push, approvals, milestones |
| [16 – Open Source and What People Pay For](docs/16-open-core-commercial-model.md) | The commercial model: everything local is free; Cloud and Team are the paid lines; decisions of 2026-10-29 |
| [Self-hosting](docs/self-hosting.md) | Running the sync relay and the update feed under your own Cloudflare, Turso and Google accounts |

The design plans and specs these documents refer to (`docs/superpowers/`) stay in the
private development repository; a link into that folder points at an internal document.
So do the internal pricing, competitive and roadmap analyses (documents 14, 17 and 18),
the agent briefs drawn from them, the CI runner setup and the translation review sheets; `scripts/public-exclude.txt` lists everything that is
left out.

## Development and this repository

Development happens in a private repository that runs the project's signing and
self-hosted CI. This repository is published from it at each release
(`scripts/publish-public.sh`): one commit per release with the whole tree except the
design history, tagged with the version. Pull requests here are welcome and are applied
in the private repository, then arrive with the next release.

## Repository layout

```
apps/macos/    SwiftUI shell + native capture services (ScreenCaptureKit, EventKit, Accessibility)
apps/windows/  Tauri v2 shell + Rust capture services (UIA, WASAPI)
apps/mobile/   iOS and Android companion apps
core/          Shared Rust core: ingestion, memory, agent runtime, MCP host, routines, sync
server/        Sync relay (Cloudflare Worker); server-updates/ serves the update feed
website/       Marketing site + lead capture (Cloudflare Worker, static pages, D1)
docs/          Requirements and architecture documents
```

## Building from source

Every component builds without signing credentials or the hosted services; sync and auto-update are simply unavailable until configured.

- **Rust core:** `cd core && cargo build`. Needs CMake (whisper.cpp builds from source) and network access on the first build (sherpa-onnx downloads a prebuilt ONNX Runtime). Tests: [core/README.md](core/README.md).
- **macOS app:** Xcode 15+, open `apps/macos/Whimbrel.xcodeproj` and run. A free Apple ID is enough for a Debug build; the whisper model is fetched separately. Details, permission prompts and the TCC caveat for unsigned builds: [apps/macos/README.md](apps/macos/README.md).
- **Windows app:** Node, Rust (MSVC) and VS Build Tools, then `npm run tauri dev` in `apps/windows`. Details: [apps/windows/README.md](apps/windows/README.md).
- **Connectors:** `npm ci` in each `mcp-servers/*` directory.
- **Relay and update feed:** [docs/self-hosting.md](docs/self-hosting.md).

## Community

Questions, ideas and bug reports: join the [Whimbrel Discord](https://discord.gg/fetZZA8Ax), or write to hello@whimbrelapp.com.

Using Whimbrel? A like or a short review on [AlternativeTo](https://alternativeto.net/software/whimbrel/) helps other people find it.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE). Contributions: [CONTRIBUTING.md](CONTRIBUTING.md).
