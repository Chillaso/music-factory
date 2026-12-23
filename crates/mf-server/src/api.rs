use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use mf_core::{Author, Command, IdeaRequest};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use crate::Studio;
use crate::projects::FolderRequest;
use crate::studio::{
    ControllerRequest, ExportFormat, NoteRequest, OutputRequest, SamplerRequest, TransportRequest,
};

const MAX_UPLOAD: usize = 200 * 1024 * 1024;

type App = State<Arc<Studio>>;
type Reply = Result<Response, ApiError>;

/// Rutas HTTP, WebSocket y MCP. `origins` son webs permitidas además de localhost.
pub fn router(studio: Arc<Studio>, origins: Vec<String>) -> Router {
    studio.spawn_ticker();
    let mcp = crate::mcp::service(studio.clone());
    Router::new()
        .route("/api/state", get(state))
        .route("/api/schema", get(schema))
        .route("/api/history", get(history))
        .route("/api/projects", get(projects).post(create_project))
        .route(
            "/api/projects/{slug}",
            delete(delete_project).patch(rename_project),
        )
        .route("/api/projects/{slug}/open", post(open_project))
        .route("/api/projects/{slug}/duplicate", post(duplicate_project))
        .route("/api/trash/{id}/restore", post(restore_project))
        .route("/api/trash/{id}/purge", post(purge_project))
        .route("/api/folders", get(browse).post(create_folder))
        .route("/api/folder", post(set_folder))
        .route("/api/folder/show", post(show_folder))
        .route("/api/commands", post(commands))
        .route("/api/undo", post(undo))
        .route("/api/redo", post(redo))
        .route("/api/ideas", post(ideas))
        .route("/api/samples/{name}", put(upload))
        .route("/api/samplers", post(sampler))
        .route("/api/transport", post(transport))
        .route("/api/notes", post(note))
        .route("/api/controller", post(controller))
        .route("/api/output", get(outputs).post(output))
        .route("/api/export", post(export))
        .route("/api/files/{*path}", get(file))
        .route("/ws", get(websocket))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD))
        .with_state(studio)
        .route_service("/mcp", mcp)
        .layer(middleware::from_fn_with_state(Arc::new(origins), guard))
}

/// Impide que una página web cualquiera controle el estudio desde el navegador.
///
/// Comprobar `Host` frena el DNS rebinding, y comprobar `Origin` las peticiones de otras webs.
async fn guard(State(origins): State<Arc<Vec<String>>>, request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok());
    let local = host
        .or(request.uri().authority().map(|a| a.as_str()))
        .is_some_and(is_local);
    if !local {
        return (StatusCode::FORBIDDEN, "host no permitido").into_response();
    }
    let origin = request.headers().get(header::ORIGIN).cloned();
    if let Some(origin) = &origin {
        let allowed = origin.to_str().is_ok_and(|o| {
            origins.iter().any(|a| a == o)
                || o.strip_prefix("http://")
                    .or(o.strip_prefix("https://"))
                    .is_some_and(is_local)
        });
        if !allowed {
            return (StatusCode::FORBIDDEN, "origen no permitido").into_response();
        }
    }
    let preflight = request.method() == Method::OPTIONS;
    let mut response = if preflight {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    if let Some(origin) = origin {
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        headers.insert(header::VARY, HeaderValue::from_static("origin"));
        if preflight {
            let methods = HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE");
            headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, methods);
            let allowed = HeaderValue::from_static(
                "content-type, mcp-session-id, mcp-protocol-version, last-event-id",
            );
            headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, allowed);
        }
    }
    response
}

fn is_local(authority: &str) -> bool {
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    };
    ["localhost", "127.0.0.1", "[::1]"].contains(&host)
}

struct ApiError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.0.downcast_ref::<mf_core::Error>() {
            Some(mf_core::Error::NotFound { .. }) => StatusCode::NOT_FOUND,
            Some(mf_core::Error::Conflict { .. }) => StatusCode::CONFLICT,
            _ => StatusCode::BAD_REQUEST,
        };
        (status, Json(json!({ "error": format!("{:#}", self.0) }))).into_response()
    }
}

/// Ejecuta una operación del estudio fuera de los hilos de red, porque puede leer disco o mezclar.
async fn run<T: Serialize + Send + 'static>(
    studio: Arc<Studio>,
    work: impl FnOnce(&Studio) -> anyhow::Result<T> + Send + 'static,
) -> Reply {
    let result = tokio::task::spawn_blocking(move || work(&studio)).await??;
    Ok(Json(result).into_response())
}

async fn state(State(studio): App) -> Reply {
    run(studio, |s| Ok(s.state())).await
}

async fn history(State(studio): App) -> Reply {
    run(studio, |s| Ok(s.history())).await
}

/// JSON Schema de proyecto y comandos, para generar los tipos de la web.
async fn schema() -> Response {
    Json(json!({
        "project": schemars::schema_for!(mf_core::Project),
        "command": schemars::schema_for!(Command),
    }))
    .into_response()
}

async fn projects(State(studio): App) -> Reply {
    run(studio, |s| s.library()).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewProject {
    name: String,
    /// Sin batería, bajo ni teclas.
    #[serde(default)]
    empty: bool,
}

async fn create_project(State(studio): App, Json(body): Json<NewProject>) -> Reply {
    run(studio, move |s| {
        Ok(json!({ "slug": s.create_project(&body.name, body.empty)? }))
    })
    .await
}

async fn open_project(State(studio): App, Path(slug): Path<String>) -> Reply {
    run(studio, move |s| {
        s.open_project(&slug)?;
        Ok(s.state())
    })
    .await
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

async fn rename_project(
    State(studio): App,
    Path(slug): Path<String>,
    Json(body): Json<Name>,
) -> Reply {
    run(studio, move |s| {
        s.rename_project(&slug, &body.name, Author::Human)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Duplicate {
    name: Option<String>,
}

async fn duplicate_project(
    State(studio): App,
    Path(slug): Path<String>,
    Json(body): Json<Duplicate>,
) -> Reply {
    run(studio, move |s| {
        s.duplicate_project(&slug, body.name.as_deref())
    })
    .await
}

async fn delete_project(State(studio): App, Path(slug): Path<String>) -> Reply {
    run(studio, move |s| s.delete_project(&slug)).await
}

async fn restore_project(State(studio): App, Path(id): Path<String>) -> Reply {
    run(studio, move |s| s.restore_project(&id)).await
}

#[derive(Deserialize)]
struct Purge {
    confirm_name: String,
}

async fn purge_project(
    State(studio): App,
    Path(id): Path<String>,
    Json(body): Json<Purge>,
) -> Reply {
    run(studio, move |s| s.purge_project(&id, &body.confirm_name)).await
}

#[derive(Deserialize)]
struct Browse {
    path: Option<PathBuf>,
}

async fn browse(State(studio): App, Query(query): Query<Browse>) -> Reply {
    run(studio, move |s| s.browse(query.path.as_deref())).await
}

#[derive(Deserialize)]
struct NewFolder {
    parent: PathBuf,
    name: String,
}

async fn create_folder(State(studio): App, Json(body): Json<NewFolder>) -> Reply {
    run(studio, move |s| s.create_folder(&body.parent, &body.name)).await
}

async fn set_folder(State(studio): App, Json(request): Json<FolderRequest>) -> Reply {
    run(studio, move |s| {
        s.set_folder(&request)?;
        s.library()
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Show {
    slug: Option<String>,
}

async fn show_folder(State(studio): App, Json(body): Json<Show>) -> Reply {
    run(studio, move |s| {
        Ok(json!({ "path": s.show_folder(body.slug.as_deref())? }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    commands: Vec<Command>,
    message: Option<String>,
    base_revision: Option<u64>,
}

async fn commands(State(studio): App, Json(edit): Json<Edit>) -> Reply {
    run(studio, move |s| {
        s.apply(
            edit.commands,
            Author::Human,
            edit.message,
            edit.base_revision,
        )
    })
    .await
}

async fn undo(State(studio): App) -> Reply {
    run(studio, |s| {
        Ok(json!({ "revision": s.undo(Author::Human)? }))
    })
    .await
}

async fn redo(State(studio): App) -> Reply {
    run(studio, |s| {
        Ok(json!({ "revision": s.redo(Author::Human)? }))
    })
    .await
}

async fn ideas(State(studio): App, Json(request): Json<IdeaRequest>) -> Reply {
    run(studio, move |s| s.ideas(&request)).await
}

async fn upload(State(studio): App, Path(name): Path<String>, body: Bytes) -> Reply {
    run(studio, move |s| {
        Ok(json!({ "path": s.import_sample(&name, body.into())? }))
    })
    .await
}

async fn sampler(State(studio): App, Json(request): Json<SamplerRequest>) -> Reply {
    run(studio, move |s| s.create_sampler(request, Author::Human)).await
}

async fn transport(State(studio): App, Json(request): Json<TransportRequest>) -> Reply {
    run(studio, move |s| {
        Ok(json!({ "recorded": s.transport(request, Author::Human)? }))
    })
    .await
}

async fn controller(State(studio): App, Json(request): Json<ControllerRequest>) -> Reply {
    run(studio, move |s| s.set_controller(request)).await
}

async fn outputs(State(studio): App) -> Reply {
    run(studio, |s| Ok(s.outputs())).await
}

async fn output(State(studio): App, Json(request): Json<OutputRequest>) -> Reply {
    run(studio, move |s| s.set_output(request)).await
}

async fn note(State(studio): App, Json(request): Json<NoteRequest>) -> Reply {
    run(studio, move |s| s.play_note(request)).await
}

#[derive(Deserialize)]
struct Export {
    format: ExportFormat,
}

async fn export(State(studio): App, Json(body): Json<Export>) -> Reply {
    run(studio, move |s| s.export(body.format)).await
}

async fn file(State(studio): App, Path(path): Path<String>) -> Reply {
    let mime = match path.rsplit('.').next() {
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("flac") => "audio/flac",
        Some("ogg") => "audio/ogg",
        Some("mid") => "audio/midi",
        _ => "application/octet-stream",
    };
    let bytes = tokio::task::spawn_blocking(move || studio.read_file(&path)).await??;
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok((headers, bytes).into_response())
}

/// Lo que un cliente puede enviar por el WebSocket. Tocar notas por aquí evita abrir una
/// petición HTTP por cada tecla.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientMessage {
    Note(NoteRequest),
}

async fn websocket(State(studio): App, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| serve_socket(studio, socket))
}

async fn serve_socket(studio: Arc<Studio>, mut socket: WebSocket) {
    let mut events = studio.subscribe();
    loop {
        let reply = tokio::select! {
            event = events.recv() => match event {
                Ok(event) => json!(event),
                // El cliente va lento y se ha perdido avisos: que vuelva a pedir el estado.
                Err(RecvError::Lagged(_)) => json!({ "type": "resync" }),
                Err(RecvError::Closed) => return,
            },
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    let result = serde_json::from_str(&text)
                        .map_err(anyhow::Error::from)
                        .and_then(|ClientMessage::Note(note)| studio.play_note(note));
                    match result {
                        Ok(()) => continue,
                        Err(e) => json!({ "type": "error", "error": format!("{e:#}") }),
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => continue,
            },
        };
        if socket
            .send(Message::Text(reply.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
    }
}
