//! La carpeta de canciones en el disco: listar, crear, copiar, papelera y elegir carpeta.
//!
//! Aquí no hay estado ni sonido. Dos reglas protegen las canciones y lo que no es nuestro:
//! nada se escribe encima de algo que ya existe, y solo [`purge`] borra una canción.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use mf_core::{Project, Session};
use serde::Serialize;

pub const PROJECT_FILE: &str = "project.json";
/// Dentro de la carpeta de canciones, para que mover una canción sea un cambio de nombre: no copia
/// nada y no puede quedarse a medias.
const TRASH: &str = ".papelera";
const MAX_NAME: usize = 100;

#[derive(Debug, Clone, Serialize)]
pub struct SongInfo {
    /// Nombre de su carpeta. Identifica la canción y no cambia al cambiarle el nombre.
    pub slug: String,
    pub name: String,
    pub path: PathBuf,
    /// Último cambio, en milisegundos desde 1970.
    pub modified: u64,
    pub tempo: f64,
    pub tracks: usize,
    pub seconds: f64,
    /// Lo que ocupa la carpeta entera, en bytes.
    pub size: u64,
    pub files: u64,
    /// Por qué no se puede abrir, si es que no se puede.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrashedSong {
    /// Identifica la canción dentro de la papelera.
    pub id: String,
    /// Cuándo se eliminó, en milisegundos desde 1970.
    pub deleted: u64,
    #[serde(flatten)]
    pub song: SongInfo,
}

#[derive(Debug, Serialize)]
pub struct Place {
    pub name: String,
    pub path: PathBuf,
}

/// Una carpeta del ordenador donde corre el motor, vista para elegir dónde guardar.
#[derive(Debug, Serialize)]
pub struct Folder {
    pub path: PathBuf,
    pub parent: Option<PathBuf>,
    pub folders: Vec<Place>,
    /// Canciones que ya contiene.
    pub songs: usize,
    /// Sitios habituales: carpeta personal, música, discos...
    pub places: Vec<Place>,
}

// --- Leer ---

/// Canciones de la carpeta, la cambiada más recientemente primero.
pub fn list(root: &Path) -> Result<Vec<SongInfo>> {
    let entries =
        std::fs::read_dir(root).with_context(|| format!("no puedo leer {}", root.display()))?;
    let mut found: Vec<SongInfo> = entries
        .filter_map(|entry| read_info(&entry.ok()?.path()))
        .collect();
    found.sort_by(|a, b| (b.modified, &b.slug).cmp(&(a.modified, &a.slug)));
    Ok(found)
}

pub fn trash(root: &Path) -> Result<Vec<TrashedSong>> {
    let folder = root.join(TRASH);
    if !folder.exists() {
        return Ok(vec![]);
    }
    let mut found: Vec<TrashedSong> = list(&folder)?
        .into_iter()
        .filter_map(|mut song| {
            let id = song.slug.clone();
            let (slug, deleted) = id.rsplit_once('.')?;
            let deleted = deleted.parse().ok()?;
            if song.name == id {
                song.name = slug.into();
            }
            song.slug = slug.into();
            Some(TrashedSong { deleted, song, id })
        })
        .collect();
    found.sort_by_key(|t| std::cmp::Reverse(t.deleted));
    Ok(found)
}

/// Busca por el listado y no uniendo rutas: así un nombre como `../x` no lleva a ningún sitio.
pub fn find(root: &Path, slug: &str) -> Result<SongInfo> {
    let found = list(root)?.into_iter().find(|s| s.slug == slug);
    found.ok_or_else(|| missing("canción", slug))
}

pub fn find_trashed(root: &Path, id: &str) -> Result<TrashedSong> {
    let found = trash(root)?.into_iter().find(|t| t.id == id);
    found.ok_or_else(|| missing("canción en la papelera", id))
}

fn missing(kind: &'static str, id: &str) -> anyhow::Error {
    let id = id.into();
    mf_core::Error::NotFound { kind, id }.into()
}

/// `None` si la carpeta no es una canción. `project.json` es un nombre corriente: el de otro
/// programa no debe aparecer aquí, porque desde aquí se puede eliminar.
fn read_info(folder: &Path) -> Option<SongInfo> {
    let slug = folder.file_name()?.to_str()?.to_owned();
    let file = folder.join(PROJECT_FILE);
    let modified = millis(file.metadata().ok()?.modified().ok()?);
    let value: Option<serde_json::Value> = std::fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let ours = match &value {
        Some(value) => value.get("format_version").is_some() && value.get("tracks").is_some(),
        None => folder.join("samples").is_dir(),
    };
    if !ours {
        return None;
    }
    let (size, files) = measure(folder);
    let mut info = SongInfo {
        name: value
            .as_ref()
            .and_then(|v| v["name"].as_str())
            .unwrap_or(&slug)
            .into(),
        slug,
        path: folder.into(),
        modified,
        tempo: 0.0,
        tracks: 0,
        seconds: 0.0,
        size,
        files,
        problem: None,
    };
    match load(folder) {
        Ok(project) => {
            info.tempo = project.tempo;
            info.tracks = project.tracks.len();
            info.seconds = project.end() * 60.0 / project.tempo;
        }
        Err(e) => info.problem = Some(format!("{e:#}")),
    }
    Some(info)
}

/// Bytes y archivos de una carpeta, sin seguir enlaces.
fn measure(folder: &Path) -> (u64, u64) {
    let mut total = (0, 0);
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let (size, files) = if meta.is_dir() {
            measure(&entry.path())
        } else {
            (meta.len(), 1)
        };
        total = (total.0 + size, total.1 + files);
    }
    total
}

/// Lee una canción y comprueba que es válida.
pub fn load(folder: &Path) -> Result<Project> {
    let path = folder.join(PROJECT_FILE);
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("no puedo leer {}", path.display()))?;
    let project: Project =
        serde_json::from_str(&text).with_context(|| format!("{} está dañado", path.display()))?;
    project.validate()?;
    Ok(project)
}

// --- Escribir ---

pub fn save(folder: &Path, project: &Project) -> Result<()> {
    write_json(&folder.join(PROJECT_FILE), project)
}

/// Escribe en un archivo aparte y lo renombra: un corte de luz no lo deja a medias.
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_string_pretty(value)?)
        .and_then(|()| std::fs::rename(&temporary, path))
        .with_context(|| format!("no puedo guardar {}", path.display()))
}

/// Quita espacios sobrantes y rechaza nombres que no se podrían mostrar.
pub fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("la canción necesita un nombre");
    }
    if name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        bail!("el nombre debe tener como mucho {MAX_NAME} letras, en una sola línea");
    }
    Ok(name.into())
}

/// Crea una canción: con batería, bajo y teclas o, si `empty`, sin ninguna pista.
pub fn create(root: &Path, name: &str, empty: bool) -> Result<String> {
    let name = clean_name(name)?;
    fill_new(root, &folder_name(&name), |folder| {
        let mut project = Project::new(name.clone());
        if !empty {
            let kit = mf_audio::starter_kit(folder)?;
            (project, _) = Session::new(project)?.prepare(kit, None)?;
        }
        save(folder, &project)
    })
}

/// Copia una canción con sus samples. Las exportaciones se quedan con la original.
pub fn duplicate(song: &SongInfo, root: &Path, name: Option<&str>) -> Result<String> {
    let mut project = load(&song.path)?;
    project.name = match name {
        Some(name) => clean_name(name)?,
        None => copy_name(root, &project.name)?,
    };
    fill_new(root, &folder_name(&project.name), |folder| {
        let samples = song.path.join("samples");
        if samples.exists() {
            copy_tree(&samples, &folder.join("samples"))?;
        }
        // Lo último: sin este archivo, una copia a medias no pasa por canción.
        save(folder, &project)
    })
}

fn copy_name(root: &Path, name: &str) -> Result<String> {
    let used: Vec<String> = list(root)?.into_iter().map(|s| s.name).collect();
    let short: String = name.chars().take(MAX_NAME - 15).collect();
    let names = (1..).map(|n| match n {
        1 => format!("{short} (copia)"),
        n => format!("{short} (copia {n})"),
    });
    let mut free = names.filter(|n| !used.contains(n));
    Ok(free.next().expect("siempre queda un nombre libre"))
}

/// Copia canciones enteras a otra carpeta. Si una falla, deshace las copias y no queda nada.
/// Devuelve el nombre que ha recibido cada una.
pub fn copy_all(songs: &[SongInfo], root: &Path) -> Result<Vec<String>> {
    let mut done: Vec<String> = vec![];
    for song in songs {
        let copied = fill_new(root, &song.slug, |folder| copy_tree(&song.path, folder));
        match copied {
            Ok(slug) => done.push(slug),
            Err(e) => {
                for slug in done {
                    let _ = std::fs::remove_dir_all(root.join(slug));
                }
                return Err(e.context(format!("no puedo copiar «{}»", song.name)));
            }
        }
    }
    Ok(done)
}

/// Crea una carpeta nueva y la rellena. Si algo falla la quita: es nuestra, estaba recién creada.
fn fill_new(root: &Path, base: &str, fill: impl FnOnce(&Path) -> Result<()>) -> Result<String> {
    let mut slug = base.to_owned();
    for n in 2.. {
        // `create_dir` falla si ya existe, así que nunca se pisa otra carpeta.
        match std::fs::create_dir(root.join(&slug)) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => slug = format!("{base}-{n}"),
            Err(e) => {
                return Err(e).with_context(|| format!("no puedo guardar en {}", root.display()));
            }
        }
    }
    let folder = root.join(&slug);
    if let Err(e) = fill(&folder) {
        let _ = std::fs::remove_dir_all(&folder);
        return Err(e);
    }
    Ok(slug)
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let fail = || format!("no puedo copiar {}", source.display());
        if entry.file_type()?.is_dir() {
            copy_tree(&source, &target)?;
            continue;
        }
        let meta = source.metadata().with_context(fail)?;
        if !meta.is_file() {
            bail!(
                "{} es un enlace a otra carpeta; quítalo o cópialo a mano",
                source.display()
            );
        }
        std::fs::copy(&source, &target).with_context(fail)?;
        // Conserva la fecha, para que la lista siga en el mismo orden. No es esencial.
        if let (Ok(modified), Ok(file)) = (
            meta.modified(),
            std::fs::File::options().append(true).open(&target),
        ) {
            let _ = file.set_modified(modified);
        }
    }
    Ok(())
}

// --- Papelera ---

/// Mueve una canción a la papelera, con todo lo que haya en su carpeta. Devuelve su id allí.
pub fn move_to_trash(root: &Path, slug: &str) -> Result<String> {
    let song = find(root, slug)?;
    let trash = root.join(TRASH);
    std::fs::create_dir_all(&trash)?;
    let now = millis(SystemTime::now());
    let id = (now..)
        .map(|time| format!("{slug}.{time}"))
        .find(|id| !trash.join(id).exists())
        .expect("siempre queda un nombre libre");
    std::fs::rename(&song.path, trash.join(&id)).with_context(|| {
        format!(
            "no puedo eliminar «{}»; cierra los programas que estén usando sus archivos",
            song.name
        )
    })?;
    Ok(id)
}

/// Devuelve una canción a su sitio. Si ya hay otra ahí, recibe un nombre de carpeta nuevo.
pub fn restore(root: &Path, id: &str) -> Result<String> {
    let trashed = find_trashed(root, id)?;
    let base = trashed.song.slug;
    let slug = (1..)
        .map(|n| match n {
            1 => base.clone(),
            n => format!("{base}-{n}"),
        })
        .find(|slug| !root.join(slug).exists())
        .expect("siempre queda un nombre libre");
    std::fs::rename(&trashed.song.path, root.join(&slug))
        .with_context(|| format!("no puedo recuperar «{}»", trashed.song.name))?;
    Ok(slug)
}

/// Borra para siempre una canción de la papelera. Pide su nombre para que un id equivocado, sobre
/// todo de una IA, no se lleve otra.
pub fn purge(root: &Path, id: &str, confirm_name: &str) -> Result<()> {
    let trashed = find_trashed(root, id)?;
    if trashed.song.name != confirm_name {
        bail!(
            "esa canción se llama «{}», no «{confirm_name}»; no se ha borrado nada",
            trashed.song.name
        );
    }
    std::fs::remove_dir_all(&trashed.song.path)
        .with_context(|| format!("no puedo borrar «{}»", trashed.song.name))
}

// --- Elegir carpeta ---

/// Lo que hay en una carpeta. Oculta las que empiezan por punto y las propias canciones.
pub fn browse(path: &Path) -> Result<Folder> {
    let path = absolute(path)?;
    let entries =
        std::fs::read_dir(&path).with_context(|| format!("no puedo abrir {}", path.display()))?;
    let mut folders = vec![];
    let mut songs = 0;
    for entry in entries.flatten() {
        let full = entry.path();
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || !full.is_dir() {
            continue;
        }
        if is_song(&full) {
            songs += 1;
        } else {
            folders.push(Place { name, path: full });
        }
    }
    folders.sort_by_key(|f| f.name.to_lowercase());
    Ok(Folder {
        parent: path.parent().map(Path::to_owned),
        path,
        folders,
        songs,
        places: places(),
    })
}

pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf> {
    let name = clean_name(name)?;
    if name.starts_with('.') || name.ends_with('.') || name.contains(FORBIDDEN) {
        bail!("el nombre de la carpeta no puede llevar {FORBIDDEN:?} ni empezar o acabar en punto");
    }
    if is_reserved(&name) {
        bail!("Windows no permite una carpeta llamada {name}");
    }
    let path = absolute(parent)?.join(name);
    std::fs::create_dir(&path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => anyhow::anyhow!("ya existe {}", path.display()),
        _ => anyhow::Error::new(e).context(format!("no puedo crear {}", path.display())),
    })?;
    Ok(path)
}

/// Comprueba que se puede guardar en una carpeta antes de cambiarse a ella.
pub fn check_folder(path: &Path) -> Result<PathBuf> {
    let path = absolute(path)?;
    if !path.is_dir() {
        bail!("no existe la carpeta {}", path.display());
    }
    let inside_song = path.ancestors().any(is_song);
    let inside_trash = path.ancestors().any(|p| p.ends_with(TRASH));
    if inside_song || inside_trash {
        bail!("esa carpeta es parte de una canción; elige la que contiene las canciones");
    }
    let probe = path.join(format!(".music-factory-{}", millis(SystemTime::now())));
    std::fs::File::create_new(&probe)
        .with_context(|| format!("no tengo permiso para guardar en {}", path.display()))?;
    let _ = std::fs::remove_file(probe);
    Ok(path)
}

fn is_song(folder: &Path) -> bool {
    folder.join(PROJECT_FILE).is_file() && read_info(folder).is_some()
}

fn absolute(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        bail!("indica la ruta completa de la carpeta");
    }
    Ok(path.components().collect())
}

/// Si dos rutas llevan a la misma carpeta, aunque se escriban distinto.
pub fn same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn places() -> Vec<Place> {
    let known = [
        ("Carpeta personal", dirs::home_dir()),
        ("Música", dirs::audio_dir()),
        ("Documentos", dirs::document_dir()),
        ("Escritorio", dirs::desktop_dir()),
    ];
    let mut found: Vec<Place> = known
        .into_iter()
        .filter_map(|(name, path)| {
            let name = name.into();
            path.filter(|p| p.is_dir()).map(|path| Place { name, path })
        })
        .collect();
    found.extend(drives());
    found
}

#[cfg(windows)]
fn drives() -> Vec<Place> {
    let letters = (b'A'..=b'Z').map(|l| format!("{}:\\", l as char));
    let drive = |name: String| {
        let path = PathBuf::from(&name);
        path.is_dir().then_some(Place { name, path })
    };
    letters.filter_map(drive).collect()
}

/// Discos y memorias USB, donde los monta cada distribución.
#[cfg(not(windows))]
fn drives() -> Vec<Place> {
    let user = dirs::home_dir().and_then(|h| Some(h.file_name()?.to_owned()));
    let mut roots = vec![PathBuf::from("/Volumes")];
    if let Some(user) = user {
        roots.extend(["/media", "/run/media"].map(|root| Path::new(root).join(&user)));
    }
    let entries = roots.into_iter().filter_map(|r| std::fs::read_dir(r).ok());
    entries
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| Place {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path(),
        })
        .collect()
}

/// Abre una carpeta en el explorador de archivos del ordenador donde corre el motor.
pub fn show(folder: &Path) -> Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = std::process::Command::new(program)
        .arg(folder)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("no puedo abrir el explorador; está en {}", folder.display()))?;
    // Alguien tiene que recoger el proceso cuando acabe.
    std::thread::spawn(move || child.wait());
    Ok(())
}

// --- Nombres ---

const FORBIDDEN: [char; 9] = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// Nombre de carpeta para una canción, válido en Windows y Linux.
pub fn folder_name(name: &str) -> String {
    let slug = slugify(name);
    if slug.is_empty() {
        "cancion".into()
    } else if is_reserved(&slug) {
        format!("{slug}-cancion")
    } else {
        slug
    }
}

/// Windows no deja llamar así a ningún archivo ni carpeta.
fn is_reserved(name: &str) -> bool {
    let name = name.split('.').next().unwrap_or("").to_lowercase();
    let port = |prefix| {
        let digit = name.strip_prefix(prefix);
        digit.is_some_and(|d: &str| d.len() == 1 && d.bytes().all(|b| b.is_ascii_digit()))
    };
    ["con", "prn", "aux", "nul"].contains(&name.as_str()) || port("com") || port("lpt")
}

pub fn slugify(name: &str) -> String {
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
    let short: String = parts.join("-").chars().take(60).collect();
    short.trim_end_matches('-').into()
}

fn millis(time: SystemTime) -> u64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    since.as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_folders_on_every_system() {
        assert_eq!(slugify("Mi primera canción"), "mi-primera-cancion");
        assert_eq!(slugify("../../etc"), "etc");
        assert_eq!(folder_name("¿?"), "cancion");
        assert_eq!(folder_name("Con"), "con-cancion");
        assert_eq!(folder_name("COM1"), "com1-cancion");
        assert_eq!(folder_name("Común"), "comun");
        assert!(clean_name("  ").is_err());
        assert!(clean_name("a\nb").is_err());
    }

    #[test]
    fn only_our_songs_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        create(root, "Mía", false).unwrap();
        for (folder, text) in [("web", r#"{"name":"otra cosa"}"#), ("roto", "{")] {
            std::fs::create_dir(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join(PROJECT_FILE), text).unwrap();
        }
        let slugs = |songs: Vec<SongInfo>| songs.into_iter().map(|s| s.slug).collect::<Vec<_>>();
        assert_eq!(slugs(list(root).unwrap()), ["mia"]);
        assert!(move_to_trash(root, "web").is_err());
        assert!(move_to_trash(root, "../mia").is_err());

        // Una canción nuestra que se ha estropeado sí se ve, y dice qué le pasa.
        std::fs::write(root.join("mia").join(PROJECT_FILE), "{").unwrap();
        assert!(list(root).unwrap()[0].problem.is_some());
    }

    #[test]
    fn a_failed_copy_leaves_nothing_behind() {
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        create(from.path(), "Una", false).unwrap();
        let mut songs = list(from.path()).unwrap();
        let mut lost = songs[0].clone();
        lost.path = from.path().join("no-existe");
        songs.push(lost);
        assert!(copy_all(&songs, to.path()).is_err());
        assert_eq!(std::fs::read_dir(to.path()).unwrap().count(), 0);
        assert_eq!(list(from.path()).unwrap().len(), 1);
    }
}
