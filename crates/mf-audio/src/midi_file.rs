use anyhow::Result;
use mf_core::Project;
use midly::num::{u4, u7, u15, u24, u28};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};

const TICKS_PER_BEAT: u16 = 480;

/// Archivo MIDI estándar con una pista por pista, para abrirlo en cualquier otro DAW.
pub fn to_midi(project: &Project) -> Result<Vec<u8>> {
    let mut smf = Smf::new(Header::new(
        Format::Parallel,
        Timing::Metrical(u15::new(TICKS_PER_BEAT)),
    ));
    let micros = (60_000_000.0 / project.tempo).round() as u32;
    let beats = project.beats_per_bar as u8;
    smf.tracks.push(track(vec![
        (
            0,
            TrackEventKind::Meta(MetaMessage::Tempo(u24::new(micros))),
        ),
        (
            0,
            TrackEventKind::Meta(MetaMessage::TimeSignature(beats, 2, 24, 8)),
        ),
    ]));
    let tick = |beat: f64| (beat * f64::from(TICKS_PER_BEAT)).round() as u32;
    for (index, t) in project.tracks.iter().enumerate() {
        let channel = u4::new((index % 16) as u8);
        let midi = |message| TrackEventKind::Midi { channel, message };
        let mut events = vec![(
            0,
            TrackEventKind::Meta(MetaMessage::TrackName(t.name.as_bytes())),
        )];
        for clip in &t.clips {
            for n in clip.notes.iter().filter(|n| n.start < clip.length) {
                let start = clip.start + n.start;
                let end = start + n.length.min(clip.length - n.start);
                let (key, vel) = (u7::new(n.pitch), u7::new(n.velocity));
                events.push((tick(start), midi(MidiMessage::NoteOn { key, vel })));
                let off = MidiMessage::NoteOff {
                    key,
                    vel: u7::new(0),
                };
                events.push((tick(end).max(tick(start) + 1), midi(off)));
            }
        }
        smf.tracks.push(track(events));
    }
    let mut bytes = vec![];
    smf.write_std(&mut bytes)?;
    Ok(bytes)
}

fn track(mut events: Vec<(u32, TrackEventKind)>) -> Vec<TrackEvent> {
    // A igual tiempo, soltar va antes que pulsar para que las notas repetidas no se corten.
    let is_on = |k: &TrackEventKind| {
        matches!(
            k,
            TrackEventKind::Midi {
                message: MidiMessage::NoteOn { .. },
                ..
            }
        )
    };
    events.sort_by_key(|(tick, kind)| (*tick, is_on(kind)));
    let mut last = 0;
    let mut track: Vec<TrackEvent> = events
        .into_iter()
        .map(|(tick, kind)| {
            let delta = u28::new(tick - last);
            last = tick;
            TrackEvent { delta, kind }
        })
        .collect();
    track.push(TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
    });
    track
}
