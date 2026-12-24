//! Streaming mono PCM conversion for the car microphone and call playback.
//! Linear interpolation leaves audible images when upsampling speech and
//! folds high-frequency noise into the speech band when downsampling.
use std::f64::consts::PI;

const TAPS: usize = 48;
// Includes the exact half and third sample positions of the usual
// 16/24/32/48 kHz paths. Keep the table bounded for unusual radio rates.
const PHASES: u32 = 48;

pub struct Resampler {
    pub input_rate: u32,
    output_rate: u32,
    phase: u32,
    history: [f32; TAPS],
    kernels: Vec<[f32; TAPS]>,
}

impl Resampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        let mut kernels = Vec::new();
        if input_rate != output_rate {
            // Windowed sinc with a transition band below the lower Nyquist
            // frequency. Normalize each fractional delay for unity DC gain.
            let cutoff = 0.9 * f64::from(input_rate.min(output_rate)) / f64::from(input_rate);
            let half = (TAPS / 2) as f64;
            for phase in 0..=PHASES {
                let delay = half - 1.0 + f64::from(phase) / f64::from(PHASES);
                let weights: [f64; TAPS] = std::array::from_fn(|i| {
                    let x = PI * (i as f64 - delay);
                    let sinc = if x == 0.0 {
                        cutoff
                    } else {
                        (x * cutoff).sin() / x
                    };
                    let window = 0.42 + 0.5 * (x / half).cos() + 0.08 * (2.0 * x / half).cos();
                    sinc * window
                });
                let sum = weights.iter().sum::<f64>();
                kernels.push(weights.map(|w| (w / sum) as f32));
            }
        }
        Self {
            input_rate,
            output_rate,
            phase: 0,
            history: [0.0; TAPS],
            kernels,
        }
    }

    pub fn process(&mut self, samples: impl Iterator<Item = i16>, mut emit: impl FnMut(i16)) {
        if self.input_rate == self.output_rate {
            samples.for_each(emit);
            return;
        }
        for sample in samples {
            self.history.copy_within(..TAPS - 1, 1);
            self.history[0] = f32::from(sample);
            self.phase += self.output_rate;
            while self.phase >= self.input_rate {
                self.phase -= self.input_rate;
                let index = (self.phase * PHASES + self.output_rate / 2) / self.output_rate;
                let kernel = &self.kernels[index as usize];
                let value: f32 = kernel.iter().zip(&self.history).map(|(k, s)| k * s).sum();
                emit(value.round() as i16);
            }
        }
    }

    // Keep the fractional clock through a gap but never filter old speech
    // into the packet that follows it.
    pub fn gap(&mut self, frames: usize) -> usize {
        self.history.fill(0.0);
        let total = self.phase as usize + frames * self.output_rate as usize;
        self.phase = (total % self.input_rate as usize) as u32;
        total / self.input_rate as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(input_rate: u32, output_rate: u32, hz: u32) -> Vec<i16> {
        let mut out = Vec::new();
        let samples = (0..input_rate / 5).map(|i| {
            (12000.0 * (2.0 * PI * f64::from(i * hz) / f64::from(input_rate)).sin()) as i16
        });
        Resampler::new(input_rate, output_rate).process(samples, |s| out.push(s));
        assert_eq!(out.len(), output_rate as usize / 5);
        out.split_off(out.len() / 2) // exclude filter startup
    }

    fn amplitude(data: &[i16], rate: u32, hz: u32) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in data.iter().enumerate() {
            let (sin, cos) = (2.0 * PI * i as f64 * f64::from(hz) / f64::from(rate)).sin_cos();
            re += cos * f64::from(v);
            im += sin * f64::from(v);
        }
        2.0 * re.hypot(im) / data.len() as f64
    }

    #[test]
    fn preserves_speech_band_and_rejects_images_and_aliases() {
        for (input, output) in [
            (16000, 24000),
            (16000, 48000),
            (24000, 48000),
            (32000, 48000),
        ] {
            let data = tone(input, output, 6000);
            let signal = amplitude(&data, output, 6000);
            let image = amplitude(&data, output, input - 6000);
            assert!(
                (signal - 12000.0).abs() < 120.0,
                "{input} -> {output}: {signal}"
            );
            assert!(image < 12.0, "{input} -> {output}: {image}");
        }
        // A mono speech sink can run below the phone's call sample rate.
        for input in [24000, 32000, 48000] {
            let data = tone(input, 16000, 3000);
            assert!((amplitude(&data, 16000, 3000) - 12000.0).abs() < 120.0);
            let data = tone(input, 16000, 11000);
            assert!(amplitude(&data, 16000, 5000) < 12.0);
        }
    }

    #[test]
    fn gaps_reset_history_without_losing_the_fractional_frame() {
        let mut r = Resampler::new(32000, 48000);
        let mut count = 0;
        r.process([1234].into_iter(), |_| count += 1);
        count += r.gap(2);
        r.process([0; 51].into_iter(), |sample| {
            assert_eq!(sample, 0);
            count += 1;
        });
        assert_eq!(count, 81);
    }
}
