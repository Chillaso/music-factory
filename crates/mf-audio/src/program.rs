use std::sync::Arc;

use anyhow::Result;
use mf_core::Project;

use crate::{Library, SampleData};

/// Una canción preparada para sonar: todo resuelto a índices y muestras.
///
/// Se construye fuera del hilo de audio y se le entrega entera.
pub struct Program {
    pub(crate) rate: u32,
    pub(crate) frames_per_beat: f64,
    pub(crate) beats_per_bar: u64,
    pub(crate) tracks: Vec<TrackProgram>,
    /// Ordenadas por `at`.
    pub(crate) events: Vec<Event>,
    pub(crate) loop_region: Option<(u64, u64)>,
    pub(crate) end: u64,
    /// Pista que suena al tocar el teclado MIDI.
    pub(crate) live_track: Option<u16>,
    /// Pista que suena al tocar los pads del controlador.
    pub(crate) pad_track: Option<u16>,
}

pub(crate) struct TrackProgram {
    pub id: String,
    pub gain: [f32; 2],
    pub attack: f32,
    pub release: f32,
    pub zones: Vec<ZoneProgram>,
    /// Nota de cada sonido, en orden: el primer pad toca la primera.
    pub pads: Vec<u8>,
}

pub(crate) struct ZoneProgram {
    pub sample: Arc<SampleData>,
    pub low: u8,
    pub high: u8,
    /// Nota a la que suena sin cambiar de altura, con la corrección fina incluida.
    pub root: f64,
    pub gain: f32,
    pub start: f64,
    pub end: f64,
    pub one_shot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Event {
    pub at: u64,
    pub length: u64,
    pub track: u16,
    pub pitch: u8,
    pub velocity: u8,
}

fn db(value: f32) -> f32 {
    10f32.powf(value / 20.0)
}

impl Program {
    pub fn build(
        project: &Project,
        library: &mut Library,
        rate: u32,
        live_track: Option<&str>,
        pad_track: Option<&str>,
    ) -> Result<Self> {
        let frames_per_beat = f64::from(rate) * 60.0 / project.tempo;
        let frame = |beat: f64| (beat * frames_per_beat).round() as u64;
        let any_solo = project.tracks.iter().any(|t| t.solo);
        let mut tracks = vec![];
        let mut events = vec![];
        for (index, track) in project.tracks.iter().enumerate() {
            let instrument = project.instrument(&track.instrument_id);
            let instrument = instrument.expect("proyecto validado");
            let mut zones = vec![];
            for z in &instrument.zones {
                let sample = library.get(&z.sample)?;
                let length = sample.frames.len() as u64;
                zones.push(ZoneProgram {
                    low: z.low,
                    high: z.high,
                    root: f64::from(z.root) - f64::from(z.tune_cents) / 100.0,
                    gain: db(z.gain_db),
                    start: z.start.min(length) as f64,
                    end: z.end.unwrap_or(length).min(length) as f64,
                    one_shot: z.one_shot,
                    sample,
                });
            }
            let audible = !track.mute && (!any_solo || track.solo);
            let gain = if audible { db(track.volume_db) } else { 0.0 };
            // Paneo de potencia constante, sin cambio de volumen en el centro.
            let angle = (track.pan + 1.0) * std::f32::consts::FRAC_PI_4;
            let pan = std::f32::consts::SQRT_2 * gain;
            tracks.push(TrackProgram {
                id: track.id.clone(),
                gain: [angle.cos() * pan, angle.sin() * pan],
                attack: instrument.attack_ms / 1000.0 * rate as f32,
                release: instrument.release_ms / 1000.0 * rate as f32,
                zones,
                pads: instrument.pads(),
            });
            for clip in &track.clips {
                for note in clip.notes.iter().filter(|n| n.start < clip.length) {
                    let length = note.length.min(clip.length - note.start);
                    events.push(Event {
                        at: frame(clip.start + note.start),
                        length: frame(length).max(1),
                        track: index as u16,
                        pitch: note.pitch,
                        velocity: note.velocity,
                    });
                }
            }
        }
        events.sort_by_key(|e| e.at);
        let live = |id: &str| {
            project
                .tracks
                .iter()
                .position(|t| t.id == id)
                .map(|i| i as u16)
        };
        Ok(Self {
            rate,
            frames_per_beat,
            beats_per_bar: project.beats_per_bar.into(),
            tracks,
            events,
            loop_region: project.loop_region.map(|l| (frame(l.start), frame(l.end))),
            end: frame(project.end()),
            live_track: live_track.and_then(live),
            pad_track: pad_track.and_then(live),
        })
    }
}
