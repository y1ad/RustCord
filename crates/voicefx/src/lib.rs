//! Voice changer for RustCord. One sample in, one sample out, 48 kHz mono, meant to sit
//! between the microphone conditioning (downmix + resample) and the 20 ms Opus framing.
//!
//! Everything is allocated in `VoiceFx::new`; `process` allocates nothing. The delay is
//! about 15 ms for the pitch effects and zero for the others.
//!
//! This file is a standalone crate (`crates/voicefx`) and is also compiled straight into
//! the voice crate (`crates/voice/src/activity.rs` includes it by path), so the voice crate
//! needs no new dependency.
#![forbid(unsafe_code)]

use std::f32::consts::PI;
use std::sync::atomic::{AtomicU8, Ordering};

/// Delay-line length (a power of two, so wrapping is a mask).
const LEN: usize = 8192;
const MASK: usize = LEN - 1;
/// Pitch-shifter window: the delay each tap sweeps through, in seconds.
const WINDOW_SECS: f32 = 0.030;

/// The effects on offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Effect {
    Off = 0,
    /// Lower pitch (about a fourth down).
    Deep = 1,
    /// Higher pitch (about a fourth up).
    High = 2,
    /// Much higher pitch.
    Chipmunk = 3,
    /// Very low and distorted.
    Demon = 4,
    /// Ring modulation, a metallic robot voice.
    Robot = 5,
    /// Repeating echo.
    Echo = 6,
}

impl Effect {
    pub const ALL: [Effect; 7] =
        [Effect::Off, Effect::Deep, Effect::High, Effect::Chipmunk, Effect::Demon, Effect::Robot, Effect::Echo];

    /// Name for the menu.
    pub fn label(self) -> &'static str {
        match self {
            Effect::Off => "Sin efecto",
            Effect::Deep => "Grave",
            Effect::High => "Agudo",
            Effect::Chipmunk => "Ardilla",
            Effect::Demon => "Demonio",
            Effect::Robot => "Robot",
            Effect::Echo => "Eco",
        }
    }

    pub fn id(self) -> u8 {
        self as u8
    }

    /// Unknown ids mean no effect.
    pub fn from_id(id: u8) -> Effect {
        Effect::ALL.iter().copied().find(|e| e.id() == id).unwrap_or(Effect::Off)
    }
}

/// The effect the call is using right now: set from the UI, read by the audio worker.
static GLOBAL: AtomicU8 = AtomicU8::new(0);

pub fn set_global(effect: Effect) {
    GLOBAL.store(effect.id(), Ordering::Relaxed);
}

pub fn global() -> Effect {
    Effect::from_id(GLOBAL.load(Ordering::Relaxed))
}

/// Two read taps on a delay line, half a window apart, whose delay drifts so that the
/// signal is read faster or slower than it was written; a sine-squared crossfade hides
/// the jump when a tap wraps around.
struct Shifter {
    buf: Box<[f32]>,
    write: usize,
    phase: f32,
    window: f32,
}

impl Shifter {
    fn new(rate: f32) -> Self {
        let window = (rate * WINDOW_SECS).min((LEN - 8) as f32);
        Self { buf: vec![0.0; LEN].into_boxed_slice(), write: 0, phase: 0.0, window }
    }

    fn tap(&self, phase: f32) -> f32 {
        let delay = phase * self.window + 2.0;
        let pos = (self.write as f32 - delay).rem_euclid(LEN as f32);
        let i0 = pos as usize & MASK;
        let i1 = (i0 + 1) & MASK;
        let frac = pos - pos.floor();
        self.buf[i0] * (1.0 - frac) + self.buf[i1] * frac
    }

    /// `ratio` 2.0 is an octave up, 0.5 an octave down.
    fn process(&mut self, x: f32, ratio: f32) -> f32 {
        self.buf[self.write] = x;
        self.write = (self.write + 1) & MASK;
        self.phase += (1.0 - ratio) / self.window;
        self.phase -= self.phase.floor();
        let other = (self.phase + 0.5).fract();
        let s = (PI * self.phase).sin();
        let wa = s * s;
        self.tap(self.phase) * wa + self.tap(other) * (1.0 - wa)
    }
}

pub struct VoiceFx {
    effect: Effect,
    rate: f32,
    shifter: Shifter,
    osc: f32,
    echo: Box<[f32]>,
    echo_write: usize,
    echo_delay: usize,
}

impl Default for VoiceFx {
    fn default() -> Self {
        Self::new(48_000.0)
    }
}

impl VoiceFx {
    pub fn new(rate: f32) -> Self {
        let echo_len = (rate * 0.5) as usize + 1;
        Self {
            effect: Effect::Off,
            rate,
            shifter: Shifter::new(rate),
            osc: 0.0,
            echo: vec![0.0; echo_len].into_boxed_slice(),
            echo_write: 0,
            echo_delay: (rate * 0.2) as usize,
        }
    }

    pub fn effect(&self) -> Effect {
        self.effect
    }

    pub fn set_effect(&mut self, effect: Effect) {
        self.effect = effect;
    }

    pub fn process(&mut self, x: f32) -> f32 {
        let y = match self.effect {
            Effect::Off => return x,
            Effect::Deep => self.shifter.process(x, 0.75),
            Effect::High => self.shifter.process(x, 1.3),
            Effect::Chipmunk => self.shifter.process(x, 1.7),
            Effect::Demon => (self.shifter.process(x, 0.6) * 3.0).tanh() * 0.8,
            Effect::Robot => {
                self.osc += 50.0 / self.rate;
                self.osc -= self.osc.floor();
                x * (2.0 * PI * self.osc).sin() * 1.4
            }
            Effect::Echo => {
                let len = self.echo.len();
                let read = (self.echo_write + len - self.echo_delay) % len;
                let delayed = self.echo[read];
                self.echo[self.echo_write] = x + delayed * 0.4;
                self.echo_write = (self.echo_write + 1) % len;
                x + delayed * 0.5
            }
        };
        y.clamp(-1.0, 1.0)
    }

    pub fn process_block(&mut self, block: &mut [f32]) {
        for s in block {
            *s = self.process(*s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn run(effect: Effect, freq: f32) -> Vec<f32> {
        let mut fx = VoiceFx::new(RATE);
        fx.set_effect(effect);
        (0..RATE as usize * 2)
            .map(|i| fx.process(0.5 * (2.0 * PI * freq * i as f32 / RATE).sin()))
            .collect()
    }

    /// Rising zero crossings per second over the last 1.5 s: the pitch in Hz.
    fn pitch(out: &[f32]) -> f32 {
        let tail = &out[24_000..];
        let n = tail.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32;
        n / (tail.len() as f32 / RATE)
    }

    #[test]
    fn off_passes_the_signal_through() {
        let mut fx = VoiceFx::new(RATE);
        for i in 0..1000 {
            let x = (i as f32 * 0.01).sin() * 0.3;
            assert_eq!(fx.process(x), x);
        }
    }

    #[test]
    fn ids_round_trip_and_unknown_ids_mean_off() {
        for effect in Effect::ALL {
            assert_eq!(Effect::from_id(effect.id()), effect);
        }
        assert_eq!(Effect::from_id(200), Effect::Off);
    }

    #[test]
    fn pitch_effects_move_the_pitch() {
        for (effect, ratio) in [(Effect::Deep, 0.75), (Effect::High, 1.3), (Effect::Chipmunk, 1.7)] {
            let out = run(effect, 440.0);
            let want = 440.0 * ratio;
            let got = pitch(&out);
            assert!((got - want).abs() < want * 0.1, "{effect:?}: wanted {want} Hz, got {got} Hz");
            let rms = (out[24_000..].iter().map(|s| s * s).sum::<f32>() / 24_000.0).sqrt();
            assert!(rms > 0.1, "{effect:?} is too quiet: {rms}");
        }
    }

    #[test]
    fn every_effect_stays_in_range_on_noise() {
        let mut seed = 12345u32;
        for effect in Effect::ALL {
            let mut fx = VoiceFx::new(RATE);
            fx.set_effect(effect);
            for _ in 0..96_000 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let x = (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
                let y = fx.process(x);
                assert!(y.is_finite() && (-1.0..=1.0).contains(&y), "{effect:?}: {y}");
            }
        }
    }
}
