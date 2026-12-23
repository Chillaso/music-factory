//! Un teclado MIDI virtual hace el papel del Akai: aparece, toca y se desenchufa.
//! Windows no permite puertos virtuales, y sin servicio MIDI (CI) la prueba se salta.
#![cfg(unix)]

use std::sync::atomic::Ordering::Relaxed;
use std::thread::sleep;
use std::time::{Duration, Instant};

use mf_audio::{Live, LiveOptions, Message, Program, starter_kit};
use mf_core::{Author, Project, Session};
use midir::{MidiOutput, os::unix::VirtualOutput};

const NAME: &str = "MF Prueba MPK mini";

fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let begin = Instant::now();
    while !condition() {
        assert!(
            begin.elapsed() < Duration::from_secs(5),
            "no ha ocurrido: {what}"
        );
        sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_keyboard_connects_by_itself_and_plays() {
    let Ok(output) = MidiOutput::new("MF Prueba") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new(Project::new("x")).unwrap();
    let (song, _) = session
        .prepare(starter_kit(dir.path()).unwrap(), None)
        .unwrap();
    session.commit(song.into(), Author::Human, String::new());
    let mut library = mf_audio::Library::new(dir.path());
    let live = Live::start(LiveOptions {
        audio: false,
        midi: true,
        buffer: 256,
    })
    .unwrap();
    let program = Program::build(
        session.project(),
        &mut library,
        live.output.rate,
        Some("chords"),
        Some("drums"),
    )
    .unwrap();
    assert!(
        live.shared
            .inbox
            .push(Message::Program(program.into()))
            .is_ok()
    );

    // Se enchufa con el programa ya en marcha.
    let mut keyboard = output.create_virtual(NAME).unwrap();
    let connected = || live.midi_devices().iter().any(|d| d.name.contains(NAME));
    wait_for("conexión", connected);
    keyboard.send(&[0x90, 60, 100]).unwrap();
    wait_for("la nota suena", || live.shared.voices() == 1);
    assert!(live.shared.take_peak() > 0.0);
    keyboard.send(&[0x80, 60, 0]).unwrap();
    wait_for("la nota se apaga", || live.shared.voices() == 0);

    // Un toque flojo suena tan fuerte como uno a tope, salvo que se pida lo contrario.
    let mut loudness = |force: u8, full: bool| {
        live.shared.full_velocity.store(full, Relaxed);
        live.shared.take_peak();
        keyboard.send(&[0x90, 60, force]).unwrap();
        wait_for("la nota suena", || live.shared.voices() == 1);
        sleep(Duration::from_millis(150));
        keyboard.send(&[0x80, 60, 0]).unwrap();
        wait_for("la nota se apaga", || live.shared.voices() == 0);
        live.shared.take_peak()
    };
    let (hard, soft, by_force) = (loudness(127, true), loudness(30, true), loudness(30, false));
    assert!((soft / hard - 1.0).abs() < 0.1, "{soft} y {hard}");
    assert!(by_force < hard * 0.2, "{by_force} y {hard}");

    drop(keyboard);
    wait_for("desconexión", || !connected());
}
