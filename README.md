# Music Factory

Un estudio de música sencillo que manejas tú, una IA o los dos a la vez sobre la misma canción.
Este repositorio es el motor: sonido, sampler, MIDI, API y MCP. La pantalla es
[Music Factory Web](https://github.com/Chillaso/music-factory-web).

## Empezar

Necesitas [Rust](https://rustup.rs). En Ubuntu o Debian, también las cabeceras de audio:

```bash
sudo apt install libasound2-dev
```

Arranca el estudio (la primera vez tarda porque compila todo):

```bash
cargo run --release
```

Eso arranca solo el motor. Para abrir también la pantalla, clona `music-factory-web` al lado de esta
carpeta y ejecuta allí `npm start`: arranca los dos.

Enchufa el Akai en cualquier momento: se conecta solo y toca la pista **Teclas**. Las canciones se
guardan en `MusicFactory`, dentro de tu carpeta personal.

## Conectar una IA

Con el estudio en marcha, ejecuta el comando de la que uses:

```bash
claude mcp add --transport http music-factory http://127.0.0.1:7777/mcp
```

```bash
codex mcp add music-factory --url http://127.0.0.1:7777/mcp
```

```bash
copilot mcp add --transport http music-factory http://127.0.0.1:7777/mcp
```

Si abres Claude Code dentro de esta carpeta no hace falta: ya lee `.mcp.json`. Prueba con algo así:

> Hazme un bucle lo-fi tranquilo con acordes, batería y bajo, y explícame cada parte.

> Crea un sampler con /ruta/a/mi/audio.wav y déjalo listo para tocarlo con los pads.

> Graba lo que toque en la pista de teclas y luego ajústalo un poco al tempo.

## Opciones

| Opción | Para qué |
| --- | --- |
| `--projects <carpeta>` | Guardar las canciones en otro sitio |
| `--buffer 128` | Menos retraso al tocar. Si se oyen cortes, vuelve a 256 o sube a 512 |
| `--port 8000` | Usar otro puerto |
| `--allow-origin <url>` | Permitir una web que no esté en localhost |
| `--no-audio`, `--no-midi` | Arrancar sin tarjeta de sonido o sin teclados |

## Documentación

- [Roadmap](docs/roadmap.md): qué viene ahora y qué aprenderás en cada fase
- [Arquitectura](docs/arquitectura.md): cómo está hecho y por qué
- [API](docs/api.md): lo que usa la web
- [Guía para agentes](docs/guia-agentes.md): cómo debe trabajar una IA con tu música
- [Referencia](docs/referencia.md): todos los comandos y herramientas, generada desde el código
