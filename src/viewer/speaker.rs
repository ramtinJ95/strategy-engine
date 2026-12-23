//! The sound device of a window. A thread of its own opens it, holds it and
//! lets it go, so the window never waits for one and runs on without. The
//! device asks for samples when it needs them, and the mix makes them there
//! from the levels the window last sent.
use crate::sound::{Levels, Mix};
use cpal::{
    ErrorKind, FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering::Relaxed},
    mpsc::{self, Receiver, Sender},
};

/// What the panel and a reply say where nothing can play.
pub(super) const NO_OUTPUT: &str = "No sound output";
/// The words for each state of a speaker, by its number.
const SAYS: [&str; 3] = [
    NO_OUTPUT,
    "Opening the sound output",
    "Plays on this computer",
];
const LOST: u8 = 0;
const OPENING: u8 = 1;
const PLAYS: u8 = 2;

/// What to play, and the share of it that is let through.
type Heard = (Levels, f32);

pub(super) struct Speaker {
    levels: Sender<Heard>,
    sent: Option<Heard>,
    end: Sender<()>,
    state: Arc<AtomicU8>,
}

impl Speaker {
    /// The device the system plays on by default.
    pub fn open() -> Self {
        Self::with(stream)
    }

    /// Hold what `open` returns until this speaker goes or it is lost, which
    /// it says by the sender it is given.
    fn with<S>(
        open: impl FnOnce(Receiver<Heard>, Sender<()>) -> Result<S, cpal::Error> + Send + 'static,
    ) -> Self {
        let (levels, heard) = mpsc::channel();
        let (end, ended) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(OPENING));
        let (lost, now) = (end.clone(), state.clone());
        let run = move || {
            match open(heard, lost) {
                Ok(_held) => {
                    now.store(PLAYS, Relaxed);
                    let _ = ended.recv();
                }
                Err(e) => eprintln!("{NO_OUTPUT}: {e}"),
            }
            now.store(LOST, Relaxed);
        };
        if let Err(e) = std::thread::Builder::new()
            .name("speaker".into())
            .spawn(run)
        {
            eprintln!("{NO_OUTPUT}: {e}");
            state.store(LOST, Relaxed);
        }
        Self {
            levels,
            sent: None,
            end,
            state,
        }
    }

    pub fn play(&mut self, levels: Levels, master: f32) {
        let heard = (levels, master);
        if self.sent.as_ref() != Some(&heard) {
            // Nobody listens once the device is lost, and the panel says so.
            let _ = self.levels.send(heard.clone());
            self.sent = Some(heard);
        }
    }

    /// Whether it plays, or may yet.
    pub fn sounds(&self) -> bool {
        self.state.load(Relaxed) != LOST
    }

    pub fn says(&self) -> &'static str {
        SAYS[usize::from(self.state.load(Relaxed))]
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        let _ = self.end.send(());
    }
}

fn stream(heard: Receiver<Heard>, lost: Sender<()>) -> Result<cpal::Stream, cpal::Error> {
    let device = (cpal::default_host().default_output_device())
        .ok_or(cpal::Error::from(ErrorKind::DeviceNotAvailable))?;
    let config = device.default_output_config()?;
    let build = match config.sample_format() {
        SampleFormat::F32 => play::<f32>,
        SampleFormat::I16 => play::<i16>,
        SampleFormat::I24 => play::<cpal::I24>,
        SampleFormat::I32 => play::<i32>,
        _ => return Err(ErrorKind::UnsupportedConfig.into()),
    };
    let stream = build(&device, config.into(), heard, lost)?;
    stream.play()?;
    Ok(stream)
}

fn play<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    heard: Receiver<Heard>,
    lost: Sender<()>,
) -> Result<cpal::Stream, cpal::Error> {
    let mut mix = Mix::new(config.sample_rate);
    let mut now = Heard::default();
    let mut one = Vec::new();
    let channels = usize::from(config.channels);
    let fill = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
        while let Ok(next) = heard.try_recv() {
            now = next;
        }
        one.resize(out.len() / channels, 0.);
        mix.fill(&now.0, now.1, &mut one);
        for (all, sample) in out.chunks_mut(channels).zip(&one) {
            all.fill(T::from_sample(*sample));
        }
    };
    let failed = move |e: cpal::Error| match e.kind() {
        // It plays on after these.
        ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => {}
        _ => {
            eprintln!("Sound output lost: {e}");
            let _ = lost.send(());
        }
    };
    device.build_output_stream(config, fill, failed, None)
}

#[test]
fn a_lost_device_is_said_and_looked_for_again() {
    let until = |s: &Speaker, words: &str| {
        let start = std::time::Instant::now();
        while s.says() != words {
            assert!(start.elapsed().as_secs() < 10, "{} not {words}", s.says());
            std::thread::yield_now();
        }
    };
    let (give, take) = mpsc::channel();
    let speaker = Speaker::with(move |heard, lost| {
        give.send(lost).unwrap();
        Ok(heard)
    });
    until(&speaker, "Plays on this computer");
    let mut sound = super::sound::Sound::with(speaker);
    sound.play(Levels::default());
    take.recv().unwrap().send(()).unwrap();
    until(sound.speaker().unwrap(), NO_OUTPUT);
    // The window goes on, and says so, until sound is turned on again.
    sound.play(Levels::default());
    assert_eq!(sound.output(), NO_OUTPUT);
    for on in [false, true] {
        assert!(sound.set(&super::Control::Sound { on }).unwrap());
    }
    assert!(sound.speaker().is_none());

    let none = Speaker::with::<()>(|_, _| Err(ErrorKind::DeviceNotAvailable.into()));
    until(&none, NO_OUTPUT);
}
