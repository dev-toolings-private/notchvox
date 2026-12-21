//! Microphone: which one to use, level meter, and the samples themselves when a
//! recording is asked for. It closes as soon as the recording ends: while a
//! Bluetooth headset has its microphone on, Windows plays everything in it at
//! phone quality. A USB microphone has no such effect, so it is preferred. The
//! stream lives on its own thread because cpal streams are not `Send` on every
//! backend.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpal::ErrorKind;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{DeviceType, InterfaceType};

use crate::config::Config;
use crate::journal;
use crate::output::{self, Moment};
use crate::t;

/// Sound kept from before the key press, when the microphone was still open.
const PRE_ROLL: Duration = Duration::from_millis(300);

/// Sound normally arrives every 10 ms. After this much nothing, the microphone is
/// gone, whatever Windows says: AirPods that drop out only send a burst of
/// « buffer overrun » errors, then silence.
const STALLED: Duration = Duration::from_millis(700);
/// A headset whose link fails goes on sending crumbs: measured on AirPods Pro, all of
/// the sound for 2.3 s, then 5 % of it for 5 s, and again. Below this share of the
/// expected sound, over this time, what is said is lost.
const ENOUGH: f64 = 0.4;
const STARVED: Duration = Duration::from_millis(800);
/// Windows may move the sound while a headset changes over to its microphone, and
/// again when it changes back.
const SWITCHES: Duration = Duration::from_secs(4);
const SWITCHES_BACK: Duration = Duration::from_secs(8);
/// How long to wait for a microphone when there is none.
const COMES_BACK: Duration = Duration::from_secs(5);

/// Mono samples, -1.0 to 1.0, at the microphone's own rate.
pub struct Chunk {
    pub rate: u32,
    pub samples: Vec<f32>,
}

/// One opening of the microphone. Each has its own state, so a new one can
/// start while the last one is still closing.
struct Opening {
    /// Sound is really coming in.
    live: AtomicBool,
    /// No microphone, or it went away.
    failed: AtomicBool,
    level: AtomicU32,
    out: Mutex<Out>,
}

struct Out {
    sink: Option<Sender<Chunk>>,
    /// The last moments, for a recording that starts now.
    before: VecDeque<f32>,
    /// In use without a sink: level meter only.
    metering: bool,
    /// Another microphone was chosen.
    leave: bool,
    /// Last time sound arrived.
    heard: Option<Instant>,
    /// The stream is closing: too late to record with it.
    closed: bool,
}

pub struct Meter {
    /// Part of the name of the chosen microphone; empty to let `choose` decide.
    wanted: RefCell<String>,
    /// Seconds it stays open once nobody listens. `ALWAYS`: until Notchvox quits.
    stay: Arc<AtomicU64>,
    current: RefCell<Option<Arc<Opening>>>,
}

/// For `Meter::stay`.
const ALWAYS: u64 = u64::MAX;

fn stay(config: &Config) -> u64 {
    if config.keep_mic_open { ALWAYS } else { config.mic_stays_seconds }
}

impl Meter {
    pub fn new(config: &Config) -> Self {
        let meter = Self {
            wanted: RefCell::new(config.microphone.trim().to_string()),
            stay: Arc::new(AtomicU64::new(stay(config))),
            current: RefCell::default(),
        };
        if stay(config) == ALWAYS {
            meter.open(None, false);
        }
        meter
    }

    /// The settings changed. A microphone that is open follows at once.
    pub fn set_stay(&self, config: &Config) {
        self.stay.store(stay(config), Ordering::Relaxed);
        if stay(config) == ALWAYS {
            self.open_idle();
        }
    }

    /// Open, or still open, although nobody may be listening.
    pub fn is_open(&self) -> bool {
        self.live()
    }

    fn open_idle(&self) {
        let busy = self.current.borrow().as_ref().is_some_and(|o| {
            let out = o.out.lock().unwrap();
            !out.closed && !out.leave
        });
        if !busy {
            self.open(None, false);
        }
    }

    /// Latest input level, 0.0 (silence) to 1.0 (loud).
    pub fn level(&self) -> f32 {
        self.current.borrow().as_ref().map_or(0.0, |o| f32::from_bits(o.level.load(Ordering::Relaxed)))
    }

    /// False while the microphone is still waking up: what is said is lost.
    pub fn live(&self) -> bool {
        self.current.borrow().as_ref().is_some_and(|o| o.live.load(Ordering::Relaxed))
    }

    /// There is no microphone to wait for.
    pub fn failed(&self) -> bool {
        self.current.borrow().as_ref().is_some_and(|o| o.failed.load(Ordering::Relaxed))
    }

    pub fn start(&self) {
        self.open(None, true);
    }

    /// Like `start`, and delivers the sound until the receiver is dropped. The
    /// channel closes by itself when there is no usable microphone.
    pub fn record(&self) -> Receiver<Chunk> {
        let (tx, rx) = channel();
        self.open(Some(tx), false);
        rx
    }

    /// Uses the microphone that is already open, or opens it.
    fn open(&self, sink: Option<Sender<Chunk>>, metering: bool) {
        let mut current = self.current.borrow_mut();
        if let Some(opening) = &*current {
            let mut out = opening.out.lock().unwrap();
            if !out.closed && !out.leave {
                (out.sink, out.metering) = (sink, metering);
                return;
            }
        }
        let opening = Arc::new(Opening {
            live: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            level: AtomicU32::new(0),
            out: Mutex::new(Out { sink, before: VecDeque::new(), metering, leave: false, heard: None, closed: false }),
        });
        *current = Some(opening.clone());
        let (wanted, stay) = (self.wanted.borrow().clone(), self.stay.clone());
        thread::spawn(move || {
            let output = output::Guard::new();
            if let Err(err) = run(&opening, &wanted, &stay, &output) {
                journal::note(t!("journal.microphone", error = format_args!("{err:#}")));
                opening.failed.store(true, Ordering::Relaxed);
            }
            opening.live.store(false, Ordering::Relaxed);
            opening.level.store(0f32.to_bits(), Ordering::Relaxed);
            let mut out = opening.out.lock().unwrap();
            (out.sink, out.closed) = (None, true);
            out.before.clear();
            drop(out);
            output.closing();
            // The headset goes back to its music, or comes back after a drop-out.
            let closed = Instant::now();
            while closed.elapsed() < SWITCHES_BACK {
                output.check(Moment::Switching);
                thread::sleep(Duration::from_millis(300));
            }
        });
    }

    /// Nobody listens any more.
    pub fn stop(&self) {
        if let Some(opening) = &*self.current.borrow() {
            let mut out = opening.out.lock().unwrap();
            (out.sink, out.metering) = (None, false);
        }
    }

    pub fn wanted(&self) -> String {
        self.wanted.borrow().clone()
    }

    /// Takes effect at the next recording.
    pub fn set_wanted(&self, name: &str) {
        *self.wanted.borrow_mut() = name.to_string();
        if let Some(opening) = &*self.current.borrow() {
            opening.out.lock().unwrap().leave = true;
        }
        if self.stay.load(Ordering::Relaxed) == ALWAYS {
            self.open(None, false);
        }
    }
}

impl Drop for Meter {
    /// Closing the window during a microphone test must not leave it open.
    fn drop(&mut self) {
        self.stop();
        if let Some(opening) = &*self.current.borrow() {
            opening.out.lock().unwrap().leave = true;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Usb,
    /// Headset that is not on USB: Bluetooth. Using its microphone spoils its sound.
    Wireless,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Microphone {
    pub name: String,
    pub kind: Kind,
    /// Windows' own choice.
    pub default: bool,
}

/// The microphones connected right now. Slow enough to stay off the UI thread.
pub fn microphones() -> Vec<Microphone> {
    connected().map(|list| list.into_iter().map(|(microphone, _)| microphone).collect()).unwrap_or_default()
}

fn connected() -> anyhow::Result<Vec<(Microphone, cpal::Device)>> {
    let host = cpal::default_host();
    let default = host.default_input_device().and_then(|d| d.id().ok());
    let list = host.input_devices()?.filter_map(|device| {
        let about = device.description().ok()?;
        let kind = match (about.interface_type(), about.device_type()) {
            (InterfaceType::Usb, _) => Kind::Usb,
            // Windows does not say « Bluetooth » for AirPods, only « headset ».
            (InterfaceType::Bluetooth, _) | (_, DeviceType::Headset | DeviceType::Handset) => Kind::Wireless,
            _ => Kind::Other,
        };
        let is_default = default.is_some() && device.id().ok() == default;
        Some((Microphone { name: about.name().to_string(), kind, default: is_default }, device))
    });
    Ok(list.collect())
}

/// The microphone to record with: the wanted one if it is connected, else
/// Windows' default, unless that is a wireless headset and a USB one is there.
pub fn choose(list: &[Microphone], wanted: &str) -> Option<usize> {
    let wanted = wanted.to_lowercase();
    let named = || list.iter().position(|m| m.name.to_lowercase().contains(&wanted)).filter(|_| !wanted.is_empty());
    let default = list.iter().position(|m| m.default);
    let usb = || list.iter().position(|m| m.kind == Kind::Usb);
    named().or_else(|| match default {
        Some(at) if list[at].kind != Kind::Wireless => Some(at),
        // Windows takes a while to name a default when a headset comes back:
        // until then, any microphone is better than none.
        _ => usb().or(default).or((!list.is_empty()).then_some(0)),
    })
}

fn run(opening: &Arc<Opening>, wanted: &str, stay: &AtomicU64, output: &output::Guard) -> anyhow::Result<()> {
    // AirPods that dropped out come back by themselves after a few seconds.
    let start = Instant::now();
    let (mut list, chosen) = loop {
        let list = connected()?;
        let names: Vec<Microphone> = list.iter().map(|(microphone, _)| microphone.clone()).collect();
        if let Some(chosen) = choose(&names, wanted) {
            break (list, chosen);
        }
        let waited_for = opening.out.lock().unwrap().sink.is_some();
        if !waited_for || start.elapsed() > COMES_BACK {
            anyhow::bail!(t!("microphone.not_plugged"));
        }
        thread::sleep(Duration::from_millis(250));
    };
    let (Microphone { name, .. }, device) = list.swap_remove(chosen);
    let config = device.default_input_config()?;
    let rate = config.sample_rate();
    let channels = usize::from(config.channels()).max(1);
    journal::opened(&name, rate);

    let lost = Arc::new(AtomicBool::new(false));
    let gone = lost.clone();
    let mut skipped = false;
    let err_fn = move |err: cpal::Error| match err.kind() {
        // They come by the dozen: one line is enough.
        ErrorKind::Xrun if skipped => {}
        ErrorKind::Xrun => {
            skipped = true;
            journal::note(t!("microphone.lost_sound"));
        }
        kind => {
            journal::note(t!("journal.microphone_error", error = err));
            // Glitches pass; a stream that is gone must end the recording.
            if matches!(kind, ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated) {
                gone.store(true, Ordering::SeqCst);
            }
        }
    };
    let arrived = Arc::new(AtomicU64::new(0));
    let counted = arrived.clone();
    let pre_roll = (f64::from(rate) * PRE_ROLL.as_secs_f64()) as usize;
    let heard = opening.clone();
    let on_sound = move |samples: &mut dyn Iterator<Item = f32>| {
        let all: Vec<f32> = samples.collect();
        publish(&heard.level, all.iter().copied());
        // A Bluetooth headset first sends perfect silence while it switches over.
        if all.iter().any(|s| *s != 0.0) {
            heard.live.store(true, Ordering::Relaxed);
        }
        counted.fetch_add((all.len() / channels) as u64, Ordering::Relaxed);
        let mut mono: Vec<f32> =
            all.chunks(channels).map(|frame| frame.iter().sum::<f32>() / frame.len() as f32).collect();
        let mut out = heard.out.lock().unwrap();
        out.heard = Some(Instant::now());
        let Some(sink) = out.sink.clone() else {
            out.before.extend(mono);
            let extra = out.before.len().saturating_sub(pre_roll);
            out.before.drain(..extra);
            return;
        };
        if !out.before.is_empty() {
            mono = out.before.drain(..).chain(mono).collect();
        }
        if sink.send(Chunk { rate, samples: mono }).is_err() {
            out.sink = None;
        }
    };

    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config.into(),
            move |data: &[f32], _: &cpal::InputCallbackInfo| on_sound(&mut data.iter().copied()),
            err_fn,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            config.into(),
            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                on_sound(&mut data.iter().map(|s| *s as f32 / i16::MAX as f32))
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::U16 => device.build_input_stream(
            config.into(),
            move |data: &[u16], _: &cpal::InputCallbackInfo| {
                on_sound(&mut data.iter().map(|s| (*s as f32 - 32768.0) / 32768.0))
            },
            err_fn,
            None,
        )?,
        other => anyhow::bail!(t!("microphone.format", format = format_args!("{other:?}"))),
    };
    stream.play()?;
    let mut idle_since: Option<Instant> = None;
    let opened = Instant::now();
    let mut checked = opened;
    let mut supply = Supply::default();
    loop {
        thread::sleep(Duration::from_millis(30));
        if checked.elapsed() > Duration::from_millis(300) {
            checked = Instant::now();
            output.check(if opened.elapsed() < SWITCHES { Moment::Switching } else { Moment::Steady });
        }
        if lost.load(Ordering::SeqCst) {
            anyhow::bail!(t!("microphone.unplugged"));
        }
        let mut out = opening.out.lock().unwrap();
        if out.heard.is_some_and(|at| at.elapsed() > STALLED) {
            drop(out);
            anyhow::bail!(t!("microphone.dropped"));
        }
        let idle = out.sink.is_none() && !out.metering;
        if !idle {
            idle_since = None;
            drop(out);
            if supply.is_short(Instant::now(), arrived.load(Ordering::Relaxed), rate) {
                anyhow::bail!(t!("microphone.starved"));
            }
            continue;
        }
        supply = Supply::default();
        let idle_for = idle_since.get_or_insert_with(Instant::now).elapsed();
        if out.leave || is_over(idle_for, stay.load(Ordering::Relaxed)) {
            out.closed = true;
            return Ok(());
        }
    }
}

/// How much sound arrived lately.
#[derive(Default)]
struct Supply(VecDeque<(Instant, u64)>);

impl Supply {
    fn is_short(&mut self, now: Instant, arrived: u64, rate: u32) -> bool {
        // A headset takes its time before the first sound.
        if arrived == 0 {
            return false;
        }
        self.0.push_back((now, arrived));
        while self.0.get(1).is_some_and(|(at, _)| now - *at >= STARVED) {
            self.0.pop_front();
        }
        let (since, had) = self.0[0];
        let time = now - since;
        time >= STARVED && ((arrived - had) as f64) < ENOUGH * time.as_secs_f64() * f64::from(rate)
    }
}

fn is_over(idle: Duration, stay: u64) -> bool {
    stay != ALWAYS && idle >= Duration::from_secs(stay)
}

/// RMS of the buffer, mapped to a perceptual 0..1 scale and smoothed.
fn publish(level: &AtomicU32, samples: impl Iterator<Item = f32>) {
    let (sum, n) = samples.fold((0.0f32, 0usize), |(s, n), x| (s + x * x, n + 1));
    if n == 0 {
        return;
    }
    let rms = (sum / n as f32).sqrt();
    let db = 20.0 * rms.max(1e-5).log10(); // ~ -100 dB .. 0 dB
    let target = ((db + 55.0) / 45.0).clamp(0.0, 1.0);
    let prev = f32::from_bits(level.load(Ordering::Relaxed));
    let next = if target > prev { target } else { prev * 0.85 + target * 0.15 };
    level.store(next.to_bits(), Ordering::Relaxed);
}

/// Streaming conversion to another rate, by windowed sinc.
///
/// The filter matters more than it seems. Repeating the samples of an 8 kHz
/// headset to reach 16 kHz mirrors the voice above 4 kHz: people hardly hear it,
/// but « Fais une recherche sur l'actualité IA » was recognised as « C'est une
/// recherche sur l'actualité hier ».
pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    /// Highest frequency kept, as a share of the input rate.
    cutoff: f64,
    /// Input samples needed on each side of an output sample.
    reach: usize,
    input: VecDeque<f32>,
    /// Position of the next output sample in `input`.
    at: f64,
}

impl Resampler {
    /// Crossings of the sinc kept on each side: more is sharper and slower.
    const LOBES: f64 = 24.0;

    pub fn new(from: u32, to: u32) -> Self {
        let step = f64::from(from.max(1)) / f64::from(to);
        let cutoff = 0.5 * 0.96 / step.max(1.0);
        let reach = (Self::LOBES / (2.0 * cutoff)).ceil() as usize;
        // Silence before the first sample, so that it can be converted too.
        Self { step, cutoff, reach, input: std::iter::repeat_n(0.0, reach).collect(), at: reach as f64 }
    }

    pub fn push(&mut self, samples: &[f32]) -> Vec<i16> {
        self.input.extend(samples);
        let mut out = Vec::with_capacity((samples.len() as f64 / self.step) as usize + 1);
        while self.at as usize + self.reach < self.input.len() {
            let center = self.at as usize;
            let mut sum = 0.0;
            for n in center + 1 - self.reach..=center + self.reach {
                sum += f64::from(self.input[n]) * self.kernel(n as f64 - self.at);
            }
            out.push((sum.clamp(-1.0, 1.0) * 32767.0) as i16);
            self.at += self.step;
        }
        let done = (self.at as usize + 1).saturating_sub(self.reach).min(self.input.len());
        self.input.drain(..done);
        self.at -= done as f64;
        out
    }

    /// Low-pass filter at `x` input samples from its centre (Blackman window).
    fn kernel(&self, x: f64) -> f64 {
        use std::f64::consts::PI;
        let width = x / self.reach as f64;
        if width.abs() >= 1.0 {
            return 0.0;
        }
        let window = 0.42 + 0.5 * (PI * width).cos() + 0.08 * (2.0 * PI * width).cos();
        let angle = 2.0 * PI * self.cutoff * x;
        let sinc = if angle.abs() < 1e-9 { 1.0 } else { angle.sin() / angle };
        2.0 * self.cutoff * sinc * window
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_microphone_stays_as_long_as_asked() {
        let config = |keep, seconds| Config { keep_mic_open: keep, mic_stays_seconds: seconds, ..Config::default() };
        let over = |idle: u64, config: &Config| is_over(Duration::from_secs(idle), stay(config));
        assert!(over(0, &Config::default()));
        assert!(!over(14, &config(false, 15)) && over(15, &config(false, 15)));
        assert!(!over(1_000_000, &config(true, 0)));
    }

    #[test]
    fn a_headset_that_sends_crumbs_is_noticed() {
        // As measured: 80 samples every 10 ms for 2.3 s, then one packet out of fifteen.
        let start = Instant::now();
        let (mut supply, mut arrived, mut noticed) = (Supply::default(), 0, None);
        for step in 0..400u64 {
            let at = step * 10;
            if at > 900 && (at < 3200 || step % 15 == 0) {
                arrived += 80;
            }
            let short = step % 3 == 0 && supply.is_short(start + Duration::from_millis(at), arrived, 8000);
            if short && noticed.is_none() {
                noticed = Some(at);
            }
        }
        let noticed = noticed.unwrap();
        assert!((3200..3900).contains(&noticed), "{noticed}");
    }

    fn microphone(name: &str, kind: Kind, default: bool) -> Microphone {
        Microphone { name: name.into(), kind, default }
    }

    #[test]
    fn a_usb_microphone_spares_the_headset() {
        let airpods = microphone("Casque (AirPods Pro)", Kind::Wireless, true);
        let elgato = microphone("Microphone (Elgato Wave Go)", Kind::Usb, false);
        let camera = microphone("Webcam", Kind::Usb, false);
        assert_eq!(choose(&[], ""), None);
        assert_eq!(choose(std::slice::from_ref(&airpods), ""), Some(0));
        // Just reconnected, not yet Windows' default.
        assert_eq!(choose(&[microphone("Casque (AirPods Pro)", Kind::Wireless, false)], ""), Some(0));
        assert_eq!(choose(&[airpods.clone(), elgato.clone()], ""), Some(1));
        // A choice made here wins, and is only set aside while it is unplugged.
        let all = [airpods.clone(), camera.clone(), elgato];
        assert_eq!(choose(&all, "elgato wave"), Some(2));
        assert_eq!(choose(&all, "airpods"), Some(0));
        assert_eq!(choose(&[airpods, camera], "elgato wave"), Some(1));
        // So does a choice made in Windows, as long as it is not the headset.
        let line = microphone("Entrée ligne", Kind::Other, true);
        assert_eq!(choose(&[microphone("Webcam", Kind::Usb, false), line], ""), Some(1));
    }

    fn tone(rate: u32, hertz: f32) -> Vec<f32> {
        (0..rate).map(|i| (i as f32 / rate as f32 * hertz * std::f32::consts::TAU).sin() * 0.5).collect()
    }

    /// Strength of one frequency in a 16 kHz sound, edges left out.
    fn strength(sound: &[i16], hertz: f32) -> f32 {
        let middle = &sound[1_600..sound.len() - 1_600];
        let (mut a, mut b) = (0.0, 0.0);
        for (i, s) in middle.iter().enumerate() {
            let angle = i as f32 / 16_000.0 * hertz * std::f32::consts::TAU;
            a += f32::from(*s) / 32768.0 * angle.cos();
            b += f32::from(*s) / 32768.0 * angle.sin();
        }
        a.hypot(b) * 2.0 / middle.len() as f32
    }

    fn resample(sound: &[f32], from: u32) -> Vec<i16> {
        let mut resampler = Resampler::new(from, 16_000);
        sound.chunks(441).flat_map(|chunk| resampler.push(chunk)).collect()
    }

    #[test]
    fn resampling_keeps_length_and_tone_across_chunks() {
        for from in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let out = resample(&tone(from, 440.0), from);
            // The last few milliseconds wait for sound that never comes.
            assert!((15_900..=16_000).contains(&out.len()), "{from}: {}", out.len());
            let kept = strength(&out, 440.0);
            assert!((0.49..0.51).contains(&kept), "{from}: {kept}");
        }
    }

    #[test]
    fn resampling_invents_no_frequency() {
        // Phone quality: 3 kHz must not come back as 5 kHz.
        let out = resample(&tone(8_000, 3_000.0), 8_000);
        assert!(strength(&out, 3_000.0) > 0.49);
        assert!(strength(&out, 5_000.0) < 0.001, "{}", strength(&out, 5_000.0));
        // Studio quality: 10 kHz does not fit in 16 kHz, and must not come back as 6 kHz.
        let out = resample(&tone(48_000, 10_000.0), 48_000);
        assert!(strength(&out, 6_000.0) < 0.001, "{}", strength(&out, 6_000.0));
    }
}
