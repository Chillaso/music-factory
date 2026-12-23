//! El motor en tiempo real.
//!
//! Regla de oro: `Engine::process` corre en el hilo de audio, así que no reserva ni libera
//! memoria, no toma cerrojos y no hace E/S. Recibe mensajes y devuelve lo que ya no usa por
//! colas sin bloqueo; quien está fuera se encarga de liberarlo.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use crossbeam_queue::ArrayQueue;

use crate::SampleData;
use crate::controller::{Control, PADS};
use crate::program::{Event, Program};

const MAX_VOICES: usize = 64;
/// Un volumen de voz moderado deja margen para sumar varias pistas sin saturar.
const VOICE_GAIN: f32 = 0.7;
const CLICK_FRAMES: u32 = 1_200;
const TEST_NOTES: [f32; 3] = [523.25, 659.25, 783.99];
const TEST_NOTE_SECONDS: f32 = 0.25;
const VIBRATO_HZ: f64 = 5.5;
const VIBRATO_SEMITONES: f64 = 0.5;

pub enum Message {
    Program(Arc<Program>),
    Play,
    /// Para y apaga las notas que estén sonando.
    Stop,
    /// Mueve la reproducción a una posición en negras.
    Seek(f64),
    Metronome(bool),
    Record(bool),
    /// Nota tocada en directo. Sin pista, va a la que esté preparada para el teclado.
    Note {
        track: Option<u16>,
        pitch: u8,
        velocity: u8,
    },
    /// Pad del controlador: toca el sonido número `index` de la pista de pads. Si no hay
    /// ninguna, toca `pitch` en la pista del teclado.
    Pad {
        index: u8,
        pitch: u8,
        velocity: u8,
    },
    /// Sube o baja las notas en directo, en semitonos.
    Bend(f32),
    /// Vibrato de las notas en directo, de 0 a 1.
    Vibrato(f32),
    /// Pedal: mientras está pisado, las teclas siguen sonando al soltarlas.
    Sustain(bool),
    /// Tres notas para comprobar por dónde sale el sonido.
    Test,
}

/// Pulsación (`velocity` > 0) o liberación grabada, con su posición en negras.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecordedNote {
    pub beat: f64,
    pub pitch: u8,
    pub velocity: u8,
    /// Viene de un pad, así que va a la pista de pads.
    pub pad: bool,
}

/// Lo que comparten el hilo de audio y el resto del programa.
pub struct Shared {
    pub inbox: ArrayQueue<Message>,
    pub recorded: ArrayQueue<RecordedNote>,
    /// Gestos en el controlador, para la pantalla y las ruedas.
    pub controls: ArrayQueue<Control>,
    /// El controlador suena y se graba siempre a la fuerza máxima, se toque como se toque.
    pub full_velocity: AtomicBool,
    retired: ArrayQueue<Retired>,
    playing: AtomicBool,
    beat: AtomicU64,
    peak: AtomicU32,
    voices: AtomicU32,
    live_notes: AtomicU64,
}

/// Memoria que el hilo de audio devuelve para que se libere fuera de él.
#[allow(dead_code)]
enum Retired {
    Program(Arc<Program>),
    Sample(Arc<SampleData>),
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            inbox: ArrayQueue::new(1024),
            recorded: ArrayQueue::new(8192),
            controls: ArrayQueue::new(1024),
            full_velocity: AtomicBool::new(true),
            retired: ArrayQueue::new(1024),
            playing: AtomicBool::new(false),
            beat: AtomicU64::new(0),
            peak: AtomicU32::new(0),
            voices: AtomicU32::new(0),
            live_notes: AtomicU64::new(0),
        }
    }
}

impl Shared {
    pub fn playing(&self) -> bool {
        self.playing.load(Relaxed)
    }
    pub fn beat(&self) -> f64 {
        f64::from_bits(self.beat.load(Relaxed))
    }
    /// Pico desde la última consulta. Por encima de 1 la salida está saturando.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Relaxed))
    }
    pub fn voices(&self) -> u32 {
        self.voices.load(Relaxed)
    }
    /// Pulsaciones en directo recibidas desde el arranque.
    pub fn live_notes(&self) -> u64 {
        self.live_notes.load(Relaxed)
    }
    /// Libera lo que el motor ha dejado de usar. Hay que llamarla de vez en cuando.
    pub fn collect(&self) {
        while self.retired.pop().is_some() {}
    }

    fn retire(&self, item: Retired) {
        // Con la cola llena es preferible perder esa memoria a liberarla en el hilo de audio.
        if let Err(item) = self.retired.push(item) {
            std::mem::forget(item);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Ending {
    /// Tocada en directo: suena hasta que se suelte la tecla.
    Key,
    /// Tocada con un pad: suena hasta que se suelte ese pad.
    Pad(u8),
    /// Del secuenciador: se suelta sola tras estos frames.
    After(u64),
    Never,
}

struct Voice {
    sample: Arc<SampleData>,
    track: u16,
    pitch: u8,
    position: f64,
    step: f64,
    end: f64,
    gain: f32,
    level: f32,
    attack: f32,
    release: f32,
    releasing: bool,
    ending: Ending,
}

pub struct Engine {
    shared: Arc<Shared>,
    program: Option<Arc<Program>>,
    voices: Vec<Voice>,
    playing: bool,
    recording: bool,
    metronome: bool,
    position: u64,
    click: u32,
    click_accent: bool,
    /// Frames que lleva sonando la prueba de sonido.
    test: Option<u32>,
    bend: f32,
    vibrato: f32,
    vibrato_phase: f64,
    sustain: bool,
    /// Teclas soltadas con el pedal pisado.
    sustained: [bool; 128],
    /// Nota que hizo sonar cada pad pulsado.
    held_pads: [Option<u8>; PADS],
}

impl Engine {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            program: None,
            voices: Vec::with_capacity(MAX_VOICES),
            playing: false,
            recording: false,
            metronome: false,
            position: 0,
            click: CLICK_FRAMES,
            click_accent: false,
            test: None,
            bend: 0.0,
            vibrato: 0.0,
            vibrato_phase: 0.0,
            sustain: false,
            sustained: [false; 128],
            held_pads: [None; PADS],
        }
    }

    pub fn is_silent(&self) -> bool {
        self.voices.is_empty()
    }

    pub fn position(&self) -> u64 {
        self.position
    }

    /// Rellena `out` con el siguiente bloque de audio estéreo.
    pub fn process(&mut self, out: &mut [[f32; 2]]) {
        while let Some(message) = self.shared.inbox.pop() {
            self.handle(message);
        }
        out.fill([0.0; 2]);
        let Some(program) = self.program.clone() else {
            return;
        };

        let mut done = 0;
        while done < out.len() {
            if self.playing {
                self.start_events(&program);
            }
            let span = self.span(&program, out.len() - done);
            self.mix(&program, &mut out[done..done + span]);
            done += span;
            if self.playing {
                self.position += span as u64;
                match program.loop_region {
                    Some((start, end)) if self.position == end => self.position = start,
                    None if !self.recording && self.position >= program.end => self.playing = false,
                    _ => {}
                }
            }
        }

        let mut peak = 0.0f32;
        for sample in out.iter_mut().flatten() {
            peak = peak.max(sample.abs());
            *sample = sample.clamp(-1.0, 1.0);
        }
        self.publish(&program, peak);
        // `program` es una copia del Arc y `self.program` sigue vivo: aquí nunca se libera.
    }

    /// Frames que se pueden mezclar de golpe hasta que ocurra algo.
    fn span(&self, program: &Program, available: usize) -> usize {
        if !self.playing {
            return available;
        }
        let next_event = program.events.partition_point(|e| e.at <= self.position);
        let next_event = program.events.get(next_event).map(|e| e.at);
        let next_beat = self.metronome.then(|| {
            let beat = (self.position as f64 / program.frames_per_beat).floor() as u64;
            // El redondeo puede devolver la posición actual; entonces toca el tiempo siguiente.
            let at = beat_frame(program, beat + 1);
            if at > self.position {
                at
            } else {
                beat_frame(program, beat + 2)
            }
        });
        let loop_end = program
            .loop_region
            .map(|(_, end)| end)
            .filter(|e| *e > self.position);
        let song_end = program.loop_region.is_none().then_some(program.end);
        let song_end = song_end.filter(|e| *e > self.position);
        [next_event, next_beat, loop_end, song_end]
            .into_iter()
            .flatten()
            .map(|at| (at - self.position) as usize)
            .fold(available, usize::min)
            .max(1)
    }

    fn start_events(&mut self, program: &Program) {
        let now = self.position;
        let first = program.events.partition_point(|e| e.at < now);
        for event in program.events[first..].iter().take_while(|e| e.at == now) {
            let Event {
                track,
                pitch,
                velocity,
                length,
                ..
            } = *event;
            self.start(program, track, pitch, velocity, Ending::After(length));
        }
        if self.metronome {
            let beat = (self.position as f64 / program.frames_per_beat).round() as u64;
            if beat_frame(program, beat) == self.position {
                self.click = 0;
                self.click_accent = beat.is_multiple_of(program.beats_per_bar);
            }
        }
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Program(program) => self.replace_program(program),
            Message::Play => {
                // Pulsar play al final de la canción vuelve a empezar.
                if self
                    .program
                    .as_ref()
                    .is_some_and(|p| p.loop_region.is_none() && self.position >= p.end)
                {
                    self.position = 0;
                }
                self.playing = true;
            }
            Message::Stop => {
                self.playing = false;
                self.recording = false;
                self.release_all();
            }
            Message::Seek(beat) => {
                if let Some(p) = &self.program {
                    self.position = (beat.max(0.0) * p.frames_per_beat).round() as u64;
                }
                self.release_all();
            }
            Message::Metronome(on) => self.metronome = on,
            Message::Record(on) => self.recording = on,
            Message::Note {
                track,
                pitch,
                velocity,
            } => self.live_note(track, pitch, velocity),
            Message::Pad {
                index,
                pitch,
                velocity,
            } => self.live_pad(index, pitch, velocity),
            Message::Test => self.test = Some(0),
            Message::Bend(semitones) => self.bend = semitones,
            Message::Vibrato(amount) => self.vibrato = amount,
            Message::Sustain(on) => {
                self.sustain = on;
                if !on {
                    for pitch in 0..128u8 {
                        if self.sustained[usize::from(pitch)] {
                            self.live_note(None, pitch, 0);
                        }
                    }
                }
            }
        }
    }

    fn live_note(&mut self, track: Option<u16>, pitch: u8, velocity: u8) {
        let Some(program) = self.program.clone() else {
            return;
        };
        if track.is_none() {
            let sustained = &mut self.sustained[usize::from(pitch & 0x7F)];
            if velocity == 0 && self.sustain {
                *sustained = true;
                return;
            }
            // Repetir una nota que mantenía el pedal suelta antes la anterior.
            if std::mem::take(sustained) && velocity > 0 {
                self.record(&program, pitch, 0, false);
                self.release(|v| v.ending == Ending::Key && v.pitch == pitch);
            }
            self.record(&program, pitch, velocity, false);
        }
        let Some(track) = track.or(program.live_track) else {
            return;
        };
        if velocity > 0 {
            self.shared.live_notes.fetch_add(1, Relaxed);
            self.start(&program, track, pitch, velocity, Ending::Key);
        } else {
            self.release(|v| v.track == track && v.pitch == pitch && v.ending == Ending::Key);
        }
    }

    fn live_pad(&mut self, index: u8, pitch: u8, velocity: u8) {
        let Some(program) = self.program.clone() else {
            return;
        };
        let slot = usize::from(index);
        if velocity == 0 {
            // Se suelta lo que sonó al pulsar, aunque la canción haya cambiado mientras tanto.
            match self.held_pads[slot].take() {
                Some(pitch) => {
                    self.record(&program, pitch, 0, true);
                    self.release(|v| v.ending == Ending::Pad(index));
                }
                None => self.live_note(None, pitch, 0),
            }
            return;
        }
        let Some(track) = program.pad_track else {
            return self.live_note(None, pitch, velocity);
        };
        let sounds = &program.tracks[usize::from(track)].pads;
        if let Some(pitch) = sounds.get(slot).copied() {
            self.held_pads[slot] = Some(pitch);
            self.record(&program, pitch, velocity, true);
            self.shared.live_notes.fetch_add(1, Relaxed);
            self.start(&program, track, pitch, velocity, Ending::Pad(index));
        }
    }

    fn record(&self, program: &Program, pitch: u8, velocity: u8, pad: bool) {
        if self.recording && self.playing {
            // Si la cola está llena se pierde la nota, pero el audio no se corta.
            let _ = self.shared.recorded.push(RecordedNote {
                beat: self.position as f64 / program.frames_per_beat,
                pitch,
                velocity,
                pad,
            });
        }
    }

    fn release(&mut self, which: impl Fn(&Voice) -> bool) {
        for v in self.voices.iter_mut().filter(|v| which(v)) {
            v.releasing = true;
        }
    }

    fn release_all(&mut self) {
        self.voices.iter_mut().for_each(|v| v.releasing = true);
    }

    fn replace_program(&mut self, next: Arc<Program>) {
        if let Some(old) = self.program.take() {
            // Un cambio de tempo mantiene el punto musical, no el segundo.
            let ratio = next.frames_per_beat / old.frames_per_beat;
            if ratio != 1.0 {
                self.position = (self.position as f64 * ratio).round() as u64;
            }
            // Las pistas pueden haber cambiado de sitio o desaparecido.
            for v in &mut self.voices {
                let id = &old.tracks[usize::from(v.track)].id;
                match next.tracks.iter().position(|t| t.id == *id) {
                    Some(index) => v.track = index as u16,
                    None => (v.track, v.gain) = (u16::MAX, 0.0),
                }
            }
            self.drop_voices(|v| v.track == u16::MAX);
            self.shared.retire(Retired::Program(old));
        }
        self.program = Some(next);
    }

    fn drop_voices(&mut self, finished: impl Fn(&Voice) -> bool) {
        let mut i = 0;
        while i < self.voices.len() {
            if finished(&self.voices[i]) {
                let voice = self.voices.swap_remove(i);
                self.shared.retire(Retired::Sample(voice.sample));
            } else {
                i += 1;
            }
        }
    }

    fn start(&mut self, program: &Program, track: u16, pitch: u8, velocity: u8, ending: Ending) {
        let Some(t) = program.tracks.get(usize::from(track)) else {
            return;
        };
        for zone in t
            .zones
            .iter()
            .filter(|z| (z.low..=z.high).contains(&pitch) && z.end > z.start)
        {
            if self.voices.len() == MAX_VOICES {
                // Se sacrifica la voz que menos se oye.
                let quietest = (0..MAX_VOICES).min_by(|a, b| {
                    let loudness = |i: usize| self.voices[i].level * self.voices[i].gain;
                    loudness(*a).total_cmp(&loudness(*b))
                });
                let voice = self.voices.swap_remove(quietest.unwrap_or(0));
                self.shared.retire(Retired::Sample(voice.sample));
            }
            let force = f32::from(velocity) / 127.0;
            self.voices.push(Voice {
                sample: zone.sample.clone(),
                track,
                pitch,
                position: zone.start,
                step: 2f64.powf((f64::from(pitch) - zone.root) / 12.0)
                    * f64::from(zone.sample.rate)
                    / f64::from(program.rate),
                end: zone.end,
                gain: zone.gain * force * force * VOICE_GAIN,
                level: 0.0,
                attack: 1.0 / t.attack.max(1.0),
                // Al menos 2 ms: cortar en seco produce un chasquido.
                release: 1.0 / t.release.max(program.rate as f32 * 0.002),
                releasing: false,
                ending: if zone.one_shot { Ending::Never } else { ending },
            });
        }
    }

    fn mix(&mut self, program: &Program, out: &mut [[f32; 2]]) {
        // El mando solo afecta a lo que se toca con las teclas, no a la canción ni a los pads.
        self.vibrato_phase += out.len() as f64 / f64::from(program.rate) * VIBRATO_HZ;
        self.vibrato_phase %= 1.0;
        let wave = (self.vibrato_phase * std::f64::consts::TAU).sin();
        let shift = f64::from(self.bend) + wave * f64::from(self.vibrato) * VIBRATO_SEMITONES;
        let bend = 2f64.powf(shift / 12.0);
        for v in &mut self.voices {
            let gain = program.tracks[usize::from(v.track)].gain;
            let step = if v.ending == Ending::Key {
                v.step * bend
            } else {
                v.step
            };
            for frame in out.iter_mut() {
                if v.position >= v.end || (v.releasing && v.level <= 0.0) {
                    v.position = v.end;
                    break;
                }
                if let Ending::After(left) = &mut v.ending {
                    if *left == 0 {
                        v.releasing = true;
                    } else {
                        *left -= 1;
                    }
                }
                v.level = if v.releasing {
                    v.level - v.release
                } else {
                    (v.level + v.attack).min(1.0)
                };
                let level = v.level.max(0.0) * v.gain;
                let [l, r] = interpolate(&v.sample.frames, v.position);
                frame[0] += l * level * gain[0];
                frame[1] += r * level * gain[1];
                v.position += step;
            }
        }
        self.drop_voices(|v| v.position >= v.end);

        for frame in out.iter_mut() {
            let Some(frames) = self.test else { break };
            let t = frames as f32 / program.rate as f32;
            let note = t / TEST_NOTE_SECONDS;
            let Some(frequency) = TEST_NOTES.get(note as usize) else {
                self.test = None;
                break;
            };
            // Entra y sale suave para que no chasquee.
            let shape = (note.fract() * std::f32::consts::PI).sin();
            let value = (t * frequency * std::f32::consts::TAU).sin() * shape * 0.3;
            frame[0] += value;
            frame[1] += value;
            self.test = Some(frames + 1);
        }

        for frame in out.iter_mut() {
            if self.click >= CLICK_FRAMES {
                break;
            }
            let t = self.click as f32 / program.rate as f32;
            let frequency = if self.click_accent { 1_600.0 } else { 1_000.0 };
            let fade = 1.0 - self.click as f32 / CLICK_FRAMES as f32;
            let value = (t * frequency * std::f32::consts::TAU).sin() * fade * 0.25;
            frame[0] += value;
            frame[1] += value;
            self.click += 1;
        }
    }

    fn publish(&self, program: &Program, peak: f32) {
        let s = &self.shared;
        s.playing.store(self.playing, Relaxed);
        s.beat.store(
            (self.position as f64 / program.frames_per_beat).to_bits(),
            Relaxed,
        );
        s.voices.store(self.voices.len() as u32, Relaxed);
        // En números positivos, el orden de los bits de un f32 es el de su valor.
        s.peak.fetch_max(peak.to_bits(), Relaxed);
    }
}

fn beat_frame(program: &Program, beat: u64) -> u64 {
    (beat as f64 * program.frames_per_beat).round() as u64
}

/// Interpolación cúbica de Hermite entre las cuatro muestras más cercanas.
fn interpolate(frames: &[[f32; 2]], position: f64) -> [f32; 2] {
    let i = position as usize;
    let t = (position - i as f64) as f32;
    let at = |index: usize| frames.get(index).copied().unwrap_or([0.0; 2]);
    let (a, b, c, d) = (at(i.saturating_sub(1)), at(i), at(i + 1), at(i + 2));
    std::array::from_fn(|ch| {
        let (a, b, c, d) = (a[ch], b[ch], c[ch], d[ch]);
        let c1 = 0.5 * (c - a);
        let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
        let c3 = 0.5 * (d - a) + 1.5 * (b - c);
        ((c3 * t + c2) * t + c1) * t + b
    })
}
