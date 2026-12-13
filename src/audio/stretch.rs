//! WSOLA time-stretching: change speed without changing pitch.

/// Stretch interleaved audio. `speed` < 1 makes it slower (longer).
pub fn stretch(input: &[f32], channels: usize, sr: u32, speed: f64) -> Vec<f32> {
    let ch = channels.max(1);
    let frames = input.len() / ch;
    if (speed - 1.0).abs() < 1e-9 || frames == 0 || speed.is_nan() || speed <= 0.0 {
        return input.to_vec();
    }
    let out_frames = (frames as f64 / speed).round() as usize;
    let n = ((sr as f64 * 0.040) as usize).max(64) & !1; // frame: 40 ms
    let hs = n / 2; // output hop (50% overlap)
    let ha = hs as f64 * speed; // nominal input hop
    let tol = (sr as f64 * 0.010) as isize; // search ±10 ms
    if frames < n * 2 {
        return linear_resample(input, ch, out_frames);
    }

    let mono: Vec<f32> = input.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
    const DEC: usize = 4;
    let mono_dec: Vec<f32> = mono.chunks(DEC).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    let window: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect();

    let mut out = vec![0.0f32; (out_frames + n) * ch];
    let mut norm = vec![0.0f32; out_frames + n];
    let max_start = (frames - n) as isize;
    let mut prev: isize = 0;
    let mut k = 0usize;
    loop {
        let out_pos = k * hs;
        if out_pos >= out_frames {
            break;
        }
        let nominal = (k as f64 * ha).round() as isize;
        let chosen = if k == 0 {
            0
        } else {
            let natural = prev + hs as isize;
            best_offset(&mono, &mono_dec, DEC, natural, nominal, tol, hs, max_start)
        };
        let chosen = chosen.clamp(0, max_start) as usize;
        for i in 0..n {
            let w = window[i];
            let src = (chosen + i) * ch;
            let dst = (out_pos + i) * ch;
            for c in 0..ch {
                out[dst + c] += input[src + c] * w;
            }
            norm[out_pos + i] += w;
        }
        prev = chosen as isize;
        k += 1;
    }
    out.truncate(out_frames * ch);
    for (i, f) in out.chunks_mut(ch).enumerate() {
        let w = norm[i];
        if w > 1e-3 {
            for x in f {
                *x /= w;
            }
        }
    }
    out
}

/// Find the input start near `nominal` whose first `len` samples best match the
/// natural continuation at `natural` (coarse search on decimated signal, then refine).
#[allow(clippy::too_many_arguments)]
fn best_offset(mono: &[f32], dec: &[f32], d: usize, natural: isize, nominal: isize, tol: isize, len: usize, max_start: isize) -> isize {
    let natural = natural.clamp(0, max_start);
    let lo = (nominal - tol).max(0);
    let hi = (nominal + tol).min(max_start);
    if lo >= hi {
        return nominal.clamp(0, max_start);
    }
    let dlen = len / d;
    let nat_d = natural as usize / d;
    let mut best = (nominal, f32::MIN);
    let mut c = lo / d as isize;
    while c * d as isize <= hi {
        let cs = c as usize;
        if cs + dlen <= dec.len() && nat_d + dlen <= dec.len() {
            let s: f32 = dec[cs..cs + dlen].iter().zip(&dec[nat_d..nat_d + dlen]).map(|(a, b)| a * b).sum();
            if s > best.1 {
                best = (c * d as isize, s);
            }
        }
        c += 1;
    }
    // Refine at full rate.
    let center = best.0;
    let mut fine = (center, f32::MIN);
    let nat = natural as usize;
    for cand in (center - d as isize)..=(center + d as isize) {
        if cand < 0 || cand > max_start {
            continue;
        }
        let cs = cand as usize;
        if cs + len > mono.len() || nat + len > mono.len() {
            continue;
        }
        let s: f32 = mono[cs..cs + len].iter().zip(&mono[nat..nat + len]).map(|(a, b)| a * b).sum();
        if s > fine.1 {
            fine = (cand, s);
        }
    }
    fine.0
}

fn linear_resample(input: &[f32], ch: usize, out_frames: usize) -> Vec<f32> {
    let frames = input.len() / ch;
    let mut out = Vec::with_capacity(out_frames * ch);
    for i in 0..out_frames {
        let x = i as f64 * (frames.saturating_sub(1)) as f64 / (out_frames.max(2) - 1) as f64;
        let a = x.floor() as usize;
        let b = (a + 1).min(frames - 1);
        let f = (x - a as f64) as f32;
        for c in 0..ch {
            out.push(input[a * ch + c] * (1.0 - f) + input[b * ch + c] * f);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, secs: f32, sr: u32) -> Vec<f32> {
        let n = (secs * sr as f32) as usize;
        (0..n).flat_map(|i| {
            let v = (i as f32 / sr as f32 * freq * std::f32::consts::TAU).sin() * 0.5;
            [v, v]
        }).collect()
    }

    fn rms(v: &[f32]) -> f32 {
        (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt()
    }

    #[test]
    fn stretch_identity() {
        let s = sine(440.0, 0.5, 48_000);
        assert_eq!(stretch(&s, 2, 48_000, 1.0), s);
    }

    #[test]
    fn stretch_len() {
        let s = sine(440.0, 2.0, 48_000);
        for speed in [0.5, 0.75, 0.9] {
            let out = stretch(&s, 2, 48_000, speed);
            assert_eq!(out.len() % 2, 0);
            let expect = s.len() as f64 / speed;
            let ratio = out.len() as f64 / expect;
            assert!((ratio - 1.0).abs() < 0.01, "speed {speed}: ratio {ratio}");
        }
    }

    #[test]
    fn stretch_finite_and_energy() {
        let s = sine(440.0, 2.0, 48_000);
        let out = stretch(&s, 2, 48_000, 0.6);
        assert!(out.iter().all(|x| x.is_finite()));
        // ignore the fade edges
        let mid = &out[out.len() / 4..out.len() * 3 / 4];
        let r = rms(mid) / rms(&s);
        assert!((r - 1.0).abs() < 0.15, "rms ratio {r}");
    }

    #[test]
    fn stretch_preserves_pitch() {
        // Count zero crossings per second on the left channel.
        let sr = 48_000;
        let s = sine(440.0, 2.0, sr);
        let out = stretch(&s, 2, sr, 0.5);
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        let mid = &left[left.len() / 4..left.len() * 3 / 4];
        let zc = mid.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        let freq = zc as f32 / 2.0 / (mid.len() as f32 / sr as f32);
        assert!((freq - 440.0).abs() < 10.0, "freq {freq}");
    }

    #[test]
    fn stretch_empty_and_tiny() {
        assert!(stretch(&[], 2, 48_000, 0.5).is_empty());
        let tiny = vec![0.1f32; 20];
        assert!(stretch(&tiny, 2, 48_000, 0.5).len() >= 20);
    }
}
