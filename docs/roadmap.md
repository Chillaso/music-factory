# Roadmap

Cada fase deja algo que puedes usar y te enseña una parte de la producción. El orden importa más que
las fechas: conviene hacer una canción corta con cada fase antes de pasar a la siguiente.

## Fase 0: la base ✅

- [x] Sampler con tres modos: teclado afinado, cortar un ritmo en pads y kit de varios sonidos
- [x] Batería, bajo y teclas incluidos, generados por código y sin licencias de terceros
- [x] Teclado MIDI que se conecta solo, grabación, metrónomo y bucle
- [x] Edición por comandos, con historial y deshacer compartidos entre tú y la IA
- [x] Ideas de acordes, batería y bajo, explicadas
- [x] MCP, API y WebSocket
- [x] Exportación a WAV y MIDI

**Aprendes:** qué son el tempo, el compás, una pista y un clip.
**Reto:** pide a la IA un bucle de cuatro compases y cambia a mano tres cosas.

## Fase 1: verlo y tocarlo

En marcha, en [Music Factory Web](https://github.com/Chillaso/music-factory-web).

- [x] Web mínima: pistas, reproducir, parar, grabar, volumen y deshacer
- [x] Editor de notas (piano roll) que resalta las notas de la tonalidad
- [x] Pads en pantalla y arrastrar un audio para crear un sampler
- [x] Botón de ideas, con escuchar antes de aplicar
- [x] Perfil para tu Akai: pads, ruedas, palanca y pedal, con su pantalla para repartirlos
- [x] Elegir la salida de sonido y probarla
- [x] Paneles que se pueden cambiar de tamaño
- [x] Tus canciones: crear, abrir, cambiar el nombre, duplicar, eliminar con papelera y elegir la carpeta
- [ ] «Mueve un control para asignarlo», y elegir la salida también en Windows
- [ ] Cuenta atrás antes de grabar y ajuste automático al ritmo (ya se puede ajustar con un botón)

**Aprendes:** ritmo, escalas y a tocar a tiempo.
**Reto:** graba una melodía de ocho notas con el Akai sobre un bucle.

## Fase 2: tus propios sonidos

- [ ] Grabar con el micrófono directamente a un pad
- [ ] Ver la onda y mover los cortes con el ratón
- [ ] Ajustar un audio al tempo sin cambiarle el tono, y al revés
- [ ] Biblioteca de samples con etiquetas, búsqueda y origen o licencia de cada uno
- [ ] Capas por fuerza, reproducción al revés y filtro
- [ ] Exportar e importar instrumentos SFZ, un formato abierto que leen otros samplers

**Aprendes:** qué hace que un sonido sea grave, brillante, corto o largo.
**Reto:** haz un kit solo con sonidos de tu cocina.

## Fase 3: la IA como compañera

- [ ] Apartado para conectar Claude Code, Codex o Copilot con tu sesión
- [ ] Propuestas: la IA prepara dos o tres versiones y tú escuchas y eliges, sin tocar la original
- [ ] Proteger pistas para que la IA no las cambie
- [ ] Oído para la IA: medir volumen, graves, agudos y choques entre pistas, ya que no puede escuchar
- [ ] Modo profesor: «¿por qué suena mejor así?», con ejercicios cortos sobre tu propia canción

**Aprendes:** a describir lo que oyes y a decidir con criterio.
**Reto:** pide tres bajos distintos y explica por qué eliges uno.

## Fase 4: que suene bien

- [ ] Ecualizador, compresor, reverb y delay, con pocos controles y nombres claros
- [ ] Ajustes que cambian con el tiempo (automatización)
- [ ] Bajar el bajo cuando suena el bombo (sidechain)
- [ ] Medidor de volumen y preparación final según dónde vayas a publicar
- [ ] Comparar con una canción de referencia
- [ ] Un sintetizador sencillo

**Aprendes:** mezcla. Primero volumen y paneo, luego ecualización y solo después compresión.
**Reto:** mezcla un bucle usando únicamente volúmenes y paneo.

## Fase 5: canciones completas y otras herramientas

- [ ] Secciones (introducción, estrofa, estribillo) que se mueven y repiten como bloques
- [ ] Pistas de audio para voces y guitarras
- [ ] Importar MIDI y exportar cada pista por separado
- [ ] DAWproject, un formato abierto para pasar el proyecto a otros programas
- [ ] Plugins CLAP, un estándar abierto que funciona en Windows y Linux

**Aprendes:** estructura, tensión y descanso.
**Reto:** termina y exporta una canción de dos minutos.

## Fase 6: desde cualquier dispositivo

- [ ] Acceso por la red de casa con contraseña y HTTPS
- [ ] Móvil o tablet como mando y como pads
- [ ] Escuchar en el otro dispositivo
- [ ] Instaladores para Windows y Linux

## Ideas para más adelante

Las tres primeras son las que más encajan con lo que buscas.

1. **Captura al vuelo.** El motor recuerda siempre los últimos minutos que has tocado. Si te sale
   algo bonito sin estar grabando, lo recuperas con un botón.
2. **Tararear a notas.** Cantas una melodía y se convierte en notas para cualquier instrumento.
3. **Máquina del tiempo.** Recorrer las versiones de una canción, oírlas y rescatar una sola pista.
4. **Diario de aprendizaje.** Guarda qué conceptos has usado y propone el siguiente paso.
5. **De objeto a kit.** Grabas un minuto de golpes en una mesa y sale una batería ya ordenada.
6. **Variaciones.** Mismo ritmo, un poco distinto cada cuatro compases, para que no canse.
7. **Notas seguras.** El teclado ajusta lo que tocas a la escala mientras aprendes; luego lo apagas.
8. **Radiografía.** Cargas una canción tuya de referencia y te muestra tempo, tonalidad y estructura.
9. **Separar una grabación** en voz, batería y resto con un modelo que corra en tu equipo.
10. **Modo directo.** Lanzar clips con los pads, como en un concierto.

## Límites conocidos de la base

- El tempo y la tonalidad son únicos para toda la canción.
- Las ideas de batería, acordes y bajo solo funcionan en 4/4.
- Del teclado solo se leen notas y su fuerza; mandos, rueda de tono y pedal llegan en la fase 1.
- El historial de deshacer se pierde al cerrar. La canción no.
- Solo se usa la salida de audio predeterminada del sistema, elegida al arrancar.
