//! Tiny synthesizer for metronome clicks and drum sounds (no samples needed).

use crate::model::Lane;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sound {
    Click { accent: bool },
    Drum { lane: Lane, vel: f32, open: bool },
}

#[derive(Debug, Clone, Copy)]
struct Params {
    f0: f32,
    f1: f32,
    sweep: f32,
    tone_decay: f32,
    tone_amp: f32,
    noise_decay: f32,
    noise_amp: f32,
    /// One-pole high-pass coefficient for the noise (0 = none, →1 = brighter).
    hp: f32,
}

const SILENT: Params = Params { f0: 0.0, f1: 0.0, sweep: 1.0, tone_decay: 0.001, tone_amp: 0.0, noise_decay: 0.001, noise_amp: 0.0, hp: 0.0 };

fn params(sound: Sound) -> (Params, f32) {
    match sound {
        Sound::Click { accent } => {
            let f = if accent { 1600.0 } else { 1050.0 };
            (Params { f0: f, f1: f, tone_decay: 0.012, tone_amp: 0.8, ..SILENT }, 1.0)
        }
        Sound::Drum { lane, vel, open } => {
            let p = match lane {
                Lane::Kick => Params { f0: 150.0, f1: 45.0, sweep: 0.04, tone_decay: 0.28, tone_amp: 1.0, noise_decay: 0.008, noise_amp: 0.15, hp: 0.0 },
                Lane::Snare => Params { f0: 210.0, f1: 180.0, sweep: 0.02, tone_decay: 0.07, tone_amp: 0.45, noise_decay: 0.12, noise_amp: 0.6, hp: 0.6 },
                Lane::HiHat => Params { noise_decay: if open { 0.3 } else { 0.035 }, noise_amp: 0.4, hp: 0.95, ..SILENT },
                Lane::HiHatPedal => Params { noise_decay: 0.03, noise_amp: 0.3, hp: 0.9, ..SILENT },
                Lane::Tom1 => Params { f0: 240.0, f1: 190.0, sweep: 0.05, tone_decay: 0.25, tone_amp: 0.8, noise_decay: 0.01, noise_amp: 0.1, hp: 0.3 },
                Lane::Tom2 => Params { f0: 175.0, f1: 140.0, sweep: 0.05, tone_decay: 0.28, tone_amp: 0.8, noise_decay: 0.01, noise_amp: 0.1, hp: 0.3 },
                Lane::FloorTom => Params { f0: 120.0, f1: 95.0, sweep: 0.06, tone_decay: 0.35, tone_amp: 0.85, noise_decay: 0.01, noise_amp: 0.1, hp: 0.3 },
                Lane::Crash => Params { noise_decay: 0.8, noise_amp: 0.35, hp: 0.9, ..SILENT },
                Lane::Ride => Params { f0: 3200.0, f1: 3200.0, tone_decay: 0.4, tone_amp: 0.08, noise_decay: 0.6, noise_amp: 0.18, hp: 0.95, ..SILENT },
            };
            (p, vel.clamp(0.0, 1.0))
        }
    }
}

/// One playing sound. Call `next_sample()` per sample until `done()`.
pub struct Voice {
    p: Params,
    gain: f32,
    t: u32,
    len: u32,
    dt: f32,
    phase: f32,
    rng: u32,
    hp_x: f32,
    hp_y: f32,
}

impl Voice {
    pub fn new(sound: Sound, sr: f32) -> Voice {
        let (p, gain) = params(sound);
        let longest = p.tone_decay.max(p.noise_decay);
        let len = (longest * 5.0 * sr).ceil().max(1.0) as u32;
        Voice { p, gain, t: 0, len, dt: 1.0 / sr, phase: 0.0, rng: 0x9E37_79B9, hp_x: 0.0, hp_y: 0.0 }
    }

    pub fn next_sample(&mut self) -> f32 {
        if self.done() {
            return 0.0;
        }
        let t = self.t as f32 * self.dt;
        self.t += 1;
        let p = &self.p;
        let mut out = 0.0;
        if p.tone_amp > 0.0 {
            let f = p.f1 + (p.f0 - p.f1) * (-t / p.sweep).exp();
            self.phase = (self.phase + std::f32::consts::TAU * f * self.dt) % std::f32::consts::TAU;
            out += self.phase.sin() * p.tone_amp * (-t / p.tone_decay).exp();
        }
        if p.noise_amp > 0.0 {
            // xorshift32 white noise
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 17;
            self.rng ^= self.rng << 5;
            let x = (self.rng as f32 / u32::MAX as f32) * 2.0 - 1.0;
            let y = if p.hp > 0.0 { p.hp * (self.hp_y + x - self.hp_x) } else { x };
            self.hp_x = x;
            self.hp_y = y;
            out += y * p.noise_amp * (-t / p.noise_decay).exp();
        }
        // 2 ms attack ramp avoids clicks on the first sample
        let attack = (t / 0.002).min(1.0);
        out * self.gain * attack
    }

    pub fn done(&self) -> bool {
        self.t >= self.len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(s: Sound) -> Vec<f32> {
        let mut v = Voice::new(s, 48_000.0);
        let mut out = Vec::new();
        while !v.done() {
            out.push(v.next_sample());
            assert!(out.len() < 48_000 * 5, "voice never finished");
        }
        out
    }

    #[test]
    fn voice_finishes_and_is_finite() {
        let mut sounds = vec![Sound::Click { accent: true }, Sound::Click { accent: false }];
        for lane in Lane::ALL {
            sounds.push(Sound::Drum { lane, vel: 1.0, open: false });
        }
        sounds.push(Sound::Drum { lane: Lane::HiHat, vel: 1.0, open: true });
        for s in sounds {
            let out = render(s);
            assert!(!out.is_empty());
            assert!(out.iter().all(|x| x.is_finite() && x.abs() <= 1.5), "{s:?}");
            let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(peak > 0.05, "{s:?} is silent");
        }
    }

    #[test]
    fn open_hihat_rings_longer() {
        let closed = render(Sound::Drum { lane: Lane::HiHat, vel: 1.0, open: false }).len();
        let open = render(Sound::Drum { lane: Lane::HiHat, vel: 1.0, open: true }).len();
        assert!(open > closed * 3);
    }

    #[test]
    fn velocity_scales_level() {
        let peak = |vel| render(Sound::Drum { lane: Lane::Snare, vel, open: false }).iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak(0.3) < peak(1.0) * 0.5);
    }
}
