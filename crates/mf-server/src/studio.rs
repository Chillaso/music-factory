use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use mf_audio::{Library, Live, Message, Program, RecordedNote, SampleData, SamplerMode};
use mf_core::{Author, Command, HistoryEntry, Idea, IdeaRequest, Note, Project, Session};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// El estudio: la canción abierta, el motor de sonido y todo lo que se puede hacer con ellos.
///
/// La API y el MCP llaman a estos mismos métodos. Si algo se puede hacer desde uno, se puede
/// hacer desde el otro.
pub struct Studio {
    projects: PathBuf,
    live: Live,
    inner: Mutex<Inner>,
    transport: Mutex<Transport>,
    events: broadcast::Sender<Event>,
}

struct Inner {
    slug: String,
    session: Session,
    library: Library,
    live_track: Option<String>,
    metronome: bool,
    /// Pista en la que se está grabando.
    recording: Option<String>,
}

/// Avisos que reciben los clientes por WebSocket.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// La canción ha cambiado o se ha abierto otra: hay que volver a pedir el estado.
    Changed {
        slug: String,
        revision: u64,
    },
    Transport(Transport),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Transport {
    pub playing: bool,
    pub recording: bool,
    pub metronome: bool,
    /// Posición en negras.
    pub beat: f64,
    /// Pico reciente de la mezcla. Por encima de 1 satura.
    pub peak: f32,
    pub voices: u32,
    /// Pulsaciones en directo desde el arranque; sirve para comprobar que el teclado llega.
    pub live_notes: u64,
}

#[derive(Debug, Serialize)]
pub struct State {
    pub slug: String,
    pub revision: u64,
    pub project: Arc<Project>,
    /// Pista que suena y se graba al tocar el teclado MIDI.
    pub live_track_id: Option<String>,
    pub midi_devices: Vec<String>,
    pub audio_output: String,
    pub sample_rate: u32,
    pub transport: Transport,
}

#[derive(Debug, Serialize)]
pub struct Applied {
    pub revision: u64,
    /// Ids creados, en el orden de los comandos.
    pub created: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransportAction {
    Play,
    Stop,
    /// Reproduce y graba lo que se toque en el teclado MIDI. Se guarda como clip al parar.
    Record,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct TransportRequest {
    pub action: Option<TransportAction>,
    /// Mueve la reproducción a esta posición, en negras.
    pub beat: Option<f64>,
    pub metronome: Option<bool>,
    /// Pista que sonará y se grabará al tocar el teclado MIDI.
    pub live_track_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteRequest {
    /// Si se omite, suena la pista preparada para el teclado.
    #[serde(default)]
    pub track_id: Option<String>,
    pub pitch: u8,
    /// De 1 a 127 pulsa la nota; 0 la suelta.
    pub velocity: u8,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SamplerRequest {
    pub name: String,
    /// Samples del proyecto, como `samples/voz.wav`.
    pub files: Vec<String>,
    #[serde(default)]
    pub mode: SamplerMode,
}

#[derive(Debug, Serialize)]
pub struct SamplerCreated {
    pub revision: u64,
    pub instrument_id: String,
    pub track_id: String,
    pub mode: SamplerMode,
    pub pads: usize,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Wav,
    Midi,
}

#[derive(Debug, Serialize)]
pub struct Exported {
    /// Ruta relativa al proyecto; se descarga en `/api/files/<path>`.
    pub path: String,
    pub absolute_path: PathBuf,
    pub peak: Option<f32>,
}

impl Studio {
    /// Abre la última canción usada o crea la primera.
    pub fn open(projects: PathBuf, live: Live) -> Result<Self> {
        std::fs::create_dir_all(&projects)
            .with_context(|| format!("no puedo crear {}", projects.display()))?;
        let slug = match list(&projects)?.into_iter().next() {
            Some(slug) => slug,
            None => create(&projects, "Mi primera canción")?,
        };
        let mut inner = load(&projects, slug)?;
        let project = inner.session.project().clone();
        let program = build(
            &mut inner.library,
            &project,
            live.output.rate,
            inner.live_track.as_deref(),
        )?;
        let studio = Self {
            projects,
            live,
            inner: Mutex::new(inner),
            transport: Mutex::default(),
            events: broadcast::channel(256).0,
        };
        studio.send_program(program)?;
        Ok(studio)
    }

    /// Publica la posición 30 veces por segundo y libera la memoria que devuelve el motor.
    pub fn spawn_ticker(self: &Arc<Self>) {
        let studio: Weak<Self> = Arc::downgrade(self);
        thread::spawn(move || {
            while let Some(studio) = studio.upgrade() {
                studio.tick();
                drop(studio);
                thread::sleep(Duration::from_millis(33));
            }
        });
    }

    fn tick(&self) {
        let shared = &self.live.shared;
        shared.collect();
        let (metronome, recording) = {
            let inner = self.lock();
            (inner.metronome, inner.recording.is_some())
        };
        let now = Transport {
            playing: shared.playing(),
            recording,
            metronome,
            beat: shared.beat(),
            peak: shared.take_peak(),
            voices: shared.voices(),
            live_notes: shared.live_notes(),
        };
        let mut last = self.transport.lock().expect("transporte");
        if *last != now {
            *last = now.clone();
            drop(last);
            let _ = self.events.send(Event::Transport(now));
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn state(&self) -> State {
        let inner = self.lock();
        State {
            slug: inner.slug.clone(),
            revision: inner.session.revision(),
            project: inner.session.project().clone(),
            live_track_id: inner.live_track.clone(),
            midi_devices: self.live.midi_devices(),
            audio_output: self.live.output.device.clone(),
            sample_rate: self.live.output.rate,
            transport: self.transport.lock().expect("transporte").clone(),
        }
    }

    pub fn history(&self) -> Vec<HistoryEntry> {
        self.lock().session.log().to_vec()
    }

    // --- Proyectos ---

    pub fn list_projects(&self) -> Result<Vec<String>> {
        list(&self.projects)
    }

    pub fn create_project(&self, name: &str) -> Result<String> {
        let slug = create(&self.projects, name)?;
        self.open_project(&slug)?;
        Ok(slug)
    }

    pub fn open_project(&self, slug: &str) -> Result<()> {
        if !list(&self.projects)?.iter().any(|s| s == slug) {
            return Err(mf_core::Error::NotFound {
                kind: "canción",
                id: slug.into(),
            }
            .into());
        }
        let mut next = load(&self.projects, slug.into())?;
        let program = {
            let project = next.session.project().clone();
            build(
                &mut next.library,
                &project,
                self.live.output.rate,
                next.live_track.as_deref(),
            )?
        };
        let mut inner = self.lock();
        if inner.recording.is_some() {
            bail!("para la grabación antes de cambiar de canción");
        }
        next.metronome = inner.metronome;
        self.send(Message::Stop)?;
        self.send_program(program)?;
        self.send(Message::Seek(0.0))?;
        *inner = next;
        self.announce(&inner);
        Ok(())
    }

    // --- Edición ---

    pub fn apply(
        &self,
        commands: Vec<Command>,
        author: Author,
        message: Option<String>,
        base_revision: Option<u64>,
    ) -> Result<Applied> {
        self.apply_locked(&mut self.lock(), commands, author, message, base_revision)
    }

    fn apply_locked(
        &self,
        inner: &mut Inner,
        commands: Vec<Command>,
        author: Author,
        message: Option<String>,
        base_revision: Option<u64>,
    ) -> Result<Applied> {
        let count = commands.len();
        let (next, created) = inner.session.prepare(commands, base_revision)?;
        let next = Arc::new(next);
        // Primero se comprueba que suena y que se puede guardar; solo entonces cambia algo.
        let program = self.build_program(inner, &next)?;
        self.save(inner, &next)?;
        let message = message.unwrap_or_else(|| {
            if count == 1 {
                "1 cambio".into()
            } else {
                format!("{count} cambios")
            }
        });
        inner.session.commit(next, author, message);
        self.send_program(program)?;
        self.announce(inner);
        Ok(Applied {
            revision: inner.session.revision(),
            created,
        })
    }

    pub fn undo(&self, author: Author) -> Result<u64> {
        self.travel(author, "deshacer", Session::peek_undo, Session::undo)
    }

    pub fn redo(&self, author: Author) -> Result<u64> {
        self.travel(author, "rehacer", Session::peek_redo, Session::redo)
    }

    fn travel(
        &self,
        author: Author,
        what: &str,
        peek: fn(&Session) -> Option<&Arc<Project>>,
        go: fn(&mut Session, Author),
    ) -> Result<u64> {
        let mut inner = self.lock();
        let Some(target) = peek(&inner.session).cloned() else {
            bail!("no hay nada que {what}")
        };
        let program = self.build_program(&mut inner, &target)?;
        self.save(&inner, &target)?;
        go(&mut inner.session, author);
        self.send_program(program)?;
        self.announce(&inner);
        Ok(inner.session.revision())
    }

    pub fn ideas(&self, request: &IdeaRequest) -> Result<Vec<Idea>> {
        Ok(mf_core::suggest(self.lock().session.project(), request)?)
    }

    // --- Samples ---

    /// Guarda un audio en el proyecto y devuelve su ruta `samples/...`.
    pub fn import_sample(&self, file_name: &str, bytes: Vec<u8>) -> Result<String> {
        let path = Path::new(file_name);
        let stem = slugify(path.file_stem().and_then(|s| s.to_str()).unwrap_or(""));
        let extension = slugify(path.extension().and_then(|e| e.to_str()).unwrap_or(""));
        if stem.is_empty() || extension.is_empty() {
            bail!("'{file_name}' necesita nombre y extensión, por ejemplo voz.wav");
        }
        // Decodificar aquí evita guardar archivos que luego no sonarían.
        SampleData::decode(bytes.clone(), &extension)
            .with_context(|| format!("no puedo usar '{file_name}'"))?;
        let folder = self.folder(&self.lock()).join("samples");
        std::fs::create_dir_all(&folder)?;
        for n in 1.. {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!("-{n}")
            };
            let name = format!("{stem}{suffix}.{extension}");
            let target = folder.join(&name);
            if !target.exists() {
                std::fs::write(&target, bytes)?;
            } else if std::fs::read(&target)? != bytes {
                continue;
            }
            return Ok(format!("samples/{name}"));
        }
        unreachable!("siempre queda un nombre libre")
    }

    /// Crea instrumento y pista a partir de samples, y la deja lista para tocar.
    pub fn create_sampler(
        &self,
        request: SamplerRequest,
        author: Author,
    ) -> Result<SamplerCreated> {
        let mut inner = self.lock();
        let number = inner.session.project().next_id;
        let (instrument_id, track_id) = (format!("ins_{number}"), format!("trk_{}", number + 1));
        let mut samples = vec![];
        for file in &request.files {
            check_sample_path(file)?;
            samples.push((file.clone(), inner.library.get(file)?));
        }
        let files: Vec<_> = samples
            .iter()
            .map(|(p, s)| (p.clone(), s.as_ref()))
            .collect();
        let (instrument, mode) = mf_audio::build_sampler(
            &request.name,
            Some(instrument_id.clone()),
            &files,
            request.mode,
        )?;
        let Command::AddInstrument { zones, .. } = &instrument else {
            unreachable!()
        };
        let pads = zones.len();
        let track = Command::AddTrack {
            id: Some(track_id.clone()),
            name: request.name.clone(),
            instrument_id: instrument_id.clone(),
            volume_db: -6.0,
            pan: 0.0,
        };
        let previous = inner.live_track.replace(track_id.clone());
        let message = Some(format!("Sampler '{}'", request.name));
        match self.apply_locked(&mut inner, vec![instrument, track], author, message, None) {
            Ok(applied) => Ok(SamplerCreated {
                revision: applied.revision,
                instrument_id,
                track_id,
                mode,
                pads,
            }),
            Err(e) => {
                inner.live_track = previous;
                Err(e)
            }
        }
    }

    // --- Sonido ---

    pub fn transport(&self, request: TransportRequest, author: Author) -> Result<Option<Applied>> {
        let mut inner = self.lock();
        if let Some(id) = request.live_track_id {
            if inner.session.project().track(&id).is_none() {
                return Err(mf_core::Error::NotFound { kind: "pista", id }.into());
            }
            if inner.recording.is_some() {
                bail!("para la grabación antes de cambiar de pista");
            }
            inner.live_track = Some(id);
            let project = inner.session.project().clone();
            let program = self.build_program(&mut inner, &project)?;
            self.send_program(program)?;
            self.announce(&inner);
        }
        if let Some(on) = request.metronome {
            inner.metronome = on;
            self.send(Message::Metronome(on))?;
        }
        if let Some(beat) = request.beat {
            if !(0.0..=mf_core::MAX_BEATS).contains(&beat) {
                bail!("beat fuera de rango");
            }
            self.send(Message::Seek(beat))?;
        }
        match request.action {
            Some(TransportAction::Play) => self.send(Message::Play)?,
            Some(TransportAction::Record) => {
                let track = inner.live_track.clone();
                let track = track.filter(|id| inner.session.project().track(id).is_some());
                let track = track.context("elige antes la pista a grabar con live_track_id")?;
                while self.live.shared.recorded.pop().is_some() {}
                self.send(Message::Record(true))?;
                self.send(Message::Play)?;
                inner.recording = Some(track);
            }
            Some(TransportAction::Stop) => {
                self.send(Message::Stop)?;
                if let Some(track) = inner.recording.take() {
                    return self.finish_recording(&mut inner, track, author);
                }
            }
            None => {}
        }
        Ok(None)
    }

    fn finish_recording(
        &self,
        inner: &mut Inner,
        track_id: String,
        author: Author,
    ) -> Result<Option<Applied>> {
        let shared = &self.live.shared;
        // El motor atiende el Stop en su siguiente bloque, unos milisegundos después.
        for _ in 0..100 {
            if !shared.playing() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let recorded: Vec<_> = std::iter::from_fn(|| shared.recorded.pop()).collect();
        let bar = f64::from(inner.session.project().beats_per_bar);
        let loop_end = inner.session.project().loop_region.map(|l| l.end);
        let Some((start, length, notes)) = take_to_clip(&recorded, shared.beat(), bar, loop_end)
        else {
            return Ok(None);
        };
        let name = "Grabación".into();
        let clip = Command::AddClip {
            id: None,
            track_id,
            name,
            start,
            length,
            notes,
        };
        self.apply_locked(
            inner,
            vec![clip],
            author,
            Some("Grabación MIDI".into()),
            None,
        )
        .map(Some)
    }

    pub fn play_note(&self, request: NoteRequest) -> Result<()> {
        if request.pitch > 127 || request.velocity > 127 {
            bail!("pitch y velocity van de 0 a 127");
        }
        let track = match request.track_id {
            None => None,
            Some(id) => {
                let inner = self.lock();
                let index = inner
                    .session
                    .project()
                    .tracks
                    .iter()
                    .position(|t| t.id == id);
                Some(index.ok_or(mf_core::Error::NotFound { kind: "pista", id })? as u16)
            }
        };
        self.send(Message::Note {
            track,
            pitch: request.pitch,
            velocity: request.velocity,
        })
    }

    // --- Archivos ---

    pub fn export(&self, format: ExportFormat) -> Result<Exported> {
        let (project, slug, folder, program) = {
            let mut inner = self.lock();
            let project = inner.session.project().clone();
            let program = match format {
                ExportFormat::Wav => Some(self.build_program(&mut inner, &project)?),
                ExportFormat::Midi => None,
            };
            let folder = self.folder(&inner);
            (project, inner.slug.clone(), folder, program)
        };
        std::fs::create_dir_all(folder.join("exports"))?;
        // Nunca se pisa una exportación anterior.
        let file = |extension: &str| {
            (1..)
                .map(|n| format!("exports/{slug}-{n}.{extension}"))
                .find(|path| !folder.join(path).exists())
                .expect("siempre queda un nombre libre")
        };
        let (path, peak) = match program {
            Some(program) => {
                let rendered = mf_audio::render(program)?;
                let path = file("wav");
                mf_audio::write_wav(&folder.join(&path), &rendered.audio)?;
                (path, Some(rendered.peak))
            }
            None => {
                let path = file("mid");
                std::fs::write(folder.join(&path), mf_audio::to_midi(&project)?)?;
                (path, None)
            }
        };
        Ok(Exported {
            absolute_path: folder.join(&path),
            path,
            peak,
        })
    }

    /// Lee un archivo de `samples/` o `exports/` del proyecto abierto.
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        let missing = || mf_core::Error::NotFound {
            kind: "archivo",
            id: path.into(),
        };
        let (folder, name) = path.split_once('/').ok_or_else(missing)?;
        if !["samples", "exports"].contains(&folder) || !is_plain_name(name) {
            return Err(missing().into());
        }
        let full = self.folder(&self.lock()).join(folder).join(name);
        std::fs::read(full).map_err(|_| missing().into())
    }

    // --- Interno ---

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("el estudio ha fallado antes")
    }

    fn folder(&self, inner: &Inner) -> PathBuf {
        self.projects.join(&inner.slug)
    }

    fn build_program(&self, inner: &mut Inner, project: &Project) -> Result<Program> {
        let live_track = inner.live_track.clone();
        build(
            &mut inner.library,
            project,
            self.live.output.rate,
            live_track.as_deref(),
        )
    }

    fn save(&self, inner: &Inner, project: &Project) -> Result<()> {
        save(&self.folder(inner), project)
    }

    fn send(&self, message: Message) -> Result<()> {
        let sent = self.live.shared.inbox.push(message);
        sent.map_err(|_| anyhow::anyhow!("el motor de audio no responde"))
    }

    fn send_program(&self, program: Program) -> Result<()> {
        self.send(Message::Program(Arc::new(program)))
    }

    fn announce(&self, inner: &Inner) {
        let revision = inner.session.revision();
        let _ = self.events.send(Event::Changed {
            slug: inner.slug.clone(),
            revision,
        });
    }
}

fn build(
    library: &mut Library,
    project: &Project,
    rate: u32,
    live: Option<&str>,
) -> Result<Program> {
    Program::build(project, library, rate, live)
}

/// Canciones de la carpeta, la más reciente primero.
fn list(projects: &Path) -> Result<Vec<String>> {
    let mut found = vec![];
    for entry in std::fs::read_dir(projects)? {
        let entry = entry?;
        if let Ok(meta) = entry.path().join("project.json").metadata() {
            found.push((
                meta.modified()?,
                entry.file_name().to_string_lossy().into_owned(),
            ));
        }
    }
    found.sort_by(|a, b| b.cmp(a));
    Ok(found.into_iter().map(|(_, slug)| slug).collect())
}

/// Crea una canción con los sonidos de partida.
fn create(projects: &Path, name: &str) -> Result<String> {
    let base = slugify(name);
    if base.is_empty() {
        bail!("el nombre necesita alguna letra o número");
    }
    let mut slug = base.clone();
    for n in 2.. {
        // `create_dir` falla si ya existe, así que nunca se pisa otra canción.
        match std::fs::create_dir(projects.join(&slug)) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => slug = format!("{base}-{n}"),
            Err(e) => return Err(e.into()),
        }
    }
    let folder = projects.join(&slug);
    let session = Session::new(Project::new(name))?;
    let (project, _) = session.prepare(mf_audio::starter_kit(&folder)?, None)?;
    save(&folder, &project)?;
    Ok(slug)
}

fn load(projects: &Path, slug: String) -> Result<Inner> {
    let folder = projects.join(&slug);
    let path = folder.join("project.json");
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("no puedo leer {}", path.display()))?;
    let project: Project =
        serde_json::from_str(&text).with_context(|| format!("{} está dañado", path.display()))?;
    // El teclado empieza en la última pista, que en una canción nueva son las teclas.
    let live_track = project.tracks.last().map(|t| t.id.clone());
    let session = Session::new(project)?;
    let library = Library::new(folder);
    Ok(Inner {
        slug,
        session,
        library,
        live_track,
        metronome: false,
        recording: None,
    })
}

/// Escribe en un archivo aparte y lo renombra: un corte de luz no deja la canción a medias.
fn save(folder: &Path, project: &Project) -> Result<()> {
    let temporary = folder.join("project.json.tmp");
    std::fs::write(&temporary, serde_json::to_string_pretty(project)?)
        .and_then(|()| std::fs::rename(&temporary, folder.join("project.json")))
        .with_context(|| format!("no puedo guardar en {}", folder.display()))
}

fn slugify(name: &str) -> String {
    let lower = name.to_lowercase();
    let plain = lower.chars().map(|c| match c {
        'á' | 'à' => 'a',
        'é' | 'è' => 'e',
        'í' => 'i',
        'ó' | 'ò' => 'o',
        'ú' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c if c.is_ascii_alphanumeric() => c,
        _ => '-',
    });
    let joined: String = plain.collect();
    let parts: Vec<&str> = joined.split('-').filter(|p| !p.is_empty()).collect();
    parts.join("-").chars().take(60).collect()
}

fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':'])
}

fn check_sample_path(path: &str) -> Result<()> {
    if path.strip_prefix("samples/").is_some_and(is_plain_name) {
        Ok(())
    } else {
        bail!("'{path}' no es un sample del proyecto; impórtalo antes")
    }
}

/// Convierte lo tocado en un clip que empieza y acaba en compases enteros.
fn take_to_clip(
    recorded: &[RecordedNote],
    stopped_at: f64,
    bar: f64,
    loop_end: Option<f64>,
) -> Option<(f64, f64, Vec<Note>)> {
    let mut held: Vec<RecordedNote> = vec![];
    let mut played: Vec<(RecordedNote, f64)> = vec![];
    for event in recorded {
        let previous = held.iter().position(|h| h.pitch == event.pitch);
        if let Some(on) = previous.map(|i| held.remove(i)) {
            // Si el bucle ha dado la vuelta con la tecla pulsada, la nota llega hasta su final.
            let end = if event.beat > on.beat {
                event.beat
            } else {
                loop_end.unwrap_or(on.beat)
            };
            played.push((on, end));
        }
        if event.velocity > 0 {
            held.push(*event);
        }
    }
    played.extend(held.into_iter().map(|on| (on, stopped_at)));
    let first = played.iter().map(|(on, _)| on.beat).reduce(f64::min)?;
    let start = (first / bar).floor() * bar;
    let notes = played.iter().map(|(on, end)| {
        Note::new(
            on.pitch,
            on.beat - start,
            (end - on.beat).max(0.05),
            on.velocity,
        )
    });
    let last = played
        .iter()
        .map(|(on, end)| end.max(on.beat + 0.05))
        .fold(0.0, f64::max);
    let length = ((last - start) / bar).ceil().max(1.0) * bar;
    Some((start, length, notes.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(beat: f64, pitch: u8, velocity: u8) -> RecordedNote {
        RecordedNote {
            beat,
            pitch,
            velocity,
        }
    }

    #[test]
    fn a_take_becomes_a_clip_aligned_to_bars() {
        let take = [event(5.0, 60, 90), event(5.5, 64, 80), event(6.0, 60, 0)];
        let (start, length, notes) = take_to_clip(&take, 9.0, 4.0, None).unwrap();
        assert_eq!((start, length), (4.0, 8.0));
        assert_eq!((notes[0].start, notes[0].length), (1.0, 1.0));
        assert_eq!(
            (notes[1].start, notes[1].length),
            (1.5, 3.5),
            "seguía pulsada al parar"
        );
        assert!(take_to_clip(&[], 9.0, 4.0, None).is_none());
        assert!(take_to_clip(&[event(1.0, 60, 0)], 9.0, 4.0, None).is_none());
    }

    #[test]
    fn a_note_held_across_the_loop_ends_at_the_loop() {
        let take = [event(3.5, 60, 90), event(0.5, 60, 0)];
        let (_, _, notes) = take_to_clip(&take, 1.0, 4.0, Some(4.0)).unwrap();
        assert_eq!((notes[0].start, notes[0].length), (3.5, 0.5));
    }

    #[test]
    fn slugs_are_safe_folder_names() {
        assert_eq!(slugify("Mi primera canción"), "mi-primera-cancion");
        assert_eq!(slugify("../../etc"), "etc");
        assert_eq!(slugify("¿?"), "");
    }
}
