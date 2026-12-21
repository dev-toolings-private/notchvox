# Notices

Notchvox is released under the [MIT license](LICENSE). It is built on other people's
work, listed here.

## Code in this repository that is not ours

- **`vendor/gpui_renderer_d3d11`** is GPUI's Direct3D 11 renderer, version 0.3.0, from
  [zed-industries/gpui](https://github.com/zed-industries/gpui), under the Apache
  License 2.0 (`vendor/gpui_renderer_d3d11/LICENSE-APACHE`). **It is modified**: one
  value in `src/directx_renderer.rs`, marked `NOTCHVOX PATCH`, makes the renderer draw in
  the window's top composition layer, so that the glass effect can sit in the one below.
  Nothing else differs from the published crate.

- **`assets/logos`** holds the marks of Claude, OpenAI, Grok and OpenCode, as SVG files
  taken from [T3 Code](https://github.com/pingdotgg/t3code) (MIT,
  `assets/logos/LICENSE`). That license covers the files, not the marks: see « Names ».

## Libraries

Notchvox links about 420 Rust crates, each under its own license: MIT, Apache-2.0, BSD,
ISC, Zlib, Unicode-3.0 and MPL-2.0 for a few (`dwrote`, `option-ext`), used unmodified.
`Cargo.lock` names every one of them and its version. The main ones:

- [GPUI](https://github.com/zed-industries/gpui) and
  [GPUI Kit](https://github.com/longbridge/gpui-kit), Apache-2.0: the interface.
- The icons are [Lucide](https://lucide.dev)'s (ISC), as shipped by GPUI Kit.
- [cpal](https://github.com/RustAudio/cpal) (Apache-2.0), the microphone;
  [rusqlite](https://github.com/rusqlite/rusqlite) with SQLite (MIT, public domain), the
  conversations; [resvg](https://github.com/linebender/resvg) (Apache-2.0 or MIT), the
  drawings; [ureq](https://github.com/algesten/ureq) and
  [rustls](https://github.com/rustls/rustls), the network.
- [windows-rs](https://github.com/microsoft/windows-rs) (MIT or Apache-2.0), Windows
  itself.

`make licenses` writes the license texts of every crate linked into the program to
`target\THIRD-PARTY-LICENSES.txt`. That file goes with the program: `make install` puts it
next to `notchvox.exe`, and `make package` puts it in the release archive.

## Designs we looked at

No code was taken from these; they are named because the layout owes them something.

- The conversation thread is laid out after [T3 Code](https://github.com/pingdotgg/t3code).
- The effort slider and the list of models, after the Codex desktop app.
- The island welded to the edge of the screen, after the notch of a MacBook and the apps
  that live in it.

## Names

Notchvox is an independent project. It is not affiliated with, nor endorsed by, Anthropic,
OpenAI, xAI, Mistral AI, Groq, Microsoft, or the authors of OpenCode and Orca. Claude,
Claude Code, Codex, ChatGPT, Grok, OpenCode and Orca are names or trademarks of their
owners.

Their names and marks appear in Notchvox for one purpose: next to a model or an assistant,
to say who answers. They are shown whole, not redrawn, and never as Notchvox's own identity. If you
own one of them and want it removed, open an issue: it will be replaced by initials.
