//! Las ruedas del controlador: qué mueve cada una y cómo se convierte un giro en un ajuste.

use std::time::{Duration, Instant};

use mf_audio::KNOBS;
use mf_core::{Command, InstrumentPatch, Project, ProjectPatch, TrackPatch};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Un giro se da por terminado, y pasa al historial, tras este rato quieto.
const REST: Duration = Duration::from_millis(500);

/// Lo que mueve una rueda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KnobTarget {
    None,
    /// Volumen de la pista del teclado.
    Volume,
    /// Izquierda o derecha.
    Pan,
    /// Lo que tarda el sonido en aparecer.
    Attack,
    /// Lo que tarda en apagarse al soltar.
    Release,
    /// Volumen de la pista de los pads.
    PadVolume,
    Tempo,
}

pub const DEFAULT_KNOBS: [KnobTarget; KNOBS] = [
    KnobTarget::Volume,
    KnobTarget::Pan,
    KnobTarget::Attack,
    KnobTarget::Release,
    KnobTarget::PadVolume,
    KnobTarget::None,
    KnobTarget::None,
    KnobTarget::None,
];

/// Un ajuste concreto de la canción, con el recorrido completo de la rueda entre 0 y 1.
struct Setting {
    target: KnobTarget,
    /// Pista o instrumento.
    id: String,
    name: String,
}

impl Setting {
    fn find(
        project: &Project,
        target: KnobTarget,
        live: Option<&str>,
        pads: Option<&str>,
    ) -> Option<Self> {
        let track = match target {
            KnobTarget::None => return None,
            KnobTarget::Tempo => {
                return Some(Self {
                    target,
                    id: String::new(),
                    name: "la canción".into(),
                });
            }
            KnobTarget::PadVolume => project.track(pads?)?,
            _ => project.track(live?)?,
        };
        let id = match target {
            KnobTarget::Attack | KnobTarget::Release => &track.instrument_id,
            _ => &track.id,
        };
        Some(Self {
            target,
            id: id.clone(),
            name: track.name.clone(),
        })
    }

    fn position(&self, project: &Project) -> Option<f64> {
        let position = match self.target {
            KnobTarget::None => return None,
            KnobTarget::Volume | KnobTarget::PadVolume => {
                (f64::from(project.track(&self.id)?.volume_db) + 48.0) / 54.0
            }
            KnobTarget::Pan => (f64::from(project.track(&self.id)?.pan) + 1.0) / 2.0,
            // Al cuadrado: más precisión en los tiempos cortos, que es donde se nota.
            KnobTarget::Attack => {
                (f64::from(project.instrument(&self.id)?.attack_ms) / 1000.0).sqrt()
            }
            KnobTarget::Release => {
                (f64::from(project.instrument(&self.id)?.release_ms) / 3000.0).sqrt()
            }
            KnobTarget::Tempo => (project.tempo - 60.0) / 120.0,
        };
        Some(position.clamp(0.0, 1.0))
    }

    fn value(&self, position: f64) -> f64 {
        match self.target {
            KnobTarget::None => 0.0,
            KnobTarget::Volume | KnobTarget::PadVolume => position * 54.0 - 48.0,
            KnobTarget::Pan => position * 2.0 - 1.0,
            KnobTarget::Attack => position * position * 1000.0,
            KnobTarget::Release => position * position * 3000.0,
            KnobTarget::Tempo => (60.0 + position * 120.0).round(),
        }
    }

    fn command(&self, position: f64) -> Command {
        let value = self.value(position);
        let id = self.id.clone();
        let track = |set| Command::UpdateTrack {
            id: id.clone(),
            set,
        };
        let instrument = |set| Command::UpdateInstrument {
            id: id.clone(),
            set,
        };
        match self.target {
            KnobTarget::Pan => track(TrackPatch {
                pan: Some(value as f32),
                ..Default::default()
            }),
            KnobTarget::Attack => instrument(InstrumentPatch {
                attack_ms: Some(value as f32),
                ..Default::default()
            }),
            KnobTarget::Release => instrument(InstrumentPatch {
                release_ms: Some(value as f32),
                ..Default::default()
            }),
            KnobTarget::Tempo => Command::UpdateProject {
                set: ProjectPatch {
                    tempo: Some(value),
                    ..Default::default()
                },
            },
            _ => track(TrackPatch {
                volume_db: Some(value as f32),
                ..Default::default()
            }),
        }
    }

    fn message(&self) -> String {
        let what = match self.target {
            KnobTarget::Pan => "Colocar",
            KnobTarget::Attack => "Entrada de",
            KnobTarget::Release => "Salida de",
            KnobTarget::Tempo => "Tempo de",
            _ => "Volumen de",
        };
        format!("{what} {} con una rueda", self.name)
    }
}

struct Turn {
    setting: Setting,
    position: f64,
    last: Instant,
}

/// Giros en marcha. Suenan al momento, pero cada uno entra en el historial como un solo paso.
#[derive(Default)]
pub struct Knobs {
    /// Última posición recibida de cada rueda.
    seen: [Option<u8>; KNOBS],
    turns: [Option<Turn>; KNOBS],
}

impl Knobs {
    /// Registra un movimiento. Devuelve el valor nuevo si la rueda mueve algo.
    pub fn turn(
        &mut self,
        index: usize,
        value: u8,
        target: KnobTarget,
        project: &Project,
        live: Option<&str>,
        pads: Option<&str>,
    ) -> Option<f64> {
        let before = self.seen[index].replace(value);
        let turn = match &mut self.turns[index] {
            Some(turn) => turn,
            slot => {
                let setting = Setting::find(project, target, live, pads)?;
                let position = setting.position(project)?;
                slot.insert(Turn {
                    setting,
                    position,
                    last: Instant::now(),
                })
            }
        };
        // Sin saber dónde estaba la rueda, el primer aviso solo sirve de referencia.
        turn.position = approach(turn.position, before.unwrap_or(value), value);
        turn.last = Instant::now();
        Some(turn.setting.value(turn.position))
    }

    /// Cambios que deben oírse ya, aunque aún no estén en la canción.
    pub fn preview(&self) -> Vec<Command> {
        self.turns
            .iter()
            .flatten()
            .map(|t| t.setting.command(t.position))
            .collect()
    }

    /// Saca los giros terminados, listos para guardar.
    pub fn finished(&mut self, now: Instant) -> Vec<(Command, String)> {
        self.turns
            .iter_mut()
            .filter_map(|slot| {
                slot.take_if(|t| now.saturating_duration_since(t.last) >= REST)
                    .map(|t| (t.setting.command(t.position), t.setting.message()))
            })
            .collect()
    }
}

/// Mueve `position` en proporción a lo que le queda de recorrido a la rueda. Así no da un
/// salto cuando la rueda y el ajuste no coinciden, y ambos llegan a la vez al final.
fn approach(position: f64, before: u8, now: u8) -> f64 {
    let (before, now) = (f64::from(before), f64::from(now));
    if now > before {
        position + (1.0 - position) * (now - before) / (127.0 - before)
    } else if now < before {
        position - position * (before - now) / before
    } else if now == 127.0 {
        1.0
    } else if now == 0.0 {
        0.0
    } else {
        position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_knob_never_jumps_and_reaches_both_ends() {
        let small = approach(0.9, 10, 11);
        assert!(small > 0.9 && small < 0.901, "{small}");
        assert_eq!(approach(0.3, 40, 127), 1.0);
        assert_eq!(approach(0.3, 40, 0), 0.0);
        assert_eq!(approach(0.3, 64, 64), 0.3);
    }
}
