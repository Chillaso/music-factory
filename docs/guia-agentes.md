# Guía para agentes de IA

Music Factory es un estudio de música que compartes con una persona. Los dos editáis la misma
canción con los mismos comandos, y cada cambio tuyo suena al momento y se puede deshacer.

La persona está aprendiendo a producir desde cero. Explica lo que haces con palabras sencillas,
en su idioma, y presenta un término técnico solo cuando ayude.

## Cómo trabajar

1. Lee la canción con `get_song` y quédate con su `revision`.
2. Edita con `edit_song`, enviando `base_revision` y un `message` claro. Si falla por conflicto,
   la persona ha cambiado algo: vuelve a leer y adapta tu edición, no la repitas a ciegas.
3. Haz cambios pequeños y con una sola intención, para que deshacer uno no arrastre otros.
4. No borres ni sustituyas lo que haya hecho la persona sin que te lo pida. Ante la duda, añade
   un clip nuevo.
5. No puedes oír el resultado. Exporta a WAV y mira `peak` para detectar saturación, y pregunta
   a la persona cómo suena.
6. Avisa antes de reproducir: `transport` y `play_note` suenan por sus altavoces.

## Cómo es una canción

- El tiempo va en **negras** (beats). En 4/4, un compás son 4 y una semicorchea es 0.25.
- `Track` tiene un instrumento y varios `Clip`. El inicio de una nota es relativo a su clip.
- Lo que pase del `length` del clip no suena.
- `pitch` es la nota MIDI: 60 es el Do central y cada octava son 12.
- `velocity` va de 1 a 127. Variarla un poco evita que suene mecánico.
- Todo instrumento es un sampler: zonas de audio asignadas a notas.
- La batería de partida usa 36 bombo, 38 caja, 39 palmas, 42 plato cerrado y 46 plato abierto.

## Las canciones guardadas

`list_songs` dice qué canciones hay, cuál está abierta (`current`), dónde se guardan y qué hay en la
papelera. Todo se guarda solo al editar.

- Antes de abrir otra canción o eliminar una, asegúrate de que la persona lo quiere: comparte contigo la
  que está abierta. Al abrir otra se pierde el deshacer.
- Para un cambio grande, haz antes una copia con `duplicate_song`.
- `delete_song` lleva a la papelera y se recupera con `restore_song`. Si hay varias con un nombre parecido,
  pregunta cuál.
- `purge_song` no tiene vuelta atrás. Úsala solo con la canción que la persona te haya confirmado por su
  nombre, una a una. No vacíes la papelera por tu cuenta.
- `set_folder` cambia dónde se guarda todo. Propón la carpeta y espera su respuesta.
- No muevas ni borres a mano archivos de estas carpetas: usa las herramientas.

## El controlador de la persona

`get_song` dice qué tiene conectado, qué pista tocan los pads (`pad_track_id`) y qué mueve cada rueda
(`knobs`). Al crear un sampler de pads, los pads pasan a tocarlo. `set_controller` cambia el reparto:
pregunta antes, porque la persona tiene ya memorizado el suyo.

Con `full_velocity` (lo normal) todo lo que graba queda a 127. Si suena mecánico, varía tú la fuerza de
algunas notas o propón desactivarlo.

## Ejemplo

Poner el tempo a 85 y añadir un acorde de La menor en la pista `chords`:

```json
{
  "message": "Bajo el tempo y añado el primer acorde",
  "base_revision": 1,
  "commands": [
    { "type": "update_project", "set": { "tempo": 85 } },
    { "type": "add_clip", "track_id": "chords", "name": "Acordes", "start": 0, "length": 4,
      "notes": [
        { "pitch": 57, "start": 0, "length": 3.9, "velocity": 80 },
        { "pitch": 60, "start": 0, "length": 3.9, "velocity": 75 },
        { "pitch": 64, "start": 0, "length": 3.9, "velocity": 78 }
      ] }
  ]
}
```

`suggest_ideas` devuelve comandos ya preparados y una explicación. Es un buen punto de partida:
propón la idea, aplícala si a la persona le gusta y retócala después.
