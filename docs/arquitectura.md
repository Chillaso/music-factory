# Arquitectura

## La decisión principal

**Interfaz web, con el motor en Rust corriendo en el ordenador donde está el Akai.**

```
  Akai ──MIDI──▶ ┌───────────── tu ordenador ─────────────┐ ──▶ altavoces
                 │  Music Factory (Rust)                  │
                 │  MIDI ▶ sampler ▶ mezcla ▶ sonido      │
                 └──▲──────────────▲──────────────────▲───┘
                    │ HTTP y WS    │ HTTP y WS        │ MCP
                  web aquí     web en otro         Claude Code,
                               dispositivo*        Codex, Copilot
```

\* Todavía no: hoy solo escucha en `127.0.0.1`. Ver «Otros dispositivos».

La web tiene sentido porque **el sonido no pasa por el navegador**. Cuando pulsas una tecla, el MIDI
llega directo al motor y sale por la tarjeta de sonido. La web solo dibuja y envía órdenes, así que
aunque vaya lenta o se cierre, la música no se corta.

Si más adelante quieres un icono y una ventana propia, se puede envolver la misma web en una
aplicación de escritorio sin rehacer nada.

## Retraso al tocar

El motor pide bloques de 512 muestras a 48 kHz: 10,7 ms por bloque. Ese es solo uno de los tramos; el
teclado, el sistema y la tarjeta suman el resto. El total depende del equipo y no lo hemos medido aún
con el Akai. 
Antes eran 256, pero dejaban mudos unos auriculares USB (Logitech Zone Vibe 125) para todo el sistema:
PipeWire ajusta la tarjeta al bloque más pequeño que alguien pide, y esa se quedaba parada al
abrirse. Con 512 y con 1024 suena.
No bajes el valor por defecto sin probarlo con ellos recién abiertos, sin otro programa sonando.

## Por dónde sale el sonido

En Linux el motor pregunta a PipeWire (`pw-dump`) y mueve solo su propio sonido (`pw-metadata`), sin
tocar la salida del sistema. La elegida se guarda en `ajustes.json`, en la carpeta de arranque. En Windows
se usa la del sistema.

## El controlador

`controller.rs` traduce lo que envía el Akai. Al conectar un MPK mini 3 le pregunta por su programa,
solo para leerlo, y así sabe qué notas y qué ruedas usa; nunca se escribe en él. Otros teclados usan
un reparto habitual: pads en el canal 10 desde la nota 36 y ruedas en los controles 70 a 77.

Teclas y pads entran a la fuerza máxima (127), se toquen como se toquen, y así se graban también. Con
`full_velocity` en `false` cuenta la fuerza: el volumen va con su cuadrado, y a media fuerza baja 12 dB.

Los giros suenan al momento, pero entran en el historial como un solo paso cuando la rueda se para.

Las notas en directo empiezan en el siguiente bloque. Las de la canción caen en su muestra exacta.

## Otros dispositivos

- **Mando a distancia** (fase 6): la web en el móvil o la tablet controla el estudio y el sonido sale
  por el ordenador. Es la opción buena para tocar.
- **Escuchar en el otro dispositivo**: posible enviando audio por la red, pero con un retraso que
  sirve para escuchar y no para tocar.
- **Akai conectado al otro dispositivo**: el navegador puede leer MIDI, pero
  [solo en páginas seguras (HTTPS)](https://developer.mozilla.org/docs/Web/API/Web_MIDI_API) y
  [no en Safari](https://caniuse.com/midi). La red añade retraso.

Abrirlo a la red exige antes contraseña y HTTPS: quien llegue a la API puede cambiar tus canciones,
y por MCP se pueden importar audios de cualquier carpeta del ordenador.

## Por qué Rust

El audio en directo no perdona pausas: si un bloque llega tarde, se oye un chasquido. Rust no tiene
recolector de basura que pare el programa, y el mismo código compila en Windows y Linux.

| Pieza | Biblioteca | Notas |
| --- | --- | --- |
| Sonido | [cpal](https://docs.rs/cpal) | WASAPI en Windows, ALSA (y PipeWire a través de él) en Linux |
| Teclados | [midir](https://docs.rs/midir) | MIDI estándar, sin controladores propios |
| Leer audio | [symphonia](https://docs.rs/symphonia) | WAV, FLAC, MP3, OGG, AAC |
| API | [axum](https://docs.rs/axum) | HTTP y WebSocket |
| MCP | [rmcp](https://docs.rs/rmcp) | SDK oficial |

## La IA y tú, las mismas manos

Una canción solo cambia mediante **comandos**: `add_clip`, `update_note`, `update_track`... La web los
envía por HTTP y la IA por MCP, pero son los mismos. De ahí sale lo demás:

- Lo que hace la IA lo puedes retocar nota a nota, y al revés.
- Un solo historial. Puedes deshacer lo que hizo la IA, y cada cambio dice quién lo hizo.
- Un grupo de comandos se aplica entero o no se aplica.
- Cada edición puede indicar la `revision` que leyó. Si has tocado algo mientras la IA pensaba, su
  edición se rechaza en vez de pisar la tuya.

El **motor de ideas** no usa IA: aplica reglas de teoría musical, funciona sin conexión y devuelve
comandos junto a una explicación. Una IA puede partir de esas ideas o ir por libre.

## Dentro del motor

El hilo de audio no puede esperar a nadie. Recibe la canción ya preparada (`Program`) por una cola
sin bloqueos y devuelve la anterior para que se libere fuera. Al exportar se usa el mismo motor, solo
que más rápido que en tiempo real.

## Una canción es una carpeta

```
MusicFactory/
  mi-primera-cancion/
    project.json   la canción, en texto legible
    samples/       los audios originales, sin convertir
    exports/       WAV y MIDI exportados
  .papelera/       canciones eliminadas, enteras
```

Los samples se abren en cualquier programa, el MIDI lleva las notas a otro DAW y la carpeta se puede
copiar o guardar en Git. No edites `project.json` con la canción abierta: el motor lo sobrescribirá.

- **Se guarda antes de darse por hecho.** Si el disco falla, el cambio se rechaza. Por eso la web puede
  decir «Guardada» sin un botón de guardar.
- **La carpeta no cambia de nombre** aunque cambie el de la canción: otro programa puede estar usando sus
  samples. Los archivos exportados sí llevan el nombre actual.
- **Cada canción tiene sus propios samples.** Duplicar los copia, así que eliminar una nunca deja muda a
  otra.
- **Eliminar es mover a `.papelera`**, en la misma carpeta: es un cambio de nombre, instantáneo y
  completo. Nada se borra solo; borrar para siempre pide el nombre exacto.
- **Solo se lista lo nuestro.** `project.json` es un nombre corriente: si no tiene la forma de una canción,
  se ignora y no se puede eliminar desde aquí.

### Elegir la carpeta

El navegador no sirve para elegirla: solo ve las del dispositivo donde está abierto y no dice su ruta. Por
eso el motor enseña las suyas. Al cambiar, las canciones se copian o se quedan, pero nunca se mueven: mover
entre discos es copiar y borrar, y no compensa el riesgo.

La elegida se apunta en `ajustes.json`, que sigue en la carpeta de arranque (`MusicFactory` o la de
`--projects`). Si al arrancar no aparece, por ejemplo por un disco sin enchufar, se usa la de arranque y se
avisa, sin crear otra vacía en su lugar. `--projects` manda sobre la elegida.

Al abrir otra canción, la `revision` sigue contando desde la anterior. Así, si una IA leyó la canción A y tú
has abierto la B, su edición se rechaza en vez de caer en la B.

## Conectar cuentas de IA

Hoy, tu Claude Code, Codex o Copilot se conecta al MCP con tu propia sesión. Music Factory no ve ni
guarda ninguna credencial.

Para el apartado dentro de la aplicación (fase 3), esto es lo que dice cada proveedor, consultado en
diciembre de 2026. Conviene volver a mirarlo al construirlo.

| Proveedor | Qué permite | Plan |
| --- | --- | --- |
| Claude | [No permite](https://code.claude.com/docs/en/legal-and-compliance) que otra aplicación ofrezca el inicio de sesión de Claude.ai ni maneje sus credenciales. Sí que uses el programa Claude Code oficial, sin modificar, con tu suscripción | Abrir tu Claude Code ya instalado, con la sesión que inicias tú. Alternativa: clave de API |
| Codex | [Documenta](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server) cómo usar `codex app-server` desde otra aplicación con el plan de ChatGPT | Abrir tu Codex mediante `app-server` |
| Copilot | [Su SDK](https://docs.github.com/en/copilot/how-tos/copilot-sdk/auth/authenticate) usa la sesión iniciada en Copilot CLI | Usar el SDK o tu CLI |

En los tres casos la idea es la misma: Music Factory abre **tu** herramienta y le da el MCP, y nunca
te pide una contraseña. Si algún día lo distribuyes a otras personas, revisa antes las condiciones.

**Computer Use** podrá manejar la web cuando exista, pero el MCP es más rápido y preciso porque
trabaja con notas y no con píxeles. Queda como alternativa.
