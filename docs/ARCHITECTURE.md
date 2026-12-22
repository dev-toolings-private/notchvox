# Architecture

Windows app only. The voice server, `notchvox-voice` (Parakeet for speech, Gemma for cleanup), is a separate program, not published yet; the routes the app uses are listed under « Who transcribes ».

## A dictation

1. Press **Ctrl + Shift + Space**: the microphone opens, `context.rs` reads the focused app, and 16 kHz mono PCM16 goes to the server over a WebSocket. Hold the shortcut while speaking, or tap it and tap it again to finish.
2. While the user speaks, the server sends back a live preview.
3. At the end, the recording goes on until 250 ms of silence (0.4 to 1.2 s): the last word is often still on its way. Then the server transcribes the whole clip again and its LLM cleans the text up.
4. The app applies snippets and `heard -> written` replacements, pastes with Ctrl+V, then restores the previous clipboard text.

If the connection drops, the recording is sent again in full. If the server is away, the island says so at once. A server whose speech model did not load is refused: its stand-in would make words up.

A question (Ctrl + Alt + M, the microphone button, or the dictation shortcut while the conversation is in front) takes the same path without cleanup or context, then goes to an assistant. When the server is away it falls back to Windows' online recognizer.

## A task prepared for an agent

Ctrl + Alt + P records like a question; the words then go to `brief.rs` instead of the conversation. The aim is to keep the search for files out of the agent's own context.

```mermaid
sequenceDiagram
    actor User
    participant Island as island.rs
    participant Place as place.rs
    participant Scout as tools.rs (scout)
    participant For as brief_for.rs
    participant Page as brief_page.rs
    User->>Island: Ctrl + Alt + P, then speaks
    Island->>Place: folders(window, agent)
    Place-->>Island: one sure folder, or several
    Island->>Page: the words, once transcribed
    opt no sure folder
        User->>Page: chooses the folder
    end
    Island->>Scout: task, folder
    Scout-->>For: the facts (Claude Code, read-only)
    For-->>Page: the prompt, written for one model
    opt another model
        User->>Page: chooses it
        Page->>For: the same facts, no new search
        For-->>Page: its prompt
    end
    User->>Page: reads, corrects, clicks « Coller »
    Page->>Island: hand_over_brief
    Island->>User: written in the agent, not sent
```

- `place::folders` starts at key-down, on the window the user was in. In a terminal it takes the tab in sight, and the Claude Code below it: each one writes its process and its folder in `~/.claude/sessions/<pid>.json`. That format is not documented: without it, the user chooses. In Orca, the folder comes from `worktreePath`, for agents of this PC only. One folder in sight is searched at once; with none or several, the page lists those where an agent runs.
- `place::is_a_project` refuses a drive, the personal folder and what is above it.
- `tools::scout` starts Claude Code with `Read`, `Grep` and `Glob` alone. `--restricted` keeps them inside the folder, and `SECRETS` are denied to all three: checked on 2026-12-21 with 2.1.353, where without that list a plain `Grep` showed the content of a `.env`. A version that does not know `--restricted` is refused. `scout_for_real` (ignored) checks it again.
- It has no web on purpose: whoever reads the files of the user must not be able to send them elsewhere.
- `Brief::number` changes with each search: the answer of one that was stopped or replaced is dropped.
- The prompt goes to whoever the user was with when speaking (`Recipient`), not to the app in front when it is ready.
- The scout brings facts (`Goal`, `Where`, `Limits`, `Check`, `Command`, `Open`, `New look`); `brief_for::READERS` holds what differs between models, with its sources. Claude gets tags, GPT the four parts of the Codex guide; the sentences come from the guide of each model. OpenAI has none for Terra and Luna: theirs is deduced from the tasks it recommends them for. Read the guides again when a new version comes out.
- Tried on 2026-12-21 on a tiny project with one question left open: Opus 5.6, Sonnet 5.6, Sol 6.2 and Astra 6.3 decided and said so, Fable 5.2 went on and asked, Terra 6.1 and Luna 6 asked before touching a file.
- The agent in front decides the family (`Folders::agent`); `brief_for` in `config.toml` remembers one model for each.
- English is asked for right after the request, not in `brief_prompt.txt`: there, 2 answers in 13 came back in French, against none in 10.
- `brief_prompt.txt` asks for no limit but those that were said: the first version invented some.

## An update

`update.rs` keeps one state for the whole app; the bar and the window draw it.

- `Island::tick` asks for the latest release at the start, then every 24 hours, and an hour after a failure, which stays silent. Only an installed Notchvox does: one with `install.ps1` beside it. A build from the sources is never replaced. « Check now » in the settings asks at once, even with the daily check turned off.
- A click downloads the archive, compares its SHA-256 with the one GitHub gives, and unpacks it with Windows' `tar.exe` in the temporary folder.
- Then Notchvox waits: for a recording, an answer, a question half written, a prepared prompt. The button says « Restart » meanwhile, and a click on it does not wait.
- `REPLACE` runs once Notchvox has quit and calls the `install.ps1` of the new version, so an old Notchvox does not need to know what a new one installs. The shortcut and the entry that starts with Windows are kept out of its reach. If it fails, what is installed starts again.
- The program that starts reads `NOTCHVOX_UPDATED` to say whether the update worked.

## Who transcribes

`voice.rs` takes one of two ways, chosen in the bar (`provider` in `config.toml`):

- **A cloud provider** (`cloud.rs`), by default as soon as one has a key. The whole clip is sent at the end, so there is no live preview; then the provider's chat model cleans the text up, only when it needs it. The spoken language is stated, which Parakeet does not allow.
- **Our server**, otherwise. It also takes over when the provider fails, if it is up; the user is told.

`PROVIDERS` holds everything that differs between providers. Keys come from `.env` in the folder Notchvox is started from, else from the Windows Credential Manager (`keys.rs`). The cleanup prompt for French, `src/prompt_fr.txt`, is a copy of the server's: change both. Any other spoken language, or none stated, gets `src/prompt_en.txt`, which follows the conventions of the transcript's own language (`cloud::cleanup`).

Mistral's newer Transcribe 3 is not used on purpose: it is a preview, and their terms allow training on what preview models receive (read on 2026-12-18).

With our server, the app uses `GET /health`, `PUT /v1/dictionary` and the WebSocket `/v1/transcribe/ws`. Its `start` message names the language spoken (`language` in `config.toml`): the server picks its cleanup prompt by it, French or the one for every other language. The server listens on its own loopback, port 8765, reached through an SSH tunnel.

## App context

At key-down the app reads, on its own thread, the focused app's exe name, its window title and the text around the caret (1200 characters before, 300 after) through UI Automation. It travels in the WebSocket `end` message (a multipart POST may carry it too). The server puts it in a `<contexte>` block just before `<transcript>`, so the static prompt prefix stays cacheable. The prompt allows two uses only: spelling misheard names like the document does, and joining a sentence already started.

| Rule | Where |
|---|---|
| Password fields: never read | app |
| `context_exclude` apps (password managers, terminals): app name only | app |
| Strings that look like tokens: replaced by `…` | app |
| Reads stop at the edges of the focused field (Chromium ranges cover the whole page) | app |
| Cloud provider: app name only | app |
| Our server with a cloud LLM: app name only, unless `VOICE_LLM__CONTEXT_TO_CLOUD=true` | server |
| Never logged (`ctx=none/app/text` only), never stored | both |

"Local" means `openai_compat` with a loopback or private-network `base_url`. `skip_if_clean` still skips the LLM, except when a name in the context looks like a word the ASR spelled differently (« Cloé » / « Chloé »).

Switches: `context_app` and `context_text` in `config.toml`. A file that cannot be read turns both off.

Limits: only the focused field is read, not the messages above a chat box. An app that has not published its accessibility tree yet gives its name only. The gain in cleanup quality has not been benchmarked.

## The app

| File | Role |
|---|---|
| `island.rs` | the bar and its states: at rest, open, its menu, listening, transcribing, a message |
| `tray.rs` | the icon by the clock and its menu |
| `window.rs`, `chat.rs`, `journal.rs` | the conversation panel (settings, diagnostic); its conversations page; the messages and timings it shows |
| `answer.rs` | what an answer looks like: text, code, and drawings |
| `viewer.rs` | a drawing on its own, in a larger window |
| `history.rs` | the conversations, in SQLite, and what is being asked right now |
| `places.rs` | where the bar and the window were left |
| `cue.rs` | the sound that says the microphone listens, made in memory |
| `crash.rs` | a panic on any thread is written to `crash.log` before the program stops |
| `startup.rs` | starting with Windows, in the `Run` key that Task Manager also shows |
| `voice.rs` | one recording: microphone → provider or server → paste or question |
| `cloud.rs`, `keys.rs` | the cloud providers; their API keys |
| `audio.rs` | microphone, level meter, resampling |
| `context.rs` | focused app and text around the caret |
| `paste.rs`, `polish.rs` | Ctrl+V and Enter; snippets, dictionary, « envoie » at the end |
| `place.rs` | what the window in front is: an app, a bare terminal, a terminal with an agent |
| `orca.rs` | the agents running in Orca, and writing straight to them |
| `speech.rs` | Windows recognizer, fallback for questions |
| `mouse.rs` | the mouse button that dictates |
| `i18n.rs`, `locales/*.toml` | every text of the app, one file per language |
| `agent.rs` | who answers the questions, with which model; the conversation |
| `brief.rs`, `brief_for.rs`, `brief_page.rs` | a task prepared for an agent; the model it is written for; its page |
| `tools.rs`, `acp.rs` | Claude Code, Codex, Grok and OpenCode, as installed on the PC; the protocol OpenCode speaks |

- A shortcut that another program owns is replaced by the next one on the list; the bar shows the real ones.
- The microphone closes as soon as a recording ends. While a Bluetooth headset has its microphone on, Windows plays everything in it at phone quality; opening it takes 1 to 3 s (measured on AirPods Pro, at 8 kHz), and what is said meanwhile is lost.
- A USB microphone has neither problem. `audio::choose` prefers it to a wireless headset, looks again at every recording, and respects a choice made in the bar or in Windows.
- `make debug` opens the Diagnostic page and keeps the last recording in `%TEMP%\notchvox-dernier-son.wav`, to hear what the microphone really sends. Otherwise no sound is written to disk.
- `history.rs` is the one place that knows a conversation: the panel only asks it. An assistant's own session is kept in memory only; after a restart the last ten exchanges are told again. `secure_delete` is on: what is erased leaves the file. The assistants keep their own copies.
- There is one conversation, in one ordinary window that opens small (500 × 620). A question asked from the bar opens it (`Island::heard_question`). Below `WIDE` it is a panel: pin, cross, always on top, history over the page. Above, it has the buttons of Windows and the history beside.
- The sound plays once `Meter::live` says the microphone is open, not when the key goes down: on a Bluetooth headset that is seconds later. Escape is a global hotkey only while something is recorded and the window is not the one listening (`Island::hold_escape`). The last dictation stays in `Island::last_written`, never on disk.
- The settings come in five `Part`s, one page each. In them the side lists the parts instead of the conversations (`Control::in_settings`); below `WIDE` they are tabs above the page (`Control::tabs`).
- `place.rs` tells an app, a terminal with an agent, and a bare shell. In Windows Terminal with several tabs, the window's title is the one of the tab in sight, and each tab's console has its tab's title: `look` asks the consoles' titles to find the tab in sight. Reading a console means leaving one's own and joining it, so Notchvox asks itself, in a process of its own (`notchvox.exe --console-titles <pids>`). Two tabs of the same title, or titles it cannot read, count as a shell. `real_windows_terminal` (ignored) checks it against a real Windows Terminal.
- While the user speaks, the bar says where the dictation goes (`Island::tell_where`, found on another thread). The paste looks again: the user may have moved.
- `rust-toolchain.toml` names a dated nightly: the floating one may stop building this from one day to the next. To move it, pick a later date and run the tests and the release build.
- `scripts/licenses.ps1` (`make licenses`) lists what `cargo tree` says is linked into the Windows program and gathers each crate's license files from cargo's registry, one copy of each distinct text. `scripts/package.ps1` (`make package`) makes the release archive: the program, that file, LICENSE, NOTICE and the READMEs.
- `scripts/install.ps1` (`make install`, `make uninstall`) installs for the current user: the program in `%LOCALAPPDATA%\Programs\Notchvox`, a shortcut in the Start menu, and the entry that starts it with Windows follows if it was on. Its parameters move every place it writes, to test it without touching the real ones.
- The app was called Murmure until 0.1.0. What it kept then is taken over at the first launch, once: the folder `%APPDATA%\murmure` is renamed (`config::adopt_old_name`), a key kept as `murmure/<provider>` moves when it is first read (`keys::saved`), and the `Murmure` entry that started it with Windows is replaced (`startup::adopt`).
- The welcome page (`Page::Welcome`) opens once, at the first launch (`welcomed` in `places.json`). It reuses the rows of the settings (`Control::voice_rows`, `shortcut_rows`).
- `bar` in `config.toml` is `top`, `bottom`, `pill`, `floating` or `hidden`. The pill is the floating capsule, solid instead of glass, always at `Hwnd::bottom_centre`, not draggable, with white bars. An island is welded to its edge after CodeNotch: black, its corners flared into the edge (`welded_outline`), with a window region so that clicks pass around it. `win::fills_its_screen` hides it under a full-screen app on the same screen.
- The window's surfaces are `island::color`: one piece of smoked glass, a raised card, chips, a white button. The thread is laid out like T3 Code's (MIT); the effort slider and the list of models, like Codex's desktop app. Claude Code gives its list in answer to the `initialize` request of its `stream-json` mode, before any question (`tools::claude_models`); `claude_known` is only used when it does not. With an OpenAI key the list comes from `/models` (`cloud::openai_models` keeps the names that answer questions); `PROVIDERS` is only used when that fails, and for Mistral and Groq. An assistant's mark is its maker's (`assets/logos`, files from T3 Code), shown only to say who answers; one that has none gets its initials in a tile (`chat::logo`). `Icons`, in `main.rs`, serves the marks next to the Lucide icons.
- A drawing is an SVG written by the assistant, following `DRAWINGS` in `agent.rs`. `answer::drawing` refuses any that names something outside itself: the SVG library would open files of this PC, and the assistant may have read a hostile page.
- The speeds come from the assistants themselves (`codex debug models`); for Claude Code, only Opus 5.5 is offered, the one whose documentation says it works without a terminal. Its answer tells when it was refused (`fast_mode_state`).
- The window has no microphone of its own: `Island::listen_for_window` lends the bar's, and the words come back through `take_said`. The window must never call the island while the island is updating it: see the `defer` in `open_window`.
- The ordinary window is blurred by Windows itself (`Hwnd::acrylic`, Windows 11 22H2 and later). GPUI's `Blurred` vanishes while the window is being maximized. See `.memory/window-maximize-animation.md`.
- A terminal inside another app (Orca, VS Code) is recognised by its field, which xterm.js always calls `xterm-helper-textarea`. `orca` does not tell which terminal is in sight, so the title written above the pane is compared with the agents' own. No match means a bare terminal: one line, and no Enter by itself.
- What was dictated is shown on the Diagnostic page and kept in memory only. `journal::note` messages must never contain it: they go to the terminal and into « Copier le diagnostic ».
- The bar works on its own window through `Island::in_own_window`, never `update_in`: GPUI attaches an entity to the last window that drew it, and closing the ordinary window used to stop the bar for good.
- The ordinary window's look follows [Monocode](https://github.com/hardbeat920/monocode)'s native app (MIT), without its code: the desktop blurred by Windows under a dark tint, one ink at several strengths (`ink` in `window.rs`), no system title bar, groups split by hairlines.
- `build.rs` puts `assets/notchvox.ico` into the executable, as icon 1: windows and the icon by the clock both use it. `assets/logo.svg` is the drawing; at 16, 20 and 24 px the icon has a larger V and a lighter grey, so that it reads by the clock.
- Web pages can carry orders for whoever reads them, so an assistant that answers gets the web and nothing else (`scout` gets the files, and no web). Claude Code and Grok get a list of allowed tools. Codex gets its command tool turned off and a read-only sandbox; a version without that switch is refused. OpenCode gets an agent of our own whose rules deny everything else, and `acp.rs` refuses every permission.
- Grok speaks ACP too, but its tools can only be taken away on its command line. Codex has no ACP of its own.
- Each assistant keeps its own conversation. When another one takes over, it is told the last ten exchanges.
- OpenCode 2.6.4 was tried for real: questions, follow-ups, web, and a failed attempt to read a file. OpenCode 1, whose settings have other names, was only written from its documentation.
- A language is a file in `locales/` and a line in `i18n::LANGUAGES`. Tests fail when a text or a `{name}` is missing, or when a text is no longer used. The instructions given to the assistants and to the cleanup stay in French: they are not shown, and ask to answer in the language of the question.
- `mouse.rs` installs a `WH_MOUSE_LL` hook, only while a button is chosen, on a thread that does nothing else. It keeps that button from the other apps and lets everything else through.
- A dictation started by a click has no key to release. The session ends it (`Event::Ended`) after `end_after_silence_ms` without sound, once at least 250 ms were spoken, or after 8 s when nobody speaks. In a room louder than `Silence::LOUDEST_QUIET` it never sees silence: a second click ends it. The keyboard shortcut does not use this: whoever taps it taps it again.
- A click gives the keyboard to the bar (GPUI answers `MA_ACTIVATE`). `Island::give_focus_back` returns it to the app behind before a dictation and before its paste.
- `orca.rs` goes through `orca.exe` (`host list`, `terminal list`, `terminal send`), about 0.7 s each. Only terminals with an `agentIdentity` are offered. Without Enter, a text of several lines is marked as pasted (`ESC [200~`), and no other control character gets through. The text is an argument of that command: programs of the same Windows session can see it.
- `place.rs` knows an agent by the window's title, by the processes below the terminal when it has a single tab, or by the bottom of its screen, read through UI Automation in about 30 ms. That text is never sent, logged nor kept. Tried with Claude Code in Windows Terminal, and with a bare `cmd`.
- An agent is recognised by its terminal, not by its title, which it changes as it works. Its project comes from Orca (`worktree list`, `project list`): a copy made for a branch has a folder of another name.
- `Meter::stay` keeps the microphone open between two recordings. Measured on AirPods Pro: 2.9 s to open it, 6 ms to use it again.
- Windows changes the sound output when a Bluetooth headset leaves and when it comes back (`Microsoft-Windows-Audio/Operational`, event 65). Closing the microphone of the AirPods does too: the sound goes to the screen 60 ms later (measured on 2026-12-19).
- `output.rs` puts the output back when Windows moves it in the 4 s after the microphone opens, once, and in the 8 s after it closes, once. A device that has just arrived is followed instead. Reading is documented, changing goes through `IPolicyConfig`, which is not.
- A failing Bluetooth link sends crumbs instead of stopping: on 2026-12-19, AirPods Pro through a Barrot USB adapter gave 2.3 s of sound, then about 5 % of it for 5 s, and again. Same with cpal, with WASAPI directly, at 16 kHz and as a communications stream: it is below this program. `Supply` notices it within a second, ends the recording and tells the user. Reopening works but leaves a hole of 1.7 s. Reconnecting the AirPods cured it: all of the sound for 20 s, with the same adapter, port and driver.
- Enter after a paste waits for `clipboard_restore_ms`: it must not overtake the text.
- A lock file keeps a second copy from starting: both would paste.
- `SendInput` cannot type into a window running as administrator. Windows does not report it: nothing is pasted there.
