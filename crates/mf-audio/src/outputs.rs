//! Por dónde sale el sonido, y cambiarlo sin tocar la configuración del sistema.
//!
//! En Linux se pregunta a PipeWire con sus propias herramientas y solo se mueve el sonido de
//! este programa. En otros sistemas se elige en su mezclador, así que aquí no hay lista.

use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutputPort {
    pub id: String,
    pub name: String,
    /// El sistema dice que no hay nada enchufado.
    pub unplugged: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Outputs {
    /// `false` si en este equipo la salida se elige en el sistema.
    pub can_choose: bool,
    /// Salida por la que suena ahora mismo.
    pub current: Option<String>,
    pub list: Vec<OutputPort>,
}

pub fn outputs() -> Outputs {
    dump().map(|(found, _)| found).unwrap_or_default()
}

/// Envía el sonido de este programa a otra salida, o a la del sistema con `None`.
///
/// Si la salida no está enchufada, el sistema usa la suya y cambia sola cuando aparece.
pub fn choose_output(id: Option<&str>) -> Result<()> {
    let (_, stream) = dump().context("aquí la salida se elige en el sonido del sistema")?;
    let stream = stream
        .context("el motor no tiene ninguna salida abierta")?
        .to_string();
    let args = match id {
        Some(id) => vec![&stream, "target.object", id],
        None => vec!["-d", &stream, "target.object"],
    };
    let done = Command::new("pw-metadata")
        .args(args)
        .output()
        .context("no encuentro pw-metadata")?;
    if !done.status.success() {
        bail!("el sistema no ha aceptado el cambio de salida");
    }
    Ok(())
}

fn dump() -> Option<(Outputs, Option<u64>)> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let dump = Command::new("pw-dump").output().ok()?;
    let objects: Vec<Value> = serde_json::from_slice(&dump.stdout).ok()?;
    Some(read(&objects, std::process::id()))
}

fn read(objects: &[Value], pid: u32) -> (Outputs, Option<u64>) {
    let kind = |o: &Value, name: &str| o["type"].as_str().is_some_and(|t| t.ends_with(name));
    let props = |o: &Value| o["info"]["props"].clone();
    let ours: Vec<&Value> = objects
        .iter()
        .filter(|o| kind(o, ":Client") && props(o)["application.process.id"] == pid)
        .map(|o| &o["id"])
        .collect();
    let nodes = |class: &'static str| {
        objects
            .iter()
            .filter(move |o| kind(o, ":Node") && o["info"]["props"]["media.class"] == class)
    };
    let stream = nodes("Stream/Output/Audio")
        .find(|o| ours.contains(&&o["info"]["props"]["client.id"]))
        .and_then(|o| o["id"].as_u64());
    let target = objects
        .iter()
        .filter(|o| kind(o, ":Link"))
        .find(|o| stream.is_some() && o["info"]["output-node-id"].as_u64() == stream)
        .map(|o| &o["info"]["input-node-id"]);
    let mut found = Outputs {
        can_choose: true,
        ..Default::default()
    };
    for sink in nodes("Audio/Sink") {
        let p = props(sink);
        let Some(id) = p["node.name"].as_str() else {
            continue;
        };
        let name = ["node.nick", "node.description"]
            .iter()
            .find_map(|key| p[*key].as_str().filter(|s| !s.is_empty()));
        if Some(&sink["id"]) == target {
            found.current = Some(id.to_owned());
        }
        found.list.push(OutputPort {
            id: id.to_owned(),
            name: name.unwrap_or(id).to_owned(),
            unplugged: is_unplugged(objects, &p),
        });
    }
    (found, stream)
}

fn is_unplugged(objects: &[Value], sink: &Value) -> bool {
    let Some(device) = objects.iter().find(|o| o["id"] == sink["device.id"]) else {
        return false;
    };
    let port = &sink["card.profile.device"];
    let routes = device["info"]["params"]["EnumRoute"].as_array();
    let mut routes = routes.into_iter().flatten().filter(|r| {
        let devices = r["devices"].as_array();
        r["direction"] == "Output" && devices.is_some_and(|d| d.contains(port))
    });
    routes
        .next()
        .is_some_and(|first| first["available"] == "no" && routes.all(|r| r["available"] == "no"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_where_this_program_sounds() {
        let node = |id: u64, props: Value| json!({ "id": id, "type": "PipeWire:Interface:Node", "info": { "props": props } });
        let sink = |id, name: &str, port: u64| {
            node(
                id,
                json!({ "media.class": "Audio/Sink", "node.name": name, "node.nick": format!("Salida {id}"),
                "device.id": 9, "card.profile.device": port }),
            )
        };
        let route = |port: u64, available: &str| json!({ "direction": "Output", "devices": [port], "available": available });
        let objects = [
            json!({ "id": 5, "type": "PipeWire:Interface:Client", "info": { "props": { "application.process.id": 77 } } }),
            json!({ "id": 9, "type": "PipeWire:Interface:Device", "info": { "params": {
                "EnumRoute": [route(0, "yes"), route(1, "no")] } } }),
            sink(1, "monitor", 0),
            sink(2, "cascos", 1),
            node(
                3,
                json!({ "media.class": "Stream/Output/Audio", "client.id": 4 }),
            ),
            node(
                6,
                json!({ "media.class": "Stream/Output/Audio", "client.id": 5 }),
            ),
            json!({ "id": 7, "type": "PipeWire:Interface:Link", "info": { "output-node-id": 3, "input-node-id": 2 } }),
            json!({ "id": 8, "type": "PipeWire:Interface:Link", "info": { "output-node-id": 6, "input-node-id": 1 } }),
        ];
        let (found, stream) = read(&objects, 77);
        assert_eq!(stream, Some(6));
        assert_eq!(found.current.as_deref(), Some("monitor"));
        let unplugged: Vec<bool> = found.list.iter().map(|o| o.unplugged).collect();
        assert_eq!(unplugged, [false, true]);
        assert_eq!(read(&objects, 1).1, None);
    }
}
