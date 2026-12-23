//! Conexión con el mundo real: tarjeta de sonido y teclados MIDI.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SizedSample, SupportedBufferSize};
use midir::{MidiInput, MidiInputConnection, MidiOutput};

use crate::controller::{QUERY, is_mpk_mini_3};
use crate::{Engine, Layout, Shared};

const MIDI_CLIENT: &str = "Music Factory";
const MAX_BLOCK: usize = 1024;

#[derive(Debug, Clone, Copy)]
pub struct LiveOptions {
    /// `false` hace correr el motor sin tarjeta de sonido (servidores y pruebas).
    pub audio: bool,
    pub midi: bool,
    /// Tamaño de bloque pedido, en frames. Menos es menos retraso y más riesgo de cortes.
    pub buffer: u32,
}

/// Por dónde está saliendo el sonido.
#[derive(Debug, Clone)]
pub struct Output {
    pub device: String,
    pub rate: u32,
}

/// Un controlador conectado y lo que se sabe de él.
#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub layout: Layout,
}

/// Motor en marcha. Al soltarlo se cierran el audio y el MIDI.
pub struct Live {
    pub shared: Arc<Shared>,
    pub output: Output,
    /// `false` si se arrancó sin tarjeta de sonido.
    pub audio: bool,
    midi: Arc<Mutex<Vec<Device>>>,
    reload: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

impl Live {
    pub fn start(options: LiveOptions) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let running = Arc::new(AtomicBool::new(true));
        let output = if options.audio {
            start_audio(shared.clone(), running.clone(), options.buffer)?
        } else {
            start_clock(shared.clone(), running.clone())
        };
        let midi = Arc::new(Mutex::new(vec![]));
        let reload = Arc::new(AtomicBool::new(false));
        if options.midi {
            let (shared, running, devices) = (shared.clone(), running.clone(), midi.clone());
            let reload = reload.clone();
            thread::spawn(move || watch_midi(&shared, &running, &reload, &devices));
        }
        Ok(Self {
            shared,
            output,
            audio: options.audio,
            midi,
            reload,
            running,
        })
    }

    /// Teclados conectados ahora mismo.
    pub fn midi_devices(&self) -> Vec<Device> {
        self.midi.lock().expect("lista MIDI").clone()
    }

    /// Vuelve a preguntar a los controladores qué programa usan.
    pub fn reload_midi(&self) {
        self.reload.store(true, Relaxed);
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.running.store(false, Relaxed);
    }
}

fn start_audio(shared: Arc<Shared>, running: Arc<AtomicBool>, buffer: u32) -> Result<Output> {
    let (ready, result) = mpsc::channel();
    // El stream vive en su propio hilo porque en algunos sistemas no se puede mover entre hilos.
    thread::spawn(move || match open_stream(shared, buffer) {
        Ok((stream, output)) => {
            let _ = ready.send(Ok(output));
            while running.load(Relaxed) {
                thread::sleep(Duration::from_millis(100));
            }
            drop(stream);
        }
        Err(e) => drop(ready.send(Err(e))),
    });
    result.recv().context("el hilo de audio no ha arrancado")?
}

fn open_stream(shared: Arc<Shared>, buffer: u32) -> Result<(cpal::Stream, Output)> {
    let device = cpal::default_host()
        .default_output_device()
        .context("no hay salida de audio")?;
    let supported = device
        .default_output_config()
        .context("la salida de audio no responde")?;
    let mut config = supported.config();
    if let SupportedBufferSize::Range { min, max } = supported.buffer_size() {
        config.buffer_size = BufferSize::Fixed(buffer.clamp(*min, *max));
    }
    let output = Output {
        device: device.to_string(),
        rate: config.sample_rate,
    };
    let open = |config: cpal::StreamConfig| {
        let engine = Engine::new(shared.clone());
        match supported.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, config, engine),
            SampleFormat::I16 => stream::<i16>(&device, config, engine),
            SampleFormat::I32 => stream::<i32>(&device, config, engine),
            SampleFormat::U16 => stream::<u16>(&device, config, engine),
            other => anyhow::bail!("formato de audio {other} no compatible"),
        }
    };
    // Hay dispositivos que rechazan un tamaño que dicen admitir: se reintenta con el suyo.
    let stream = open(config).or_else(|_| {
        open(cpal::StreamConfig {
            buffer_size: BufferSize::Default,
            ..config
        })
    })?;
    stream.play().context("no puedo iniciar el audio")?;
    Ok((stream, output))
}

fn stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut engine: Engine,
) -> Result<cpal::Stream> {
    let channels = usize::from(config.channels);
    let mut block = [[0.0f32; 2]; MAX_BLOCK];
    let callback = move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
        for chunk in data.chunks_mut(MAX_BLOCK * channels) {
            let frames = chunk.len() / channels;
            engine.process(&mut block[..frames]);
            for (out, [left, right]) in chunk.chunks_exact_mut(channels).zip(&block) {
                match out {
                    [mono] => *mono = T::from_sample((left + right) * 0.5),
                    [l, r, rest @ ..] => {
                        *l = T::from_sample(*left);
                        *r = T::from_sample(*right);
                        rest.fill(T::from_sample(0.0));
                    }
                    [] => {}
                }
            }
        }
    };
    let on_error = |e| eprintln!("audio: {e}");
    Ok(device.build_output_stream(config, callback, on_error, None)?)
}

/// Sustituye a la tarjeta de sonido: avanza el motor al ritmo del reloj.
fn start_clock(shared: Arc<Shared>, running: Arc<AtomicBool>) -> Output {
    const RATE: u32 = 48_000;
    thread::spawn(move || {
        let mut engine = Engine::new(shared);
        let mut block = [[0.0; 2]; 256];
        let begin = Instant::now();
        let mut blocks = 0u64;
        while running.load(Relaxed) {
            engine.process(&mut block);
            blocks += 1;
            let due = Duration::from_micros(blocks * 256 * 1_000_000 / u64::from(RATE));
            thread::sleep(due.saturating_sub(begin.elapsed()));
        }
    });
    Output {
        device: "sin audio".into(),
        rate: RATE,
    }
}

/// Nombres de las entradas MIDI que se conectarían.
pub fn midi_inputs() -> Result<Vec<String>> {
    let input = MidiInput::new(MIDI_CLIENT)?;
    let names = input
        .ports()
        .iter()
        .filter_map(|p| input.port_name(p).ok())
        .collect::<Vec<_>>();
    Ok(names.into_iter().filter(|n| is_keyboard(n)).collect())
}

fn is_keyboard(name: &str) -> bool {
    // Puertos internos del sistema, no dispositivos.
    !["Midi Through", "PipeWire", MIDI_CLIENT]
        .iter()
        .any(|system| name.contains(system))
}

type Connection = (MidiInputConnection<()>, Arc<Mutex<Layout>>);

/// Conecta cualquier teclado que aparezca y olvida los que se desenchufan.
fn watch_midi(
    shared: &Arc<Shared>,
    running: &AtomicBool,
    reload: &AtomicBool,
    devices: &Mutex<Vec<Device>>,
) {
    let mut connected: HashMap<String, Connection> = HashMap::new();
    while running.load(Relaxed) {
        match midi_inputs() {
            Ok(present) => {
                let reload = reload.swap(false, Relaxed);
                connected.retain(|name, _| present.contains(name));
                for name in &present {
                    let new = !connected.contains_key(name);
                    if new {
                        match connect(name, shared.clone()) {
                            Ok(connection) => drop(connected.insert(name.clone(), connection)),
                            Err(e) => eprintln!("MIDI: no puedo abrir '{name}': {e}"),
                        }
                    }
                    // La respuesta llega por la entrada, que ya está escuchando.
                    if (new || reload)
                        && is_mpk_mini_3(name)
                        && let Err(e) = ask_program(name)
                    {
                        eprintln!("MIDI: no puedo leer el programa de '{name}': {e}");
                    }
                }
                let mut list: Vec<_> = connected
                    .iter()
                    .map(|(name, (_, layout))| Device {
                        name: name.clone(),
                        layout: layout.lock().expect("reparto MIDI").clone(),
                    })
                    .collect();
                list.sort_by(|a, b| a.name.cmp(&b.name));
                *devices.lock().expect("lista MIDI") = list;
            }
            Err(e) => {
                eprintln!("MIDI no disponible: {e}");
                return;
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn connect(name: &str, shared: Arc<Shared>) -> Result<Connection> {
    let input = MidiInput::new(MIDI_CLIENT)?;
    let ports = input.ports();
    let port = ports
        .iter()
        .find(|p| input.port_name(p).is_ok_and(|n| n == name));
    let port = port.context("se ha desconectado")?;
    let layout = Arc::new(Mutex::new(Layout::default()));
    let known = layout.clone();
    let on_message = move |_: u64, bytes: &[u8], _: &mut ()| {
        let mut layout = known.lock().expect("reparto MIDI");
        if let Some(read) = Layout::parse(bytes) {
            *layout = read;
            return;
        }
        let (message, control) = layout.read(bytes, shared.full_velocity.load(Relaxed));
        if let Some(message) = message {
            let _ = shared.inbox.push(message);
        }
        if let Some(control) = control {
            let _ = shared.controls.push(control);
        }
    };
    let connection = input
        .connect(port, "entrada", on_message, ())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((connection, layout))
}

fn ask_program(name: &str) -> Result<()> {
    let output = MidiOutput::new(MIDI_CLIENT)?;
    let ports = output.ports();
    let named = |exact: bool| {
        ports.iter().find(|p| {
            output
                .port_name(p)
                .is_ok_and(|n| if exact { n == name } else { is_mpk_mini_3(&n) })
        })
    };
    // En Windows la entrada y la salida pueden llamarse distinto.
    let port = named(true).or_else(|| named(false));
    let port = port.context("no tiene salida")?;
    let mut connection = output
        .connect(port, "consulta")
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    connection.send(&QUERY)?;
    // Cerrar enseguida puede perder el mensaje por el camino.
    thread::sleep(Duration::from_millis(100));
    Ok(())
}
