//! Pruebas del camino completo: canción -> motor -> audio.

use std::path::Path;
use std::sync::Arc;

use mf_audio::*;
use mf_core::{Author, Command, IdeaKind, IdeaRequest, Project, Session, Style, suggest};

const RATE: u32 = 48_000;

fn starter(dir: &Path) -> Session {
    let mut session = Session::new(Project::new("prueba")).unwrap();
    apply(&mut session, starter_kit(dir).unwrap());
    session
}

fn apply(session: &mut Session, commands: Vec<Command>) {
    let (next, _) = session.prepare(commands, None).unwrap();
    session.commit(next.into(), Author::Human, String::new());
}

fn json(session: &mut Session, commands: &str) {
    apply(session, serde_json::from_str(commands).unwrap());
}

fn program(session: &Session, dir: &Path) -> Program {
    Program::build(
        session.project(),
        &mut Library::new(dir),
        RATE,
        Some("chords"),
        Some("drums"),
    )
    .unwrap()
}

fn loudness(frames: &[[f32; 2]]) -> f32 {
    (frames.iter().flatten().map(|s| s * s).sum::<f32>() / (frames.len() * 2) as f32).sqrt()
}

fn second(audio: &SampleData, from: f64, to: f64) -> &[[f32; 2]] {
    &audio.frames[(from * f64::from(RATE)) as usize..(to * f64::from(RATE)) as usize]
}

#[test]
fn a_song_made_from_ideas_renders_without_clipping() {
    let dir = tempfile::tempdir().unwrap();
    for style in [Style::Lofi, Style::House, Style::Trap, Style::Pop] {
        let mut s = starter(dir.path());
        for kind in [IdeaKind::Chords, IdeaKind::Drums, IdeaKind::Bass] {
            let request = IdeaRequest {
                kind,
                style,
                track_id: None,
                start: 0.0,
            };
            let idea = suggest(s.project(), &request).unwrap().remove(0);
            apply(&mut s, idea.commands);
        }
        let result = render(program(&s, dir.path())).unwrap();
        // 16 negras a 90 BPM son 10,67 segundos, más la cola.
        assert!(result.audio.frames.len() as f64 / f64::from(RATE) > 10.6);
        assert!(loudness(second(&result.audio, 0.0, 10.0)) > 0.02);
        assert!(
            result.peak > 0.2 && result.peak < 1.0,
            "{style:?}: pico {}",
            result.peak
        );
    }
}

#[test]
fn notes_start_and_stop_when_they_should() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = starter(dir.path());
    json(
        &mut s,
        r#"[{"type":"update_project","set":{"tempo":60}},
        {"type":"add_clip","track_id":"chords","name":"x","start":1,"length":4,
         "notes":[{"pitch":60,"start":0,"length":1}]}]"#,
    );
    let audio = render(program(&s, dir.path())).unwrap().audio;
    assert_eq!(loudness(second(&audio, 0.0, 0.999)), 0.0);
    assert!(loudness(second(&audio, 1.0, 2.0)) > 0.02);
    assert_eq!(
        loudness(second(&audio, 2.3, 4.0)),
        0.0,
        "la nota se apaga tras soltarla"
    );
}

#[test]
fn muting_and_deleting_while_playing_leaves_no_stuck_notes() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = starter(dir.path());
    json(
        &mut s,
        r#"[{"type":"add_clip","track_id":"chords","name":"x","start":0,"length":16,
        "notes":[{"pitch":60,"start":0,"length":16}]}]"#,
    );
    let shared = Arc::new(Shared::default());
    let mut engine = Engine::new(shared.clone());
    let send = |m| assert!(shared.inbox.push(m).is_ok());
    let mut block = vec![[0.0; 2]; 4_800];
    send(Message::Program(program(&s, dir.path()).into()));
    send(Message::Play);
    engine.process(&mut block);
    assert!(loudness(&block) > 0.0);

    // Quitar otra pista cambia los índices, pero la nota sigue sonando.
    json(&mut s, r#"[{"type":"remove_track","id":"drums"}]"#);
    send(Message::Program(program(&s, dir.path()).into()));
    engine.process(&mut block);
    assert!(loudness(&block) > 0.0);

    json(&mut s, r#"[{"type":"remove_track","id":"chords"}]"#);
    send(Message::Program(program(&s, dir.path()).into()));
    engine.process(&mut block);
    assert_eq!(loudness(&block), 0.0);
    assert!(engine.is_silent());
}

#[test]
fn loop_repeats_and_live_playing_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = starter(dir.path());
    json(
        &mut s,
        r#"[{"type":"update_project","set":{"tempo":60}},
        {"type":"set_loop","region":{"start":0,"end":1}}]"#,
    );
    let shared = Arc::new(Shared::default());
    let mut engine = Engine::new(shared.clone());
    let send = |m| assert!(shared.inbox.push(m).is_ok());
    let mut block = vec![[0.0; 2]; 12_000];
    send(Message::Program(program(&s, dir.path()).into()));
    send(Message::Metronome(true));
    send(Message::Record(true));
    send(Message::Play);
    (0..5).for_each(|_| engine.process(&mut block));
    assert_eq!(
        engine.position(),
        12_000,
        "1,25 vueltas a un bucle de un segundo"
    );

    send(Message::Note {
        track: None,
        pitch: 64,
        velocity: 90,
    });
    engine.process(&mut block);
    send(Message::Note {
        track: None,
        pitch: 64,
        velocity: 0,
    });
    engine.process(&mut block);
    assert_eq!(
        shared.recorded.pop(),
        Some(RecordedNote {
            beat: 0.25,
            pitch: 64,
            velocity: 90,
            pad: false,
        })
    );
    assert_eq!(
        shared.recorded.pop(),
        Some(RecordedNote {
            beat: 0.5,
            pitch: 64,
            velocity: 0,
            pad: false,
        })
    );
    assert_eq!(shared.live_notes(), 1);

    // El pad 1 toca el primer sonido de la batería, aunque el teclado esté en los acordes.
    send(Message::Pad {
        index: 0,
        pitch: 99,
        velocity: 100,
    });
    engine.process(&mut block);
    let hit = shared.recorded.pop().unwrap();
    assert!(hit.pad);
    let kit = {
        let project = s.project();
        let track = project.track("drums").unwrap();
        project.instrument(&track.instrument_id).unwrap().pads()
    };
    assert_eq!(hit.pitch, kit[0]);
}

#[test]
fn sampler_picks_the_right_mode() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = starter(dir.path());
    let load = |name: &str| SampleData::load(&dir.path().join("samples").join(name)).unwrap();
    let build = |sample: &SampleData| {
        let files = [("samples/x.wav".to_owned(), sample)];
        let (command, mode) = build_sampler("x", None, &files, SamplerMode::Auto).unwrap();
        let Command::AddInstrument { zones, .. } = command else {
            panic!()
        };
        (mode, zones)
    };

    let (mode, zones) = build(&load("keys_c4.wav"));
    assert_eq!((mode, zones[0].root), (SamplerMode::Keys, 60));
    assert!(zones[0].tune_cents.abs() < 5.0);
    assert_eq!(build(&load("snare.wav")).0, SamplerMode::Kit);

    // Un ritmo exportado por la propia aplicación se vuelve a cortar en sus golpes.
    json(
        &mut s,
        r#"[{"type":"add_clip","track_id":"drums","name":"x","start":0,"length":4,"notes":[
        {"pitch":36,"start":0,"length":1},{"pitch":38,"start":1,"length":1},
        {"pitch":36,"start":2,"length":1},{"pitch":38,"start":3,"length":1}]}]"#,
    );
    let path = dir.path().join("beat.wav");
    write_wav(&path, &render(program(&s, dir.path())).unwrap().audio).unwrap();
    let (mode, zones) = build(&SampleData::load(&path).unwrap());
    assert_eq!((mode, zones.len()), (SamplerMode::Slices, 4));
    assert_eq!(
        zones.iter().map(|z| z.low).collect::<Vec<_>>(),
        [36, 37, 38, 39]
    );
}

#[test]
fn midi_export_is_a_valid_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = starter(dir.path());
    json(
        &mut s,
        r#"[{"type":"add_clip","track_id":"chords","name":"x","start":4,"length":4,
        "notes":[{"pitch":60,"start":0,"length":1},{"pitch":60,"start":1,"length":1}]}]"#,
    );
    let bytes = to_midi(s.project()).unwrap();
    let smf = midly::Smf::parse(&bytes).unwrap();
    assert_eq!(smf.tracks.len(), 4);
    let ticks: Vec<u32> = smf.tracks[3].iter().map(|e| e.delta.as_int()).collect();
    assert_eq!(ticks, [0, 1920, 480, 0, 480, 0]);
}
