# Orders said out loud (prototype)

**Ctrl + Alt + K**, « ouvre le dossier Photos », and it is done in the window in front. A prototype on the branch `proto/voice-control`, to find out whether it can feel immediate.

## How it works

1. The key goes down. While the user speaks, `hands.rs` asks Windows for the controls in sight of the front window: their kind, name and place. No picture is taken.
2. `listener.rs` listens with two ears, and the first short pause (100 ms) is enough for both:
   - `ear.rs`, on this PC: the speech recognizer that comes with Windows, given our own verbs (`PHRASES`, `CLICK`, `OPEN`…) and the names in sight. It hears a whole order in 2 to 26 ms, and is trusted from 0.8 of confidence on;
   - `live.rs`, when the first one does not understand: `gpt-realtime-2.1` hears the voice itself and answers with acts, without any transcription in between. When the user goes on speaking, its answer is dropped and it is asked again.
3. `order.rs` carries it out: at once for the first ear (`reflex`), up to eight rounds with the model, looking again in between.
4. A control is worked through UI Automation when it allows it, and the mouse does not move. The keyboard is only used to write and for shortcuts.

A provider without such a model (Mistral, Groq), or one that does not answer, gets the recording to transcribe (`Ahead`), then the words, as before: that takes 0.6 to 0.8 s for a simple order and 1.5 to 2.1 s for the others.

## What keeps it safe

- `risk`: a button that sends, deletes, pays, installs or accepts waits for a yes, given by the button or by the same shortcut; so do Enter chosen by a model, a program to start and a spoken web address, since one letter misheard is another site. No answer in 20 s is a no.
- Escape stops it. When a model is at work, so does moving the mouse.
- The apps of `context_exclude` (password managers, terminals) are neither read nor worked by a model. Password fields are never listed.
- A model can only name a control in sight, a key of `KEYS` or an app of the Start menu. It has no command to run. What it reads was written by apps and web pages, so its answer is checked, never trusted.
- What leaves the PC: the voice, as it is said, to the provider. The app's name, the names of the open apps and those of the controls in sight only follow when the ear of this PC did not understand. These may be names of files or of conversations. `control = "reflex"` keeps them here.
- Off until the user turns it on, in the settings, on the page of the shortcuts: `control = "off"`. The switch says what leaves the PC. Until then Ctrl + Alt + K belongs to the other apps.

## Measured on 2026-12-23

`scripts/order-bench.ps1` says 20 orders in French, with a voice of Windows, at the pace of speech, through the very code of the app. « First act » goes from the last word to the moment the first act starts. Four runs, OpenAI, one PC.

| | Orders | First act, median | Before the two ears |
|---|---|---|---|
| Understood on this PC | 11 | 0.19 s (slowest 0.21 s) | 0.63 to 0.83 s |
| By the model that hears | 9 | 0.87 to 0.97 s | 1.5 to 2.1 s |
| All | 20 | 0.21 s | 0.79 s |

- 17 to 19 of 20 led to the expected act. « github.com », which that voice says badly, was wrong each time.
- Two of the 36 orders left to the model took 3 s, the time the provider took to answer.
- On this PC, right orders had 0.91 of confidence or more, wrong ones 0.56 or less. That voice and that recognizer are both Microsoft's: a real voice, in a real room, was not measured.
- Also tried: `gpt-live-transcribe` gives words while they are said, but its last one 0.47 s after, and it mishears short orders; `gpt-realtime-2.1-mini` is no faster than the full model and got 5 of 20 wrong; the whole order sent only at the end costs 0.13 s more.

Seven orders were also carried out for real, in two made-up windows (Explorer and Chrome): open a folder, go back, make a named folder, fill two fields, write in a field, and a button « Envoyer » refused, then accepted. All seven worked in a row. The order that needs several rounds with the model, the new folder, starts after 0.8 s and is over after 2.8 s.

## Known limits

- The front window only, and only what it describes: games and drawings show nothing, Discord very little.
- A model does not press Escape: that key stops the order itself.
- An address opened by Chrome or Edge, not by another app.
- Our own server transcribes orders, but only reflexes follow: its model is not asked.
- Once the switch was used, `config.toml` holds `control`, which Notchvox 0.1.3 and older do not know: they ignore the whole file and say so.
