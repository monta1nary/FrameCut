//! Mixing the audio tracks for preview playback.

/// Above this level the soft limiter starts to bend the signal.
const KNEE: f32 = 0.8;

/// Linear below the knee, then smoothly approaching 1.0 without ever reaching it.
pub fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        let head = 1.0 - KNEE;
        (KNEE + head * ((a - KNEE) / head).tanh()).copysign(x)
    }
}

/// Mixes `tracks` interleaved stereo tracks (`input` holds `2 * tracks` samples per
/// frame) into `out` with `out_channels` channels. Returns the number of frames.
pub fn mix(
    input: &[f32],
    tracks: usize,
    gains: &[f32],
    out: &mut [f32],
    out_channels: usize,
) -> usize {
    if tracks == 0 || out_channels == 0 {
        return 0;
    }
    let frames = (input.len() / (tracks * 2)).min(out.len() / out_channels);
    for (frame, dst) in input
        .chunks_exact(tracks * 2)
        .zip(out.chunks_exact_mut(out_channels))
        .take(frames)
    {
        let (mut left, mut right) = (0.0f32, 0.0f32);
        for (pair, gain) in frame.as_chunks::<2>().0.iter().zip(gains) {
            left += pair[0] * gain;
            right += pair[1] * gain;
        }
        let (left, right) = (soft_limit(left), soft_limit(right));
        if out_channels == 1 {
            dst[0] = (left + right) * 0.5;
        } else {
            dst[0] = left;
            dst[1] = right;
            dst[2..].fill(0.0);
        }
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_is_transparent_below_knee_and_never_clips() {
        assert_eq!(soft_limit(0.5), 0.5);
        assert_eq!(soft_limit(-0.7), -0.7);
        for x in [0.81f32, 1.0, 2.0, 10.0, 1000.0] {
            let y = soft_limit(x);
            assert!(y > KNEE && y <= 1.0, "{x} -> {y}");
            assert_eq!(soft_limit(-x), -y);
        }
        assert!(soft_limit(1.5) > soft_limit(1.2));
    }

    #[test]
    fn mixes_with_gains_and_mutes() {
        // Two tracks, two frames: track A = (0.2, 0.2), track B = (0.4, -0.4).
        let input = [0.2, 0.2, 0.4, -0.4, 0.2, 0.2, 0.4, -0.4];
        let mut out = [9.0f32; 8];
        let frames = mix(&input, 2, &[1.0, 0.5], &mut out, 4);
        assert_eq!(frames, 2);
        assert!((out[0] - 0.4).abs() < 1e-6);
        assert!((out[1] - 0.0).abs() < 1e-6);
        assert_eq!(&out[2..4], &[0.0, 0.0]);

        let mut mono = [0.0f32; 2];
        mix(&input, 2, &[0.0, 1.0], &mut mono, 1);
        assert!(mono[0].abs() < 1e-6, "muted track A, B is out of phase");
    }
}
