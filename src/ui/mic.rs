// SPDX-License-Identifier: GPL-3.0-only
//! Which GStreamer element records from the microphone, and an end that always comes (the same file in every app that
//! records with a pipeline of its own). The phone's sound service may be gone, or there and not answering: a call that
//! reaches it then waits for as long as that lasts, and the app would stand still with it.
use std::time::Duration;

use gst::prelude::*;

/// How long the sound service gets to answer; it takes well under a second.
const PATIENCE: Duration = Duration::from_secs(2);

/// The first one that opens, or None when there is no microphone to be had. (Not "autoaudiosrc": without a sound service
/// it ends up at OpenAL's, which fails, and then never comes back when it's told to stop.)
pub fn source() -> Option<&'static str> {
    // (ALSA goes through the same service: when that doesn't answer, asking again is no use.)
    match in_time(PATIENCE, || opens("pulsesrc"))? {
        true => Some("pulsesrc"),
        false => in_time(PATIENCE, || opens("alsasrc"))?.then_some("alsasrc"),
    }
}

/// Ends the recording. With `whole` the file is completed first: the sound still on its way is written, and its end.
pub fn finish(pipeline: &gst::Pipeline, whole: bool) {
    let p = pipeline.clone();
    in_time(PATIENCE * 3, move || {
        if whole && p.send_event(gst::event::Eos::new()) && let Some(bus) = p.bus() {
            let _ = bus.timed_pop_filtered(gst::ClockTime::from_seconds(3), &[gst::MessageType::Eos, gst::MessageType::Error]);
        }
        let _ = p.set_state(gst::State::Null);
    });
}

fn opens(name: &str) -> bool {
    let Ok(e) = gst::ElementFactory::make(name).build() else { return false };
    let ok = e.set_state(gst::State::Ready).is_ok();
    let _ = e.set_state(gst::State::Null);
    ok
}

/// What `f` gives, or None when it isn't done by then (it goes on by itself, on its own thread).
fn in_time<T: Send + 'static>(patience: Duration, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(patience).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_waits_for_ever() {
        assert_eq!(in_time(Duration::from_secs(60), || 7), Some(7));
        assert_eq!(in_time(Duration::from_millis(50), || std::thread::sleep(Duration::from_secs(60))), None);
    }

    #[test]
    fn a_recording_ends_whole() {
        gst::init().unwrap();
        let f = std::env::temp_dir().join(format!("mic-{}.wav", std::process::id()));
        let line = format!("audiotestsrc is-live=true ! audio/x-raw,format=S16LE,rate=8000,channels=1 ! wavenc ! filesink location=\"{}\"", f.display());
        let Ok(p) = gst::parse::launch(&line) else { return };
        let p = p.downcast::<gst::Pipeline>().unwrap();
        p.set_state(gst::State::Playing).unwrap();
        assert!(p.state(gst::ClockTime::from_seconds(60)).0.is_ok());
        std::thread::sleep(Duration::from_millis(500));
        finish(&p, true);
        let b = std::fs::read(&f).unwrap();
        let _ = std::fs::remove_file(&f);
        // The header is written again at the end, with the real length in it.
        assert!(b.len() > 44 && u32::from_le_bytes([b[40], b[41], b[42], b[43]]) as usize == b.len() - 44, "{}", b.len());
        assert_eq!(p.current_state(), gst::State::Null);
    }
}
