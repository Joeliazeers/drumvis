//! Tempo (BPM) and beat-phase detection from audio.

#[derive(Debug, Clone, PartialEq)]
pub struct BpmResult {
    pub bpm: f64,
    /// Song time of the first detected beat (seconds, within the first beat period).
    pub first_beat_s: f64,
    /// 0..1, higher = clearer pulse.
    pub confidence: f32,
    /// Common octave alternatives (×2, ÷2).
    pub alternatives: Vec<f64>,
}

use rustfft::{num_complex::Complex, FftPlanner};

const MIN_BPM: f64 = 60.0;
const MAX_BPM: f64 = 200.0;
const PRIOR_CENTER: f64 = 120.0;
/// Width of the log-Gaussian tempo prior, in octaves.
const PRIOR_WIDTH: f64 = 1.0;
const WIN: usize = 1024;
const HOP: usize = 256;

fn prior(bpm: f64) -> f64 {
    let x = (bpm / PRIOR_CENTER).log2() / PRIOR_WIDTH;
    (-0.5 * x * x).exp()
}

fn interp(v: &[f64], x: f64) -> f64 {
    if x < 0.0 {
        return 0.0;
    }
    let i = x.floor() as usize;
    if i + 1 >= v.len() {
        return v.last().copied().filter(|_| i < v.len()).unwrap_or(0.0);
    }
    let f = x - i as f64;
    v[i] * (1.0 - f) + v[i + 1] * f
}

/// Below this frequency, onsets count as "low band" (kick / bass) for beat phase.
const LOW_BAND_HZ: f64 = 250.0;

struct Envelope {
    full: Vec<f64>,
    low: Vec<f64>,
    fps: f64,
    /// Seconds of frame 0.
    t0: f64,
}

/// Spectral-flux onset envelopes (full band and low band).
fn onset_envelope(mono: &[f32], sr: u32) -> Envelope {
    // Crude decimation to ~22 kHz (box filter), plenty for onset detection.
    let d = ((sr as f64 / 22_050.0).round() as usize).max(1);
    let x: Vec<f32> = mono.chunks(d).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    let sr2 = sr as f64 / d as f64;
    if x.len() < WIN * 4 {
        return Envelope { full: vec![], low: vec![], fps: sr2 / HOP as f64, t0: 0.0 };
    }
    let low_bins = ((LOW_BAND_HZ / (sr2 / WIN as f64)).ceil() as usize).max(2);
    let window: Vec<f32> = (0..WIN).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WIN as f32).cos()).collect();
    let fft = FftPlanner::<f32>::new().plan_fft_forward(WIN);
    let bins = WIN / 2;
    let mut prev = vec![0.0f32; bins];
    let mut buf = vec![Complex::new(0.0f32, 0.0); WIN];
    let mut env = Vec::with_capacity(x.len() / HOP);
    let mut low_env = Vec::with_capacity(x.len() / HOP);
    let mut i = 0;
    while i + WIN <= x.len() {
        for (k, b) in buf.iter_mut().enumerate() {
            *b = Complex::new(x[i + k] * window[k], 0.0);
        }
        fft.process(&mut buf);
        let mut flux = 0.0f64;
        let mut low = 0.0f64;
        for k in 1..bins {
            let m = (1.0 + 100.0 * buf[k].norm()).ln();
            let diff = m - prev[k];
            if diff > 0.0 {
                flux += diff as f64;
                if k < low_bins {
                    low += diff as f64;
                }
            }
            prev[k] = m;
        }
        env.push(flux);
        low_env.push(low);
        i += HOP;
    }
    let fps = sr2 / HOP as f64;
    // Frame k is centred at k*HOP + WIN/2.
    Envelope { full: normalize_env(env, fps), low: normalize_env(low_env, fps), fps, t0: (WIN as f64 / 2.0) / sr2 }
}

/// Zero the first frame, subtract the local mean (~0.5 s) and half-wave rectify.
fn normalize_env(mut env: Vec<f64>, fps: f64) -> Vec<f64> {
    if let Some(first) = env.first_mut() {
        *first = 0.0; // first frame has no predecessor
    }
    let half = ((fps * 0.25) as usize).max(1);
    let mut prefix = vec![0.0; env.len() + 1];
    for (k, v) in env.iter().enumerate() {
        prefix[k + 1] = prefix[k] + v;
    }
    (0..env.len())
        .map(|k| {
            let a = k.saturating_sub(half);
            let b = (k + half + 1).min(env.len());
            let mean = (prefix[b] - prefix[a]) / (b - a) as f64;
            (env[k] - mean).max(0.0)
        })
        .collect()
}

/// Sum of the envelope sampled every `period` frames starting at `phase`.
fn comb(env: &[f64], phase: f64, period: f64) -> f64 {
    let mut acc = 0.0;
    let mut x = phase;
    while x < env.len() as f64 - 1.0 {
        acc += interp(env, x);
        x += period;
    }
    acc
}

pub fn detect_bpm(mono: &[f32], sr: u32) -> Option<BpmResult> {
    if sr == 0 || mono.is_empty() {
        return None;
    }
    let rms = (mono.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / mono.len() as f64).sqrt();
    if rms < 1e-4 {
        return None;
    }
    let Envelope { full: env, low, fps, t0 } = onset_envelope(mono, sr);
    let max_lag = (fps * 60.0 / MIN_BPM * 8.5).ceil() as usize;
    if env.len() < (fps * 60.0 / MIN_BPM * 4.0) as usize {
        return None;
    }
    let energy: f64 = env.iter().map(|v| v * v).sum();
    if energy <= 1e-12 {
        return None;
    }
    // Normalised autocorrelation.
    let n = env.len();
    let ac: Vec<f64> = (0..max_lag.min(n - 1))
        .map(|l| env[..n - l].iter().zip(&env[l..]).map(|(a, b)| a * b).sum::<f64>() / (n - l) as f64)
        .collect();

    // Score a tempo by its autocorrelation at several multiples of the period.
    let score = |bpm: f64| {
        let lag = fps * 60.0 / bpm;
        let mut s = 0.0;
        let mut k = 1.0;
        while k * lag < ac.len() as f64 - 1.0 && k <= 4.0 {
            s += interp(&ac, k * lag);
            k += 1.0;
        }
        s / (k - 1.0).max(1.0)
    };

    // Coarse search (0.5 BPM steps) weighted by the prior, then fine refine.
    let mut best = (MIN_BPM, f64::MIN);
    let mut raw_scores = Vec::new();
    let mut b = MIN_BPM;
    while b <= MAX_BPM {
        let sc = score(b);
        raw_scores.push(sc);
        let w = sc * prior(b);
        if w > best.1 {
            best = (b, w);
        }
        b += 0.5;
    }
    let mut fine = best.0;
    let mut fine_score = f64::MIN;
    let mut f = best.0 - 1.0;
    while f <= best.0 + 1.0 {
        let sc = score(f);
        if sc > fine_score {
            fine_score = sc;
            fine = f;
        }
        f += 0.01;
    }
    let bpm = (fine * 10.0).round() / 10.0;

    let mean = raw_scores.iter().sum::<f64>() / raw_scores.len() as f64;
    let confidence = if mean > 0.0 { ((fine_score / mean - 1.0) / 3.0).clamp(0.0, 1.0) as f32 } else { 0.0 };

    // Beat phase: comb of pulses at the detected period.
    let period = fps * 60.0 / fine;
    let mut best_phase = (0.0, f64::MIN);
    let steps = (period * 10.0).ceil() as usize;
    for s in 0..steps {
        let ph = s as f64 / 10.0;
        let acc = comb(&env, ph, period);
        if acc > best_phase.1 {
            best_phase = (ph, acc);
        }
    }
    // Off-beat hi-hats/shakers can out-score the beat in the full band; the beat
    // is where the low end (kick, bass) hits, so let the low band pick between
    // the found phase and the one half a beat away.
    let half_phase = (best_phase.0 + period / 2.0) % period;
    if comb(&low, half_phase, period) > comb(&low, best_phase.0, period) * 1.2 {
        best_phase.0 = half_phase;
    }
    let period_s = 60.0 / fine;
    let first_beat_s = (best_phase.0 / fps + t0).rem_euclid(period_s);

    let mut alternatives: Vec<f64> = [bpm * 2.0, bpm / 2.0].into_iter().filter(|a| (40.0..=260.0).contains(a)).collect();
    alternatives.sort_by(|a, b| prior(*b).total_cmp(&prior(*a)));
    Some(BpmResult { bpm, first_beat_s, confidence, alternatives })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Click track with a little noise; optional off-beat hats for realism.
    fn clicks(bpm: f64, start: f64, secs: f64, sr: u32, offbeats: bool) -> Vec<f32> {
        let n = (secs * sr as f64) as usize;
        let mut v = vec![0.0f32; n];
        let mut rng = 12345u32;
        for x in v.iter_mut() {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            *x = ((rng as f32 / u32::MAX as f32) * 2.0 - 1.0) * 0.05;
        }
        let period = 60.0 / bpm;
        let mut k = 0;
        loop {
            let t = start + k as f64 * period;
            if t >= secs {
                break;
            }
            let i0 = (t * sr as f64) as usize;
            let amp = if k % 4 == 0 { 1.0 } else { 0.7 };
            for j in 0..(sr as usize / 50) {
                if i0 + j < n {
                    let tt = j as f32 / sr as f32;
                    v[i0 + j] += amp * (tt * 2.0 * std::f32::consts::PI * 120.0).sin() * (-tt / 0.03).exp();
                }
            }
            if offbeats {
                let i1 = ((t + period / 2.0) * sr as f64) as usize;
                for j in 0..(sr as usize / 100) {
                    if i1 + j < n {
                        let tt = j as f32 / sr as f32;
                        v[i1 + j] += 0.25 * (tt * 2.0 * std::f32::consts::PI * 5000.0).sin() * (-tt / 0.005).exp();
                    }
                }
            }
            k += 1;
        }
        v
    }

    fn assert_bpm(bpm: f64, offbeats: bool) {
        let sig = clicks(bpm, 0.1, 20.0, 44_100, offbeats);
        let r = detect_bpm(&sig, 44_100).expect("no result");
        let ok = (r.bpm - bpm).abs() < 1.0 || r.alternatives.first().is_some_and(|a| (a - bpm).abs() < 1.0);
        assert!(ok, "expected {bpm}, got {r:?}");
    }

    #[test]
    fn bpm_click_120() {
        assert_bpm(120.0, true);
    }

    #[test]
    fn bpm_click_90() {
        assert_bpm(90.0, true);
    }

    #[test]
    fn bpm_click_174() {
        assert_bpm(174.0, false);
    }

    #[test]
    fn bpm_click_137_5_fractional() {
        assert_bpm(137.5, true);
    }

    #[test]
    fn bpm_phase() {
        let sig = clicks(100.0, 0.37, 20.0, 44_100, false);
        let r = detect_bpm(&sig, 44_100).unwrap();
        assert!((r.bpm - 100.0).abs() < 1.0, "{r:?}");
        let period = 60.0 / r.bpm;
        let d = (r.first_beat_s - 0.37).rem_euclid(period);
        let err = d.min(period - d);
        assert!(err < 0.02, "phase err {err} ({r:?})");
    }

    /// Low kick on the beat, loud broadband shaker on the off-beat (common in real music).
    #[test]
    fn bpm_phase_prefers_low_kick_over_offbeat_hats() {
        let sr = 44_100u32;
        let (bpm, start, secs) = (100.0, 0.5, 20.0);
        let n = (secs * sr as f64) as usize;
        let mut v = vec![0.0f32; n];
        let period = 60.0 / bpm;
        let mut rng = 777u32;
        let mut k = 0;
        while start + k as f64 * period < secs {
            let t = start + k as f64 * period;
            let i0 = (t * sr as f64) as usize;
            for j in 0..(sr as usize / 5) {
                let tt = j as f32 / sr as f32;
                let f = 50.0 + 90.0 * (-tt / 0.03).exp();
                if i0 + j < n {
                    v[i0 + j] += 0.7 * (tt * f * std::f32::consts::TAU).sin() * (-tt / 0.12).exp();
                }
            }
            let i1 = ((t + period / 2.0) * sr as f64) as usize;
            for j in 0..(sr as usize / 30) {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let tt = j as f32 / sr as f32;
                if i1 + j < n {
                    v[i1 + j] += 0.3 * ((rng as f32 / u32::MAX as f32) * 2.0 - 1.0) * (-tt / 0.01).exp();
                }
            }
            k += 1;
        }
        let r = detect_bpm(&v, sr).unwrap();
        assert!((r.bpm - bpm).abs() < 1.0, "{r:?}");
        let p = 60.0 / r.bpm;
        let d = (r.first_beat_s - start).rem_euclid(p);
        let err = d.min(p - d);
        assert!(err < 0.03, "phase locked to off-beat: err {err} ({r:?})");
    }

    #[test]
    fn bpm_silence_none() {
        assert!(detect_bpm(&vec![0.0; 44_100 * 10], 44_100).is_none());
        assert!(detect_bpm(&[], 44_100).is_none());
    }
}
