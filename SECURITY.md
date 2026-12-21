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
- **Conversations** are kept in `%APPDATA%\notchvox\conversations.db`, not encrypted.
  Dictations are never kept.
- **Crashes** leave a trace in `%APPDATA%\notchvox\crash.log`, on this PC only: the
  date, the place in the code, the panic's message and the call stack. The message may
  quote what the program was handling, so « Copy the diagnostic » only takes the date and
  the place.
- **No telemetry**, no update check: Notchvox calls nothing but the provider or server
  you set. Without either, the voice of a question goes through Windows' own online
  speech recognition.

See « What leaves the machine » in the [README](README.md) for the full table.
