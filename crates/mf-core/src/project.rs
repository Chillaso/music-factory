use std::collections::HashSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Error, Result, invalid};

pub const FORMAT_VERSION: u32 = 1;
/// Límite de duración de una canción, en negras.
pub const MAX_BEATS: f64 = 10_000.0;

/// Una canción completa. Es exactamente lo que se guarda en `project.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Project {
    pub format_version: u32,
    pub name: String,
    /// Velocidad en negras por minuto (BPM).
    pub tempo: f64,
    pub beats_per_bar: u32,
    pub key: Key,
    /// Tramo que se repite al reproducir. `null` reproduce de principio a fin.
    pub loop_region: Option<LoopRegion>,
    pub instruments: Vec<Instrument>,
    pub tracks: Vec<Track>,
    /// Contador para generar ids. No se reutilizan.
    pub next_id: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Key {
    /// Nota principal en notación anglosajona: C, C#, Db, D... (C es Do, A es La).
    pub tonic: String,
    pub mode: Mode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Major,
    Minor,
}

impl Key {
    /// Clase de altura de la tónica: C = 0 ... B = 11.
    pub fn pitch_class(&self) -> Option<u8> {
        let mut chars = self.tonic.chars();
        let base: i32 = match chars.next()? {
            'C' => 0,
            'D' => 2,
            'E' => 4,
            'F' => 5,
            'G' => 7,
            'A' => 9,
            'B' => 11,
            _ => return None,
        };
        let shift = match chars.as_str() {
            "" => 0,
            "#" => 1,
            "b" => -1,
            _ => return None,
        };
        Some((base + shift).rem_euclid(12) as u8)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LoopRegion {
    /// Inicio en negras desde el principio de la canción.
    pub start: f64,
    pub end: f64,
}

/// Un sampler: uno o varios trozos de audio repartidos por las teclas o pads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Instrument {
    pub id: String,
    pub name: String,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub zones: Vec<Zone>,
}

impl Instrument {
    /// Notas de sus sonidos, de grave a agudo, si cada uno se dispara con una sola nota.
    /// Vacío si es un instrumento de teclas.
    pub fn pads(&self) -> Vec<u8> {
        if self.zones.iter().any(|z| z.low != z.high) {
            return vec![];
        }
        let mut notes: Vec<u8> = self.zones.iter().map(|z| z.low).collect();
        notes.sort_unstable();
        notes.dedup();
        notes
    }
}

/// Un trozo de audio y las notas MIDI que lo disparan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    /// Ruta dentro del proyecto, siempre `samples/<archivo>`.
    pub sample: String,
    /// Nota MIDI en la que el audio suena a su altura original.
    pub root: u8,
    /// Primera y última nota MIDI que disparan esta zona.
    pub low: u8,
    pub high: u8,
    /// Corrección fina de afinación, en centésimas de semitono.
    #[serde(default)]
    pub tune_cents: f32,
    #[serde(default)]
    pub gain_db: f32,
    /// Recorte del audio, en muestras del archivo original.
    #[serde(default)]
    pub start: u64,
    #[serde(default)]
    pub end: Option<u64>,
    /// `true` suena hasta el final aunque se suelte la tecla (típico en batería).
    #[serde(default)]
    pub one_shot: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub instrument_id: String,
    pub volume_db: f32,
    /// -1 izquierda, 0 centro, 1 derecha.
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub clips: Vec<Clip>,
}

/// Un bloque de notas colocado en una pista.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Clip {
    pub id: String,
    pub name: String,
    /// En negras desde el principio de la canción.
    pub start: f64,
    pub length: f64,
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// Se genera si se omite.
    #[serde(default)]
    pub id: String,
    /// Nota MIDI de 0 a 127. 60 es el Do central.
    pub pitch: u8,
    /// En negras desde el principio del clip.
    pub start: f64,
    pub length: f64,
    /// Fuerza de 1 a 127.
    #[serde(default = "default_velocity")]
    pub velocity: u8,
}

fn default_velocity() -> u8 {
    100
}

impl Note {
    pub fn new(pitch: u8, start: f64, length: f64, velocity: u8) -> Self {
        Self {
            id: String::new(),
            pitch,
            start,
            length,
            velocity,
        }
    }
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            format_version: FORMAT_VERSION,
            name: name.into(),
            tempo: 90.0,
            beats_per_bar: 4,
            key: Key {
                tonic: "A".into(),
                mode: Mode::Minor,
            },
            loop_region: None,
            instruments: vec![],
            tracks: vec![],
            next_id: 1,
        }
    }

    pub fn instrument(&self, id: &str) -> Option<&Instrument> {
        self.instruments.iter().find(|i| i.id == id)
    }

    pub fn track(&self, id: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    /// Final del último clip, en negras.
    pub fn end(&self) -> f64 {
        self.tracks
            .iter()
            .flat_map(|t| &t.clips)
            .map(|c| c.start + c.length)
            .fold(0.0, f64::max)
    }

    /// Comprueba la canción entera. Se ejecuta tras cada edición y al abrir un archivo.
    pub fn validate(&self) -> Result<()> {
        if self.format_version != FORMAT_VERSION {
            return invalid(format!(
                "formato de proyecto {} no compatible (se esperaba {FORMAT_VERSION})",
                self.format_version
            ));
        }
        range("tempo", self.tempo, 20.0, 300.0)?;
        range("beats_per_bar", self.beats_per_bar.into(), 1.0, 16.0)?;
        if self.key.pitch_class().is_none() {
            return invalid(format!(
                "tónica '{}' no válida; usa C, C#, Db, D...",
                self.key.tonic
            ));
        }
        if let Some(l) = self.loop_region {
            range("loop_region.start", l.start, 0.0, MAX_BEATS)?;
            range("loop_region.end", l.end, 0.0, MAX_BEATS)?;
            if l.end - l.start < 0.25 {
                return invalid("loop_region debe durar al menos 0.25 negras");
            }
        }
        let mut ids = HashSet::new();
        let mut unique = |id: &str| {
            if id.is_empty() {
                invalid("hay un id vacío")
            } else if ids.insert(id.to_owned()) {
                Ok(())
            } else {
                Err(Error::DuplicateId(id.to_owned()))
            }
        };
        for i in &self.instruments {
            unique(&i.id)?;
            range("attack_ms", i.attack_ms.into(), 0.0, 10_000.0)?;
            range("release_ms", i.release_ms.into(), 0.0, 10_000.0)?;
            for z in &i.zones {
                z.validate()?;
            }
        }
        for t in &self.tracks {
            unique(&t.id)?;
            if self.instrument(&t.instrument_id).is_none() {
                return Err(Error::NotFound {
                    kind: "instrumento",
                    id: t.instrument_id.clone(),
                });
            }
            range("volume_db", t.volume_db.into(), -90.0, 12.0)?;
            range("pan", t.pan.into(), -1.0, 1.0)?;
            for c in &t.clips {
                unique(&c.id)?;
                range("clip.start", c.start, 0.0, MAX_BEATS)?;
                range("clip.length", c.length, 0.01, MAX_BEATS)?;
                range("final del clip", c.start + c.length, 0.0, MAX_BEATS)?;
                for n in &c.notes {
                    unique(&n.id)?;
                    range("pitch", n.pitch.into(), 0.0, 127.0)?;
                    range("velocity", n.velocity.into(), 1.0, 127.0)?;
                    range("note.start", n.start, 0.0, MAX_BEATS)?;
                    range("note.length", n.length, 0.001, MAX_BEATS)?;
                }
            }
        }
        Ok(())
    }
}

impl Zone {
    fn validate(&self) -> Result<()> {
        let file = self.sample.strip_prefix("samples/").unwrap_or("");
        if file.is_empty() || file.contains(['/', '\\', ':']) || file.starts_with('.') {
            return invalid(format!(
                "'{}' no es una ruta samples/<archivo>",
                self.sample
            ));
        }
        range("root", self.root.into(), 0.0, 127.0)?;
        range("high", self.high.into(), 0.0, 127.0)?;
        if self.low > self.high {
            return invalid("low no puede ser mayor que high");
        }
        range("tune_cents", self.tune_cents.into(), -1200.0, 1200.0)?;
        range("gain_db", self.gain_db.into(), -90.0, 24.0)?;
        if self.end.is_some_and(|end| end <= self.start) {
            return invalid("end debe ser mayor que start");
        }
        Ok(())
    }
}

fn range(name: &str, value: f64, min: f64, max: f64) -> Result<()> {
    // También rechaza NaN.
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        invalid(format!(
            "{name} = {value} está fuera de rango ({min} a {max})"
        ))
    }
}
