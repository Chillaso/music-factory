use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    Clip, Error, Instrument, Key, LoopRegion, Note, Project, Result, Track, Zone, invalid,
};

/// Una edición de la canción. Los `id` de los elementos nuevos son opcionales: indícalos
/// solo si otro comando del mismo lote necesita referirse a ellos.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Cambia nombre, tempo, compás o tonalidad.
    UpdateProject {
        set: ProjectPatch,
    },
    /// Fija el tramo que se repite, o lo quita con `null`.
    SetLoop {
        region: Option<LoopRegion>,
    },

    AddInstrument {
        #[serde(default)]
        id: Option<String>,
        name: String,
        zones: Vec<Zone>,
        #[serde(default = "default_attack")]
        attack_ms: f32,
        #[serde(default = "default_release")]
        release_ms: f32,
    },
    UpdateInstrument {
        id: String,
        set: InstrumentPatch,
    },
    /// Retoca una zona del sampler por su posición en la lista.
    UpdateZone {
        instrument_id: String,
        index: usize,
        set: ZonePatch,
    },
    /// Falla si alguna pista lo está usando.
    RemoveInstrument {
        id: String,
    },

    AddTrack {
        #[serde(default)]
        id: Option<String>,
        name: String,
        instrument_id: String,
        #[serde(default = "default_volume")]
        volume_db: f32,
        #[serde(default)]
        pan: f32,
    },
    UpdateTrack {
        id: String,
        set: TrackPatch,
    },
    RemoveTrack {
        id: String,
    },

    /// Coloca un bloque de notas en una pista. Todos los tiempos van en negras.
    AddClip {
        #[serde(default)]
        id: Option<String>,
        track_id: String,
        name: String,
        start: f64,
        length: f64,
        #[serde(default)]
        notes: Vec<Note>,
    },
    UpdateClip {
        id: String,
        set: ClipPatch,
    },
    /// Crea copias seguidas justo detrás del clip.
    DuplicateClip {
        id: String,
        times: u32,
    },
    RemoveClip {
        id: String,
    },

    AddNotes {
        clip_id: String,
        notes: Vec<Note>,
    },
    /// Sustituye todas las notas del clip.
    SetNotes {
        clip_id: String,
        notes: Vec<Note>,
    },
    /// Sustituye una nota existente, buscada por `note.id`.
    UpdateNote {
        clip_id: String,
        note: Note,
    },
    RemoveNotes {
        clip_id: String,
        note_ids: Vec<String>,
    },
    /// Acerca las notas a la rejilla. `grid` en negras (0.25 = semicorchea), `strength` de 0 a 1.
    Quantize {
        clip_id: String,
        grid: f64,
        #[serde(default = "default_strength")]
        strength: f64,
    },
}

fn default_attack() -> f32 {
    1.0
}
fn default_release() -> f32 {
    80.0
}
fn default_volume() -> f32 {
    -6.0
}
fn default_strength() -> f64 {
    1.0
}

/// Genera un struct de cambios parciales: solo se aplican los campos presentes.
macro_rules! patch {
    ($name:ident for $target:ty { $($field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(default, deny_unknown_fields)]
        pub struct $name {
            $(#[serde(skip_serializing_if = "Option::is_none")] pub $field: Option<$ty>,)*
        }
        impl $name {
            fn apply(self, target: &mut $target) {
                $(if let Some(value) = self.$field { target.$field = value; })*
            }
        }
    };
}

patch!(ProjectPatch for Project { name: String, tempo: f64, beats_per_bar: u32, key: Key });
patch!(InstrumentPatch for Instrument {
    name: String, attack_ms: f32, release_ms: f32, zones: Vec<Zone>,
});
patch!(ZonePatch for Zone {
    root: u8, low: u8, high: u8, tune_cents: f32, gain_db: f32, start: u64, one_shot: bool,
});
patch!(TrackPatch for Track {
    name: String, instrument_id: String, volume_db: f32, pan: f32, mute: bool, solo: bool,
});
patch!(ClipPatch for Clip { name: String, start: f64, length: f64 });

impl Project {
    /// Aplica un comando y devuelve los ids que ha creado. No valida el resultado:
    /// de eso se encarga [`crate::Session`], que aplica lotes completos o nada.
    pub(crate) fn apply(&mut self, command: Command) -> Result<Vec<String>> {
        let mut created = vec![];
        match command {
            Command::UpdateProject { set } => set.apply(self),
            Command::SetLoop { region } => self.loop_region = region,

            Command::AddInstrument {
                id,
                name,
                zones,
                attack_ms,
                release_ms,
            } => {
                let id = self.id_or(id, "ins");
                created.push(id.clone());
                self.instruments.push(Instrument {
                    id,
                    name,
                    attack_ms,
                    release_ms,
                    zones,
                });
            }
            Command::UpdateInstrument { id, set } => set.apply(self.instrument_mut(&id)?),
            Command::UpdateZone {
                instrument_id,
                index,
                set,
            } => {
                let zone = self.instrument_mut(&instrument_id)?.zones.get_mut(index);
                set.apply(zone.ok_or(Error::NotFound {
                    kind: "zona",
                    id: index.to_string(),
                })?);
            }
            Command::RemoveInstrument { id } => {
                self.instrument_mut(&id)?;
                if let Some(t) = self.tracks.iter().find(|t| t.instrument_id == id) {
                    return invalid(format!("la pista '{}' usa el instrumento '{id}'", t.id));
                }
                self.instruments.retain(|i| i.id != id);
            }

            Command::AddTrack {
                id,
                name,
                instrument_id,
                volume_db,
                pan,
            } => {
                let id = self.id_or(id, "trk");
                created.push(id.clone());
                self.tracks.push(Track {
                    id,
                    name,
                    instrument_id,
                    volume_db,
                    pan,
                    mute: false,
                    solo: false,
                    clips: vec![],
                });
            }
            Command::UpdateTrack { id, set } => set.apply(self.track_mut(&id)?),
            Command::RemoveTrack { id } => {
                self.track_mut(&id)?;
                self.tracks.retain(|t| t.id != id);
            }

            Command::AddClip {
                id,
                track_id,
                name,
                start,
                length,
                notes,
            } => {
                let id = self.id_or(id, "clp");
                let notes = self.with_note_ids(notes);
                created.push(id.clone());
                self.track_mut(&track_id)?.clips.push(Clip {
                    id,
                    name,
                    start,
                    length,
                    notes,
                });
            }
            Command::UpdateClip { id, set } => set.apply(self.clip_mut(&id)?),
            Command::DuplicateClip { id, times } => {
                if !(1..=256).contains(&times) {
                    return invalid("times debe estar entre 1 y 256");
                }
                let original = self.clip_mut(&id)?.clone();
                for n in 1..=times {
                    let mut copy = original.clone();
                    copy.id = self.id_or(None, "clp");
                    copy.start += copy.length * f64::from(n);
                    copy.notes.iter_mut().for_each(|note| note.id.clear());
                    copy.notes = self.with_note_ids(copy.notes);
                    created.push(copy.id.clone());
                    let track = self
                        .tracks
                        .iter_mut()
                        .find(|t| t.clips.iter().any(|c| c.id == id));
                    track.expect("la pista del clip existe").clips.push(copy);
                }
            }
            Command::RemoveClip { id } => {
                self.clip_mut(&id)?;
                self.tracks
                    .iter_mut()
                    .for_each(|t| t.clips.retain(|c| c.id != id));
            }

            Command::AddNotes { clip_id, notes } => {
                let notes = self.with_note_ids(notes);
                created.extend(notes.iter().map(|n| n.id.clone()));
                self.clip_mut(&clip_id)?.notes.extend(notes);
            }
            Command::SetNotes { clip_id, notes } => {
                let notes = self.with_note_ids(notes);
                created.extend(notes.iter().map(|n| n.id.clone()));
                self.clip_mut(&clip_id)?.notes = notes;
            }
            Command::UpdateNote { clip_id, note } => {
                let clip = self.clip_mut(&clip_id)?;
                match clip.notes.iter_mut().find(|n| n.id == note.id) {
                    Some(slot) => *slot = note,
                    None => {
                        return Err(Error::NotFound {
                            kind: "nota",
                            id: note.id,
                        });
                    }
                }
            }
            Command::RemoveNotes { clip_id, note_ids } => {
                let clip = self.clip_mut(&clip_id)?;
                if let Some(id) = note_ids
                    .iter()
                    .find(|id| !clip.notes.iter().any(|n| n.id == **id))
                {
                    return Err(Error::NotFound {
                        kind: "nota",
                        id: id.clone(),
                    });
                }
                clip.notes.retain(|n| !note_ids.contains(&n.id));
            }
            Command::Quantize {
                clip_id,
                grid,
                strength,
            } => {
                if !(0.01..=16.0).contains(&grid) || !(0.0..=1.0).contains(&strength) {
                    return invalid("grid debe estar entre 0.01 y 16, y strength entre 0 y 1");
                }
                for n in &mut self.clip_mut(&clip_id)?.notes {
                    n.start += ((n.start / grid).round() * grid - n.start) * strength;
                }
            }
        }
        Ok(created)
    }

    fn id_or(&mut self, id: Option<String>, prefix: &str) -> String {
        if let Some(id) = id {
            self.reserve(&id);
            return id;
        }
        let id = format!("{prefix}_{}", self.next_id);
        self.next_id += 1;
        id
    }

    /// Si alguien elige un id como `clp_7`, el contador salta por encima para no repetirlo.
    fn reserve(&mut self, id: &str) {
        let number = id.rsplit_once('_').and_then(|(_, n)| n.parse::<u64>().ok());
        if let Some(n) = number.filter(|n| *n < 1 << 40) {
            self.next_id = self.next_id.max(n + 1);
        }
    }

    fn with_note_ids(&mut self, mut notes: Vec<Note>) -> Vec<Note> {
        for n in &mut notes {
            if n.id.is_empty() {
                n.id = self.id_or(None, "n");
            } else {
                self.reserve(&n.id);
            }
        }
        notes
    }

    fn instrument_mut(&mut self, id: &str) -> Result<&mut Instrument> {
        let found = self.instruments.iter_mut().find(|i| i.id == id);
        found.ok_or(Error::NotFound {
            kind: "instrumento",
            id: id.into(),
        })
    }

    fn track_mut(&mut self, id: &str) -> Result<&mut Track> {
        let found = self.tracks.iter_mut().find(|t| t.id == id);
        found.ok_or(Error::NotFound {
            kind: "pista",
            id: id.into(),
        })
    }

    fn clip_mut(&mut self, id: &str) -> Result<&mut Clip> {
        let found = self
            .tracks
            .iter_mut()
            .flat_map(|t| &mut t.clips)
            .find(|c| c.id == id);
        found.ok_or(Error::NotFound {
            kind: "clip",
            id: id.into(),
        })
    }
}
