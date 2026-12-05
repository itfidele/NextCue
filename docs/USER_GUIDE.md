# NextCue user guide

NextCue is a native desktop assistant for live interviews, practice, meetings, and video notes or subtitles. It listens to both sides of a conversation, transcribes speech on your device, notices when the other person has asked a question, and starts a suggested answer the moment the question ends.

The interface is drawn by [GPUI](https://www.gpui.rs/) (the GPU-accelerated Rust UI behind the Zed editor) with [GPUI Kit](https://gpui-kit.com) components. There is no embedded web browser: the app uses about 120 MB of memory with its window open, and nothing at all for windows while it sits in the tray.

## How a live answer happens

1. **Listen.** NextCue captures the other side of the call (Mac system audio, or a loopback input on Windows/Linux) and your microphone at the same time, labelled *Interviewer* (or *Others*) and *You*.
2. **Detect speech.** Silero voice-activity detection examines audio in 32 ms frames. A sentence ends after about half a second of silence, instead of a fixed volume threshold that mistakes noise for speech.
3. **Transcribe.** Whisper runs on the Apple GPU through Metal (CPU elsewhere). A sentence takes roughly 0.1 s to transcribe on Apple Silicon. Live captions appear while people are still talking.
4. **Detect the question.** Only the other side's speech triggers answers. A lead-in ("I see you were at Shopify.") becomes context for the question that follows. If the interviewer keeps talking after a pause, the answer in progress is cancelled and replaced by one for the whole question.
5. **Answer.** The answer streams into the main window and the floating overlay. The first lines are short talking points you can start saying immediately. Each answer records how long the first word took.

## Install and run from source

Requirements:

- [Rust](https://rustup.rs/). The repository pins Rust 1.100.1 in `rust-toolchain.toml`; rustup installs it automatically.
- macOS 13 or newer with Xcode (for Metal). Windows needs Visual Studio Build Tools and LLVM (`libclang`). Linux needs the packages listed in `.github/actions/setup-desktop/action.yml`.
- For local answers, [Ollama](https://ollama.com/) and a model:

```sh
ollama pull qwen2.5:3b-instruct
cargo run --release
```

In **Settings → Listening & transcription**, choose **Set up**. NextCue downloads the speech model you picked once and verifies its SHA-256 digest. It also downloads the 1 MB Silero voice detector. The first load compiles GPU shaders (about 20 seconds, once); after that the model loads in well under a second.

| Speech model | English | Other languages |
| --- | --- | --- |
| Fast (default) | Whisper Base English, 5-bit, 57 MB | Whisper Base multilingual, 5-bit, 57 MB |
| Accurate | Whisper Small English, 5-bit, 181 MB | Whisper Small multilingual, 5-bit, 181 MB |

Installs from NextCue 0.1 keep working on their 148 MB model until you choose **Upgrade**.

## Choose your AI

**Settings → Your AI** offers four providers:

- **Ollama (local, default).** Answers never leave the computer. NextCue loads the model as soon as you open a session and keeps it loaded for 30 minutes. It uses a fixed 8K context so Ollama never reloads between questions. A 3–4B model such as `qwen2.5:3b-instruct` gives the fastest first word and needs about 2 GB of memory. Larger models remain selectable.
- **Claude API (fastest cloud option).** Paste an Anthropic API key (stored in the OS keychain). Answers stream directly from the Messages API, Claude Haiku 5.5 by default. The session background is marked for prompt caching, so a long resume is not reprocessed for each question.
- **ChatGPT account.** Sign in through OpenAI in your browser and enable plan usage. NextCue requests the least reasoning effort each model supports so the first word arrives quickly. Plan terms and usage limits apply. OpenAI allows this sign-in flow for local personal projects; a paid or hosted offering needs [OpenAI approval](https://developers.openai.com/cookbook/articles/sign-in-with-chatgpt).
- **Claude account (Claude Code).** Uses your installed, signed-in [Claude Code](https://code.claude.com/docs/en/setup) CLI with tools disabled. Each answer starts that program, so the Claude API option is faster.

**Jev context hints** (optional, TypeSafe API key) now run *alongside* each answer rather than before it, so they never delay the first word.

## Sessions

Pick **Live interview**, **Practice**, **Meeting**, or **Video** on Home. Add a title, company, role, and background (paste a resume or job description, or import a `.txt`, `.md`, or `.json` file). Answers only use personal facts you provide. Choose **Start & listen** to begin immediately.

On the live screen:

- **Start listening / Stop** (⌘L / Ctrl+L) controls capture. Level meters show which side is speaking.
- **Auto-answer** suggests an answer whenever the other side asks something. Type a question and press Enter, or press Enter in an empty box to answer the last thing they said.
- Browse earlier answers, copy one, or **Answer again**.
- **Notes** (Meeting and Video) refresh about once a minute while new speech arrives.
- **Background** lets you edit the session context mid-call; it applies to the next answer.
- **Export** saves Markdown; Video sessions also export SRT and WebVTT subtitles.

**Listen to** in Settings chooses **Both sides** (default), **Their audio** only, or **My mic** only. With My mic only (for example, practicing with someone in the room), questions are detected from your microphone. Use headphones when listening to both sides. NextCue drops microphone speech that overlaps the other side, which removes most speaker echo, but headphones are more reliable.

On macOS, their audio comes from ScreenCaptureKit and needs **Screen & System Audio Recording** permission. The microphone needs **Microphone** permission. On Windows and Linux, route the call into a loopback or virtual input (for example VB-Cable or a PulseAudio monitor) and choose it under **Their audio**. If none is set, NextCue listens to your microphone and tells you why.

## Floating overlay

Open it from the rail, the live screen, or the answer shortcut (**Cmd/Ctrl+Shift+Space**). It is a compact card that stays above other windows, never takes keyboard focus from your call, and shows the detected question, the streaming answer, and live captions. Drag its header to move it; it has its own listen button.

## Background, tray, and shortcuts

With **Keep running in the menu bar** on, closing the window keeps NextCue in the tray (macOS and Windows). Closed windows hold no GPU surface. The tray offers Show/Hide, Start listening, Take meeting notes, Answer questions, Pause, Settings, and Quit. Linux has no tray in this version, so closing the window quits.

Shortcuts (editable in Settings): **Cmd/Ctrl+Shift+Space** toggles the overlay, **Cmd/Ctrl+Shift+H** hides or shows NextCue (always available as a recovery shortcut), and **Cmd/Ctrl+Shift+M** runs the meeting action. In the app: ⌘N new interview, ⌘, Settings, ⌘L listen, ⌘W close the window, ⌘Q quit.

**Meeting hints** (off by default) notice Zoom or Teams starting, or a meeting page opening through the optional [browser companion](../browser-extension/README.md). They never start audio unless you choose an action under **When a meeting starts**. Hints show presence; they do not confirm that a call is active.

## Privacy

- With Ollama selected and Jev off, transcription and answers stay on your computer. Model downloads are the only network access.
- Audio is processed in memory and never saved.
- Sessions are plain JSON files: one per session under `sessions/`, plus `settings.json`, in your data folder (Settings → Appearance & privacy → Open folder). Only changed sessions are written, at most once a second. Data from NextCue 0.1 (`state.json`) is migrated on first launch and kept as `state.json.migrated`.
- API keys and account tokens live in the OS credential store, never in settings files.
- Connected providers (Claude API, ChatGPT, Claude Code, Jev) receive the question, recent transcript, and session background under their own terms.

## Changes from 0.1 and current limits

- The 0.1 options to exclude the overlay from screen capture (Windows only, best effort) and to let clicks pass through it were not carried over. A visible NextCue window can appear in a screen share; hide it (Cmd/Ctrl+Shift+H) or share a single application window.
- PDF/DOCX import, screen or coding-question image analysis, and verified active-call detection are not included.
- Windows and Linux builds compile in CI but still need hands-on verification of audio, tray, and shortcuts.
- Answers can be wrong. Review them and speak from your own experience.

## Development

```sh
cargo test                       # unit tests (no network, no models)
cargo clippy --all-targets
NEXTCUE_DATA_DIR=/tmp/nextcue cargo run   # run against a scratch data folder
```

Opt-in integration tests use real models:

```sh
# Silero + Whisper (Metal) on a 16 kHz mono recording
NEXTCUE_TEST_MODELS=/path/to/models NEXTCUE_TEST_WAV=/path/to/speech.wav \
  cargo test --lib real_offline_pipeline -- --ignored --nocapture
# Ollama streaming and cancellation (uses smollm2:135m by default)
cargo test --lib real_ollama -- --ignored
```

`cargo run --features screenshots` with `NEXTCUE_SCREENSHOT_DIR=/tmp/shots` renders every screen to PNG with the real GPU renderer and quits. Add `NEXTCUE_TOUR_ASK="question"` to also capture a streamed answer and print its first-word time.

References: [GPUI](https://www.gpui.rs/), [GPUI Kit](https://gpui-kit.com), [whisper-rs](https://docs.rs/whisper-rs/0.15.1/whisper_rs/), [Silero VAD](https://github.com/snakers4/silero-vad), [Ollama API](https://docs.ollama.com/api/chat), [Anthropic Messages API](https://docs.anthropic.com/en/api/messages), [ScreenCaptureKit bindings](https://docs.rs/screencapturekit/11.0.0/screencapturekit/), [WebVTT](https://www.w3.org/TR/webvtt1/).
