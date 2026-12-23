//! Sugerencias basadas en reglas de teoría musical. Funcionan sin conexión y sin IA, y
//! devuelven comandos normales, así que se aplican, se retocan y se deshacen como cualquier edición.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Command, Error, LoopRegion, Mode, Note, Project, Result, Track, invalid};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IdeaKind {
    /// Consejos sobre qué hacer ahora con esta canción.
    NextStep,
    Drums,
    Chords,
    /// Línea de bajo que sigue los acordes que ya haya en la canción.
    Bass,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    #[default]
    Lofi,
    House,
    Trap,
    Pop,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IdeaRequest {
    pub kind: IdeaKind,
    #[serde(default)]
    pub style: Style,
    /// Pista de destino. Si se omite, se elige una adecuada.
    #[serde(default)]
    pub track_id: Option<String>,
    /// Dónde colocar la idea, en negras.
    #[serde(default)]
    pub start: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Idea {
    pub title: String,
    /// Explicación para alguien que está aprendiendo.
    pub why: String,
    /// Listos para enviar tal cual. Vacío si es solo un consejo.
    pub commands: Vec<Command>,
}

const KICK: u8 = 36;
const SNARE: u8 = 38;
const HAT: u8 = 42;

pub fn suggest(project: &Project, request: &IdeaRequest) -> Result<Vec<Idea>> {
    match request.kind {
        IdeaKind::NextStep => Ok(next_steps(project)),
        IdeaKind::Drums => drums(project, request),
        IdeaKind::Chords => chords(project, request),
        IdeaKind::Bass => bass(project, request),
    }
}

/// Un kit tiene sonidos sueltos en las notas de bombo y caja.
fn is_drums(project: &Project, track: &Track) -> bool {
    project.instrument(&track.instrument_id).is_some_and(|i| {
        [KICK, SNARE].iter().all(|p| {
            i.zones
                .iter()
                .any(|z| z.one_shot && z.low == *p && z.high == *p)
        })
    })
}

fn is_bass(track: &Track) -> bool {
    let name = track.name.to_lowercase();
    name.contains("bajo") || name.contains("bass")
}

fn target<'a>(
    project: &'a Project,
    request: &IdeaRequest,
    what: &str,
    fits: impl Fn(&Track) -> bool,
) -> Result<&'a Track> {
    match &request.track_id {
        Some(id) => project.track(id).ok_or(Error::NotFound {
            kind: "pista",
            id: id.clone(),
        }),
        None => project.tracks.iter().find(|t| fits(t)).ok_or_else(|| {
            Error::Invalid(format!(
                "no encuentro una pista de {what}; crea una o indica track_id"
            ))
        }),
    }
}

fn clip(track: &Track, name: &str, start: f64, length: f64, notes: Vec<Note>) -> Vec<Command> {
    vec![Command::AddClip {
        id: None,
        track_id: track.id.clone(),
        name: name.into(),
        start,
        length,
        notes,
    }]
}

fn four_four(project: &Project) -> Result<()> {
    if project.beats_per_bar == 4 {
        Ok(())
    } else {
        invalid("de momento las ideas de batería, acordes y bajo solo funcionan en 4/4")
    }
}

fn drums(project: &Project, request: &IdeaRequest) -> Result<Vec<Idea>> {
    four_four(project)?;
    let track = target(project, request, "batería", |t| is_drums(project, t))?;
    let hits = |pitch: u8, steps: &[f64], velocity: u8| -> Vec<Note> {
        steps
            .iter()
            .map(|s| Note::new(pitch, *s, 0.25, velocity))
            .collect()
    };
    let every = |step: f64| -> Vec<f64> {
        (0..(4.0 / step) as u32)
            .map(|i| f64::from(i) * step)
            .collect()
    };
    let (title, why, kick, snare, hat): (_, _, &[f64], &[f64], Vec<f64>) = match request.style {
        Style::Lofi => (
            "Ritmo lo-fi relajado",
            "El bombo se adelanta un poco al tercer tiempo y los platos van con swing (un pelín tarde), que es lo que da la sensación perezosa.",
            &[0.0, 1.5, 2.5],
            &[1.0, 3.0],
            (0..8)
                .map(|i| f64::from(i) * 0.5 + if i % 2 == 1 { 0.08 } else { 0.0 })
                .collect(),
        ),
        Style::House => (
            "Cuatro por cuatro de house",
            "Un bombo en cada tiempo sostiene el baile. Los platos suenan justo entre bombos y crean el tira y afloja.",
            &[0.0, 1.0, 2.0, 3.0],
            &[1.0, 3.0],
            vec![0.5, 1.5, 2.5, 3.5],
        ),
        Style::Trap => (
            "Ritmo de trap a medio tiempo",
            "La caja cae solo en el tercer tiempo, así que se siente lento aunque los platos corran rápido por encima.",
            &[0.0, 0.75, 2.75],
            &[2.0],
            every(0.25),
        ),
        Style::Pop => (
            "Ritmo pop básico",
            "Bombo en 1 y 3, caja en 2 y 4, platos en corcheas. Es el esqueleto de miles de canciones y un buen punto de partida.",
            &[0.0, 2.0, 2.5],
            &[1.0, 3.0],
            every(0.5),
        ),
    };
    let mut notes = hits(KICK, kick, 110);
    notes.extend(hits(SNARE, snare, 100));
    // Alternar la fuerza de los platos evita que suenen a máquina.
    notes.extend(
        hat.iter()
            .enumerate()
            .map(|(i, s)| Note::new(HAT, *s, 0.25, if i % 2 == 0 { 78 } else { 55 })),
    );
    let mut commands = clip(track, title, request.start, 4.0, notes);
    if let Command::AddClip { id, .. } = &mut commands[0] {
        *id = Some(format!("drums_{}", project.next_id));
    }
    commands.push(Command::DuplicateClip {
        id: format!("drums_{}", project.next_id),
        times: 3,
    });
    Ok(vec![Idea {
        title: title.into(),
        why: why.into(),
        commands,
    }])
}

fn scale(project: &Project) -> [u8; 7] {
    let tonic = project.key.pitch_class().unwrap_or(0);
    let steps = match project.key.mode {
        Mode::Major => [0, 2, 4, 5, 7, 9, 11],
        Mode::Minor => [0, 2, 3, 5, 7, 8, 10],
    };
    steps.map(|s| (tonic + s) % 12)
}

/// Clases de altura del acorde construido sobre un grado de la escala (0 = tónica).
fn chord(scale: &[u8; 7], degree: usize, size: usize) -> Vec<u8> {
    (0..size).map(|i| scale[(degree + i * 2) % 7]).collect()
}

fn chords(project: &Project, request: &IdeaRequest) -> Result<Vec<Idea>> {
    four_four(project)?;
    let track = target(project, request, "acordes", |t| {
        !is_drums(project, t) && !is_bass(t)
    })?;
    let options: [(&str, [usize; 4], &str); 3] = match project.key.mode {
        Mode::Major => [
            (
                "I - V - vi - IV",
                [0, 4, 5, 3],
                "La progresión más usada del pop: sale de casa, sube la tensión, se pone melancólica y prepara la vuelta.",
            ),
            (
                "ii - V - I - vi",
                [1, 4, 0, 5],
                "Viene del jazz. No empieza en casa, así que suena a que ya estaba en marcha.",
            ),
            (
                "I - vi - IV - V",
                [0, 5, 3, 4],
                "Clásica de los años 50. El último acorde pide volver al principio.",
            ),
        ],
        Mode::Minor => [
            (
                "i - VI - III - VII",
                [0, 5, 2, 6],
                "Oscura pero esperanzadora: tras el primer acorde menor, los otros tres son mayores.",
            ),
            (
                "i - iv - VI - VII",
                [0, 3, 5, 6],
                "Se hunde un poco más en lo triste y luego sube paso a paso hacia el principio.",
            ),
            (
                "i - VII - VI - VII",
                [0, 6, 5, 6],
                "Baja y vuelve a subir por acordes vecinos. Muy fácil de tocar y perfecta para un bucle.",
            ),
        ],
    };
    // Las séptimas dan el color suave típico del lo-fi y el house.
    let size = if matches!(request.style, Style::Lofi | Style::House) {
        4
    } else {
        3
    };
    let scale = scale(project);
    Ok(options
        .into_iter()
        .map(|(title, degrees, why)| {
            let notes = degrees.iter().enumerate().flat_map(|(bar, degree)| {
                chord(&scale, *degree, size).into_iter().map(move |pc| {
                    // Todas las notas entre Sol3 y Fa#4: los acordes cambian sin dar saltos.
                    let pitch = 55 + (i32::from(pc) - 55).rem_euclid(12) as u8;
                    Note::new(pitch, bar as f64 * 4.0, 3.9, 80)
                })
            });
            Idea {
                title: title.into(),
                why: why.into(),
                commands: clip(track, title, request.start, 16.0, notes.collect()),
            }
        })
        .collect())
}

/// Nota raíz del acorde de la escala que mejor encaja con lo que suena en un compás.
fn root_of_bar(project: &Project, scale: &[u8; 7], bar_start: f64) -> Option<u8> {
    let mut weight = [0.0; 12];
    for track in project
        .tracks
        .iter()
        .filter(|t| !is_drums(project, t) && !is_bass(t))
    {
        for c in &track.clips {
            for n in &c.notes {
                let start = (c.start + n.start).max(bar_start);
                let end = (c.start + (n.start + n.length).min(c.length)).min(bar_start + 4.0);
                weight[usize::from(n.pitch % 12)] += (end - start).max(0.0);
            }
        }
    }
    if weight.iter().sum::<f64>() == 0.0 {
        return None;
    }
    // La raíz pesa algo más para distinguir, por ejemplo, Am7 de C.
    let score = |degree: usize| -> f64 {
        let c = chord(scale, degree, 4);
        weight[usize::from(c[0])] * 1.1
            + weight[usize::from(c[1])]
            + weight[usize::from(c[2])]
            + weight[usize::from(c[3])] * 0.5
    };
    (0..7)
        .max_by(|a, b| score(*a).total_cmp(&score(*b)))
        .map(|d| scale[d])
}

fn bass(project: &Project, request: &IdeaRequest) -> Result<Vec<Idea>> {
    four_four(project)?;
    let track = target(project, request, "bajo", is_bass)?;
    let scale = scale(project);
    let (title, why, hits): (_, _, &[(f64, f64)]) = match request.style {
        Style::House => (
            "Bajo a contratiempo",
            "Suena entre los bombos en vez de encima, así los dos se oyen claros y el ritmo empuja.",
            &[(0.5, 0.4), (1.5, 0.4), (2.5, 0.4), (3.5, 0.4)],
        ),
        Style::Trap => (
            "Bajo largo",
            "Notas graves y largas que llenan el hueco que deja la caja a medio tiempo.",
            &[(0.0, 2.6), (2.75, 1.2)],
        ),
        Style::Lofi | Style::Pop => (
            "Bajo con las raíces",
            "Toca la nota principal de cada acorde. Es la forma más segura de que la armonía se entienda.",
            &[(0.0, 1.4), (1.5, 0.9), (2.5, 1.4)],
        ),
    };
    let mut notes = vec![];
    let mut last = scale[0];
    let mut found = false;
    for bar in 0..4 {
        let offset = f64::from(bar) * 4.0;
        if let Some(root) = root_of_bar(project, &scale, request.start + offset) {
            last = root;
            found = true;
        }
        let pitch = 28 + (i32::from(last) - 28).rem_euclid(12) as u8;
        notes.extend(
            hits.iter()
                .map(|(s, l)| Note::new(pitch, offset + s, *l, 95)),
        );
    }
    if !found {
        return invalid("no hay acordes en ese tramo; añade acordes antes de pedir un bajo");
    }
    Ok(vec![Idea {
        title: title.into(),
        why: why.into(),
        commands: clip(track, title, request.start, 16.0, notes),
    }])
}

fn next_steps(project: &Project) -> Vec<Idea> {
    let tip = |title: &str, why: &str, commands| Idea {
        title: title.into(),
        why: why.into(),
        commands,
    };
    let has = |fits: &dyn Fn(&Track) -> bool| {
        project
            .tracks
            .iter()
            .any(|t| fits(t) && !t.clips.is_empty())
    };
    let drums = has(&|t| is_drums(project, t));
    let bass = has(&is_bass);
    let chords = has(&|t| !is_drums(project, t) && !is_bass(t));
    let end = project.end();
    let mut tips = vec![];
    if !chords {
        tips.push(tip("Pon unos acordes", "Los acordes marcan la emoción de la canción. Pide ideas de tipo 'chords' y quédate con la que más te guste.", vec![]));
    }
    if !drums {
        tips.push(tip("Añade una batería", "Con un ritmo debajo se nota enseguida si la idea funciona. Pide ideas de tipo 'drums'.", vec![]));
    }
    if chords && !bass {
        tips.push(tip("Añade un bajo", "El bajo une la batería y los acordes. Las ideas de tipo 'bass' siguen los acordes que ya tienes.", vec![]));
    }
    if end > 0.0 && project.loop_region.is_none() {
        let region = Some(LoopRegion { start: 0.0, end });
        tips.push(tip(
            "Trabaja en bucle",
            "Repetir un trozo corto mientras pruebas cambios es la forma más rápida de avanzar.",
            vec![Command::SetLoop { region }],
        ));
    }
    if chords && drums && bass {
        tips.push(tip("Pon una melodía encima", "Activa la grabación y toca con el teclado notas de la escala. Luego usa 'quantize' si alguna se ha ido de tiempo.", vec![]));
        if end <= 32.0 {
            tips.push(tip("Convierte el bucle en canción", "Duplica los clips y quita elementos en algunas partes. Una introducción sin batería hace que su entrada tenga más fuerza.", vec![]));
        }
    }
    tips
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Author, Key, Session};

    fn band() -> Session {
        let zone = |p: u8| {
            format!(
                r#"{{"sample":"samples/a.wav","root":{p},"low":{p},"high":{p},"one_shot":true}}"#
            )
        };
        let json = format!(
            r#"[{{"type":"add_instrument","id":"kit","name":"Kit","zones":[{},{}]}},
                {{"type":"add_instrument","id":"keys","name":"Teclas","zones":[]}},
                {{"type":"add_track","id":"d","name":"Batería","instrument_id":"kit"}},
                {{"type":"add_track","id":"b","name":"Bajo","instrument_id":"keys"}},
                {{"type":"add_track","id":"k","name":"Teclas","instrument_id":"keys"}}]"#,
            zone(36),
            zone(38)
        );
        let mut s = Session::new(Project::new("x")).unwrap();
        run(&mut s, serde_json::from_str(&json).unwrap());
        s
    }

    fn run(s: &mut Session, commands: Vec<Command>) {
        let (next, _) = s.prepare(commands, None).unwrap();
        s.commit(next.into(), Author::Ai, String::new());
    }

    fn ask(kind: IdeaKind, style: Style) -> IdeaRequest {
        IdeaRequest {
            kind,
            style,
            track_id: None,
            start: 0.0,
        }
    }

    #[test]
    fn every_idea_applies_cleanly_and_stays_in_key() {
        for mode in [Mode::Major, Mode::Minor] {
            for style in [Style::Lofi, Style::House, Style::Trap, Style::Pop] {
                let mut s = band();
                let set = crate::ProjectPatch {
                    key: Some(Key {
                        tonic: "F#".into(),
                        mode,
                    }),
                    ..Default::default()
                };
                run(&mut s, vec![Command::UpdateProject { set }]);
                let ideas = suggest(s.project(), &ask(IdeaKind::Chords, style)).unwrap();
                assert_eq!(ideas.len(), 3);
                run(&mut s, ideas[0].commands.clone());
                for kind in [IdeaKind::Drums, IdeaKind::Bass] {
                    for idea in suggest(s.project(), &ask(kind, style)).unwrap() {
                        run(&mut s, idea.commands);
                    }
                }
                let scale = scale(s.project());
                for id in ["b", "k"] {
                    for n in &s.project().track(id).unwrap().clips[0].notes {
                        assert!(scale.contains(&(n.pitch % 12)));
                    }
                }
            }
        }
    }

    #[test]
    fn bass_follows_the_roots_of_the_chords() {
        // La menor: i - VI - III - VII son La, Fa, Do y Sol.
        for style in [Style::Pop, Style::Lofi] {
            let mut s = band();
            let ideas = suggest(s.project(), &ask(IdeaKind::Chords, style)).unwrap();
            run(&mut s, ideas[0].commands.clone());
            let bass = suggest(s.project(), &ask(IdeaKind::Bass, style)).unwrap();
            let Command::AddClip { notes, .. } = &bass[0].commands[0] else {
                panic!()
            };
            let roots: Vec<_> = notes.iter().step_by(3).map(|n| n.pitch % 12).collect();
            assert_eq!(roots, [9, 5, 0, 7], "{style:?}");
        }
    }

    #[test]
    fn bass_without_chords_explains_what_is_missing() {
        let error = suggest(band().project(), &ask(IdeaKind::Bass, Style::Pop)).unwrap_err();
        assert!(error.to_string().contains("acordes"));
    }
}
