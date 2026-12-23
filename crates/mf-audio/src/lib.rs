//! Audio de Music Factory: sampler, motor en tiempo real, MIDI y exportación.
//!
//! La reproducción en vivo y la exportación usan el mismo [`Engine`], así que lo que se
//! exporta es lo que se oye.

mod analysis;
mod controller;
mod engine;
mod live;
mod midi_file;
mod outputs;
mod program;
mod render;
mod sample;
mod sampler;
mod starter;

pub use controller::{Control, KNOBS, Layout, PADS};
pub use engine::{Engine, Message, RecordedNote, Shared};
pub use live::{Device, Live, LiveOptions, Output, midi_inputs};
pub use midi_file::to_midi;
pub use outputs::{OutputPort, Outputs, choose_output, outputs};
pub use program::Program;
pub use render::{Rendered, render, write_wav};
pub use sample::{Library, SampleData};
pub use sampler::{SamplerMode, build_sampler};
pub use starter::starter_kit;
