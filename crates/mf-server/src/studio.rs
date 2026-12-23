use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use mf_audio::{
    Control, KNOBS, Library, Live, Message, Outputs, Program, RecordedNote, SampleData, SamplerMode,
};
use mf_core::{Author, Command, HistoryEntry, Idea, IdeaRequest, Note, Project, Session};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::knobs::{DEFAULT_KNOBS, KnobTarget, Knobs};
use crate::library::{self, slugify, write_json};

const SETTINGS_FILE: &str = "ajustes.json";

/// El estudio: la canción abierta, el motor de sonido y todo lo que se puede hacer con ellos.
///
/// La API y el MCP llaman a estos mismos métodos. Si algo se puede hacer desde uno, se puede
/// hacer desde el otro.
pub struct Studio {
    /// Carpeta de arranque. Aquí viven los ajustes aunque las canciones se guarden en otra.
    pub(crate) home: PathBuf,
    /// `true` si la carpeta viene de `--projects`: manda sobre la elegida en la web al arrancar.
    pub(crate) fixed: bool,
    pub(crate) live: Live,
    /// Una operación con carpetas cada vez. Se toma siempre antes que `inner`.
    pub(crate) files: Mutex<()>,
    pub(crate) inner: Mutex<Inner>,
    transport: Mutex<Transport>,
    /// Preferencias del equipo, iguales para todas las canciones.
    pub(crate) settings: Mutex<Settings>,
    pub(crate) events: broadcast::Sender<Event>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    knobs: [KnobTarget; KNOBS],
    full_velocity: bool,
    /// Salida de sonido elegida. Sin ella se usa la del sistema.
    output: Option<ChosenOutput>,
    /// Carpeta de canciones elegida. Sin ella se usa la de arranque.
    pub(crate) folder: Option<PathBuf>,
    /// Carpetas usadas antes, la última primero.
    pub(crate) recent_folders: Vec<PathBuf>,
    /// Canción abierta la última vez.
    pub(crate) last_song: Option<String>,
}

/// El nombre se guarda para poder decir cuál falta cuando está desenchufada.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChosenOutput {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct OutputState {
    #[serde(flatten)]
    outputs: Outputs,
    chosen: Option<ChosenOutput>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            knobs: DEFAULT_KNOBS,
            full_velocity: true,
            output: None,
            folder: None,
            recent_folders: vec![],
            last_song: None,
        }
    }
}

pub(crate) struct Inner {
    /// Carpeta de canciones. Cambia a la vez que la canción abierta.
    pub(crate) root: PathBuf,
    pub(crate) slug: String,
    pub(crate) session: Session,
    library: Library,
    live_track: Option<String>,
    /// Última pista de pads elegida. Puede haber dejado de servir: usa [`Inner::pads`].
    pad_track: Option<String>,
    knobs: Knobs,
    pub(crate) metronome: bool,
    /// Pista en la que se está grabando.
    pub(crate) recording: Option<String>,
}

impl Inner {
    pub(crate) fn load(root: &Path, slug: &str) -> Result<Self> {
        let folder = root.join(slug);
        let project = library::load(&folder)?;
        // El teclado empieza en la última pista, que en una canción nueva son las teclas.
        let live_track = project.tracks.last().map(|t| t.id.clone());
        Ok(Self {
            root: root.into(),
            slug: slug.into(),
            session: Session::new(project)?,
            library: Library::new(folder),
            live_track,
            pad_track: None,
            knobs: Knobs::default(),
            metronome: false,
            recording: None,
        })
    }

    pub(crate) fn folder(&self) -> PathBuf {
        self.root.join(&self.slug)
    }

    pub(crate) fn program(&mut self, project: &Project, rate: u32) -> Result<Program> {
        let pads = self.pads(project);
        let live = self.live_track.as_deref();
        Program::build(project, &mut self.library, rate, live, pads.as_deref())
    }

    /// Pista que tocan los pads: la última elegida o, si no, la primera que tenga pads.
    fn pads(&self, project: &Project) -> Option<String> {
        let has_pads = |id: &str| {
            let track = project.track(id)?;
            let instrument = project.instrument(&track.instrument_id)?;
            (!instrument.pads().is_empty()).then(|| id.to_owned())
        };
        let chosen = self.pad_track.as_deref().and_then(has_pads);
        chosen.or_else(|| project.tracks.iter().find_map(|t| has_pads(&t.id)))
    }

    /// Elegir una pista de pads la deja también lista para los pads del controlador.
    fn choose_live(&mut self, project: &Project, id: String) {
        let before = self.pad_track.replace(id.clone());
        if self.pads(project).as_ref() != Some(&id) {
            self.pad_track = before;
        }
        self.live_track = Some(id);
    }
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
    /// Ha cambiado la lista de canciones, la papelera o la carpeta.
    Library,
    Transport(Transport),
    /// Se ha tocado algo en el controlador. Sirve para iluminarlo en pantalla.
    Key {
        pitch: u8,
        velocity: u8,
    },
    Pad {
        index: u8,
        velocity: u8,
    },
    Knob {
        index: u8,
        /// Valor nuevo del ajuste, en sus unidades. `null` si la rueda no mueve nada.
        value: Option<f64>,
    },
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
    /// Carpeta de la canción en el disco. Todo lo que se aplica queda guardado ahí al momento.
    pub folder: PathBuf,
    pub revision: u64,
    pub project: Arc<Project>,
    /// Pista que suena y se graba al tocar el teclado MIDI.
    pub live_track_id: Option<String>,
    /// Pista que suena al tocar los pads del controlador.
    pub pad_track_id: Option<String>,
    pub midi_devices: Vec<String>,
    /// Programa que tiene puesto el controlador, si sabe decirlo.
    pub controller_program: Option<String>,
    /// Qué mueve cada rueda, de la 1 a la 8.
    pub knobs: [KnobTarget; KNOBS],
    /// Teclas y pads suenan siempre al máximo. Si es `false`, según la fuerza.
    pub full_velocity: bool,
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

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ControllerRequest {
    /// Qué mueve cada una de las 8 ruedas.
    pub knobs: Option<[KnobTarget; KNOBS]>,
    /// Pista que tocan los pads. Cada pad toca un sonido, en orden de nota.
    pub pad_track_id: Option<String>,
    /// `true`: teclas y pads suenan y se graban siempre a la fuerza máxima. `false`: según lo
    /// fuerte que se toquen.
    pub full_velocity: Option<bool>,
    /// Vuelve a leer el programa del controlador, por si se ha cambiado en él.
    pub reload: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputRequest {
    /// Salida elegida. `null` sigue a la del sistema; si se omite, solo se prueba el sonido.
    #[serde(default, deserialize_with = "present")]
    pub id: Option<Option<String>>,
}

/// Distingue un campo con `null` de uno que no está.
fn present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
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
    ///
    /// `home` es la carpeta de arranque. Con `fixed` también es la de canciones, se haya elegido la
    /// que se haya elegido antes.
    pub fn open(home: PathBuf, fixed: bool, live: Live) -> Result<Self> {
        let home = std::path::absolute(home)?;
        std::fs::create_dir_all(&home)
            .with_context(|| format!("no puedo crear {}", home.display()))?;
        let settings = read_settings(&home.join(SETTINGS_FILE));
        let chosen = settings.folder.clone().filter(|_| !fixed);
        // Si falta, puede ser un disco sin enchufar: no se crea, para no dar por perdido lo que hay.
        let root = chosen.filter(|f| f.is_dir()).unwrap_or(home.clone());
        let mut inner = crate::projects::first_song(&root, settings.last_song.as_deref())?;
        let project = inner.session.project().clone();
        let program = inner.program(&project, live.output.rate)?;
        if live.audio
            && let Some(output) = settings.output.clone()
        {
            thread::spawn(move || restore_output(&output));
        }
        live.shared
            .full_velocity
            .store(settings.full_velocity, Relaxed);
        let studio = Self {
            home,
            fixed,
            live,
            files: Mutex::default(),
            inner: Mutex::new(inner),
            transport: Mutex::default(),
            settings: Mutex::new(settings),
            events: broadcast::channel(256).0,
        };
        studio.send_program(program)?;
        studio.remember_song(&studio.lock().slug);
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
        self.read_controller();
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

    /// Avisa a la pantalla de lo que se toca y convierte los giros en ajustes de la canción.
    fn read_controller(&self) {
        let controls = &self.live.shared.controls;
        let mut inner = self.lock();
        let mut turned = false;
        // Con límite, para que un controlador averiado no retenga el estudio.
        for control in std::iter::from_fn(|| controls.pop()).take(1024) {
            let event = match control {
                Control::Key { pitch, velocity } => Event::Key { pitch, velocity },
                Control::Pad { index, velocity } => Event::Pad { index, velocity },
                Control::Knob { index, value } => {
                    let project = inner.session.project().clone();
                    let (live, pads) = (inner.live_track.clone(), inner.pads(&project));
                    let slot = usize::from(index);
                    let target = self.settings.lock().expect("ajustes").knobs[slot];
                    let (live, pads) = (live.as_deref(), pads.as_deref());
                    let value = inner.knobs.turn(slot, value, target, &project, live, pads);
                    turned |= value.is_some();
                    Event::Knob { index, value }
                }
            };
            let _ = self.events.send(event);
        }
        for (command, message) in inner.knobs.finished(Instant::now()) {
            // Falla si han borrado la pista a mitad del giro; entonces no hay nada que guardar.
            let done = self.apply_locked(
                &mut inner,
                vec![command],
                Author::Human,
                Some(message),
                None,
            );
            if let Err(e) = done {
                eprintln!("rueda: {e:#}");
            }
            turned = true;
        }
        if turned && let Err(e) = self.preview_knobs(&mut inner) {
            eprintln!("rueda: {e:#}");
        }
    }

    /// Hace sonar los giros en marcha sin guardarlos.
    fn preview_knobs(&self, inner: &mut Inner) -> Result<()> {
        let commands = inner.knobs.preview();
        if commands.is_empty() {
            return Ok(());
        }
        let (project, _) = inner.session.prepare(commands, None)?;
        let program = self.build_program(inner, &project)?;
        self.send_program(program)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn state(&self) -> State {
        let inner = self.lock();
        let devices = self.live.midi_devices();
        State {
            slug: inner.slug.clone(),
            folder: inner.folder(),
            revision: inner.session.revision(),
            project: inner.session.project().clone(),
            live_track_id: inner.live_track.clone(),
            pad_track_id: inner.pads(inner.session.project()),
            controller_program: devices.iter().find_map(|d| d.layout.program.clone()),
            midi_devices: devices.into_iter().map(|d| d.name).collect(),
            knobs: self.settings.lock().expect("ajustes").knobs,
            full_velocity: self.live.shared.full_velocity.load(Relaxed),
            audio_output: self.live.output.device.clone(),
            sample_rate: self.live.output.rate,
            transport: self.transport.lock().expect("transporte").clone(),
        }
    }

    pub fn history(&self) -> Vec<HistoryEntry> {
        self.lock().session.log().to_vec()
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

    pub(crate) fn apply_locked(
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
        // Con el estudio retenido, la canción no puede irse a la papelera a mitad.
        let inner = self.lock();
        let folder = inner.folder().join("samples");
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
        let previous = (inner.live_track.clone(), inner.pad_track.clone());
        inner.live_track = Some(track_id.clone());
        if zones.iter().all(|z| z.low == z.high) {
            inner.pad_track = Some(track_id.clone());
        }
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
                (inner.live_track, inner.pad_track) = previous;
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
            let project = inner.session.project().clone();
            inner.choose_live(&project, id);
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

    pub fn set_controller(&self, request: ControllerRequest) -> Result<()> {
        let mut inner = self.lock();
        if let Some(id) = request.pad_track_id {
            let project = inner.session.project().clone();
            if project.track(&id).is_none() {
                return Err(mf_core::Error::NotFound { kind: "pista", id }.into());
            }
            if inner.recording.is_some() {
                bail!("para la grabación antes de cambiar de pista");
            }
            let before = inner.pad_track.replace(id.clone());
            if inner.pads(&project).as_ref() != Some(&id) {
                inner.pad_track = before;
                bail!("esa pista es de teclas; los pads necesitan un sonido por nota");
            }
            let program = self.build_program(&mut inner, &project)?;
            self.send_program(program)?;
        }
        if let Some(knobs) = request.knobs {
            self.change_settings(|s| s.knobs = knobs)?;
        }
        if let Some(full) = request.full_velocity {
            self.change_settings(|s| s.full_velocity = full)?;
            self.live.shared.full_velocity.store(full, Relaxed);
        }
        if request.reload {
            self.live.reload_midi();
        }
        self.announce(&inner);
        Ok(())
    }

    pub(crate) fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<()> {
        let mut settings = self.settings.lock().expect("ajustes");
        let mut next = settings.clone();
        change(&mut next);
        write_json(&self.home.join(SETTINGS_FILE), &next)?;
        *settings = next;
        Ok(())
    }

    pub fn outputs(&self) -> OutputState {
        OutputState {
            outputs: if self.live.audio {
                mf_audio::outputs()
            } else {
                Outputs::default()
            },
            chosen: self.settings.lock().expect("ajustes").output.clone(),
        }
    }

    /// Cambia por dónde suena este programa y toca tres notas para comprobarlo.
    pub fn set_output(&self, request: OutputRequest) -> Result<()> {
        if let Some(id) = request.id {
            let available = self.outputs();
            let output = match id {
                Some(id) => {
                    let found = available.outputs.list.into_iter().find(|o| o.id == id);
                    let found = found.context("esa salida ya no está disponible")?;
                    Some(ChosenOutput {
                        id,
                        name: found.name,
                    })
                }
                None => None,
            };
            mf_audio::choose_output(output.as_ref().map(|o| o.id.as_str()))?;
            self.change_settings(|s| s.output = output)?;
            // El sistema tarda un instante en mover el sonido.
            thread::sleep(Duration::from_millis(200));
        }
        self.send(Message::Test)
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
        let project = inner.session.project().clone();
        let pad_track = inner.pads(&project).unwrap_or_else(|| track_id.clone());
        // Lo tocado con teclas y con pads va cada uno a su pista, o junto si es la misma.
        let mut takes = vec![(track_id, vec![])];
        if pad_track != takes[0].0 {
            takes.push((pad_track, vec![]));
        }
        for note in recorded {
            let slot = if note.pad { takes.len() - 1 } else { 0 };
            takes[slot].1.push(note);
        }
        let commands: Vec<Command> = takes
            .into_iter()
            .filter_map(|(track_id, notes)| {
                let (start, length, notes) = take_to_clip(&notes, shared.beat(), bar, loop_end)?;
                Some(Command::AddClip {
                    id: None,
                    track_id,
                    name: "Grabación".into(),
                    start,
                    length,
                    notes,
                })
            })
            .collect();
        if commands.is_empty() {
            return Ok(None);
        }
        self.apply_locked(inner, commands, author, Some("Grabación MIDI".into()), None)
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
        let (project, folder, program) = {
            let mut inner = self.lock();
            let project = inner.session.project().clone();
            let program = match format {
                ExportFormat::Wav => Some(self.build_program(&mut inner, &project)?),
                ExportFormat::Midi => None,
            };
            (project, inner.folder(), program)
        };
        // Con el nombre actual, que es el que la persona buscará en otro programa.
        let name = library::folder_name(&project.name);
        std::fs::create_dir_all(folder.join("exports"))?;
        // Nunca se pisa una exportación anterior.
        let file = |extension: &str| {
            (1..)
                .map(|n| format!("exports/{name}-{n}.{extension}"))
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
        let full = self.lock().folder().join(folder).join(name);
        std::fs::read(full).map_err(|_| missing().into())
    }

    // --- Interno ---

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("el estudio ha fallado antes")
    }

    fn build_program(&self, inner: &mut Inner, project: &Project) -> Result<Program> {
        inner.program(project, self.live.output.rate)
    }

    fn save(&self, inner: &Inner, project: &Project) -> Result<()> {
        library::save(&inner.folder(), project)
    }

    pub(crate) fn send(&self, message: Message) -> Result<()> {
        let sent = self.live.shared.inbox.push(message);
        sent.map_err(|_| anyhow::anyhow!("el motor de audio no responde"))
    }

    pub(crate) fn send_program(&self, program: Program) -> Result<()> {
        self.send(Message::Program(Arc::new(program)))
    }

    pub(crate) fn announce(&self, inner: &Inner) {
        let revision = inner.session.revision();
        let _ = self.events.send(Event::Changed {
            slug: inner.slug.clone(),
            revision,
        });
    }
}

/// Vuelve a la salida elegida. El sistema tarda un poco en dar de alta el sonido del motor.
fn restore_output(output: &ChosenOutput) {
    let mut result = Ok(());
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(250));
        result = mf_audio::choose_output(Some(&output.id));
        if result.is_ok() {
            return;
        }
    }
    if let Err(e) = result {
        eprintln!("no puedo usar la salida {}: {e:#}", output.name);
    }
}

/// Unos ajustes que faltan o no se entienden no deben impedir abrir el estudio.
fn read_settings(path: &Path) -> Settings {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Settings::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        eprintln!("{} no se entiende y se ignora: {e}", path.display());
        Settings::default()
    })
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
            pad: false,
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
}
