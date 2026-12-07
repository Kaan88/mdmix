//! The sound the speaker test plays and the plumbing the voice test needs, as plain sample math: no device here.
//! Samples are `f32` in -1..1, interleaved by frame.

/// The speaker positions of a WAVEFORMATEXTENSIBLE channel mask, by bit, with the short names the CLI takes.
pub const SPEAKER_BITS: [(u32, &str, &str); 8] = [
    (0x1, "FL", "front left"),
    (0x2, "FR", "front right"),
    (0x4, "C", "centre"),
    (0x8, "LFE", "subwoofer"),
    (0x10, "BL", "back left"),
    (0x20, "BR", "back right"),
    (0x200, "SL", "side left"),
    (0x400, "SR", "side right"),
];

/// The front-of-centre pair of the legacy 7.1 mask (`KSAUDIO_SPEAKER_7POINT1`, 0xFF), named for the speaker test of
/// such a setup but not offered as a channel of its own (the G6's setups don't use them).
pub const LEGACY_SPEAKER_BITS: [(u32, &str, &str); 2] = [
    (0x40, "FLC", "front left of centre"),
    (0x80, "FRC", "front right of centre"),
];

/// The named channels of `mask`, in the order they sit in a frame (bit order), as (index in frame, short name,
/// long name). Bits in neither [`SPEAKER_BITS`] nor [`LEGACY_SPEAKER_BITS`] still take a frame slot but get no
/// name.
pub fn channels_of_mask(mask: u32) -> Vec<(usize, &'static str, &'static str)> {
    let mut out = Vec::new();
    let mut index = 0;
    for bit in 0..32 {
        let b = 1u32 << bit;
        if mask & b == 0 {
            continue;
        }
        if let Some((_, short, long)) = SPEAKER_BITS
            .iter()
            .chain(&LEGACY_SPEAKER_BITS)
            .find(|(m, _, _)| *m == b)
        {
            out.push((index, *short, *long));
        }
        index += 1;
    }
    out
}

/// A small xorshift generator: the noise is the same on every run, and needs no crate.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// `seconds` of soft pink-ish noise (white noise through a one-pole low-pass), at `level` peak, with 20 ms fades at
/// both ends so it doesn't click. For the LFE channel pass `low = true`: a heavier low-pass.
pub fn test_noise(rate: u32, seconds: f64, level: f32, low: bool) -> Vec<f32> {
    let n = (f64::from(rate) * seconds).max(0.0) as usize;
    let fade = (rate as usize / 50).min(n / 2).max(1);
    let a = if low { 0.02 } else { 0.35 };
    let mut noise = Noise(0x6b8b_4567);
    let mut y = 0.0f32;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        y += a * (noise.next() - y);
        let gain = ((i.min(n - 1 - i)) as f32 / fade as f32).min(1.0);
        out.push(y * gain);
    }
    // bring the peak to `level`
    let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    if peak > 0.0 {
        for v in &mut out {
            *v *= level / peak;
        }
    }
    out
}

/// Interleaved frames of `channels` channels with `mono` on the channels in `on` and silence elsewhere.
pub fn place(mono: &[f32], channels: usize, on: &[usize]) -> Vec<f32> {
    let mut out = vec![0.0f32; mono.len() * channels];
    for (f, v) in mono.iter().enumerate() {
        for &c in on.iter().filter(|c| **c < channels) {
            out[f * channels + c] = *v;
        }
    }
    out
}

/// The average of each frame's channels.
pub fn to_mono(frames: &[f32], channels: usize) -> Vec<f32> {
    if channels == 0 {
        return Vec::new();
    }
    frames
        .chunks_exact(channels)
        .map(|f| f.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// `mono` from rate `from` to rate `to`, by linear interpolation.
pub fn resample(mono: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || mono.is_empty() || from == 0 || to == 0 {
        return mono.to_vec();
    }
    let n = (mono.len() as u64 * u64::from(to) / u64::from(from)) as usize;
    let step = f64::from(from) / f64::from(to);
    (0..n)
        .map(|i| {
            let x = i as f64 * step;
            let j = x as usize;
            let t = (x - j as f64) as f32;
            let a = mono[j.min(mono.len() - 1)];
            let b = mono[(j + 1).min(mono.len() - 1)];
            a + (b - a) * t
        })
        .collect()
}

/// The sample encodings shared-mode streams use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    F32,
    I16,
    /// 32-bit container, `valid` significant bits (24 or 32), left-aligned.
    I32,
}

impl SampleFormat {
    pub fn bytes(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::F32 | SampleFormat::I32 => 4,
        }
    }
}

/// Samples to little-endian bytes in `format`, clamped to -1..1.
pub fn encode(samples: &[f32], format: SampleFormat, out: &mut [u8]) {
    for (s, b) in samples.iter().zip(out.chunks_exact_mut(format.bytes())) {
        let v = s.clamp(-1.0, 1.0);
        match format {
            SampleFormat::F32 => b.copy_from_slice(&v.to_le_bytes()),
            SampleFormat::I16 => b.copy_from_slice(&((v * 32767.0) as i16).to_le_bytes()),
            SampleFormat::I32 => {
                b.copy_from_slice(&((f64::from(v) * 2_147_483_647.0) as i32).to_le_bytes())
            }
        }
    }
}

/// Little-endian bytes in `format` to samples.
pub fn decode(bytes: &[u8], format: SampleFormat) -> Vec<f32> {
    bytes
        .chunks_exact(format.bytes())
        .map(|b| match format {
            SampleFormat::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            SampleFormat::I16 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
            SampleFormat::I32 => {
                (f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 2_147_483_648.0) as f32
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_channels() {
        let names = |m| channels_of_mask(m).iter().map(|c| c.1).collect::<Vec<_>>();
        assert_eq!(names(0x3), ["FL", "FR"]);
        assert_eq!(
            names(0x63F),
            ["FL", "FR", "C", "LFE", "BL", "BR", "SL", "SR"]
        );
        assert_eq!(names(0x60F), ["FL", "FR", "C", "LFE", "SL", "SR"]);
        // 5.1 surround: the side channels sit right after LFE in the frame
        assert_eq!(channels_of_mask(0x60F)[4].0, 4);
        // the legacy 7.1 mask names its front-of-centre pair instead of skipping it
        assert_eq!(
            names(0xFF),
            ["FL", "FR", "C", "LFE", "BL", "BR", "FLC", "FRC"]
        );
        assert_eq!(channels_of_mask(0xFF)[7].0, 7);
    }

    #[test]
    fn noise_is_bounded_and_faded() {
        let n = test_noise(48000, 0.5, 0.25, false);
        assert_eq!(n.len(), 24000);
        let peak = n.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.25).abs() < 1e-6);
        assert_eq!(n[0], 0.0);
        assert!(n[n.len() - 1].abs() < 0.01);
        assert_eq!(test_noise(48000, 0.5, 0.25, false), n, "the same every run");
        assert!(test_noise(48000, 0.0, 0.25, true).is_empty());
    }

    #[test]
    fn placing_and_mixing() {
        let p = place(&[0.5, -0.5], 3, &[1]);
        assert_eq!(p, [0.0, 0.5, 0.0, 0.0, -0.5, 0.0]);
        assert_eq!(to_mono(&[1.0, 0.0, 0.5, 0.5], 2), [0.5, 0.5]);
    }

    #[test]
    fn resampling() {
        assert_eq!(resample(&[0.0, 1.0], 1, 2), [0.0, 0.5, 1.0, 1.0]);
        assert_eq!(resample(&[1.0; 441], 44100, 48000).len(), 480);
        assert_eq!(resample(&[0.3, 0.4], 48000, 48000), [0.3, 0.4]);
    }

    #[test]
    fn sample_formats_round_trip() {
        let s = [0.0f32, 0.5, -0.5, 1.0, -1.0];
        for f in [SampleFormat::F32, SampleFormat::I16, SampleFormat::I32] {
            let mut b = vec![0u8; s.len() * f.bytes()];
            encode(&s, f, &mut b);
            let back = decode(&b, f);
            for (x, y) in s.iter().zip(back) {
                assert!((x - y).abs() < 1e-3, "{f:?} {x} {y}");
            }
        }
    }
}
