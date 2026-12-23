//! Servidor de Music Factory. [`Studio`] contiene toda la lógica; `api` (HTTP y WebSocket)
//! y `mcp` son dos puertas finas a las mismas operaciones.

mod api;
mod knobs;
mod library;
mod mcp;
mod projects;
mod studio;

pub use api::router;
pub use studio::Studio;
