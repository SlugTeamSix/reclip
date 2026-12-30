//! Save-time microphone cleanup at 48 kHz. The capture thread only buffers
//! unmodified packets. Each save gets its own filter and fixed scratch space.

const HOP: usize = 256; // 5.3 ms at 48 kHz

pub struct MicFilter {
    noise: Option<Suppressor>,
    gate: Option<Gate>,
}

impl MicFilter {
    pub fn new(noise_suppression: bool, gate_db: Option<i8>) -> Self {
        Self {
            noise: noise_suppression.then(Suppressor::default),
            gate: gate_db.map(Gate::new),
        }
    }

    /// Feed consecutive normalized mono samples before applying mic volume.
    /// Look ahead within this block only, so there is no extra encoder delay.
    pub fn process(&mut self, mono: &mut [f32]) {
        if let Some(noise) = &mut self.noise {
            for frame in mono.chunks_mut(HOP) {
                noise.process(frame);
            }
        }
        if let Some(gate) = &mut self.gate {
            gate.process(mono);
        }
    }
}

#[derive(Default)]
struct Suppressor {
    low: [f32; 4],
    bands: [Band; 4],
}

impl Suppressor {
    fn process(&mut self, frame: &mut [f32]) {
        // CursorPcm inserts digital silence for packet gaps. Leave those
        // gaps silent, but don't reset at individual zero crossings.
        if frame.iter().all(|&x| x == 0.) {
            *self = Self::default();
            return;
        }
        let mut split = [[0.; 4]; HOP];
        let mut energy = [0.; 4];
        let mut at = 0;
        while at < frame.len() {
            // Keep the four filter updates together in a branch-free loop.
            let first = at;
            while at < frame.len() {
                if frame[at] == 0. && frame[at..].iter().take(8).all(|&s| s == 0.) {
                    break;
                }
                at += 1;
            }
            // Four one-pole filters at 70, 240, 900 and 3,500 Hz. With all
            // gains at unity the differences add up to x minus the rumble.
            for (&x, bins) in frame[first..at].iter().zip(&mut split[first..at]) {
                let poles = [0.009_121, 0.030_928, 0.111_135, 0.367_547];
                for (lp, c) in self.low.iter_mut().zip(poles) {
                    *lp += c * (x - *lp);
                }
                let [rumble, low, mid, high] = self.low;
                *bins = [low - rumble, mid - low, high - mid, x - high];
                for (sum, &part) in energy.iter_mut().zip(bins.iter()) {
                    *sum += part * part;
                }
            }
            let gap = at;
            while at < frame.len() && frame[at] == 0. {
                at += 1;
            }
            if at - gap > 1 {
                self.low = [0.; 4];
            }
        }
        // Smooth changes across samples to avoid a click at each hop.
        let mut gain = [0.; 4];
        let mut goal = [0.; 4];
        for i in 0..4 {
            gain[i] = self.bands[i].gain;
            self.bands[i].update(energy[i] / frame.len() as f32);
            goal[i] = self.bands[i].gain;
        }
        for (sample, part) in frame.iter_mut().zip(&split) {
            let mut y = 0.;
            for i in 0..4 {
                gain[i] += 0.05 * (goal[i] - gain[i]);
                y += gain[i] * part[i];
            }
            *sample = y.clamp(-1., 1.);
        }
    }
}

struct Band {
    level: f32,
    floor: f32,
    gain: f32,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            level: 0.,
            floor: 0.,
            gain: 1.,
        }
    }
}

impl Band {
    fn update(&mut self, power: f32) {
        // Track a low envelope per band. Follow a falling background quickly,
        // but let syllables rise well above the estimate. Limit what can be
        // learned as noise to avoid swallowing a sustained vowel.
        const LIMIT: f32 = 0.000_063; // −42 dBFS of noise power per band
        let initial = self.level == 0.;
        if initial {
            self.level = power;
            self.floor = 0.65 * power.min(LIMIT);
        }
        self.level += 0.25 * (power - self.level);
        let observed = self.level.min(LIMIT);
        let error = observed - self.floor;
        self.floor += if error < 0. {
            0.35 * error
        } else {
            (0.025 * error).min(0.014 * self.floor.max(1e-10))
        };
        let signal = self.level.max(power * 0.7).max(1e-12);
        // Attenuate stationary sound by at most 14 dB. Open quickly
        // for transients and return to attenuation over about 60 ms.
        let target = (1. - 2. * (self.floor / signal).powi(2)).max(0.2);
        if initial {
            self.gain = target.max(0.4);
        } else {
            self.gain += (target - self.gain) * if target > self.gain { 1. } else { 0.09 };
        }
    }
}

struct Gate {
    threshold_power: f32,
    gain: f32,
    hold: usize,
}

impl Gate {
    fn new(db: i8) -> Self {
        Self {
            threshold_power: 10_f32.powf(f32::from(db.clamp(-70, -20)) / 10.),
            gain: 0.,
            hold: 0,
        }
    }

    fn process(&mut self, mono: &mut [f32]) {
        const ATTACK: f32 = 1. / 72.; // 1.5 ms
        const HOLD: usize = 48 * 160;
        const RELEASE: f32 = 1. / (48. * 85.);
        let energy = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>();
        let mut current = energy(&mono[..HOP.min(mono.len())]);
        let mut offset = 0;
        while offset < mono.len() {
            // The RMS detector sees up to 10.7 ms ahead so the gate can open
            // before a consonant. Hold through short pauses, then fade out.
            let window = &mono[offset..(offset + 2 * HOP).min(mono.len())];
            let n = HOP.min(window.len());
            let next = energy(&window[n..]);
            if current + next >= self.threshold_power * window.len().max(HOP) as f32 {
                self.hold = HOLD;
            }
            current = next;
            let frame = &mut mono[offset..offset + n];
            if self.gain == 1. && self.hold >= n {
                self.hold -= n;
            } else if self.gain == 0. && self.hold == 0 {
                frame.fill(0.);
            } else {
                for sample in frame {
                    if self.hold > 0 {
                        self.hold -= 1;
                        self.gain = (self.gain + ATTACK).min(1.);
                    } else {
                        self.gain = (self.gain - RELEASE).max(0.);
                    }
                    *sample *= self.gain;
                }
            }
            offset += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(x: &mut [f32], noise: bool, gate: Option<i8>) {
        let mut filter = MicFilter::new(noise, gate);
        for block in x.chunks_mut(1024) {
            filter.process(block);
        }
    }

    #[test]
    fn bypass_is_exact_and_threshold_is_in_dbfs() {
        let mut signal = [-1., -0.2, 0., 1. / 32768., 0.02, 32767. / 32768.];
        let original = signal;
        filter(&mut signal, false, None);
        assert_eq!(signal, original);
        let mut soft = [0.001; 1071]; // −60 dBFS
        filter(&mut soft, false, Some(-55));
        assert_eq!(soft, [0.; 1071]);
        soft.fill(0.001);
        filter(&mut soft, false, Some(-65));
        assert!(soft[0] > 0. && soft[0] < 0.001);
        assert!(soft[72..].iter().all(|&s| s == 0.001));
    }

    #[test]
    fn gate_anticipates_voice_then_holds_and_fades_between_phrases() {
        let mut mono = vec![0.001; 24_000];
        let start = 1024 + 2 * HOP;
        let stop = start + 2048;
        mono[start..stop].fill(0.1);
        filter(&mut mono, false, Some(-45));
        assert_eq!(mono[0], 0.);
        assert_eq!(mono[start], 0.1);
        assert_eq!(mono[stop + 48 * 140], 0.001);
        let fade = mono[stop + 48 * 180];
        assert!(fade > 0. && fade < 0.001);
        assert_eq!(mono[stop + 48 * 250], 0.);
        assert!(
            mono[..start]
                .windows(2)
                .all(|w| (0.0..=0.000_015).contains(&(w[1] - w[0])))
        );
        assert!(
            mono[stop..]
                .windows(2)
                .all(|w| (0.0..=0.000_001).contains(&(w[0] - w[1])))
        );
    }

    #[test]
    fn steady_fan_is_quieter_without_swallowing_a_voice() {
        const RATE: usize = 48_000;
        let tone = |i: usize, hz: f32| (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin();
        let mut mono = (0..3 * RATE)
            .map(|i| {
                let fan = 0.009 * tone(i, 137.) + 0.004 * tone(i, 1531.);
                if (RATE..2 * RATE).contains(&i) {
                    fan + 0.1 * tone(i, 225.) + 0.04 * tone(i, 675.)
                } else {
                    fan
                }
            })
            .collect::<Vec<_>>();
        let energy = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>();
        let fan = energy(&mono[..RATE]);
        let voice = energy(&mono[RATE..2 * RATE]);
        let mut gated = mono.clone();
        filter(&mut mono, true, None);
        assert!(energy(&mono[..RATE]) < 0.15 * fan);
        assert!(energy(&mono[2 * RATE..]) < 0.15 * fan);
        assert!(energy(&mono[RATE..2 * RATE]) > 0.75 * voice);
        filter(&mut gated, true, Some(-45));
        assert!(energy(&gated[RATE..2 * RATE]) > 0.75 * voice);
        assert!(gated[5 * RATE / 2..].iter().all(|&s| s == 0.));
    }

    #[test]
    fn packet_gaps_do_not_ring_and_short_final_blocks_stay_in_range() {
        let mut signal = [1.; 1027];
        signal[HOP - 3..1000].fill(0.);
        signal[1000..].fill(-1.);
        filter(&mut signal, true, Some(-45));
        assert!(signal.iter().all(|x| (-1.0..=1.0).contains(x)));
        assert!(signal[HOP - 3..1000].iter().all(|&s| s == 0.));
        assert!(signal[1000].abs() > 0.9);
    }
}
