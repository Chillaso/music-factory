use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use symphonia::core::errors::Error;
use symphonia::core::formats::{TrackType, probe::Hint};
use symphonia::core::io::MediaSourceStream;

/// Diez minutos a 48 kHz. Un sample más largo casi siempre es un error y ocuparía mucha memoria.
const MAX_FRAMES: usize = 10 * 60 * 48_000;

/// Audio decodificado, siempre en estéreo.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleData {
    pub rate: u32,
    pub frames: Vec<[f32; 2]>,
}

impl SampleData {
    /// Decodifica WAV, FLAC, MP3, OGG, AAC y lo demás que admite Symphonia.
    pub fn decode(bytes: Vec<u8>, extension: &str) -> Result<Self> {
        let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        let mut hint = Hint::new();
        hint.with_extension(extension);
        let mut format = symphonia::default::get_probe()
            .probe(&hint, stream, Default::default(), Default::default())
            .context("no reconozco el formato de audio")?;
        let track = format
            .default_track(TrackType::Audio)
            .context("el archivo no tiene audio")?;
        let params = track.codec_params.as_ref().and_then(|p| p.audio());
        let mut decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params.context("códec desconocido")?, &Default::default())
            .context("códec de audio no compatible")?;
        let track_id = track.id;

        let mut data = SampleData {
            rate: 0,
            frames: vec![],
        };
        let mut buffer: Vec<f32> = vec![];
        loop {
            let packet = match format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => break,
                // Muchos archivos reales terminan a mitad de un bloque: se usa lo leído.
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e).context("audio dañado"),
            };
            if packet.track_id != track_id {
                continue;
            }
            let decoded = match decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(Error::DecodeError(_)) => continue,
                Err(e) => return Err(e).context("audio dañado"),
            };
            data.rate = decoded.spec().rate();
            let channels = decoded.spec().channels().count();
            decoded.copy_to_vec_interleaved(&mut buffer);
            data.frames
                .extend(buffer.chunks_exact(channels.max(1)).map(|f| match f {
                    [mono] => [*mono, *mono],
                    [left, right, ..] => [*left, *right],
                    [] => [0.0, 0.0],
                }));
            if data.frames.len() > MAX_FRAMES {
                bail!("el audio dura más de 10 minutos; recórtalo antes de importarlo");
            }
        }
        if data.frames.is_empty() || data.rate == 0 {
            bail!("el archivo no contiene audio");
        }
        Ok(data)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let bytes =
            std::fs::read(path).with_context(|| format!("no puedo leer {}", path.display()))?;
        Self::decode(bytes, extension).with_context(|| format!("al abrir {}", path.display()))
    }
}

/// Samples de un proyecto, decodificados una sola vez.
///
/// Mientras un sample esté aquí, el hilo de audio nunca es quien libera su memoria.
pub struct Library {
    root: PathBuf,
    loaded: HashMap<String, Arc<SampleData>>,
}

impl Library {
    pub fn new(project_dir: impl Into<PathBuf>) -> Self {
        Self {
            root: project_dir.into(),
            loaded: HashMap::new(),
        }
    }

    /// `path` es la ruta relativa que usan las zonas, ya validada por `mf-core`.
    pub fn get(&mut self, path: &str) -> Result<Arc<SampleData>> {
        if let Some(sample) = self.loaded.get(path) {
            return Ok(sample.clone());
        }
        let sample = Arc::new(SampleData::load(&self.root.join(path))?);
        self.loaded.insert(path.to_owned(), sample.clone());
        Ok(sample)
    }
}
