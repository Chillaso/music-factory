//! Usa el servidor como lo haría un cliente: por HTTP y por MCP, sin tarjeta de sonido.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use http_body_util::BodyExt;
use mf_audio::{Control, Live, LiveOptions, Message, Shared};
use mf_server::{Studio, router};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const JSON: (&str, &str) = ("content-type", "application/json");
const MCP_ACCEPT: (&str, &str) = ("accept", "application/json, text/event-stream");

fn app() -> (TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let app = start(&dir);
    (dir, app)
}

fn start(dir: &TempDir) -> Router {
    start_shared(dir).0
}

/// También devuelve la entrada del motor, para simular el controlador.
fn start_shared(dir: &TempDir) -> (Router, Arc<Shared>) {
    let live = Live::start(LiveOptions {
        audio: false,
        midi: false,
        buffer: 256,
    })
    .unwrap();
    let shared = live.shared.clone();
    let studio = Studio::open(dir.path().into(), false, live).unwrap();
    (router(Arc::new(studio), vec![]), shared)
}

async fn raw(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Response<Body> {
    let mut request = Request::builder().method(method).uri(uri);
    if !headers.iter().any(|(k, _)| *k == "host") {
        request = request.header("host", "localhost:7777");
    }
    for (key, value) in headers {
        request = request.header(*key, *value);
    }
    app.clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap()
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (StatusCode, Vec<u8>) {
    let response = raw(app, method, uri, headers, body).await;
    (
        response.status(),
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
}

async fn call(app: &Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let (status, bytes) = send(app, method, uri, &[JSON], body.to_string().into()).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn ok(app: &Router, method: &str, uri: &str, body: Value) -> Value {
    let (status, value) = call(app, method, uri, body).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {value}");
    value
}

async fn state(app: &Router) -> Value {
    ok(app, "GET", "/api/state", Value::Null).await
}

/// Llama a una herramienta MCP. Devuelve si ha fallado y el texto que vería el agente.
async fn tool(app: &Router, name: &str, arguments: Value) -> (bool, String) {
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": { "name": "prueba", "version": "1" } } });
    let response = raw(
        app,
        "POST",
        "/mcp",
        &[JSON, MCP_ACCEPT],
        init.to_string().into(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let session = response.headers()["mcp-session-id"]
        .to_str()
        .unwrap()
        .to_owned();
    let headers = [JSON, MCP_ACCEPT, ("mcp-session-id", session.as_str())];
    let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    send(app, "POST", "/mcp", &headers, ready.to_string().into()).await;
    let body = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": name, "arguments": arguments } });
    let (status, bytes) = send(app, "POST", "/mcp", &headers, body.to_string().into()).await;
    let text = String::from_utf8(bytes).unwrap();
    assert_eq!(status, StatusCode::OK, "{text}");
    let reply = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.strip_prefix("data:")?).ok())
        .find(|value| value["id"] == 2)
        .unwrap_or_else(|| panic!("{text}"));
    let result = &reply["result"];
    let shown = result["content"][0]["text"].as_str().unwrap_or(&text);
    (result["isError"] == true, shown.to_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn person_and_ai_edit_the_same_song() {
    let (dir, app) = app();

    // La IA pide una idea y la aplica.
    let (failed, ideas) = tool(&app, "suggest_ideas", json!({ "kind": "chords" })).await;
    assert!(!failed, "{ideas}");
    let ideas: Value = serde_json::from_str(&ideas).unwrap();
    let edit =
        json!({ "commands": ideas[0]["commands"], "message": "Acordes", "base_revision": 1 });
    let (failed, text) = tool(&app, "edit_song", edit.clone()).await;
    assert!(!failed, "{text}");

    // La persona retoca una nota concreta de ese clip.
    let song = state(&app).await;
    let clip = &song["project"]["tracks"][2]["clips"][0];
    let mut note = clip["notes"][0].clone();
    note["velocity"] = json!(33);
    let change =
        json!({ "commands": [{ "type": "update_note", "clip_id": clip["id"], "note": note }] });
    assert_eq!(
        ok(&app, "POST", "/api/commands", change).await["revision"],
        3
    );

    // La IA trabaja sobre una versión antigua: se le avisa en vez de pisar el retoque.
    let (failed, text) = tool(&app, "edit_song", edit).await;
    assert!(failed && text.contains("revisión"), "{text}");

    let history = ok(&app, "GET", "/api/history", Value::Null).await;
    assert_eq!(
        (&history[0]["author"], &history[1]["author"]),
        (&json!("ai"), &json!("human"))
    );

    // Al reiniciar, todo sigue en disco.
    drop(app);
    let song = state(&start(&dir)).await;
    assert_eq!(
        song["project"]["tracks"][2]["clips"][0]["notes"][0]["velocity"],
        33
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sample_becomes_a_playable_instrument() {
    let (_dir, app) = app();
    let (status, audio) = send(&app, "GET", "/api/files/samples/keys_c4.wav", &[], vec![]).await;
    assert_eq!(status, StatusCode::OK);
    let (status, reply) = send(&app, "PUT", "/api/samples/Mi%20Voz.WAV", &[], audio).await;
    let reply: Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!(
        (status, &reply["path"]),
        (StatusCode::OK, &json!("samples/mi-voz.wav"))
    );

    let request = json!({ "name": "Voz", "files": [reply["path"]] });
    let sampler = ok(&app, "POST", "/api/samplers", request).await;
    assert_eq!(sampler["mode"], "keys");
    assert_eq!(
        state(&app).await["live_track_id"],
        sampler["track_id"],
        "lista para tocar"
    );

    ok(
        &app,
        "POST",
        "/api/notes",
        json!({ "pitch": 64, "velocity": 100 }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let transport = state(&app).await["transport"].clone();
    assert_eq!(
        (&transport["voices"], &transport["live_notes"]),
        (&json!(1), &json!(1))
    );

    ok(&app, "POST", "/api/undo", Value::Null).await;
    assert_eq!(
        state(&app).await["project"]["tracks"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    let fake = b"no soy audio".to_vec();
    let (status, _) = send(&app, "PUT", "/api/samples/falso.wav", &[], fake).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn playing_live_records_a_clip() {
    let (_dir, app) = app();
    let record = json!({ "action": "record", "metronome": true });
    ok(&app, "POST", "/api/transport", record).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    ok(
        &app,
        "POST",
        "/api/notes",
        json!({ "pitch": 60, "velocity": 100 }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    ok(
        &app,
        "POST",
        "/api/notes",
        json!({ "pitch": 60, "velocity": 0 }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let reply = ok(&app, "POST", "/api/transport", json!({ "action": "stop" })).await;
    assert_eq!(reply["recorded"]["revision"], 2, "{reply}");
    let song = state(&app).await;
    let clip = &song["project"]["tracks"][2]["clips"][0];
    assert_eq!(
        (&clip["start"], &clip["length"]),
        (&json!(0.0), &json!(4.0))
    );
    // 200 ms a 90 BPM son 0,3 negras.
    let length = clip["notes"][0]["length"].as_f64().unwrap();
    assert!((0.2..0.6).contains(&length), "{length}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_controller_plays_pads_and_turns_knobs() {
    let dir = tempfile::tempdir().unwrap();
    let (app, shared) = start_shared(&dir);
    let wait = |ms| tokio::time::sleep(Duration::from_millis(ms));
    let volume = |song: &Value| song["project"]["tracks"][2]["volume_db"].as_f64().unwrap();
    let before = state(&app).await;
    let pads = before["pad_track_id"].as_str().unwrap().to_owned();
    assert_eq!(before["knobs"][0], "volume");

    // Un giro completo es un solo cambio, aunque lleguen muchos avisos.
    for value in 60..=127 {
        let knob = Control::Knob { index: 0, value };
        assert!(shared.controls.push(knob).is_ok());
    }
    wait(200).await;
    assert_eq!(state(&app).await["project"], before["project"]);
    wait(700).await;
    let turned = state(&app).await;
    assert_eq!(
        turned["revision"],
        json!(before["revision"].as_u64().unwrap() + 1)
    );
    assert!((volume(&turned) - 6.0).abs() < 0.01, "{}", volume(&turned));

    // Con el teclado en los acordes, los pads se graban en su propia pista.
    ok(
        &app,
        "POST",
        "/api/transport",
        json!({ "action": "record" }),
    )
    .await;
    wait(100).await;
    for velocity in [100, 0] {
        let (index, pitch) = (0, 36);
        let pad = Message::Pad {
            index,
            pitch,
            velocity,
        };
        assert!(shared.inbox.push(pad).is_ok());
        wait(100).await;
    }
    ok(&app, "POST", "/api/transport", json!({ "action": "stop" })).await;
    let song = state(&app).await;
    let clips = |song: &Value, id: &str| {
        let tracks = song["project"]["tracks"].as_array().unwrap();
        let track = tracks.iter().find(|t| t["id"] == id).unwrap();
        track["clips"].as_array().unwrap().len()
    };
    assert_eq!(clips(&song, &pads), clips(&before, &pads) + 1);
    assert_eq!(clips(&song, "chords"), clips(&before, "chords"));

    // Lo que mueve cada rueda se recuerda al volver a abrir.
    let mut knobs = before["knobs"].clone();
    knobs[7] = json!("tempo");
    assert_eq!(before["full_velocity"], true);
    let request = json!({ "knobs": knobs, "full_velocity": false });
    ok(&app, "POST", "/api/controller", request).await;
    let (failed, _) = tool(&app, "set_controller", json!({ "pad_track_id": "chords" })).await;
    assert!(failed, "los acordes no son pads");
    let reopened = state(&start(&dir)).await;
    assert_eq!(reopened["knobs"][7], "tempo");
    assert_eq!(reopened["full_velocity"], false);

    // Sin tarjeta de sonido no hay salidas que elegir.
    let outputs = ok(&app, "GET", "/api/output", Value::Null).await;
    assert_eq!(outputs["can_choose"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn exports_and_projects() {
    let (_dir, app) = app();
    let (status, _) = call(&app, "POST", "/api/export", json!({ "format": "wav" })).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "una canción vacía no se exporta"
    );
    let ideas = ok(
        &app,
        "POST",
        "/api/ideas",
        json!({ "kind": "drums", "style": "house" }),
    )
    .await;
    ok(
        &app,
        "POST",
        "/api/commands",
        json!({ "commands": ideas[0]["commands"] }),
    )
    .await;
    for (format, magic) in [("wav", b"RIFF"), ("midi", b"MThd")] {
        let export = ok(&app, "POST", "/api/export", json!({ "format": format })).await;
        let uri = format!("/api/files/{}", export["path"].as_str().unwrap());
        let (status, bytes) = send(&app, "GET", &uri, &[], vec![]).await;
        assert_eq!((status, &bytes[..4]), (StatusCode::OK, &magic[..]));
    }

    let again = ok(&app, "POST", "/api/export", json!({ "format": "midi" })).await;
    assert_eq!(
        again["path"], "exports/mi-primera-cancion-2.mid",
        "no pisa la anterior"
    );

    let created = ok(&app, "POST", "/api/projects", json!({ "name": "Otra" })).await;
    assert_eq!(created["slug"], "otra");
    let song = ok(
        &app,
        "POST",
        "/api/projects/mi-primera-cancion/open",
        Value::Null,
    )
    .await;
    assert_eq!(
        song["project"]["tracks"][0]["clips"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let (status, _) = call(&app, "POST", "/api/projects/nada/open", Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Todos los archivos de una carpeta, para comprobar que nada los ha tocado.
fn contents(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(contents(&path));
        } else {
            found.insert(path.clone(), std::fs::read(path).unwrap());
        }
    }
    found
}

fn slugs(library: &Value) -> Vec<&str> {
    let songs = library["songs"].as_array().unwrap();
    let mut slugs: Vec<_> = songs.iter().map(|s| s["slug"].as_str().unwrap()).collect();
    slugs.sort_unstable();
    slugs
}

#[tokio::test(flavor = "multi_thread")]
async fn songs_are_copied_renamed_and_recovered() {
    let (dir, app) = app();
    let first = dir.path().join("mi-primera-cancion");
    let original = contents(&first);

    // La copia es independiente: cambiarla no toca la original.
    let uri = "/api/projects/mi-primera-cancion/duplicate";
    let copy = ok(&app, "POST", uri, json!({})).await;
    assert_eq!(copy["name"], "Mi primera canción (copia)");
    let copy = copy["slug"].as_str().unwrap().to_owned();
    ok(
        &app,
        "POST",
        &format!("/api/projects/{copy}/open"),
        json!({}),
    )
    .await;
    let tempo = json!([{ "type": "update_project", "set": { "tempo": 150 } }]);
    ok(&app, "POST", "/api/commands", json!({ "commands": tempo })).await;
    assert_eq!(contents(&first), original);

    // Cambiar el nombre no mueve la carpeta, y el de la abierta se puede deshacer.
    let rename = json!({ "name": "  Techno  " });
    ok(&app, "PATCH", &format!("/api/projects/{copy}"), rename).await;
    let song = state(&app).await;
    assert_eq!(
        (&song["project"]["name"], &song["slug"]),
        (&json!("Techno"), &json!(copy))
    );
    let rename = json!({ "name": "Lenta" });
    ok(&app, "PATCH", "/api/projects/mi-primera-cancion", rename).await;

    // Al eliminar la abierta se abre otra, y lo eliminado vuelve igual que estaba.
    let before = contents(&dir.path().join(&copy));
    let deleted = ok(
        &app,
        "DELETE",
        &format!("/api/projects/{copy}"),
        Value::Null,
    )
    .await;
    assert_eq!(deleted["opened"], "mi-primera-cancion");
    let now = state(&app).await;
    assert_eq!(now["project"]["name"], "Lenta");
    assert!(!dir.path().join(&copy).exists());

    // Una edición pensada para la canción anterior no se aplica a esta.
    let late = json!({ "commands": tempo, "base_revision": song["revision"] });
    let (status, _) = call(&app, "POST", "/api/commands", late).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let id = deleted["trash_id"].as_str().unwrap();
    let library = ok(&app, "GET", "/api/projects", Value::Null).await;
    assert_eq!(slugs(&library), ["mi-primera-cancion"]);
    assert_eq!(library["trash"][0]["id"], id);
    assert_eq!(library["trash"][0]["name"], "Techno");
    ok(
        &app,
        "POST",
        &format!("/api/trash/{id}/restore"),
        Value::Null,
    )
    .await;
    assert_eq!(contents(&dir.path().join(&copy)), before);

    // Eliminar la única canción deja una nueva abierta.
    for slug in [copy.as_str(), "mi-primera-cancion"] {
        ok(
            &app,
            "DELETE",
            &format!("/api/projects/{slug}"),
            Value::Null,
        )
        .await;
    }
    let library = ok(&app, "GET", "/api/projects", Value::Null).await;
    assert_eq!(library["songs"].as_array().unwrap().len(), 1);
    assert_eq!(library["trash"].as_array().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_deletes_with_the_same_care() {
    let (dir, app) = app();
    let (failed, _) = tool(
        &app,
        "open_song",
        json!({ "new_name": "Vacía", "empty": true }),
    )
    .await;
    assert!(!failed);
    let song = state(&app).await;
    assert_eq!(song["project"]["tracks"], json!([]));

    let (failed, text) = tool(&app, "delete_song", json!({ "slug": "../fuera" })).await;
    assert!(failed, "{text}");
    let slug = json!({ "slug": "mi-primera-cancion" });
    let (failed, deleted) = tool(&app, "delete_song", slug).await;
    assert!(!failed, "{deleted}");
    let deleted: Value = serde_json::from_str(&deleted).unwrap();
    assert_eq!(deleted["opened"], Value::Null, "no era la abierta");
    let id = &deleted["trash_id"];

    // Borrar para siempre exige acertar el nombre, y solo alcanza a la papelera.
    for (id, name) in [
        (id, "Vacía"),
        (&json!("vacia"), "Vacía"),
        (&json!("../vacia"), "Vacía"),
    ] {
        let request = json!({ "id": id, "confirm_name": name });
        let (failed, text) = tool(&app, "purge_song", request).await;
        assert!(failed, "{text}");
    }
    assert!(
        dir.path()
            .join(".papelera")
            .join(id.as_str().unwrap())
            .exists()
    );
    let request = json!({ "id": id, "confirm_name": "Mi primera canción" });
    let (failed, text) = tool(&app, "purge_song", request).await;
    assert!(!failed, "{text}");
    let library = ok(&app, "GET", "/api/projects", Value::Null).await;
    assert_eq!(
        (slugs(&library), &library["trash"]),
        (vec!["vacia"], &json!([]))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_songs_folder_can_change() {
    let (dir, app) = app();
    ok(&app, "POST", "/api/projects", json!({ "name": "Otra" })).await;
    let original = contents(&dir.path().join("otra"));
    let other = tempfile::tempdir().unwrap();
    // Lo que ya hubiera en la carpeta elegida no se toca, aunque coincida el nombre.
    std::fs::create_dir(other.path().join("otra")).unwrap();
    std::fs::write(other.path().join("otra/foto.jpg"), "mía").unwrap();

    let parent = json!({ "parent": other.path(), "name": "Música nueva" });
    let created = ok(&app, "POST", "/api/folders", parent).await;
    assert_eq!(created["songs"], 0);
    assert!(created["parent"].as_str().is_some());

    let request = json!({ "path": other.path(), "copy_songs": true });
    let library = ok(&app, "POST", "/api/folder", request).await;
    assert_eq!(slugs(&library), ["mi-primera-cancion", "otra-2"]);
    assert_eq!(library["current"], "otra-2", "sigue abierta la misma");
    assert_eq!(library["recent_folders"], json!([dir.path()]));
    assert_eq!(
        std::fs::read(other.path().join("otra/foto.jpg")).unwrap(),
        "mía".as_bytes()
    );

    let tempo = json!([{ "type": "update_project", "set": { "tempo": 70 } }]);
    ok(&app, "POST", "/api/commands", json!({ "commands": tempo })).await;
    assert_eq!(contents(&dir.path().join("otra")), original);

    // No se puede guardar dentro de una canción ni en una ruta que no existe.
    for bad in [
        other.path().join("otra-2"),
        other.path().join("nada"),
        "nada".into(),
    ] {
        let (status, _) = call(&app, "POST", "/api/folder", json!({ "path": bad })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}");
    }

    // Se recuerda al reiniciar, con la misma canción abierta.
    drop(app);
    let again = start(&dir);
    assert_eq!(state(&again).await["slug"], "otra-2");
    drop(again);

    // Si la carpeta falta, se avisa y no se crea otra vacía en su lugar.
    let path = other.path().to_owned();
    other.close().unwrap();
    let library = ok(&start(&dir), "GET", "/api/projects", Value::Null).await;
    assert_eq!(library["missing_folder"], json!(path));
    assert_eq!(library["folder"], json!(dir.path()));
    assert!(!path.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn other_websites_cannot_control_the_studio() {
    let (_dir, app) = app();
    for path in ["/api/state", "/mcp", "/ws"] {
        for bad in [
            ("origin", "https://malo.example"),
            ("origin", "http://localhost.malo.example"),
            ("host", "malo.example:7777"),
        ] {
            let (status, _) = send(&app, "GET", path, &[bad], vec![]).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path} con {bad:?}");
        }
    }
    let web = ("origin", "http://localhost:5173");
    let response = raw(&app, "GET", "/api/state", &[web], vec![]).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["access-control-allow-origin"], web.1);

    for path in [
        "project.json",
        "samples/..%2Fproject.json",
        "exports/../project.json",
    ] {
        let (status, _) = send(&app, "GET", &format!("/api/files/{path}"), &[], vec![]).await;
        assert_ne!(status, StatusCode::OK, "{path}");
    }
}
