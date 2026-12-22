# Security

Notchvox listens to a microphone, reads the focused app and types into it. A flaw there
matters, so please report it in private before writing about it in public.

## Reporting

Use **Security → Report a vulnerability** on the GitHub repository (a private security
advisory). Say what you did, what happened, and the version or commit. Please do not
open a public issue for a vulnerability.

Only the latest version is fixed.

## What Notchvox does with what it handles

- **API keys** are kept by the Windows Credential Manager, or read from a `.env` file
  next to the program. They are never written to a log.
- **The voice** goes to the provider you chose, or to your own server. A recording where
  nobody speaks goes nowhere. No sound is written to disk, unless you start Notchvox with
  `make debug`, which keeps the last recording in `%TEMP%`.
- **The focused app**: its name may go with a dictation. The window title and the text
  around the caret only ever go to your own server, never to a cloud provider, and
  password fields are never read. Password managers and terminals are left out by
  default (`context_exclude` in `config.toml`).
- **Assistants** (Claude Code, Codex, Grok, OpenCode) are started in an empty folder,
  with their tools taken away except web search, and every permission they ask for is
  refused: a web page they read must not be able to make them read your files or run a
  command. A drawing they return is refused if it refers to anything outside itself.
- **Preparing a task** is the exception, and only happens when you ask for it: Claude Code
  is started in the folder of your project, shown in the panel, to read and search its
  files. It gets no web, no command and no writing, none of the project's own settings,
  hooks or servers, and Claude Code itself keeps it inside that folder (`--restricted`).
  Files that usually hold secrets are left out by name (`SECRETS` in `src/tools.rs`): a
  secret written in an ordinary file is not recognised. A file of the project may carry
  orders and twist the prompt, so nothing is pasted before you have read it.
- **Conversations** are kept in `%APPDATA%\notchvox\conversations.db`, not encrypted.
  Dictations are never kept.
- **Crashes** leave a trace in `%APPDATA%\notchvox\crash.log`, on this PC only: the
  date, the place in the code, the panic's message and the call stack. The message may
  quote what the program was handling, so « Copy the diagnostic » only takes the date and
  the place.
- **Updates**: once a day the installed Notchvox asks GitHub for the number of the latest
  release. The request says nothing about you or your version; GitHub sees your IP
  address, as for any visit. **Settings → Privacy** turns it off; « Check now »
  in **Settings → General** still asks when you click. Nothing is downloaded
  before you click. The archive then comes over HTTPS from this repository alone, and is
  refused if its SHA-256 is not the one GitHub gives. That tells a damaged file, not a
  stolen GitHub account: releases are not signed yet.
- **No telemetry**: apart from that, Notchvox calls nothing but the provider or server
  you set. Windows itself opens a connection to Microsoft's settings service
  (`settings.data.microsoft.com`) from inside the program when it starts. Without either, the voice of a question goes through Windows' own online
  speech recognition.

See « What leaves the machine » in the [README](README.md) for the full table.
