//! A short sound once the microphone really listens: the eyes are on the text being
//! written, not on the bar. It comes when the microphone is open, not when the key goes
//! down, so it means « speak now », even on a Bluetooth headset that takes seconds.
//! Made here: no file to ship.

use std::sync::OnceLock;

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

const RATE: u32 = 44_100;

/// Two soft rising notes, about a tenth of a second.
pub fn listening() {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    let wav = WAV.get_or_init(|| wav(&notes(&[(660.0, 0.045), (990.0, 0.07)])));
    // SAFETY: the sound is static, so it outlives the asynchronous playing.
    unsafe {
        let _ = PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Each note fades in quickly and out slowly: no click at either end.
fn notes(notes: &[(f32, f32)]) -> Vec<i16> {
    let mut samples = Vec::new();
    for &(pitch, seconds) in notes {
        let count = (seconds * RATE as f32) as usize;
        samples.extend((0..count).map(|i| {
            let t = i as f32 / RATE as f32;
            let rise = (t / 0.004).min(1.0);
            let fall = (1.0 - i as f32 / count as f32).powi(2);
            let wave = (std::f32::consts::TAU * pitch * t).sin();
            (wave * rise * fall * 0.18 * i16::MAX as f32) as i16
        }));
    }
    samples
}

/// Mono, 16 bits.
fn wav(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_is_a_short_quiet_wave_file() {
        let samples = notes(&[(660.0, 0.045), (990.0, 0.07)]);
        let wav = wav(&samples);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize, wav.len() - 8);
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        let seconds = samples.len() as f32 / RATE as f32;
        assert!((0.1..0.15).contains(&seconds));
        // Quiet, and silent at both ends.
        assert!(samples.iter().all(|s| s.unsigned_abs() < i16::MAX as u16 / 5));
        assert!(samples[0] == 0 && samples.last().unwrap().unsigned_abs() < 50);
    }
}
