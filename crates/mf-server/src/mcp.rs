use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use mf_audio::SamplerMode;
use mf_core::{Author, Command, IdeaRequest};
use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ErrorData, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Studio;
use crate::studio::{
    ControllerRequest, ExportFormat, NoteRequest, SamplerRequest, TransportRequest,
};

/// La misma guía que leen las personas en `docs/`: así no puede quedarse atrás.
const GUIDE: &str = include_str!("../../../docs/guia-agentes.md");

pub fn service(studio: Arc<Studio>) -> StreamableHttpService<Tools, LocalSessionManager> {
    StreamableHttpService::new(
        move || Ok(Tools::new(studio.clone())),
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default(),
    )
}

#[derive(Clone)]
pub struct Tools {
    studio: Arc<Studio>,
    tool_router: ToolRouter<Self>,
}

#[derive(Deserialize, JsonSchema)]
struct EditSong {
    /// Se aplican en orden y como un solo paso: si uno falla, no cambia nada.
    commands: Vec<Command>,
    /// Qué has hecho, en una frase para el historial que ve la persona.
    message: String,
    /// Revisión que leíste. Si la persona ha tocado algo desde entonces, la edición se rechaza.
    base_revision: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
struct CreateSampler {
    name: String,
    /// Rutas absolutas a audios del ordenador, o samples ya importados (`samples/voz.wav`).
    files: Vec<String>,
    /// `auto` decide según el audio.
    #[serde(default)]
    mode: SamplerMode,
}

#[derive(Deserialize, JsonSchema)]
struct ExportSong {
    format: ExportFormat,
}

#[derive(Deserialize, JsonSchema)]
struct OpenSong {
    /// Canción existente, tal como aparece en `list_songs`.
    slug: Option<String>,
    /// Nombre para crear una canción nueva.
    new_name: Option<String>,
}

type ToolResult = Result<CallToolResult, ErrorData>;

#[tool_router]
impl Tools {
    pub fn new(studio: Arc<Studio>) -> Self {
        Self {
            studio,
            tool_router: Self::tool_router(),
        }
    }

    /// Ejecuta en un hilo aparte. Los fallos vuelven como texto para que el agente los corrija.
    async fn run<T: Serialize + Send + 'static>(
        &self,
        work: impl FnOnce(&Studio) -> anyhow::Result<T> + Send + 'static,
    ) -> ToolResult {
        let studio = self.studio.clone();
        let result = tokio::task::spawn_blocking(move || {
            work(&studio).and_then(|value| Ok(serde_json::to_string(&value)?))
        });
        match result.await {
            Ok(Ok(text)) => Ok(CallToolResult::success(vec![ContentBlock::text(text)])),
            Ok(Err(e)) => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "{e:#}"
            ))])),
            Err(e) => Err(ErrorData::internal_error(e.to_string(), None)),
        }
    }

    #[tool(
        description = "Lee la canción abierta: pistas, clips, notas, instrumentos, revisión, transporte y teclados conectados. Llámala antes de editar."
    )]
    async fn get_song(&self) -> ToolResult {
        self.run(|s| Ok(s.state())).await
    }

    #[tool(
        description = "Edita la canción con una lista de comandos. Sirve para todo: notas, clips, pistas, mezcla, instrumentos, tempo, tonalidad y bucle."
    )]
    async fn edit_song(&self, Parameters(edit): Parameters<EditSong>) -> ToolResult {
        self.run(move |s| {
            s.apply(
                edit.commands,
                Author::Ai,
                Some(edit.message),
                edit.base_revision,
            )
        })
        .await
    }

    #[tool(description = "Deshace el último cambio, sea de la persona o de la IA.")]
    async fn undo(&self) -> ToolResult {
        self.run(|s| Ok(json!({ "revision": s.undo(Author::Ai)? })))
            .await
    }

    #[tool(description = "Rehace el último cambio deshecho.")]
    async fn redo(&self) -> ToolResult {
        self.run(|s| Ok(json!({ "revision": s.redo(Author::Ai)? })))
            .await
    }

    #[tool(description = "Muestra quién ha cambiado qué en esta sesión.")]
    async fn get_history(&self) -> ToolResult {
        self.run(|s| Ok(s.history())).await
    }

    #[tool(
        description = "Propone ideas según la tonalidad y lo que ya hay, con una explicación y los comandos listos para edit_song. No cambia nada por sí sola."
    )]
    async fn suggest_ideas(&self, Parameters(request): Parameters<IdeaRequest>) -> ToolResult {
        self.run(move |s| s.ideas(&request)).await
    }

    #[tool(
        description = "Crea un sampler y su pista a partir de audios. Un tono se reparte afinado por el teclado, un ritmo se corta en pads y varios archivos forman un kit. Los pads empiezan en la nota 36."
    )]
    async fn create_sampler(&self, Parameters(request): Parameters<CreateSampler>) -> ToolResult {
        self.run(move |s| {
            let mut files = vec![];
            for file in request.files {
                let path = PathBuf::from(&file);
                files.push(if path.is_absolute() {
                    let bytes =
                        std::fs::read(&path).with_context(|| format!("no puedo leer {file}"))?;
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    s.import_sample(&name, bytes)?
                } else {
                    file
                });
            }
            let request = SamplerRequest {
                name: request.name,
                files,
                mode: request.mode,
            };
            s.create_sampler(request, Author::Ai)
        })
        .await
    }

    #[tool(
        description = "Controla la reproducción: play, stop, record, posición, metrónomo y qué pista toca el teclado MIDI. Suena por los altavoces de la persona."
    )]
    async fn transport(&self, Parameters(request): Parameters<TransportRequest>) -> ToolResult {
        self.run(move |s| Ok(json!({ "recorded": s.transport(request, Author::Ai)? })))
            .await
    }

    #[tool(
        description = "Configura el controlador MIDI de la persona: qué mueve cada una de sus 8 ruedas y qué pista tocan los pads. Pregúntale antes de cambiarlo."
    )]
    async fn set_controller(
        &self,
        Parameters(request): Parameters<ControllerRequest>,
    ) -> ToolResult {
        self.run(move |s| s.set_controller(request)).await
    }

    #[tool(
        description = "Pulsa o suelta una nota en directo para probar un sonido. No modifica la canción."
    )]
    async fn play_note(&self, Parameters(request): Parameters<NoteRequest>) -> ToolResult {
        self.run(move |s| s.play_note(request)).await
    }

    #[tool(
        description = "Exporta la canción a WAV o MIDI y devuelve la ruta. En WAV, un peak mayor que 1 indica que satura y hay que bajar volúmenes."
    )]
    async fn export_song(&self, Parameters(request): Parameters<ExportSong>) -> ToolResult {
        self.run(move |s| s.export(request.format)).await
    }

    #[tool(description = "Lista las canciones guardadas, la más reciente primero.")]
    async fn list_songs(&self) -> ToolResult {
        self.run(|s| s.list_projects()).await
    }

    #[tool(
        description = "Abre una canción guardada (slug) o crea una nueva (new_name) con batería, bajo y teclas."
    )]
    async fn open_song(&self, Parameters(request): Parameters<OpenSong>) -> ToolResult {
        self.run(move |s| {
            match (request.slug, request.new_name) {
                (Some(slug), None) => s.open_project(&slug)?,
                (None, Some(name)) => drop(s.create_project(&name)?),
                _ => anyhow::bail!("indica slug o new_name, solo uno"),
            }
            Ok(s.state())
        })
        .await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "music-factory",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(GUIDE)
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use super::*;

    /// La referencia se genera del código. Si cambian los comandos o las herramientas, esta
    /// prueba falla hasta que se regenere con `UPDATE_DOCS=1 cargo test -p mf-server`.
    #[test]
    fn reference_is_up_to_date() {
        let mut text = String::from(
            "# Referencia de comandos y herramientas\n\n\
             Archivo generado desde el código; no lo edites a mano. Para regenerarlo:\n\
             `UPDATE_DOCS=1 cargo test -p mf-server`. El esquema completo, con tipos y valores\n\
             por defecto, está en `GET /api/schema`.\n\n## Comandos de edición\n\n\
             Los campos con `?` son opcionales.\n\n",
        );
        let schema = serde_json::to_value(schemars::schema_for!(Command)).unwrap();
        for variant in schema["oneOf"].as_array().unwrap() {
            let required = variant["required"].as_array().unwrap();
            let fields = variant["properties"]
                .as_object()
                .unwrap()
                .keys()
                .filter(|k| *k != "type");
            let fields: Vec<String> = fields
                .map(|k| {
                    if required.contains(&json!(k)) {
                        format!("`{k}`")
                    } else {
                        format!("`{k}?`")
                    }
                })
                .collect();
            let name = variant["properties"]["type"]["const"].as_str().unwrap();
            write!(text, "- **`{name}`**: {}.", fields.join(", ")).unwrap();
            if let Some(about) = variant["description"].as_str() {
                write!(text, " {}", about.replace('\n', " ")).unwrap();
            }
            text.push('\n');
        }
        text.push_str("\n## Herramientas MCP\n\n");
        let mut tools = Tools::tool_router().list_all();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        for tool in tools {
            writeln!(
                text,
                "- **`{}`**: {}",
                tool.name,
                tool.description.unwrap_or_default()
            )
            .unwrap();
        }

        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/referencia.md");
        if std::env::var_os("UPDATE_DOCS").is_some() {
            std::fs::write(path, &text).unwrap();
        }
        let saved = std::fs::read_to_string(path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            saved == text,
            "docs/referencia.md está desfasada: UPDATE_DOCS=1 cargo test -p mf-server"
        );
    }
}
