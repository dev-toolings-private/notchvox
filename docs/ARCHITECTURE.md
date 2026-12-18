# Architecture

Windows app only. The voice server lives in its own private repository, [dev-toolings-private/murmure-voice](https://github.com/dev-toolings-private/murmure-voice).

## A dictation

1. Press **Ctrl + Shift + Space**: the microphone opens, `context.rs` reads the focused app, and 16 kHz mono PCM16 goes to the server over a WebSocket. Hold the shortcut while speaking, or tap it and tap it again to finish.
2. While the user speaks, the server sends back a live preview.
3. At the end, the recording goes on until 250 ms of silence (0.4 to 1.2 s): the last word is often still on its way. Then the server transcribes the whole clip again and its LLM cleans the text up.
4. The app applies snippets and `heard -> written` replacements, pastes with Ctrl+V, then restores the previous clipboard text.

If the connection drops, the recording is sent again in full. If the server is away, the island says so at once. A server whose speech model did not load is refused: its stand-in would make words up.

A question (Ctrl + Alt + M, the microphone button, or the dictation shortcut while writing in the island) takes the same path without cleanup or context, then goes to Claude. When the server is away it falls back to Windows' online recognizer.

The app uses `GET /health`, `PUT /v1/dictionary` and the WebSocket `/v1/transcribe/ws`. The server listens on its own loopback, port 8765, reached through an SSH tunnel.

## App context

At key-down the app reads, on its own thread, the focused app's exe name, its window title and the text around the caret (1200 characters before, 300 after) through UI Automation. It travels in the WebSocket `end` message (a multipart POST may carry it too). The server puts it in a `<contexte>` block just before `<transcript>`, so the static prompt prefix stays cacheable. The prompt allows two uses only: spelling misheard names like the document does, and joining a sentence already started.

| Rule | Where |
|---|---|
| Password fields: never read | app |
| `context_exclude` apps (password managers, terminals): app name only | app |
| Strings that look like tokens: replaced by `…` | app |
| Reads stop at the edges of the focused field (Chromium ranges cover the whole page) | app |
| Cloud LLM, fallback included: app name only, unless `llm.context_to_cloud: true` | server |
| Never logged (`ctx=none/app/text` only), never stored | both |

"Local" means `openai_compat` with a loopback or private-network `base_url`. `skip_if_clean` still skips the LLM, except when a name in the context looks like a word the ASR spelled differently (« Cloé » / « Chloé »).

Switches: `context_app` and `context_text` in `config.toml`. A file that cannot be read turns both off.

Limits: only the focused field is read, not the messages above a chat box. An app that has not published its accessibility tree yet gives its name only. The gain in cleanup quality has not been benchmarked.

## The app

| File | Role |
|---|---|
| `island.rs` | the floating bar and its states |
| `voice.rs` | one recording: microphone → server → paste or question |
| `audio.rs` | microphone, level meter, resampling |
| `context.rs` | focused app and text around the caret |
| `paste.rs`, `polish.rs` | Ctrl+V; snippets and dictionary |
| `speech.rs` | Windows recognizer, fallback for questions |
| `agent.rs` | questions to Claude, through the installed Claude Code (web search only) |

- A shortcut that another program owns is replaced by the next one on the list; the bar shows the real ones.
- The microphone closes as soon as a recording ends. While a Bluetooth headset has its microphone on, Windows plays everything in it at phone quality; opening it takes 1 to 3 s (measured on AirPods Pro, at 8 kHz), and what is said meanwhile is lost.
- A USB microphone has neither problem. `audio::choose` prefers it to a wireless headset, looks again at every recording, and respects a choice made in the bar or in Windows.
- `make debug` keeps the last recording in `%TEMP%\murmure-dernier-son.wav`, to hear what the microphone really sends. Otherwise no sound is written to disk.
- A lock file keeps a second copy from starting: both would paste.
- `SendInput` cannot type into a window running as administrator. Windows does not report it: nothing is pasted there.
