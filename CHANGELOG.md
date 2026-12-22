# Changelog

What changed in each version of Notchvox, the newest first.

## Unreleased

- The list of Claude models is the one Claude Code gives, older versions last. It was
  written in Notchvox, which only knew four of them.

## 0.1.3, 2026-12-22

- The version is written at the foot of the window's side, and in **Settings → General**
  with whether a newer one is out.
- **Check now**, next to it, asks GitHub at once instead of waiting for the daily check.

## 0.1.2, 2026-12-22

- **Update in one click**: when a newer version is out, a blue button appears in the
  window and a blue dot on the bar. A click downloads it, checks its SHA-256 and restarts
  Notchvox once nothing is in progress. Your settings, keys and conversations stay.
- For that, the installed Notchvox asks GitHub once a day for the latest version. Nothing
  about you is in the request, and **Settings → Privacy** turns it off.
- API keys can also be given in **Settings → Assistant**, next to who answers. A key given
  there does not change who transcribes.

## 0.1.1, 2026-12-22

- **Prepare a task for an agent**: press **Ctrl + Alt + P** and say what you want. Claude
  Code looks through the project of the agent in front of you, read-only, and writes a
  short prompt: the goal, the files, the limits you gave, how to check, what is left to
  say. You read it, correct it and paste it; nothing is sent.
- That prompt is in English by default, and written for the model that receives it: Opus,
  Fable, Sonnet, Sol, Astra, Terra or Luna. Another model takes one click.
- « Write in » says that its agents are those open in Orca, on which server each one runs,
  and whether your words are sent or wait for you.
- A new icon: a folded V, for vox. The old one still drew the M of Murmure.
- The archive of a release now holds `install.ps1`, which installs Notchvox for your user
  and removes it with `-Uninstall`. `get.ps1`, published next to it, downloads the latest
  release, checks it and installs it.

## 0.1.0, 2026-12-21

The first release. Notchvox is a small voice bar for Windows: it writes what you say
into the app you are in, and it knows a coding agent from a shell.

Until this release the app was called Murmure. At its first launch, Notchvox takes over
what that name kept: the settings folder, the API keys held by Windows and the entry
that started it with Windows.

### Dictation

- Press **Ctrl + Shift + Space**, speak, press again: the text is pasted where the caret
  is. Tap the shortcut or hold it. A mouse button can dictate too.
- The text is tidied before it is written: hesitations and false starts go, punctuation
  and numbers come, and your own words stay. Snippets and a personal dictionary apply.
- French has its own cleanup; every other language is tidied by the conventions of that
  language.
- A short sound says when the microphone really listens. **Esc** cancels a recording
  from any app. **Alt + Shift + Z** pastes the last dictation again.
- Speech is transcribed by Mistral, Groq or OpenAI with your own API key, or by a voice
  server of your own, `notchvox-voice`.

### Coding agents

- In a terminal, Notchvox looks for an agent (Claude Code, Codex, Grok, OpenCode). If it
  sees none, it writes on one line and never presses Enter by itself: a dictated
  sentence must not become a command. In Windows Terminal it knows which tab is in
  sight.
- While you speak, the bar says where the words will go: the agent, a terminal without
  Enter, or the app.
- With Orca, « Write in » sends your dictations straight to an agent you are not looking
  at, on this PC or on a paired server.
- A dictated message is sent by a click, by the word « send » after a pause, or at once.

### Questions

- Press **Ctrl + Alt + M** and ask out loud. The answer comes from the assistant you
  already use, with your own account: Claude Code, Codex, Grok or OpenCode. An API key
  or your own server can answer too.
- The conversation panel keeps your questions and their answers on this PC, finds a
  word in all of them, lets you choose the model, its effort and its speed, draws a
  diagram when you ask for one, and pastes an answer into the app you were in.
- The assistants are started with their tools taken away, except web search: they read
  neither your files nor run commands.

### The bar

- An island welded to the top or the bottom of the screen, a dark pill above the
  taskbar, a floating glass capsule, or nothing until you dictate.
- The island hides while an app is full screen.

### Settings and daily use

- A welcome page at the first launch: who writes your voice, the microphone, the
  shortcuts, and a try in Notepad.
- Settings in five pages: General, Voice, Assistant, Keyboard and mouse, Privacy.
- Start with Windows, from a switch that Task Manager's own switch also controls.
- The microphone is chosen by itself, a USB one first, and can be tested. With a
  Bluetooth headset it is closed after each sentence, so that music keeps its quality.
- The interface is in English and in French.
- A Diagnostic page shows where the time of the last dictation went. A crash leaves a
  trace in `crash.log`, on this PC.

### Privacy

- No account, no subscription, no telemetry, no update check.
- API keys are kept by the Windows Credential Manager.
- The window title and the text around the caret only ever go to your own server, never
  to a cloud provider. Password fields are never read, and password managers and
  terminals are left out by default.
- Dictations are never kept. Conversations are kept on this PC, and can be erased.

### Install

- `make install` builds the release and installs it for your user, without administrator
  rights. `make uninstall` removes it and keeps your settings.
- The archive of this release holds the program, its license, and the licenses of the
  421 open-source libraries it is built from.

### Known limits

- Windows 11 only; the glass effect needs 22H2 or later.
- The program is not signed: at the first start Windows shows « Windows protected your
  PC ». Choose « More info », then « Run anyway ».
- No automatic update.
- The voice server, `notchvox-voice`, is not published yet.
