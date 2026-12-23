# Music Factory: instrucciones para agentes de código

Esto es para **desarrollar** el programa. Para **hacer música** con él, lee `docs/guia-agentes.md`.

## Mapa

- `crates/mf-core`: modelo de la canción, comandos, historial e ideas. Sin audio, red ni disco.
- `crates/mf-audio`: decodificación, análisis, sampler, motor en tiempo real, MIDI y exportación.
- `crates/mf-server`: `Studio` (la lógica), y `api.rs` y `mcp.rs` como puertas finas. `library.rs` es la
  carpeta de canciones en el disco, y `projects.rs` lo que el estudio hace con ella.

## Comprobar un cambio

```bash
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

En Linux hace falta `libasound2-dev`. Las pruebas no necesitan tarjeta de sonido ni teclado.

## Reglas que no se rompen

1. **Toda edición de la canción es un `Command`.** Así la persona y la IA pueden hacer lo mismo,
   y todo se deshace. No añadas una edición que solo exista en la API o solo en el MCP.
2. **`Engine::process` y lo que llama no reservan ni liberan memoria, no toman cerrojos y no hacen
   E/S.** Lo que el motor deja de usar se devuelve con `Shared::retire`.
3. **En vivo y exportado suenan igual**: ambos usan `Engine`.
4. **Las rutas que llegan de fuera se validan** antes de tocar el disco.
5. **Tiene que funcionar en Windows y Linux.** Usa `Path`, y aísla lo específico de un sistema.
6. **`project.json` es un contrato.** Un campo nuevo lleva `#[serde(default)]`; un cambio
   incompatible sube `FORMAT_VERSION` e incluye la conversión.

7. **Las canciones no se pierden.** Nada se escribe sobre una carpeta que ya existía, eliminar es mover a
   la papelera y lo que no es una canción nuestra no se toca. Solo `library::purge` borra una canción.

## Añadir una función

1. Si edita la canción, añade la variante en `command.rs`, su efecto en `Project::apply` y sus
   límites en `Project::validate`.
2. Si suena, resuélvela en `Program::build` y úsala en `Engine`.
3. Si no es una edición, añade un método en `Studio` y expónlo en `api.rs` **y** en `mcp.rs`.
4. Prueba el comportamiento, no la implementación.
5. Actualiza la documentación en el mismo cambio.

## Documentación

- `docs/referencia.md` se genera: `UPDATE_DOCS=1 cargo test -p mf-server`. Una prueba falla si está
  desfasada.
- `docs/guia-agentes.md` es lo que recibe cada IA al conectarse por MCP. Que sea corta y exacta.
- Marca en `docs/roadmap.md` lo que termines y ajusta `docs/arquitectura.md` si cambia una decisión.
- Escribe en español sencillo. Nombres de código en inglés; comentarios en español.
