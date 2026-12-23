//! Prototype. Hears simple orders on this PC, with the speech recognizer Windows has had
//! for years. It is poor at free speech and very good at choosing among sentences it was
//! given: with the verbs of `order.rs` and the names in sight, nothing leaves the PC.
//!
//! Left to follow the microphone, it waits for half a second of silence. But it hears a
//! whole order in a few milliseconds: it is given all of it at each short pause instead.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use windows::Win32::Foundation::{E_NOTIMPL, S_OK};
use windows::Win32::Globalization::{GetUserDefaultLCID, LocaleNameToLCID, ResolveLocaleName};
use windows::Win32::Media::Audio::{WAVE_FORMAT_PCM, WAVEFORMATEX};
use windows::Win32::Media::Speech::*;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, CoTaskMemAlloc, CoTaskMemFree, ISequentialStream_Impl, IStream, IStream_Impl,
    LOCKTYPE, STATFLAG, STATSTG, STGC, STREAM_SEEK,
};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, Ref, implement, w};

use crate::context::Com;

/// What the recognizer takes, and what the recordings are made in.
pub const RATE: u32 = 16_000;
/// `SPDFID_WaveFormatEx`: the sound is described by a `WAVEFORMATEX`.
const WAVE: GUID = GUID::from_u128(0xc31adbae_527f_4ff5_a230_f62bb61ff70c);
const RULE: u32 = 1;
/// It should take milliseconds.
const LONGEST: Duration = Duration::from_millis(500);

/// What may be said.
#[derive(Default)]
pub struct Sentences {
    /// « Descends », « annule ça ».
    pub whole: Vec<String>,
    /// A verb, one of the links or none, and a name: « ouvre », « le dossier », « Photos ».
    pub verbs: Vec<String>,
    pub links: Vec<String>,
    pub names: Vec<String>,
}

#[derive(Debug)]
pub struct Guess {
    pub words: String,
    /// Out of 1. On 20 orders said by a voice of Windows, the right ones were above 0.85
    /// and the wrong ones under 0.6.
    pub sure: f32,
    /// How long the sentence lasted: much less than the user spoke, and it is only a part
    /// of what they said.
    pub lasted: Duration,
}

/// What was heard in one sound, by its number. `None`: none of the sentences.
pub type Heard = (u32, Option<Guess>);

enum Ask {
    Expect(Sentences),
    Hear(u32, Vec<i16>),
}

pub struct Ear {
    asks: Sender<Ask>,
    heard: Receiver<Heard>,
}

impl Ear {
    /// `language` as in the settings; empty for that of Windows. When Windows does not
    /// hear it, nothing ever answers: see `hear`.
    pub fn open(language: &str) -> Self {
        let (asks, asked) = channel();
        let (answers, heard) = channel();
        let language = language.to_string();
        thread::spawn(move || {
            if let Err(err) = work(&language, &asked, &answers) {
                eprintln!("notchvox: ear: {err:#}");
            }
        });
        Self { asks, heard }
    }

    /// To be told before the first sound.
    pub fn expect(&self, sentences: Sentences) {
        let _ = self.asks.send(Ask::Expect(sentences));
    }

    /// A whole order so far, at `RATE`. `false`: there is nobody to hear it.
    pub fn hear(&self, number: u32, sound: &[i16]) -> bool {
        self.asks.send(Ask::Hear(number, sound.to_vec())).is_ok()
    }

    pub fn try_recv(&self) -> Result<Heard, TryRecvError> {
        self.heard.try_recv()
    }
}

fn work(language: &str, asked: &Receiver<Ask>, answers: &Sender<Heard>) -> anyhow::Result<()> {
    let _com = Com::init().context("COM")?;
    // SAFETY: COM calls on interfaces owned by this thread; what they allocate is freed
    // here, and every buffer outlives its call.
    unsafe {
        let recognizer: ISpRecognizer = CoCreateInstance(&SpInprocRecognizer, None, CLSCTX_ALL)?;
        recognizer.SetRecognizer(&engine(language)?)?;
        let context = recognizer.CreateRecoContext()?;
        context.SetNotifyWin32Event()?;
        let interest = [SPEI_RECOGNITION, SPEI_END_SR_STREAM, SPEI_RESERVED1, SPEI_RESERVED2];
        let interest = interest.iter().fold(0u64, |all, event| all | 1 << event.0);
        context.SetInterest(interest, interest)?;
        let grammar = context.CreateGrammar(0)?;
        while let Ok(ask) = asked.recv() {
            match ask {
                Ask::Expect(sentences) => {
                    teach(&grammar, &sentences)?;
                    grammar.SetRuleIdState(RULE, SPRS_ACTIVE)?;
                }
                Ask::Hear(number, sound) => {
                    let sound: ISpStreamFormat = Sound(Mutex::new((sound, 0))).into();
                    recognizer.SetInput(&sound, false)?;
                    recognizer.SetRecoState(SPRST_ACTIVE)?;
                    let guess = listen(&context);
                    recognizer.SetRecoState(SPRST_INACTIVE)?;
                    if answers.send((number, guess)).is_err() {
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}

/// The last sentence of the sound: two of them are more than an order.
unsafe fn listen(context: &ISpRecoContext) -> Option<Guess> {
    // SAFETY: as in `work`.
    unsafe {
        let (mut found, start) = (None, Instant::now());
        while start.elapsed() < LONGEST {
            let _ = context.WaitForNotifyEvent(20);
            let mut event = SPEVENT::default();
            let mut count = 0;
            while context.GetEvents(1, &mut event, &mut count).is_ok() && count == 1 {
                let (id, held) = (event._bitfield & 0xffff, (event._bitfield >> 16) & 0xffff);
                if id == SPEI_END_SR_STREAM.0 {
                    return found;
                }
                // The event owns its object: it is released with `result`.
                if held == SPET_LPARAM_IS_OBJECT.0 && event.lParam.0 != 0 {
                    let result = windows::core::IUnknown::from_raw(event.lParam.0 as *mut c_void);
                    if id == SPEI_RECOGNITION.0 {
                        found = result.cast::<ISpRecoResult>().ok().and_then(|result| guess(&result));
                    }
                }
                event = SPEVENT::default();
            }
        }
        None
    }
}

/// The recognizer Windows has for that language.
unsafe fn engine(language: &str) -> anyhow::Result<ISpObjectToken> {
    // SAFETY: as in `work`.
    unsafe {
        let mut name = [0u16; 85];
        let locale = if language.trim().is_empty() {
            GetUserDefaultLCID()
        } else if ResolveLocaleName(&HSTRING::from(language.trim()), Some(&mut name)) > 0 {
            LocaleNameToLCID(PCWSTR(name.as_ptr()), 0)
        } else {
            0
        };
        let category: ISpObjectTokenCategory = CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
        category.SetId(SPCAT_RECOGNIZERS, false)?;
        let wanted = HSTRING::from(format!("Language={:x}", locale & 0xffff));
        let mut token = None;
        category.EnumTokens(&wanted, PCWSTR::null())?.Next(1, &mut token, None)?;
        token.with_context(|| format!("Windows does not hear « {language} »"))
    }
}

unsafe fn teach(grammar: &ISpRecoGrammar, sentences: &Sentences) -> anyhow::Result<()> {
    // SAFETY: as in `work`. A null state is the end of the sentence.
    unsafe {
        let mut start = SPSTATEHANDLE::default();
        grammar.GetRule(w!("order"), RULE, (SPRAF_TopLevel.0 | SPRAF_Active.0) as u32, true, &mut start)?;
        let (mut verb, mut link) = (SPSTATEHANDLE::default(), SPSTATEHANDLE::default());
        grammar.CreateNewState(start, &mut verb)?;
        grammar.CreateNewState(start, &mut link)?;
        // A name Windows cannot say, or has twice, is only missing.
        let add = |from, to, words: &str| {
            let words = HSTRING::from(words);
            let _ = grammar.AddWordTransition(from, to, &words, w!(" "), SPWT_LEXICAL, 1.0, std::ptr::null());
        };
        sentences.whole.iter().for_each(|words| add(start, SPSTATEHANDLE::default(), words));
        sentences.verbs.iter().for_each(|words| add(start, verb, words));
        sentences.links.iter().for_each(|words| add(verb, link, words));
        let nothing = PCWSTR::null();
        grammar.AddWordTransition(verb, link, nothing, nothing, SPWT_LEXICAL, 1.0, std::ptr::null())?;
        sentences.names.iter().for_each(|words| add(link, SPSTATEHANDLE::default(), words));
        Ok(grammar.Commit(0)?)
    }
}

unsafe fn guess(result: &ISpRecoResult) -> Option<Guess> {
    // SAFETY: as in `work`. Both answers are ours to free.
    unsafe {
        let mut text = PWSTR::null();
        // All of its words.
        result.GetText(u32::MAX, u32::MAX, true, &mut text, None).ok()?;
        let words = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        let phrase = result.GetPhrase().ok()?;
        let (sure, lasted) = ((*phrase).Base.Rule.SREngineConfidence, (*phrase).Base.ulAudioSizeTime);
        CoTaskMemFree(Some(phrase.cast()));
        // In units of 100 ns.
        Some(Guess { words: words?, sure, lasted: Duration::from_micros(u64::from(lasted) / 10) })
    }
}

/// A recording, and how many of its bytes were read.
#[implement(ISpStreamFormat)]
struct Sound(Mutex<(Vec<i16>, usize)>);

impl ISequentialStream_Impl for Sound_Impl {
    fn Read(&self, to: *mut c_void, wanted: u32, given: *mut u32) -> HRESULT {
        let mut sound = self.0.lock().unwrap();
        let left = sound.0.iter().skip(sound.1 / 2).flat_map(|sample| sample.to_le_bytes());
        let bytes: Vec<u8> = left.take(wanted as usize).collect();
        sound.1 += bytes.len();
        // SAFETY: the caller gives room for `wanted` bytes, and may not want the count.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
            if !given.is_null() {
                *given = bytes.len() as u32;
            }
        }
        S_OK
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
}

impl IStream_Impl for Sound_Impl {
    /// Only ever asked where it stands.
    fn Seek(&self, _: i64, _: STREAM_SEEK, position: *mut u64) -> windows::core::Result<()> {
        if !position.is_null() {
            // SAFETY: given by the caller to be written.
            unsafe { *position = self.0.lock().unwrap().1 as u64 };
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _: &STGC) -> windows::core::Result<()> {
        Ok(())
    }

    fn Revert(&self) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Stat(&self, _: *mut STATSTG, _: &STATFLAG) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Clone(&self) -> windows::core::Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}

impl ISpStreamFormat_Impl for Sound_Impl {
    fn GetFormat(&self, id: *const GUID) -> windows::core::Result<*mut WAVEFORMATEX> {
        // SAFETY: `id` is there to be written, whatever its type says; the caller frees
        // the description.
        unsafe {
            if !id.is_null() {
                *id.cast_mut() = WAVE;
            }
            let format = CoTaskMemAlloc(size_of::<WAVEFORMATEX>()).cast::<WAVEFORMATEX>();
            if format.is_null() {
                return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
            }
            format.write(WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 2,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            });
            Ok(format)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sounds as they are 100 ms after the last word, and the time each one takes.
    #[test]
    #[ignore = "needs the sounds of scripts/order-bench.ps1 and Windows' French recognizer"]
    fn hears_for_real() {
        let list = |words: &str| words.split('|').map(String::from).collect::<Vec<_>>();
        let start = Instant::now();
        let ear = Ear::open("fr");
        ear.expect(Sentences {
            whole: list("descends|remonte|annule ça|ouvre un nouvel onglet"),
            verbs: list("ouvre|clique sur|sélectionne|va sur"),
            links: list("le|la|le dossier|le fichier|le bouton"),
            names: list("Photos|Archives|Facture mars|Facture|Budget 2026|Budget|Paramètres|Envoyer|Bloc-notes|Chrome"),
        });
        ear.hear(99, &[0; 1600]);
        assert!(ear.heard.recv_timeout(Duration::from_secs(5)).unwrap().1.is_none());
        println!("ready in {} ms", start.elapsed().as_millis());
        for at in 0..20 {
            let wav = std::fs::read(format!("target/orders/{at:02}.wav")).unwrap();
            let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
            let mut sound: Vec<i16> = wav[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            sound.truncate(sound.iter().rposition(|s| s.unsigned_abs() > 500).unwrap());
            let said = sound.len() / 16;
            sound.extend([0; 1600]);
            let start = Instant::now();
            assert!(ear.hear(at, &sound));
            let guess = ear.heard.recv_timeout(Duration::from_secs(5)).unwrap().1;
            println!("{at:02} {said} ms, heard in {} ms: {guess:?}", start.elapsed().as_millis());
        }
    }
}
