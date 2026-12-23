# Orders said out loud (prototype)

**Ctrl + Alt + K**, « ouvre le dossier Photos », and it is done in the window in front. A prototype on the branch `proto/voice-control`, to find out whether it can feel immediate.

## How it works

1. The key goes down. While the user speaks, `hands.rs` asks Windows for the controls in sight of the front window: their kind, name and place. Then `sight.rs` looks at the window itself: see below.
2. `listener.rs` listens with two ears, and the first short pause (100 ms) is enough for both:
   - `ear.rs`, on this PC: the speech recognizer that comes with Windows, given our own verbs (`PHRASES`, `CLICK`, `OPEN`…) and the names in sight. It hears a whole order in 2 to 26 ms, and is trusted from 0.8 of confidence on;
   - `live.rs`, when the first one does not understand: `gpt-realtime-2.1` hears the voice itself and answers with acts, without any transcription in between. When the user goes on speaking, its answer is dropped and it is asked again.
3. `order.rs` carries it out: at once for the first ear (`reflex`), up to eight rounds with the model, looking again in between.
4. A control is worked through UI Automation when it allows it, and the mouse does not move. The keyboard is only used to write and for shortcuts.

A provider without such a model (Mistral, Groq), or one that does not answer, gets the recording to transcribe (`Ahead`), then the words, as before: that takes 0.6 to 0.8 s for a simple order and 1.5 to 2.1 s for the others.

## What it sees

Many windows describe little or nothing to Windows: a chat, a game, a drawing app. Two stages answer that.

1. **On this PC, whenever orders are on.** The front window is drawn once more in memory, alone: neither what covers it nor what is beside it. The recognizer that comes with Windows reads its texts, and its drawings (12 to 100 px a side) are found by their edges. « Clique sur Rejoindre » then works on a text that is only painted. Names given by Windows still come first, and a text has to start with the words said. The picture is dropped with the order. This takes 0.08 to 0.5 s, by the size of the window, on its own thread: the names go to the ear first, the texts follow while the user still speaks.
2. **With the model, only if `control_sees` is on** (off by default, a switch under the first one). It gets every text and drawing with a number and a place, and a *board*: a small picture with each drawing enlarged beside its number. Never the picture of the window. A window that describes fewer than 12 controls is shown at the first question. For any other, the model gets the names, and asks to `look` when they are not enough: that costs a second answer.

A mark is clicked with the mouse, which goes back after. The window is pictured again just before: if that place changed, the order stops and says so.

Why a board: a model that hears reads a whole picture well but aims badly at it.

| Ten spoken orders, on a made-up chat painted in one drawing | Right | Median |
|---|---|---|
| Whole picture, the model gives pixels | 3/10 | 0.97 s |
| Numbers drawn on the whole picture | 6 to 8/10 | 0.85 to 1.27 s |
| Board and list of texts | 8/10, then 10/10 | 0.89 s, then 1.16 s |

These ten were timed with a script of the same shape, before this code was written. **The code itself was never run with a real model**: the credit of the account ran out first. `sees_for_real` is ready for it.

## What keeps it safe

- `risk`: a button that sends, deletes, pays, installs or accepts waits for a yes, given by the button or by the same shortcut; so do Enter chosen by a model, a program to start and a spoken web address, since one letter misheard is another site. No answer in 20 s is a no.
- A drawing has no name but the one the model gives it. Without one, or with a name that `risk` knows, it waits for a yes too.
- Escape stops it. When a model is at work, so does moving the mouse.
- The apps of `context_exclude` (password managers, terminals) are neither read, seen nor worked by a model. Password fields are never listed, and show dots.
- A model can only name a control in sight, a key of `KEYS` or an app of the Start menu. It has no command to run. What it reads was written by apps and web pages, so its answer is checked, never trusted.
- What leaves the PC: the voice, as it is said, to the provider. The app's name, the names of the open apps and those of the controls in sight only follow when the ear of this PC did not understand. These may be names of files or of conversations. `control = "reflex"` keeps them here.
- With `control_sees`, so do the texts and the drawings of the front window, even those of a message or a document. What looks like a key is taken out of the texts first. A text painted in a drawing may still be in the board. The switch says so.
- Off until the user turns it on, in the settings, on the page of the shortcuts: `control = "off"`. The switch says what leaves the PC. Until then Ctrl + Alt + K belongs to the other apps.

## Measured on 2026-12-23

`scripts/order-bench.ps1` says 20 orders in French, with a voice of Windows, at the pace of speech, through the very code of the app. « First act » goes from the last word to the moment the first act starts. Four runs, OpenAI, one PC.

| | Orders | First act, median | Before the two ears |
|---|---|---|---|
| Understood on this PC | 11 | 0.19 s (slowest 0.21 s) | 0.63 to 0.83 s |
| By the model that hears | 9 | 0.87 to 0.97 s | 1.5 to 2.1 s |
| All | 20 | 0.21 s | 0.79 s |

- With the sight added, the orders understood on this PC kept their pace: 11 of 11 right, 0.19 s, slowest 0.21 s, twice in a row (`-Local`). « Clique sur Rejoindre », on a page that is one single drawing, was carried out for real after 0.18 s.
- 17 to 19 of 20 led to the expected act. « github.com », which that voice says badly, was wrong each time.
- Two of the 36 orders left to the model took 3 s, the time the provider took to answer.
- On this PC, right orders had 0.91 of confidence or more, wrong ones 0.56 or less. That voice and that recognizer are both Microsoft's: a real voice, in a real room, was not measured.
- Also tried: `gpt-live-transcribe` gives words while they are said, but its last one 0.47 s after, and it mishears short orders; `gpt-realtime-2.1-mini` is no faster than the full model and got 5 of 20 wrong; the whole order sent only at the end costs 0.13 s more.

Seven orders were also carried out for real, in two made-up windows (Explorer and Chrome): open a folder, go back, make a named folder, fill two fields, write in a field, and a button « Envoyer » refused, then accepted. All seven worked in a row. The order that needs several rounds with the model, the new folder, starts after 0.8 s and is over after 2.8 s.

## Known limits

- The front window only, and one still picture of it per round: no film, no video.
- Windows only reads the languages that are installed for it, and misses some short words on a colour.
- A model that reads instead of hearing (Mistral, Groq, or after a failure) gets no text nor drawing.
- Some apps give an empty picture: a protected film, for instance.
- A model does not press Escape: that key stops the order itself.
- An address opened by Chrome or Edge, not by another app.
- Our own server transcribes orders, but only reflexes follow: its model is not asked.
- Once the switch was used, `config.toml` holds `control`, which Notchvox 0.1.3 and older do not know: they ignore the whole file and say so.
