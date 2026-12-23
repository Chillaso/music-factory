//! Entiende lo que envía un controlador MIDI: teclas, pads, ruedas, mando y pedal.
//!
//! El MPK mini 3 guarda programas que cambian qué nota envía cada pad, así que se le pregunta
//! cuál tiene puesto. La consulta solo lee; nunca se escribe en el Akai. El formato no es
//! público: se conoce por <https://github.com/soyersoyer/sysex-controls>.

use crate::Message;

pub const PADS: usize = 16;
pub const KNOBS: usize = 8;
const BEND_SEMITONES: f32 = 2.0;

/// Pide al MPK mini 3 el programa que está usando.
pub(crate) const QUERY: [u8; 9] = [0xF0, 0x47, 0x7F, 0x49, 0x66, 0x00, 0x01, 0x00, 0xF7];

pub(crate) fn is_mpk_mini_3(name: &str) -> bool {
    name.contains("MPK mini 3")
}

/// Un gesto en el controlador, para mostrarlo en pantalla o mover un ajuste.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Control {
    Key {
        pitch: u8,
        velocity: u8,
    },
    Pad {
        index: u8,
        velocity: u8,
    },
    /// `value` de 0 a 127.
    Knob {
        index: u8,
        value: u8,
    },
}

/// Qué envía cada pad y cada rueda.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Nombre del programa leído del controlador, o `None` si se usa el reparto habitual.
    pub program: Option<String>,
    pad_channel: Option<u8>,
    pads: [u8; PADS],
    knobs: [Option<u8>; KNOBS],
}

impl Default for Layout {
    /// Lo más común: pads en el canal 10 desde la nota 36 y ruedas desde el control 70.
    fn default() -> Self {
        Self {
            program: None,
            pad_channel: Some(9),
            pads: std::array::from_fn(|i| 36 + i as u8),
            knobs: std::array::from_fn(|i| Some(70 + i as u8)),
        }
    }
}

impl Layout {
    /// Lee la respuesta a [`QUERY`].
    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let [0xF0, 0x47, _, 0x49, 0x67, _, _, _, data @ .., 0xF7] = bytes else {
            return None;
        };
        if data.len() < 0x54 + 20 * KNOBS {
            return None;
        }
        let name: String = data[..16]
            .iter()
            .take_while(|b| **b != 0)
            .map(|b| char::from(*b))
            .collect();
        let (pad_channel, key_channel) = (data[0x10], data[0x12]);
        Some(Self {
            program: Some(name.trim_start_matches("PGM:").trim().to_owned()),
            // En el mismo canal no hay forma de distinguir un pad de una tecla.
            pad_channel: (pad_channel != key_channel).then_some(pad_channel),
            pads: std::array::from_fn(|i| data[0x24 + 3 * i]),
            // El modo relativo (1) no dice una posición, así que esa rueda no se usa.
            knobs: std::array::from_fn(|i| {
                let knob = &data[0x54 + 20 * i..];
                (knob[0] == 0).then_some(knob[1])
            }),
        })
    }

    /// Traduce un mensaje MIDI a una orden para el motor y al gesto que la causó. Con
    /// `full_velocity`, toda pulsación cuenta como la más fuerte.
    pub(crate) fn read(
        &self,
        bytes: &[u8],
        full_velocity: bool,
    ) -> (Option<Message>, Option<Control>) {
        let [status, data @ ..] = bytes else {
            return (None, None);
        };
        let (kind, channel) = (status & 0xF0, status & 0x0F);
        match (kind, data) {
            (0x80 | 0x90, &[pitch, velocity]) => {
                let pitch = pitch & 0x7F;
                let velocity = match velocity & 0x7F {
                    _ if kind == 0x80 => 0,
                    // En MIDI, pulsar con fuerza 0 es soltar.
                    0 => 0,
                    _ if full_velocity => 127,
                    velocity => velocity,
                };
                let pad = self.pads.iter().position(|p| *p == pitch);
                match pad.filter(|_| self.pad_channel == Some(channel)) {
                    Some(index) => {
                        let index = index as u8;
                        let message = Message::Pad {
                            index,
                            pitch,
                            velocity,
                        };
                        (Some(message), Some(Control::Pad { index, velocity }))
                    }
                    None => {
                        let message = Message::Note {
                            track: None,
                            pitch,
                            velocity,
                        };
                        (Some(message), Some(Control::Key { pitch, velocity }))
                    }
                }
            }
            (0xE0, &[low, high]) => {
                let value = f32::from(u16::from(high & 0x7F) << 7 | u16::from(low & 0x7F));
                let bend = (value - 8192.0) / 8192.0 * BEND_SEMITONES;
                (Some(Message::Bend(bend)), None)
            }
            (0xB0, &[1, value]) => (Some(Message::Vibrato(f32::from(value) / 127.0)), None),
            (0xB0, &[64, value]) => (Some(Message::Sustain(value >= 64)), None),
            (0xB0, &[number, value]) => {
                let index = self.knobs.iter().position(|k| *k == Some(number));
                let knob = index.map(|i| Control::Knob {
                    index: i as u8,
                    value: value & 0x7F,
                });
                (None, knob)
            }
            _ => (None, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// El programa «FLStudio20» tal como lo envía un MPK mini 3 real, con las ruedas abreviadas.
    fn reply() -> Vec<u8> {
        let mut data = b"PGM:FLStudio20\0\0".to_vec();
        data.extend([
            9, 1, 0, 4, 0, 0, 4, 0, 0, 0, 3, 0, 0x78, 0, 0, 0, 0, 2, 1, 1,
        ]);
        let pads = [
            37, 36, 42, 54, 40, 38, 46, 44, 48, 47, 45, 43, 49, 55, 51, 53,
        ];
        for (i, note) in pads.into_iter().enumerate() {
            data.extend([note, i as u8, 16 + i as u8]);
        }
        for knob in 0..8 {
            data.extend([u8::from(knob == 7), 70 + knob, 0, 127]);
            data.extend([0; 16]);
        }
        data.extend([12, 2]);
        [&[0xF0, 0x47, 0, 0x49, 0x67, 1, 0x76, 0][..], &data, &[0xF7]].concat()
    }

    #[test]
    fn the_first_pad_is_the_first_whatever_note_it_sends() {
        let layout = Layout::parse(&reply()).unwrap();
        assert_eq!(layout.program.as_deref(), Some("FLStudio20"));
        let pad = |bytes: &[u8]| layout.read(bytes, false).1;
        let on = |index, velocity| Some(Control::Pad { index, velocity });
        assert_eq!(pad(&[0x99, 37, 100]), on(0, 100));
        assert_eq!(pad(&[0x99, 36, 100]), on(1, 100));
        assert_eq!(pad(&[0x89, 53, 64]), on(15, 0));
        // La misma nota desde las teclas sigue siendo una tecla.
        let key = Control::Key {
            pitch: 37,
            velocity: 0,
        };
        assert_eq!(pad(&[0x90, 37, 0]), Some(key));
    }

    #[test]
    fn full_velocity_only_changes_presses() {
        let force = |bytes: &[u8]| match Layout::default().read(bytes, true) {
            (Some(Message::Note { velocity: v, .. }), Some(Control::Key { velocity, .. }))
            | (Some(Message::Pad { velocity: v, .. }), Some(Control::Pad { velocity, .. })) => {
                assert_eq!(v, velocity);
                v
            }
            _ => panic!("no es una pulsación"),
        };
        assert_eq!(force(&[0x90, 60, 12]), 127);
        assert_eq!(force(&[0x99, 36, 12]), 127);
        assert_eq!(force(&[0x90, 60, 0]), 0);
        assert_eq!(force(&[0x80, 60, 64]), 0);
    }

    #[test]
    fn knobs_joystick_and_pedal() {
        let layout = Layout::parse(&reply()).unwrap();
        let knob = Control::Knob { index: 2, value: 9 };
        assert_eq!(layout.read(&[0xB0, 72, 9], false).1, Some(knob));
        assert_eq!(layout.read(&[0xB0, 77, 9], false).1, None, "rueda relativa");
        let bend = |low, high| match layout.read(&[0xE0, low, high], false).0 {
            Some(Message::Bend(value)) => value,
            _ => panic!("no es el mando"),
        };
        assert_eq!((bend(0, 64), bend(0, 0)), (0.0, -2.0));
        assert!((bend(127, 127) - 2.0).abs() < 0.001);
        let pedal = layout.read(&[0xB0, 64, 127], false).0;
        assert!(matches!(pedal, Some(Message::Sustain(true))));
    }

    #[test]
    fn odd_messages_are_ignored() {
        assert_eq!(Layout::parse(&reply()[..100]), None);
        assert_eq!(Layout::parse(&[0xF0, 0xF7]), None);
        for bytes in [&[][..], &[0x90], &[0xD9, 40], &[0xF8]] {
            let (message, control) = Layout::default().read(bytes, false);
            assert!(message.is_none() && control.is_none());
        }
    }
}
