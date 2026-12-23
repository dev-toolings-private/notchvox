# Orders said out loud (prototype)

**Ctrl + Alt + K**, « ouvre le dossier Photos », and it is done in the window in front. A prototype on the branch `proto/voice-control`, to find out whether it can feel immediate.

## How it works

1. `voice.rs` records with `Mode::Order`. At each silence of 250 ms the sound so far is transcribed ahead (`Ahead`), over a connection opened when the key went down. After 600 ms of silence the order is over, and its words are usually there.
2. `hands.rs` asks Windows for the controls in sight of the front window: their kind, name and place. No picture is taken.
3. `order.rs` tries its own few verbs and those names (`reflex`). When nothing fits clearly, a small model of the user's provider chooses among the acts of `Act`, up to eight times in a row, looking again in between.
4. A control is worked through UI Automation when it allows it, and the mouse does not move. The keyboard is only used to write and for shortcuts.

## What keeps it safe

- `risk`: a button that sends, deletes, pays, installs or accepts waits for a yes, given by the button or by the same shortcut; so do Enter chosen by a model, a program to start and a spoken web address, since one letter misheard is another site. No answer in 20 s is a no.
- Escape stops it. When a model is at work, so does moving the mouse.
- The apps of `context_exclude` (password managers, terminals) are neither read nor worked by a model. Password fields are never listed.
- A model can only name a control in sight, a key of `KEYS` or an app of the Start menu. It has no command to run. What it reads was written by apps and web pages, so its answer is checked, never trusted.
- What leaves the PC: the voice, and, for orders left to the model, the app's name, the names of the open apps and those of the controls in sight. These may be names of files or of conversations. `control = "reflex"` keeps them here, `control = "off"` removes the shortcut.

## Measured on 2026-12-23

`scripts/order-bench.ps1`: 20 orders in French said by a voice of Windows, OpenAI (`gpt-transcribe`, `gpt-6-luna`), one PC. « First act » goes from the last word to the first act. It is worked out from the measured steps, with the silence that ends the order.

| | Orders | First act |
|---|---|---|
| By reflex | 13 | 0.63 to 0.83 s |
| With the model | 7 | 1.5 to 2.1 s |
| All, median | 20 | 0.79 s |

- 18 of 20 led to the right act. The two others were misheard: « github.com » became « jtube.com », and « mets » became « mais ». A real voice was not measured.
- Transcribing takes 0.3 to 0.5 s and the silence 0.6 s: for a reflex, there is nothing else to gain. Reading a window took 18 to 210 ms, a call to the model 0.7 to 2.6 s.
- An order in three steps (« crée un nouveau dossier qui s'appelle Vacances ») took 3.2 s.

`scripts/order-bench.ps1 -Act` carries out seven orders for real, in a made-up folder and a made-up page. Each of the seven was seen to work, but over several runs: the PC was in use, and moving the mouse stopped the others, as it should. All seven in a row are still to be seen.

## Known limits

- The front window only, and only what it describes: games and drawings show nothing, Discord very little.
- A model does not press Escape: that key stops the order itself.
- An address opened by Chrome or Edge, not by another app.
- Our own server transcribes orders, but only reflexes follow: its model is not asked.
- Before a release: ask for consent the first time, with `control = "off"` until then, since names on the screen leave the PC.
