use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};

use crate::{Engine, Message, Program, SampleData, Shared};

const MAX_MINUTES: u64 = 30;
const TAIL_SECONDS: u64 = 10;

pub struct Rendered {
    pub audio: SampleData,
    /// Por encima de 1 la mezcla satura y conviene bajar volúmenes.
    pub peak: f32,
}

/// Reproduce la canción entera tan rápido como pueda, sin tener en cuenta el bucle.
pub fn render(mut program: Program) -> Result<Rendered> {
    let rate = program.rate;
    if program.end == 0 {
        bail!("la canción está vacía");
    }
    if program.end > MAX_MINUTES * 60 * u64::from(rate) {
        bail!("la canción dura más de {MAX_MINUTES} minutos");
    }
    program.loop_region = None;
    let end = program.end;
    let shared = Arc::new(Shared::default());
    let mut engine = Engine::new(shared.clone());
    let _ = shared.inbox.push(Message::Program(program.into()));
    let _ = shared.inbox.push(Message::Play);

    let limit = (end + TAIL_SECONDS * u64::from(rate)) as usize;
    let mut frames = Vec::with_capacity(limit);
    let mut block = [[0.0; 2]; 512];
    // Tras el final se deja que las últimas notas se apaguen.
    while frames.len() < limit && (frames.len() < end as usize || !engine.is_silent()) {
        engine.process(&mut block);
        shared.collect();
        frames.extend_from_slice(&block);
    }
    Ok(Rendered {
        audio: SampleData { rate, frames },
        peak: shared.take_peak(),
    })
}

/// WAV estéreo de 24 bits.
pub fn write_wav(path: &Path, audio: &SampleData) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: audio.rate,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)
        .with_context(|| format!("no puedo crear {}", path.display()))?;
    for sample in audio.frames.iter().flatten() {
        writer.write_sample((sample.clamp(-1.0, 1.0) * 8_388_607.0) as i32)?;
    }
    writer.finalize()?;
    Ok(())
}
