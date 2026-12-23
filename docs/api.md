# API

Base: `http://127.0.0.1:7777`. Todo es JSON salvo las subidas y descargas de archivos. Los errores
devuelven `{ "error": "..." }` con 400, 404 (no existe) o 409 (la revisión ya no es la actual).

| Método y ruta | Cuerpo | Qué hace |
| --- | --- | --- |
| `GET /api/state` | | Canción abierta, revisión, transporte, teclados y pista en directo |
| `GET /api/schema` | | JSON Schema de proyecto y comandos, para generar tipos |
| `GET /api/history` | | Quién cambió qué |
| `POST /api/commands` | `{ commands, message?, base_revision? }` | Edita la canción. Todo o nada |
| `POST /api/undo`, `POST /api/redo` | | Deshace o rehace |
| `POST /api/ideas` | `{ kind, style?, track_id?, start? }` | Ideas con explicación y comandos |
| `PUT /api/samples/{nombre}` | bytes del audio | Importa un sample. Devuelve `{ path }` |
| `POST /api/samplers` | `{ name, files, mode? }` | Crea instrumento y pista con samples importados |
| `POST /api/transport` | `{ action?, beat?, metronome?, live_track_id? }` | `play`, `stop`, `record`... |
| `POST /api/controller` | `{ knobs?, pad_track_id?, full_velocity?, reload? }` | Qué mueve cada una de las 8 ruedas, qué pista tocan los pads y si se toca siempre al máximo |
| `GET /api/output` | | Salidas de sonido: `can_choose`, `current`, `list` y `chosen` |
| `POST /api/output` | `{ id? }` | Cambia de salida (`null`: la del sistema) y toca tres notas de prueba. Sin `id`, solo la prueba |
| `POST /api/notes` | `{ pitch, velocity, track_id? }` | Pulsa (o suelta, con `velocity` 0) una nota |
| `POST /api/export` | `{ format }` | `wav` o `midi`. Devuelve `path` y `peak` |
| `GET /api/files/{path}` | | Descarga `samples/...` o `exports/...` de la canción abierta |

### Canciones y carpetas

`slug` es el nombre de la carpeta de la canción: la identifica y no cambia al cambiarle el nombre.
Las rutas son del ordenador donde corre el motor, no del que abre la web.

| Método y ruta | Cuerpo | Qué hace |
| --- | --- | --- |
| `GET /api/projects` | | `folder`, `current`, `songs`, `trash`, `recent_folders`, `missing_folder` y `fixed` |
| `POST /api/projects` | `{ name, empty? }` | Crea una canción y la abre. `empty`: sin pistas |
| `POST /api/projects/{slug}/open` | | La abre y devuelve el estado |
| `PATCH /api/projects/{slug}` | `{ name }` | Cambia el nombre. Si es la abierta, se puede deshacer |
| `POST /api/projects/{slug}/duplicate` | `{ name? }` | La copia con sus samples, sin exportaciones y sin abrirla |
| `DELETE /api/projects/{slug}` | | A la papelera. Devuelve `trash_id` y `opened`, la que se ha abierto si era la actual |
| `POST /api/trash/{id}/restore` | | La recupera, sin abrirla |
| `POST /api/trash/{id}/purge` | `{ confirm_name }` | La borra para siempre. Falla si el nombre no coincide |
| `GET /api/folders?path=` | | Carpetas dentro de `path` (o de la actual), cuántas canciones hay y sitios habituales |
| `POST /api/folders` | `{ parent, name }` | Crea una carpeta |
| `POST /api/folder` | `{ path, copy_songs? }` | Cambia dónde se guardan. Las originales no se tocan |
| `POST /api/folder/show` | `{ slug? }` | Abre la carpeta en el explorador de archivos del ordenador |

`kind`: `next_step`, `drums`, `chords`, `bass`. `style`: `lofi`, `house`, `trap`, `pop`.
`mode`: `auto`, `keys`, `slices`, `kit`. Los comandos están en la [referencia](referencia.md).

## WebSocket: `/ws`

El servidor envía:

- `{ "type": "changed", "slug", "revision" }`: pide `GET /api/state` si no tienes esa revisión.
- `{ "type": "library" }`: han cambiado las canciones guardadas, la papelera o la carpeta.
- `{ "type": "transport", "playing", "recording", "metronome", "beat", "peak", ... }`: hasta 30 veces
  por segundo mientras cambie.
- `{ "type": "key", "pitch", "velocity" }`, `{ "type": "pad", "index", "velocity" }` y
  `{ "type": "knob", "index", "value" }`: se ha tocado algo en el controlador. `velocity` 0 es soltar;
  `value` va en las unidades de lo que mueve la rueda, o `null` si no mueve nada.
- `{ "type": "resync" }`: te has perdido avisos; vuelve a pedir el estado.
- `{ "type": "error", "error" }`

El cliente puede enviar `{ "type": "note", "pitch", "velocity", "track_id"? }` para tocar.

## Seguridad

Solo escucha en este equipo y solo acepta páginas servidas desde `localhost` o las indicadas con
`--allow-origin`. Aún no hay usuarios ni contraseña, así que no lo expongas con un proxy o un túnel.
