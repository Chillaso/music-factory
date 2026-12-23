//! Gestión de canciones desde el estudio: abrir, crear, copiar, eliminar y cambiar de carpeta.

use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

use anyhow::{Result, bail};
use mf_audio::Message;
use mf_core::{Author, Command};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Studio;
use crate::library::{self, Folder, SongInfo, TrashedSong};
use crate::studio::{Event, Inner};

const MAX_RECENT: usize = 5;

#[derive(Debug, Serialize)]
pub struct SongLibrary {
    /// Carpeta donde se guardan las canciones.
    pub folder: PathBuf,
    /// La carpeta viene de `--projects`: al reiniciar se volverá a ella aunque se elija otra.
    pub fixed: bool,
    /// Carpeta elegida que no aparece, por ejemplo un disco sin enchufar.
    pub missing_folder: Option<PathBuf>,
    pub recent_folders: Vec<PathBuf>,
    /// Canción abierta.
    pub current: String,
    /// La cambiada más recientemente primero.
    pub songs: Vec<SongInfo>,
    pub trash: Vec<TrashedSong>,
}

#[derive(Debug, Serialize)]
pub struct Deleted {
    /// Para recuperarla de la papelera.
    pub trash_id: String,
    pub name: String,
    /// Canción que ha quedado abierta, si se ha eliminado la que lo estaba.
    pub opened: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FolderRequest {
    /// Ruta completa de una carpeta que ya existe en el ordenador de la persona.
    pub path: PathBuf,
    /// Copia allí todas las canciones actuales. Las originales se quedan donde están.
    #[serde(default)]
    pub copy_songs: bool,
}

/// La canción con la que empezar: la preferida, la más reciente que se pueda abrir o una nueva.
pub(crate) fn first_song(root: &Path, preferred: Option<&str>) -> Result<Inner> {
    first_song_except(root, preferred, None)
}

fn first_song_except(root: &Path, preferred: Option<&str>, except: Option<&str>) -> Result<Inner> {
    let mut songs = library::list(root)?;
    // `false` va antes que `true`, y el orden por fecha se mantiene entre las demás.
    songs.sort_by_key(|s| Some(s.slug.as_str()) != preferred);
    for song in songs {
        if Some(song.slug.as_str()) == except {
            continue;
        }
        match Inner::load(root, &song.slug) {
            Ok(inner) => return Ok(inner),
            // Una canción dañada no debe impedir abrir el estudio.
            Err(e) => eprintln!("no puedo abrir «{}»: {e:#}", song.name),
        }
    }
    let slug = library::create(root, "Mi primera canción", false)?;
    Inner::load(root, &slug)
}

impl Studio {
    pub fn songs_folder(&self) -> PathBuf {
        self.lock().root.clone()
    }

    pub fn library(&self) -> Result<SongLibrary> {
        let _files = self.hold_files();
        let (root, current) = self.here();
        let settings = self.settings.lock().expect("ajustes").clone();
        let missing = settings.folder.filter(|f| !self.fixed && *f != root);
        let mut recent = settings.recent_folders;
        recent.retain(|f| *f != root && f.is_dir());
        Ok(SongLibrary {
            songs: library::list(&root)?,
            trash: library::trash(&root)?,
            fixed: self.fixed,
            missing_folder: missing,
            recent_folders: recent,
            folder: root,
            current,
        })
    }

    /// Crea una canción y la abre. Con `empty` no lleva ni pistas ni sonidos.
    pub fn create_project(&self, name: &str, empty: bool) -> Result<String> {
        let _files = self.hold_files();
        self.check_not_recording()?;
        let slug = library::create(&self.here().0, name, empty)?;
        self.open_held(&slug)?;
        Ok(slug)
    }

    pub fn open_project(&self, slug: &str) -> Result<()> {
        let _files = self.hold_files();
        library::find(&self.here().0, slug)?;
        self.open_held(slug)
    }

    /// Cambia el nombre que se ve. La carpeta no se mueve, para no romper los enlaces a sus samples
    /// desde otros programas.
    pub fn rename_project(&self, slug: &str, name: &str, author: Author) -> Result<()> {
        let _files = self.hold_files();
        let name = library::clean_name(name)?;
        let (root, current) = self.here();
        let song = library::find(&root, slug)?;
        if slug == current {
            let set = serde_json::from_value(serde_json::json!({ "name": name }))?;
            let message = Some(format!("Cambiar el nombre a «{name}»"));
            let rename = vec![Command::UpdateProject { set }];
            self.apply_locked(&mut self.lock(), rename, author, message, None)?;
        } else {
            let mut project = library::load(&song.path)?;
            project.name = name;
            library::save(&song.path, &project)?;
        }
        self.announce_library();
        Ok(())
    }

    /// Copia una canción sin abrir la copia.
    pub fn duplicate_project(&self, slug: &str, name: Option<&str>) -> Result<SongInfo> {
        let _files = self.hold_files();
        let root = self.here().0;
        let copy = library::duplicate(&library::find(&root, slug)?, &root, name)?;
        self.announce_library();
        library::find(&root, &copy)
    }

    /// Mueve una canción a la papelera. Si era la abierta, abre antes otra.
    pub fn delete_project(&self, slug: &str) -> Result<Deleted> {
        let _files = self.hold_files();
        let (root, current) = self.here();
        let name = library::find(&root, slug)?.name;
        let mut opened = None;
        if slug == current {
            self.check_not_recording()?;
            let next = first_song_except(&root, None, Some(slug))?;
            opened = Some(next.slug.clone());
            self.switch(&mut self.lock(), next)?;
        }
        let trash_id = library::move_to_trash(&root, slug)?;
        self.announce_library();
        Ok(Deleted {
            trash_id,
            name,
            opened,
        })
    }

    /// Saca una canción de la papelera, sin abrirla.
    pub fn restore_project(&self, id: &str) -> Result<SongInfo> {
        let _files = self.hold_files();
        let root = self.here().0;
        let slug = library::restore(&root, id)?;
        self.announce_library();
        library::find(&root, &slug)
    }

    /// Borra para siempre una canción que ya estaba en la papelera.
    pub fn purge_project(&self, id: &str, confirm_name: &str) -> Result<()> {
        let _files = self.hold_files();
        library::purge(&self.here().0, id, confirm_name)?;
        self.announce_library();
        Ok(())
    }

    // --- Carpeta ---

    /// Mira una carpeta del ordenador. Sin ruta, la de las canciones.
    pub fn browse(&self, path: Option<&Path>) -> Result<Folder> {
        library::browse(path.unwrap_or(&self.songs_folder()))
    }

    pub fn create_folder(&self, parent: &Path, name: &str) -> Result<Folder> {
        library::browse(&library::create_folder(parent, name)?)
    }

    /// Cambia la carpeta de canciones y abre una de las que haya allí, o la misma si se copian.
    pub fn set_folder(&self, request: &FolderRequest) -> Result<()> {
        let _files = self.hold_files();
        let folder = library::check_folder(&request.path)?;
        // Retenido hasta el final: un cambio hecho durante la copia se quedaría solo en la original.
        let mut inner = self.lock();
        if library::same(&folder, &inner.root) {
            self.remember_folder(&inner.root, None)?;
            self.announce_library();
            return Ok(());
        }
        not_recording(&inner)?;
        let mut copies = vec![];
        let mut same_song = None;
        if request.copy_songs {
            let songs = library::list(&inner.root)?;
            copies = library::copy_all(&songs, &folder)?;
            let open = songs.iter().position(|s| s.slug == inner.slug);
            same_song = open.map(|i| copies[i].clone());
        }
        let before = inner.root.clone();
        let moved = match same_song {
            Some(slug) => Inner::load(&folder, &slug),
            None => first_song(&folder, None),
        }
        .and_then(|next| {
            self.remember_folder(&folder, Some(before))?;
            self.switch(&mut inner, next)
        });
        if moved.is_err() {
            for slug in copies {
                let _ = std::fs::remove_dir_all(folder.join(slug));
            }
        }
        self.announce_library();
        moved
    }

    /// Enseña una canción, o la carpeta de todas, en el explorador de archivos.
    pub fn show_folder(&self, slug: Option<&str>) -> Result<PathBuf> {
        let root = self.here().0;
        let folder = match slug {
            Some(slug) => library::find(&root, slug)?.path,
            None => root,
        };
        library::show(&folder)?;
        Ok(folder)
    }

    fn remember_folder(&self, folder: &Path, before: Option<PathBuf>) -> Result<()> {
        let chosen = (folder != self.home).then(|| folder.to_owned());
        self.change_settings(|s| {
            s.folder = chosen;
            if let Some(before) = before {
                s.recent_folders.retain(|f| *f != before && f != folder);
                s.recent_folders.insert(0, before);
                s.recent_folders.truncate(MAX_RECENT);
            }
        })
    }

    // --- Interno ---

    fn hold_files(&self) -> MutexGuard<'_, ()> {
        self.files.lock().expect("la carpeta ha fallado antes")
    }

    /// Carpeta y canción actuales. No cambian mientras se retenga `files`.
    fn here(&self) -> (PathBuf, String) {
        let inner = self.lock();
        (inner.root.clone(), inner.slug.clone())
    }

    fn check_not_recording(&self) -> Result<()> {
        not_recording(&self.lock())
    }

    fn open_held(&self, slug: &str) -> Result<()> {
        // Se lee antes de retener el estudio, para que la música y la web no esperen al disco.
        let next = Inner::load(&self.here().0, slug)?;
        self.switch(&mut self.lock(), next)?;
        self.announce_library();
        Ok(())
    }

    fn switch(&self, inner: &mut Inner, mut next: Inner) -> Result<()> {
        not_recording(inner)?;
        let project = next.session.project().clone();
        let program = next.program(&project, self.live.output.rate)?;
        next.metronome = inner.metronome;
        next.session.follow(inner.session.revision());
        self.send(Message::Stop)?;
        self.send_program(program)?;
        self.send(Message::Seek(0.0))?;
        *inner = next;
        self.announce(inner);
        self.remember_song(&inner.slug);
        Ok(())
    }

    /// Para volver a ella al arrancar. Si no se puede apuntar, no es motivo para no abrirla.
    pub(crate) fn remember_song(&self, slug: &str) {
        if let Err(e) = self.change_settings(|s| s.last_song = Some(slug.into())) {
            eprintln!("{e:#}");
        }
    }

    fn announce_library(&self) {
        let _ = self.events.send(Event::Library);
    }
}

fn not_recording(inner: &Inner) -> Result<()> {
    if inner.recording.is_some() {
        bail!("para la grabación antes de cambiar de canción");
    }
    Ok(())
}
