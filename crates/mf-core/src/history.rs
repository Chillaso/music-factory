use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Command, Error, Project, Result, invalid};

const MAX_UNDO: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    Human,
    Ai,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistoryEntry {
    pub revision: u64,
    pub author: Author,
    pub message: String,
}

/// Una canción abierta, con su historial compartido entre la persona y la IA.
pub struct Session {
    project: Arc<Project>,
    revision: u64,
    undo: Vec<Arc<Project>>,
    redo: Vec<Arc<Project>>,
    log: Vec<HistoryEntry>,
}

impl Session {
    pub fn new(project: Project) -> Result<Self> {
        project.validate()?;
        Ok(Self {
            project: project.into(),
            revision: 1,
            undo: vec![],
            redo: vec![],
            log: vec![],
        })
    }

    /// Sigue la numeración de la canción que estaba abierta antes. Así, una edición pensada para
    /// aquella se rechaza por conflicto en vez de aplicarse a esta.
    pub fn follow(&mut self, previous: u64) {
        self.revision += previous;
    }

    pub fn project(&self) -> &Arc<Project> {
        &self.project
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn log(&self) -> &[HistoryEntry] {
        &self.log
    }

    /// Calcula el resultado de un lote sin modificar la sesión: o vale entero o falla entero.
    pub fn prepare(
        &self,
        commands: Vec<Command>,
        base_revision: Option<u64>,
    ) -> Result<(Project, Vec<String>)> {
        if let Some(expected) = base_revision.filter(|r| *r != self.revision) {
            return Err(Error::Conflict {
                expected,
                actual: self.revision,
            });
        }
        if commands.is_empty() {
            return invalid("no hay comandos que aplicar");
        }
        let mut next = Project::clone(&self.project);
        let mut created = vec![];
        for (index, command) in commands.into_iter().enumerate() {
            let ids = next.apply(command);
            created.extend(ids.map_err(|e| Error::At {
                index,
                source: e.into(),
            })?);
        }
        next.validate()?;
        Ok((next, created))
    }

    pub fn commit(&mut self, next: Arc<Project>, author: Author, message: String) {
        self.undo.push(std::mem::replace(&mut self.project, next));
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.record(author, message);
    }

    /// Versión a la que volvería `undo`, para poder comprobarla antes de aplicarla.
    pub fn peek_undo(&self) -> Option<&Arc<Project>> {
        self.undo.last()
    }

    pub fn peek_redo(&self) -> Option<&Arc<Project>> {
        self.redo.last()
    }

    pub fn undo(&mut self, author: Author) {
        if let Some(previous) = self.undo.pop() {
            self.redo
                .push(std::mem::replace(&mut self.project, previous));
            self.record(author, "Deshacer".into());
        }
    }

    pub fn redo(&mut self, author: Author) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.project, next));
            self.record(author, "Rehacer".into());
        }
    }

    fn record(&mut self, author: Author, message: String) {
        self.revision += 1;
        self.log.push(HistoryEntry {
            revision: self.revision,
            author,
            message,
        });
        if self.log.len() > MAX_UNDO {
            self.log.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn session() -> Session {
        let mut s = Session::new(Project::new("prueba")).unwrap();
        edit(
            &mut s,
            r#"[{"type":"add_instrument","id":"piano","name":"Piano","zones":[]},
                {"type":"add_track","id":"t","name":"Pista","instrument_id":"piano"},
                {"type":"add_clip","id":"c","track_id":"t","name":"A","start":0,"length":4,
                 "notes":[{"pitch":60,"start":0.1,"length":1}]}]"#,
        )
        .unwrap();
        s
    }

    fn edit(s: &mut Session, json: &str) -> Result<Vec<String>> {
        let (next, created) = s.prepare(serde_json::from_str(json).unwrap(), None)?;
        s.commit(next.into(), Author::Ai, "edición".into());
        Ok(created)
    }

    #[test]
    fn a_failing_batch_changes_nothing() {
        let mut s = session();
        let before = s.project().clone();
        let bad = r#"[{"type":"remove_clip","id":"c"},{"type":"remove_track","id":"no"}]"#;
        assert!(matches!(edit(&mut s, bad), Err(Error::At { index: 1, .. })));
        let out_of_range = r#"[{"type":"update_project","set":{"tempo":9999}}]"#;
        assert!(edit(&mut s, out_of_range).is_err());
        assert_eq!(*s.project(), before);
        assert_eq!(s.revision(), 2);
    }

    #[test]
    fn undo_and_redo_cross_authors() {
        let mut s = session();
        edit(
            &mut s,
            r#"[{"type":"update_track","id":"t","set":{"mute":true}}]"#,
        )
        .unwrap();
        s.undo(Author::Human);
        assert!(!s.project().tracks[0].mute);
        s.redo(Author::Human);
        assert!(s.project().tracks[0].mute);
        assert_eq!(s.revision(), 5, "la revisión nunca retrocede");
    }

    #[test]
    fn stale_edits_are_rejected() {
        let s = session();
        let loop_off = vec![Command::SetLoop { region: None }];
        assert!(matches!(
            s.prepare(loop_off, Some(1)),
            Err(Error::Conflict { actual: 2, .. })
        ));
    }

    #[test]
    fn duplicates_get_fresh_ids_and_follow_the_original() {
        let mut s = session();
        edit(&mut s, r#"[{"type":"duplicate_clip","id":"c","times":2}]"#).unwrap();
        let starts: Vec<_> = s.project().tracks[0]
            .clips
            .iter()
            .map(|c| c.start)
            .collect();
        assert_eq!(starts, [0.0, 4.0, 8.0]);
    }

    #[test]
    fn chosen_ids_never_collide_with_generated_ones() {
        let mut s = session();
        let next = s.project().next_id;
        let clip = |id: &str| {
            format!(r#"[{{"type":"add_clip",{id}"track_id":"t","name":"B","start":0,"length":4}}]"#)
        };
        edit(&mut s, &clip(&format!(r#""id":"clp_{next}","#))).unwrap();
        edit(&mut s, &clip("")).unwrap();
    }

    #[test]
    fn quantize_respects_strength() {
        let mut s = session();
        edit(
            &mut s,
            r#"[{"type":"quantize","clip_id":"c","grid":0.25,"strength":0.5}]"#,
        )
        .unwrap();
        assert!((s.project().tracks[0].clips[0].notes[0].start - 0.05).abs() < 1e-9);
    }

    #[test]
    fn unknown_fields_and_escaping_paths_are_rejected() {
        let typo = r#"{"type":"update_track","id":"t","set":{"volumen":1}}"#;
        assert!(serde_json::from_str::<Command>(typo).is_err());
        let mut s = session();
        for path in ["../x.wav", "samples/../x.wav", "/etc/passwd", "samples/"] {
            let zone = format!(
                r#"[{{"type":"add_instrument","name":"x","zones":[{{"sample":"{path}","root":60,"low":0,"high":127}}]}}]"#
            );
            assert!(edit(&mut s, &zone).is_err(), "{path}");
        }
    }
}
