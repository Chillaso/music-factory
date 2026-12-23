//! Sonidos de partida generados por código: sin descargas ni licencias de terceros.

use std::f32::consts::TAU;
use std::path::Path;

use mf_core::{Command, Zone};

use crate::{SampleData, write_wav};

const RATE: u32 = 48_000;

fn synth(seconds: f32, mut f: impl FnMut(f32) -> f32) -> SampleData {
    let total = (seconds * RATE as f32) as usize;
    let frames = (0..total).map(|i| {
        // Los últimos 5 ms bajan a cero para no terminar en un chasquido.
        let fade = ((total - i) as f32 / (RATE as f32 * 0.005)).min(1.0);
        [(f(i as f32 / RATE as f32) * fade).clamp(-1.0, 1.0); 2]
    });
    SampleData {
        rate: RATE,
        frames: frames.collect(),
    }
}

fn noise() -> impl FnMut() -> f32 {
    let mut state = 0x9E37_79B9u32;
    move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// Ruido sin graves: la resta con la muestra anterior actúa de filtro paso alto.
fn bright_noise() -> impl FnMut() -> f32 {
    let mut source = noise();
    let mut last = 0.0;
    move || {
        let now = source();
        let high = (now - last) * 0.5;
        last = now;
        high
    }
}

/// Escribe los samples en el proyecto y devuelve los comandos que montan batería, bajo y teclas.
pub fn starter_kit(project_dir: &Path) -> anyhow::Result<Vec<Command>> {
    let samples = project_dir.join("samples");
    std::fs::create_dir_all(&samples)?;

    let mut hiss = noise();
    let mut snare_noise = bright_noise();
    let mut clap_noise = bright_noise();
    let mut closed = bright_noise();
    let mut open = bright_noise();
    let kit = [
        (
            "Bombo",
            "kick.wav",
            36,
            synth(0.45, |t| {
                // La frecuencia cae de 160 a 48 Hz; la fase es su integral.
                let phase = 48.0 * t + 112.0 * 0.035 * (1.0 - (-t / 0.035).exp());
                (phase * TAU).sin() * (-t / 0.13).exp() * 0.95 + hiss() * (-t / 0.002).exp() * 0.2
            }),
        ),
        (
            "Caja",
            "snare.wav",
            38,
            synth(0.3, |t| {
                (185.0 * t * TAU).sin() * (-t / 0.05).exp() * 0.5
                    + snare_noise() * (-t / 0.08).exp() * 0.8
            }),
        ),
        (
            "Palmas",
            "clap.wav",
            39,
            synth(0.3, |t| {
                let bursts: f32 = [0.0, 0.011, 0.022]
                    .iter()
                    .filter(|s| t >= **s)
                    .map(|s| (-(t - s) / 0.005).exp())
                    .sum();
                clap_noise() * (bursts * 0.5 + (-t / 0.07).exp() * 0.45)
            }),
        ),
        (
            "Plato cerrado",
            "hat_closed.wav",
            42,
            synth(0.09, |t| closed() * (-t / 0.018).exp() * 0.6),
        ),
        (
            "Plato abierto",
            "hat_open.wav",
            46,
            synth(0.45, |t| open() * (-t / 0.13).exp() * 0.5),
        ),
    ];
    let mut zones = vec![];
    for (_, file, note, sample) in &kit {
        write_wav(&samples.join(file), sample)?;
        zones.push(zone(file, *note, *note, *note, true));
    }

    let bass = synth(3.0, |t| {
        let phase = 65.406 * t * TAU;
        (phase.sin() * 0.7 + (phase * 2.0).sin() * 0.18 * (-t / 0.3).exp()) * (-t / 1.4).exp()
    });
    write_wav(&samples.join("bass_c2.wav"), &bass)?;
    let keys = synth(4.0, |t| {
        // Piano eléctrico sencillo: un seno que modula a otro y se apaga antes.
        let phase = 261.626 * t * TAU;
        let bell = (phase * 14.0).sin() * (-t / 0.05).exp() * 0.06;
        (phase + phase.sin() * 1.1 * (-t / 0.5).exp()).sin() * (-t / 1.1).exp() * 0.5 + bell
    });
    write_wav(&samples.join("keys_c4.wav"), &keys)?;

    let instrument = |id: &str, name: &str, zones, release_ms| Command::AddInstrument {
        id: Some(id.into()),
        name: name.into(),
        zones,
        attack_ms: 1.0,
        release_ms,
    };
    let track = |id: &str, name: &str, instrument: &str, volume_db| Command::AddTrack {
        id: Some(id.into()),
        name: name.into(),
        instrument_id: instrument.into(),
        volume_db,
        pan: 0.0,
    };
    Ok(vec![
        instrument("kit", "Batería básica", zones, 20.0),
        instrument(
            "bass",
            "Bajo redondo",
            vec![zone("bass_c2.wav", 36, 0, 127, false)],
            60.0,
        ),
        instrument(
            "keys",
            "Teclas suaves",
            vec![zone("keys_c4.wav", 60, 0, 127, false)],
            250.0,
        ),
        track("drums", "Batería", "kit", -6.0),
        track("bassline", "Bajo", "bass", -8.0),
        track("chords", "Teclas", "keys", -13.0),
    ])
}

fn zone(file: &str, root: u8, low: u8, high: u8, one_shot: bool) -> Zone {
    Zone {
        sample: format!("samples/{file}"),
        root,
        low,
        high,
        tune_cents: 0.0,
        gain_db: 0.0,
        start: 0,
        end: None,
        one_shot,
    }
}
