//! Análisis sencillo de audio para montar samplers sin ajustes a mano.

use crate::SampleData;

const HOP: usize = 256;

fn mono(sample: &SampleData) -> Vec<f32> {
    sample.frames.iter().map(|[l, r]| (l + r) * 0.5).collect()
}

/// Primera muestra que supera el silencio, para que el sonido responda al instante.
pub fn sound_start(sample: &SampleData) -> usize {
    let peak = sample
        .frames
        .iter()
        .flatten()
        .fold(0.0f32, |p, s| p.max(s.abs()));
    let threshold = peak * 0.02;
    sample
        .frames
        .iter()
        .position(|f| f[0].abs().max(f[1].abs()) > threshold)
        .unwrap_or(0)
}

/// Inicio de cada golpe, en muestras. Busca subidas bruscas de energía.
pub fn onsets(sample: &SampleData, max: usize) -> Vec<usize> {
    let audio = mono(sample);
    let energy: Vec<f32> = audio
        .chunks(HOP)
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .collect();
    let peak = energy.iter().copied().fold(0.0, f32::max);
    if peak < 1e-4 {
        return vec![];
    }
    let min_gap = (sample.rate as usize * 70 / 1000 / HOP).max(1);
    let mut found: Vec<(usize, f32)> = vec![];
    for i in 0..energy.len() {
        let past = &energy[i.saturating_sub(4)..i];
        let before = past.iter().sum::<f32>() / past.len().max(1) as f32;
        let rise = energy[i] - before;
        let far = found.last().is_none_or(|(last, _)| i - last >= min_gap);
        if far && energy[i] > peak * 0.1 && rise > peak * 0.08 && energy[i] > before * 1.6 {
            found.push((i, rise));
        }
    }
    // Si hay demasiados se quedan los más claros, pero en su orden original.
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    found.truncate(max);
    found.sort_by_key(|(i, _)| *i);
    // Un poco antes del golpe para no comerse el ataque.
    let lead = sample.rate as usize * 3 / 1000;
    found
        .into_iter()
        .map(|(i, _)| (i * HOP).saturating_sub(lead))
        .collect()
}

/// Nota MIDI con decimales si el sonido tiene una altura clara (método YIN).
pub fn pitch(sample: &SampleData) -> Option<f32> {
    let audio = mono(sample);
    let rate = sample.rate as f32;
    let max_lag = (rate / 40.0) as usize;
    let min_lag = (rate / 1500.0) as usize;
    let window = max_lag * 2;
    // Se mide algo después del ataque, que suele ser ruidoso.
    let begin = sound_start(sample) + sample.rate as usize / 20;
    let audio = audio.get(begin..begin + window + max_lag)?;

    let mut running = 0.0;
    let mut normalized = vec![1.0f32; max_lag];
    for lag in 1..max_lag {
        let difference: f32 = (0..window)
            .map(|i| (audio[i] - audio[i + lag]).powi(2))
            .sum();
        running += difference;
        normalized[lag] = if running > 0.0 {
            difference * lag as f32 / running
        } else {
            1.0
        };
    }
    let mut lag = (min_lag..max_lag - 1).find(|l| normalized[*l] < 0.12)?;
    while lag + 1 < max_lag - 1 && normalized[lag + 1] < normalized[lag] {
        lag += 1;
    }
    // Interpolación parabólica para afinar por debajo de una muestra.
    let (a, b, c) = (normalized[lag - 1], normalized[lag], normalized[lag + 1]);
    let curve = a - 2.0 * b + c;
    let shift = if curve.abs() > 1e-9 {
        0.5 * (a - c) / curve
    } else {
        0.0
    };
    let frequency = rate / (lag as f32 + shift);
    Some(69.0 + 12.0 * (frequency / 440.0).log2())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f32) -> SampleData {
        let frames = (0..48_000).map(|i| {
            let phase = i as f32 / 48_000.0 * frequency * std::f32::consts::TAU;
            [phase.sin() * 0.4 + (phase * 2.0).sin() * 0.3; 2]
        });
        SampleData {
            rate: 48_000,
            frames: frames.collect(),
        }
    }

    #[test]
    fn finds_the_pitch_of_a_tone() {
        for (frequency, note) in [(55.0, 33.0), (220.0, 57.0), (261.63, 60.0), (880.0, 81.0)] {
            let found = pitch(&tone(frequency)).unwrap();
            assert!((found - note).abs() < 0.05, "{frequency} Hz: {found}");
        }
    }

    #[test]
    fn noise_has_no_pitch() {
        let mut state = 1u32;
        let frames = (0..48_000).map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            [state as f32 / u32::MAX as f32 - 0.5; 2]
        });
        assert_eq!(
            pitch(&SampleData {
                rate: 48_000,
                frames: frames.collect()
            }),
            None
        );
    }

    #[test]
    fn finds_every_hit() {
        let mut frames = vec![[0.0; 2]; 48_000];
        let hits = [2_000, 14_000, 26_000, 40_000];
        for hit in hits {
            for i in 0..6_000 {
                let value = (i as f32 * 0.3).sin() * (-(i as f32) / 900.0).exp() * 0.8;
                frames[hit + i] = [value; 2];
            }
        }
        let found = onsets(
            &SampleData {
                rate: 48_000,
                frames,
            },
            16,
        );
        assert_eq!(found.len(), 4, "{found:?}");
        for (f, hit) in found.iter().zip(hits) {
            assert!(f.abs_diff(hit) < 500, "{f} frente a {hit}");
        }
    }
}
