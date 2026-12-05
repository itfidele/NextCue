<p align="center">
  <img src="assets/logo.svg" width="88" alt="NextCue logo" />
</p>

<h1 align="center">NextCue</h1>
<p align="center"><strong>A little help, on cue.</strong><br />Hear the question. See the answer. Say it your way.</p>

<p align="center">
  <a href="https://github.com/itfidele/NextCue/actions/workflows/ci.yml"><img src="https://github.com/itfidele/NextCue/actions/workflows/ci.yml/badge.svg" alt="CI status" /></a>
  <a href="https://github.com/itfidele/NextCue/actions/workflows/package.yml"><img src="https://github.com/itfidele/NextCue/actions/workflows/package.yml/badge.svg" alt="Desktop packaging status" /></a>
  <img src="https://img.shields.io/badge/status-early%20preview-7c6cf2" alt="Early preview" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-proprietary-555" alt="Proprietary license" /></a>
</p>

<p align="center">
  <a href="#why-nextcue">Why NextCue</a> ·
  <a href="#see-it-in-action">Screenshots</a> ·
  <a href="#get-started">Get started</a> ·
  <a href="docs/USER_GUIDE.md">User guide</a> ·
  <a href="https://github.com/itfidele/NextCue/issues">Feedback</a>
</p>

NextCue is a native desktop copilot for live interviews, meetings, and learning from videos. It hears both sides of a call, transcribes on your device, notices when the other person asks a question, and starts a suggested answer the moment the question ends. Keep it as a small floating overlay beside your call, or review saved sessions later.

![NextCue live session: a detected interview question, a suggested answer in talking points, and the labelled transcript](docs/screenshots/live.png)

## Why NextCue?

**An answer before you need it.** Voice detection ends a sentence after about half a second of silence. Whisper transcribes it on the GPU in roughly 0.1 s on Apple Silicon. The answer starts streaming right away, as short talking points you can begin saying.

**Knows who is asking.** NextCue listens to the call and your microphone separately. Only the other side's questions trigger answers. If they keep talking after a pause, the answer is replaced with one for the whole question.

**Light enough to leave running.** The interface is native GPU-rendered Rust ([GPUI](https://www.gpui.rs/)), with no embedded browser. Idle, it uses about 54 MB of memory in one process, versus about 100 MB across four processes for the previous web-view version. Closed windows hold no GPU surface at all, and the speech model unloads itself after three idle minutes.

**Your choice of AI.** Run answers locally with Ollama, or use the Claude API, a ChatGPT account, or Claude Code. Transcription always runs on your device.

## Find your workflow

| Workflow | Features |
| --- | --- |
| Live interviews | Their audio and your mic are labelled separately; automatic answers grounded in the resume and job description you provide. |
| Practice | Rehearse aloud; with "My mic only", questions are detected from your microphone. |
| Meetings | Live notes with decisions, action items, and open questions; answers to questions put to you. |
| Browser videos | Live captions, study notes, and timed SRT/WebVTT subtitles. |
| Floating overlay | An always-on-top answer card that never takes keyboard focus from your call. |
| Session library | Searchable saved sessions with Markdown export. |
| Background | Menu bar/tray controls, global shortcuts, and optional meeting hints. |

## See it in action

| Home | Floating overlay |
| --- | --- |
| ![Home with workflow choices, recent sessions, and a ready check](docs/screenshots/home.png) | ![Floating overlay showing the detected question and answer](docs/screenshots/overlay.png) |

![Settings with AI provider choice and listening options](docs/screenshots/settings.png)

Screenshots use sample session data and come from the app's own renderer (`cargo run --features screenshots`).

## Get started

**Early preview:** run NextCue from source. Packaged preview builds appear under [GitHub Releases](https://github.com/itfidele/NextCue/releases) when the author publishes them.

Install [Rust](https://rustup.rs/) (the repo pins Rust 1.100.1, installed automatically by rustup). On macOS 13+ you also need Xcode; on Windows, Visual Studio Build Tools and LLVM. For local answers, install [Ollama](https://ollama.com/):

```sh
ollama pull qwen2.5:3b-instruct
cargo run --release
```

In **Settings → Listening & transcription**, choose **Set up** to download the speech model once: 57 MB for Fast, 181 MB for Accurate, plus a 1 MB voice detector. The first load prepares the GPU for about 20 seconds, once. Then create a session and choose **Start & listen**.

On macOS, hearing the other side of a call needs **Screen & System Audio Recording** permission, and your voice needs **Microphone** permission. On Windows and Linux, route call audio into a loopback or virtual input and choose it under **Their audio**. Headphones avoid echo.

See the [user guide](docs/USER_GUIDE.md) for providers, shortcuts, the overlay, meeting hints, privacy, and limits. Pair the optional [browser companion](browser-extension/README.md) for browser meeting hints.

## Privacy and current limits

- With Ollama selected and Jev off, transcription and answers stay on your computer. Only model downloads use the internet.
- Audio is processed in memory and never saved. Sessions are plain JSON files, one per session; only changed sessions are written. Data from NextCue 0.1 is migrated automatically and the original file is kept.
- API keys and account tokens stay in the OS credential store. Connected providers receive questions and session context under their own terms.
- A visible NextCue window can appear in a screen share; hide it with Cmd/Ctrl+Shift+H or share a single window. The 0.1 options for Windows capture exclusion and click-through overlays were not carried over.
- Answers can contain errors. PDF/DOCX import, screen/coding-image analysis, and verified active-call detection are not included.
- macOS is the development platform. Windows and Linux build in CI, but their audio, tray, and shortcuts still need hands-on verification. Commercial distribution with ChatGPT subscription sign-in requires provider approval; this project's license does not grant it.

## Development and packaging

```sh
cargo test
cargo clippy --all-targets
```

Package on the target operating system with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager):

```sh
cargo install cargo-packager --locked
cargo build --release
cargo packager --release --formats app     # macOS (.app); dmg also supported
# Windows: --formats nsis    Linux: --formats appimage,deb
```

### GitHub CI/CD

- **Pull requests and pushes to `main`/`master`:** version check, browser-companion tests, and Rust tests and lints on macOS, Windows, and Linux.
- **Package desktop:** builds macOS (Apple Silicon and Intel) DMGs, a Windows NSIS installer, and Linux AppImage/deb packages with cargo-packager, then publishes a prerelease for a new version.

See the [release guide](docs/RELEASING.md) for versioning, triggers, artifacts, and signing.

## Follow along and share feedback

If NextCue interests you, **star the repository** to bookmark it and **watch releases** for updates. Have a workflow you would like it to support? [Open a feature request](https://github.com/itfidele/NextCue/issues/new). For a bug, include your operating system, app version, and steps to reproduce; remove private transcript or account information.

NextCue is created by **Fidele Kirezi Cyisa**. Feedback is welcome; reuse of the source requires permission under the license below.

## Ownership and license

Copyright © 2026 **Fidele Kirezi Cyisa**. All rights reserved.

NextCue's original code, documentation, and assets are proprietary under the [LICENSE](LICENSE). Use, modification, redistribution, and commercial reuse require the author's written permission, except where applicable law permits otherwise. This is not an open-source license. Third-party components retain their own licenses and terms.

This notice reserves rights; it does not transfer third-party ownership or replace contributor agreements. Open-source licenses also preserve copyright ownership, but grant reuse rights. See [reserved rights explained](https://choosealicense.com/no-permission/) and the [U.S. Copyright Office ownership overview](https://www.copyright.gov/what-is-copyright/).
