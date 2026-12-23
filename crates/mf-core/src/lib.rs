//! Núcleo de Music Factory: qué es una canción y cómo se edita.
//!
//! Este crate no sabe nada de audio, red ni disco. Todo cambio en una canción es un
//! [`Command`], lo pida una persona o una IA.

mod command;
mod history;
mod ideas;
mod project;

pub use command::{ClipPatch, Command, InstrumentPatch, ProjectPatch, TrackPatch, ZonePatch};
pub use history::{Author, HistoryEntry, Session};
pub use ideas::{Idea, IdeaKind, IdeaRequest, Style, suggest};
pub use project::*;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("no existe {kind} con id '{id}'")]
    NotFound { kind: &'static str, id: String },
    #[error("ya existe un elemento con id '{0}'")]
    DuplicateId(String),
    #[error("{0}")]
    Invalid(String),
    #[error("la canción ha cambiado: esperabas la revisión {expected} y va por la {actual}")]
    Conflict { expected: u64, actual: u64 },
    #[error("comando {index}: {source}")]
    At { index: usize, source: Box<Error> },
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(message.into()))
}
