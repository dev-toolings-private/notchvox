<img src="assets/logo.svg" width="96" alt="Notchvox logo">

# Notchvox

English · [Français](README.fr.md)

A small voice bar for Windows. It writes what you say into the app you are in, and it
knows a coding agent from a shell.

To install it, in PowerShell on Windows 11:

```powershell
irm https://github.com/dev-toolings-private/notchvox/releases/latest/download/get.ps1 | iex
```

- **Dictate**: click where you want to write (Claude Code, Orca, Slack…), press
  **Ctrl + Shift + Space**, speak, press again. The tidied text is pasted there.
- **Ask**: press **Ctrl + Alt + M**, ask your question, press again. The answer comes in
  a small panel, from the assistant you already use: Claude Code, Codex, Grok or
  OpenCode, with your own account.
- **Prepare**: in front of your coding agent, press **Ctrl + Alt + P** and say what you
  want. Claude Code finds the files it is about, read-only, and writes a short prompt
  that you read, correct and paste.

Notchvox is free software under the MIT license. It has no account, no subscription and
no telemetry: your voice goes to the speech provider you chose, with your own API key,
or to your own server.

> **Status: early.** The program is not signed yet. The interface is in English and
> French.

## What makes it different

- **It talks to coding agents.** In a terminal, Notchvox first looks for an agent (Claude
  Code, Codex, Grok, OpenCode). If it sees none, it writes on a single line and never
  presses Enter by itself: a dictated sentence must not become a command. In Windows
  Terminal it knows which of your tabs is in sight.
- **It says where the words will go.** While you speak, the bar shows « → Claude Code »,
  « → terminal, no Enter » or the app's name. Wrong place? **Esc** cancels.
- **It writes to an agent you are not looking at.** With Orca,
  « Write in » lists the agents that run there, on this PC and on your paired servers.
  Pick one: your dictations are written there, whatever app is in front, and wait for you
  to send them. For an agent outside Orca, keep « The active app » and click in its window.
- **Your assistants, your accounts.** Questions are answered by the command-line tools
  you have installed and signed in to. Notchvox sees no password and no token.

## Requirements

- Windows 11 (22H2 or later for the glass effect; Windows 10 is not tested).
- To build it yourself: [Rust](https://rustup.rs) (the nightly toolchain is picked by
  `rust-toolchain.toml`), the MSVC build tools with the Windows SDK, and optionally
  `make`.
- To dictate: an API key from Mistral, Groq or OpenAI, or your own voice server.

## Install

```powershell
irm https://github.com/dev-toolings-private/notchvox/releases/latest/download/get.ps1 | iex
```

This downloads the [latest release](https://github.com/dev-toolings-private/notchvox/releases/latest),
checks its SHA-256 and puts Notchvox in `%LOCALAPPDATA%\Programs\Notchvox` for your user,
without administrator rights, with a shortcut in the Start menu. Then it starts it.

When a newer version is out, a blue **Update** button appears in the window and a blue dot
on the bar: one click downloads it, checks it and restarts Notchvox. 0.1.1 and older do not
have that button: run the line above again.

To remove it and keep your settings:

```powershell
powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\Notchvox\install.ps1" -Uninstall
```

You may also download the archive yourself, unzip it, and run the `install.ps1` inside. If
Windows says that it protected your PC, choose « More info », then « Run anyway ».

## Build it yourself

```powershell
make dev
```

or, without `make`: `cargo run`. The first build takes a few minutes.

To keep it, install it for your user, without administrator rights:

```powershell
make install
```

This builds the release, puts it in `%LOCALAPPDATA%\Programs\Notchvox` with a shortcut in
the Start menu, and starts it. `make uninstall` removes it and keeps your settings.

The first time, a welcome page asks who writes your voice and which microphone to use,
shows the shortcuts, and offers a try in Notepad.

### With an API key

In **Settings → Voice**, click Mistral, Groq or OpenAI and paste your key. Notchvox checks
it, then Windows keeps it encrypted in the Credential Manager; it is not written to a
file. To erase it, open the field again and confirm it empty.

You may also copy [.env.example](.env.example) to `.env`, paste your key there and start
Notchvox from that folder. Git ignores that file, but the key is in clear text in it; it
wins over the one Windows keeps. Environment variables of the PC are ignored on purpose:
they were set for other programs.

### With your own server

Without a key, Notchvox uses a voice server of your own, `notchvox-voice` (Parakeet for
speech, Gemma for cleanup), on a machine with a GPU. That server is not published yet; the routes the app
uses are listed in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Notchvox expects it on
`http://127.0.0.1:8765` (`server_url` in `config.toml`). When it is up, it also takes
over if the provider fails or refuses the key.

## Using it

**The shortcuts.** Tap a shortcut to start and tap it again to finish, or hold it while
you speak. If another program already owns one, Notchvox picks another: hover the bar,
then a button, to see yours.

| | |
|---|---|
| Dictate | Ctrl + Shift + Space |
| Ask a question | Ctrl + Alt + M |
| Prepare a task for an agent | Ctrl + Alt + P |
| Cancel | Esc, while recording |
| Paste the last dictation again | Alt + Shift + Z |
| A mouse button that dictates | **Settings → Keyboard and mouse** |

A short sound tells you when the microphone really listens: speak from then on. The last
dictation is kept in memory only, until Notchvox closes.

**The bar.** **Settings → General** offers an island welded to the top or the bottom of
the screen, a dark pill above the taskbar, a floating glass capsule, or nothing at all
until you dictate. The island hides while an app is full screen.

**Sending.** In **Settings → Keyboard and mouse**, choose what sends a dictated message:
a click on « Send » in the bar, the word « send » said after a short pause, or at once.

**Who answers.** « Automatic » takes the first one there, in this order:

1. **Claude Code**, **Codex**, **Grok** or **OpenCode**, if it is installed and signed
   in (`claude auth login`, `codex login`, `grok login`, `opencode auth login`).
2. **Your API key** from Mistral, Groq or OpenAI. The provider bills each question.
3. **Your server**, which does not search the web.

Dictation needs none of these assistants: a key or your server is enough.

**Prepare a task.** A coding agent spends a good part of its context finding the files
before it writes a line. With **Ctrl + Alt + P**, another run of Claude Code does that
first: it reads the project of the agent in front of you, then writes the goal, the files,
the limits you gave, how to check, and what you left unsaid. Correct it in the panel, then
**Paste**: nothing is sent.

The prompt is in English, whatever language you speak, and written for the model that will
receive it: Opus, Fable or Sonnet, Sol, Astra, Terra or Luna. Each has its own layout and
instructions, taken from its maker's guide; OpenAI has none for Terra and Luna, so theirs
follow the tasks it recommends them for. Notchvox proposes a Claude model for Claude Code
and a GPT model for Codex. Change it with a click: no new search is needed, and your choice
is remembered. `brief_language = "task"` in `config.toml` keeps the language you spoke.

Notchvox knows the folder of Claude Code in a terminal and of the agents of Orca on this
PC; otherwise it asks you. It needs Claude Code, signed in, and uses your plan: about 12
seconds with Sonnet on this repository. `brief_model` in `config.toml` changes the model
that searches. The task is kept in memory only.

**The conversation panel.** Click the bubble of the bar, or Notchvox's icon by the clock.
It keeps your questions and their answers, finds a word in all of them, draws a diagram
when you ask for one, and pastes an answer into the app you were in. Its settings come
in five pages (General, Voice, Assistant, Keyboard and mouse, Privacy), and a Diagnostic
page shows where the time of the last dictation went.

**Start with Windows.** **Settings → General → Start with Windows**. It is the program
running when you click that will start: turn it on from the build you keep.

**Files.** In `%APPDATA%\notchvox\`: `config.toml`, a copy of
[config.example.toml](config.example.toml) where everything is optional, and
`dictionary.txt`, one word per line or `heard -> written`.

### Bluetooth headsets

With a Bluetooth headset's microphone, Windows plays everything in the headset at phone
quality while the microphone is open, and opening it takes one to three seconds. So
Notchvox closes it at the end of each sentence, and plays its sound only once the
microphone listens. **Settings → Voice → Keep the microphone open after a sentence** trades that wait for
muffled sound. A USB microphone has neither problem, and Notchvox prefers one as soon as
it is plugged in.

## What leaves the machine

| What | With an API key | With your server |
|---|---|---|
| Voice and dictated text | the provider you chose | your machine |
| Name of the focused app | the provider | your machine |
| Window title and text around the caret | never sent | your machine |
| Questions | whoever answers: it may search the web, but sees neither your files nor your commands | the same, or your machine when your server answers |
| Prepared tasks | what you said, and the files of the folder that Claude Code reads for it, go to Anthropic. It has no web, runs no command, and skips the usual places of secrets (`.env`, keys, credentials) | the same |

The installed Notchvox also asks GitHub once a day whether a newer version is out. That
request says nothing about you; **Settings → Privacy** turns it off.

Conversations are kept on this PC, in `%APPDATA%\notchvox\conversations.db` (SQLite, not
encrypted). **Settings → Privacy** stops keeping new ones or erases them all. Dictations
are never kept. The assistant keeps its own copy, which Notchvox does not erase.

A recording where nobody speaks is sent nowhere. Without a key nor a server, the voice of
a question goes through Windows' online speech recognition.

More in [SECURITY.md](SECURITY.md).

## Develop

```powershell
cargo test
```

If Notchvox ever stops by itself, `%APPDATA%\notchvox\crash.log` says when, where in
the code and why; the Diagnostic page shows the last one. That file stays on your PC.

`make debug` starts Notchvox with the Diagnostic page open and keeps the last recording,
to hear what the microphone really sends. While Notchvox runs, Windows locks its
executable: `make preview` and `make test-preview` build beside it, and
`make clean-preview` removes that second build.

`make package` builds the archive of a release, with the licenses of every library in it.
What changed in each version is in [CHANGELOG.md](CHANGELOG.md).

How it works is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## License and names

Notchvox is under the [MIT license](LICENSE). Third-party code and its licenses are in
[NOTICE.md](NOTICE.md).

Notchvox is an independent project. It is not affiliated with, nor endorsed by, Anthropic,
OpenAI, xAI, Mistral AI, Groq, Microsoft, or the authors of OpenCode and Orca. Claude,
Claude Code, Codex, ChatGPT, Grok, OpenCode and Orca are names or trademarks of their
owners. Notchvox starts their tools as you installed them, with your own account: their
terms of use apply to you.
