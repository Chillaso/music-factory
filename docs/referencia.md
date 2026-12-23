# Referencia de comandos y herramientas

Archivo generado desde el código; no lo edites a mano. Para regenerarlo:
`UPDATE_DOCS=1 cargo test -p mf-server`. El esquema completo, con tipos y valores
por defecto, está en `GET /api/schema`.

## Comandos de edición

Los campos con `?` son opcionales.

- **`update_project`**: `set`. Cambia nombre, tempo, compás o tonalidad.
- **`set_loop`**: `region?`. Fija el tramo que se repite, o lo quita con `null`.
- **`add_instrument`**: `attack_ms?`, `id?`, `name`, `release_ms?`, `zones`.
- **`update_instrument`**: `id`, `set`.
- **`update_zone`**: `index`, `instrument_id`, `set`. Retoca una zona del sampler por su posición en la lista.
- **`remove_instrument`**: `id`. Falla si alguna pista lo está usando.
- **`add_track`**: `id?`, `instrument_id`, `name`, `pan?`, `volume_db?`.
- **`update_track`**: `id`, `set`.
- **`remove_track`**: `id`.
- **`add_clip`**: `id?`, `length`, `name`, `notes?`, `start`, `track_id`. Coloca un bloque de notas en una pista. Todos los tiempos van en negras.
- **`update_clip`**: `id`, `set`.
- **`duplicate_clip`**: `id`, `times`. Crea copias seguidas justo detrás del clip.
- **`remove_clip`**: `id`.
- **`add_notes`**: `clip_id`, `notes`.
- **`set_notes`**: `clip_id`, `notes`. Sustituye todas las notas del clip.
- **`update_note`**: `clip_id`, `note`. Sustituye una nota existente, buscada por `note.id`.
- **`remove_notes`**: `clip_id`, `note_ids`.
- **`quantize`**: `clip_id`, `grid`, `strength?`. Acerca las notas a la rejilla. `grid` en negras (0.25 = semicorchea), `strength` de 0 a 1.

## Herramientas MCP

- **`create_sampler`**: Crea un sampler y su pista a partir de audios. Un tono se reparte afinado por el teclado, un ritmo se corta en pads y varios archivos forman un kit. Los pads empiezan en la nota 36.
- **`delete_song`**: Mueve una canción a la papelera; se recupera con restore_song. Solo si la persona lo ha pedido y ha quedado claro cuál es. Si es la abierta, se abre otra.
- **`duplicate_song`**: Copia una canción con sus samples, sin abrir la copia. Útil antes de un cambio grande.
- **`edit_song`**: Edita la canción con una lista de comandos. Sirve para todo: notas, clips, pistas, mezcla, instrumentos, tempo, tonalidad y bucle.
- **`export_song`**: Exporta la canción a WAV o MIDI y devuelve la ruta. En WAV, un peak mayor que 1 indica que satura y hay que bajar volúmenes.
- **`get_history`**: Muestra quién ha cambiado qué en esta sesión.
- **`get_song`**: Lee la canción abierta: pistas, clips, notas, instrumentos, revisión, transporte y teclados conectados. Llámala antes de editar.
- **`list_folders`**: Mira las carpetas del ordenador de la persona para elegir dónde guardar las canciones, y crea una nueva si se indica create.
- **`list_songs`**: Lista las canciones guardadas, la cambiada más recientemente primero, con su carpeta en el disco. También dice cuál está abierta (current), en qué carpeta se guardan (folder) y qué hay en la papelera (trash).
- **`open_song`**: Abre una canción guardada (slug) o crea una nueva (new_name) con batería, bajo y teclas, o vacía (empty).
- **`play_note`**: Pulsa o suelta una nota en directo para probar un sonido. No modifica la canción.
- **`purge_song`**: Borra PARA SIEMPRE una canción de la papelera, con sus samples y exportaciones. No se puede deshacer. Di antes a la persona el nombre de la canción y espera a que confirme.
- **`redo`**: Rehace el último cambio deshecho.
- **`rename_song`**: Cambia el nombre de una canción, esté abierta o no. Su carpeta y su slug no cambian.
- **`restore_song`**: Recupera una canción de la papelera, sin abrirla.
- **`set_controller`**: Configura el controlador MIDI de la persona: qué mueve cada una de sus 8 ruedas, qué pista tocan los pads y si suena siempre al máximo o según la fuerza. Pregúntale antes de cambiarlo.
- **`set_folder`**: Cambia la carpeta donde se guardan las canciones. Las que ya hay se quedan donde están; con copy_songs se copian también a la nueva. Pregunta antes a la persona.
- **`show_folder`**: Abre en la pantalla de la persona la carpeta de una canción, con sus samples y exportaciones, o la de todas.
- **`suggest_ideas`**: Propone ideas según la tonalidad y lo que ya hay, con una explicación y los comandos listos para edit_song. No cambia nada por sí sola.
- **`transport`**: Controla la reproducción: play, stop, record, posición, metrónomo y qué pista toca el teclado MIDI. Suena por los altavoces de la persona.
- **`undo`**: Deshace el último cambio, sea de la persona o de la IA.
