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
| `POST /api/controller` | `{ knobs?, pad_track_id?, reload? }` | Qué mueve cada una de las 8 ruedas y qué pista tocan los pads |
| `GET /api/output` | | Salidas de sonido: `can_choose`, `current`, `list` y `chosen` |
| `POST /api/output` | `{ id? }` | Cambia de salida (`null`: la del sistema) y toca tres notas de prueba. Sin `id`, solo la prueba |
| `POST /api/notes` | `{ pitch, velocity, track_id? }` | Pulsa (o suelta, con `velocity` 0) una nota |
| `POST /api/export` | `{ format }` | `wav` o `midi`. Devuelve `path` y `peak` |
| `GET /api/files/{path}` | | Descarga `samples/...` o `exports/...` |
| `GET`, `POST /api/projects` | `{ name }` al crear | Lista canciones, o crea una y la abre |
| `POST /api/projects/{slug}/open` | | Abre una canción |

`kind`: `next_step`, `drums`, `chords`, `bass`. `style`: `lofi`, `house`, `trap`, `pop`.
`mode`: `auto`, `keys`, `slices`, `kit`. Los comandos están en la [referencia](referencia.md).

## WebSocket: `/ws`

El servidor envía:

- `{ "type": "changed", "slug", "revision" }`: pide `GET /api/state` si no tienes esa revisión.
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
