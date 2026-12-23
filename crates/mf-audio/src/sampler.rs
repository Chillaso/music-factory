use mf_core::{Command, Zone};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{SampleData, analysis};

/// Primera nota de los pads: bombo en el estándar General MIDI.
const FIRST_PAD: u8 = 36;
const MAX_SLICES: usize = 16;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SamplerMode {
    /// Elige según el audio.
    #[default]
    Auto,
    /// Un sonido repartido por todo el teclado, afinado.
    Keys,
    /// Un audio cortado por sus golpes, un trozo por pad.
    Slices,
    /// Un archivo por pad.
    Kit,
}

/// Convierte audios en un instrumento listo para tocar.
pub fn build_sampler(
    name: &str,
    id: Option<String>,
    files: &[(String, &SampleData)],
    mode: SamplerMode,
) -> anyhow::Result<(Command, SamplerMode)> {
    let Some((path, first)) = files.first() else {
        anyhow::bail!("hace falta al menos un audio");
    };
    let mode = match mode {
        SamplerMode::Auto if files.len() > 1 => SamplerMode::Kit,
        SamplerMode::Auto if analysis::onsets(first, MAX_SLICES).len() >= 3 => SamplerMode::Slices,
        SamplerMode::Auto if analysis::pitch(first).is_some() => SamplerMode::Keys,
        SamplerMode::Auto => SamplerMode::Kit,
        chosen => chosen,
    };
    if mode != SamplerMode::Kit && files.len() > 1 {
        anyhow::bail!("los modos keys y slices usan un solo audio; para varios usa kit");
    }
    let pad = |index: usize, path: &str, start: usize, end: Option<usize>| {
        let note = FIRST_PAD + index as u8;
        Zone {
            sample: path.to_owned(),
            root: note,
            low: note,
            high: note,
            tune_cents: 0.0,
            gain_db: 0.0,
            start: start as u64,
            end: end.map(|e| e as u64),
            one_shot: true,
        }
    };
    let zones = match mode {
        SamplerMode::Keys => {
            let pitch = analysis::pitch(first).unwrap_or(60.0).clamp(0.0, 127.0);
            vec![Zone {
                root: pitch.round() as u8,
                low: 0,
                high: 127,
                tune_cents: (pitch.round() - pitch) * 100.0,
                one_shot: false,
                ..pad(0, path, analysis::sound_start(first), None)
            }]
        }
        SamplerMode::Slices => {
            let mut cuts = analysis::onsets(first, MAX_SLICES);
            if cuts.is_empty() {
                cuts.push(0);
            }
            let ends = cuts.iter().skip(1).map(|c| Some(*c)).chain([None]);
            cuts.iter()
                .zip(ends)
                .enumerate()
                .map(|(i, (s, e))| pad(i, path, *s, e))
                .collect()
        }
        _ => {
            if files.len() > usize::from(128 - FIRST_PAD) {
                anyhow::bail!("demasiados audios para un solo kit");
            }
            let files = files.iter().enumerate();
            files
                .map(|(i, (path, s))| pad(i, path, analysis::sound_start(s), None))
                .collect()
        }
    };
    let release_ms = if mode == SamplerMode::Keys {
        180.0
    } else {
        20.0
    };
    let command = Command::AddInstrument {
        id,
        name: name.into(),
        zones,
        attack_ms: 1.0,
        release_ms,
    };
    Ok((command, mode))
}
