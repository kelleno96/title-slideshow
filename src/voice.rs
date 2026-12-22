//! Voice commands: "slideshow pause", "slideshow play", "slideshow back".
//!
//! Sound is analysed on this computer by a small built-in model, and is never
//! stored or sent anywhere.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use eframe::egui;
use sherpa_onnx::{
    LinearResampler, OfflineRecognizer, OfflineRecognizerConfig, VadModelConfig, VoiceActivityDetector,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Pause,
    Play,
    Back,
}

/// The rate the models work at.
const RATE: u32 = 16_000;
const LEAD_IN: usize = RATE as usize * 4 / 10;

const MODEL: [(&str, &[u8]); 4] = [
    ("vad.onnx", include_bytes!("../assets/voice/vad.onnx")),
    ("encoder_model.ort", include_bytes!("../assets/voice/encoder_model.ort")),
    ("decoder_model_merged.ort", include_bytes!("../assets/voice/decoder_model_merged.ort")),
    ("tokens.txt", include_bytes!("../assets/voice/tokens.txt")),
];

/// Cuts sound into spoken phrases, and writes each phrase out as text.
struct Recognizer {
    phrases: VoiceActivityDetector,
    writer: OfflineRecognizer,
    /// The latest sound, ending at sample number `heard`.
    recent: Vec<f32>,
    heard: usize,
}

impl Recognizer {
    fn new() -> Result<Self, String> {
        // The engine only reads its models from files, so unpack them first.
        let dir = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("TitleSlideshow");
        let file = |name: &str| Some(dir.join(name).to_string_lossy().into_owned());
        for (name, bytes) in MODEL {
            unpack(&dir.join(name), bytes).map_err(|e| format!("can't unpack model: {e}"))?;
        }
        let mut vad = VadModelConfig { sample_rate: RATE as i32, ..Default::default() };
        vad.silero_vad.model = file("vad.onnx");
        vad.silero_vad.threshold = 0.4;
        vad.silero_vad.min_silence_duration = 0.35;
        vad.silero_vad.min_speech_duration = 0.25;
        vad.silero_vad.max_speech_duration = 6.0;
        let mut asr = OfflineRecognizerConfig::default();
        asr.model_config.moonshine.encoder = file("encoder_model.ort");
        asr.model_config.moonshine.merged_decoder = file("decoder_model_merged.ort");
        asr.model_config.tokens = file("tokens.txt");
        asr.model_config.num_threads = 2;
        let failed = "can't start speech recognition";
        Ok(Self {
            phrases: VoiceActivityDetector::create(&vad, 30.0).ok_or(failed)?,
            writer: OfflineRecognizer::create(&asr).ok_or(failed)?,
            recent: Vec::new(),
            heard: 0,
        })
    }

    /// Takes sound at `RATE`; returns the text of each phrase that just ended.
    fn hear(&mut self, samples: &[f32]) -> Vec<String> {
        self.phrases.accept_waveform(samples);
        self.recent.extend(samples);
        self.heard += samples.len();
        let excess = self.recent.len().saturating_sub(10 * RATE as usize);
        self.recent.drain(..excess);
        let mut texts = Vec::new();
        while let Some(phrase) = self.phrases.front() {
            self.phrases.pop();
            let stream = self.writer.create_stream();
            // Phrases get cut too late for soft sounds like the "sl" in "slideshow",
            // so start a little earlier.
            let start = (phrase.start().max(0) as usize).saturating_sub(LEAD_IN);
            let oldest = self.heard - self.recent.len();
            let from = start.saturating_sub(oldest).min(self.recent.len());
            let to = (start + LEAD_IN + phrase.samples().len() + LEAD_IN / 2).saturating_sub(oldest);
            let sound = &self.recent[from..to.clamp(from, self.recent.len())];
            // Even out quiet microphones and people standing far away.
            let peak = sound.iter().fold(0.01, |m: f32, s| m.max(s.abs()));
            let sound: Vec<f32> = sound.iter().map(|s| s * 0.7 / peak).collect();
            stream.accept_waveform(RATE as i32, &sound);
            self.writer.decode(&stream);
            texts.extend(stream.get_result().map(|r| r.text));
        }
        texts
    }
}

/// Spellings of each command as speech recognition tends to write them.
const COMMANDS: [(Command, &str); 5] = [
    (Command::Pause, "slideshow pause"),
    (Command::Pause, "slideshow paws"),
    (Command::Pause, "slideshow pass"),
    (Command::Play, "slideshow play"),
    (Command::Back, "slideshow back"),
];

/// The command a phrase sounds like. Such short phrases are often misheard, as in
/// "slight show back", so this compares sounds rather than spelling.
fn command(text: &str) -> Option<Command> {
    let words: Vec<_> = text.split_whitespace().collect();
    // Usually the command is the whole phrase. After other words, be stricter.
    (words.len().saturating_sub(5)..words.len()).find_map(|from| {
        let sounds = sounds(&words[from..].concat());
        if !(5..=18).contains(&sounds.len()) {
            return None;
        }
        let mut best = [(Command::Pause, f32::MAX), (Command::Play, f32::MAX), (Command::Back, f32::MAX)];
        for (command, spelling) in COMMANDS {
            let d = difference(&sounds, &self::sounds(spelling));
            let entry = best.iter_mut().find(|(c, _)| *c == command)?;
            entry.1 = entry.1.min(d);
        }
        best.sort_by(|a, b| a.1.total_cmp(&b.1));
        let limit = if from == 0 { 2.5 } else { 1.2 };
        (best[0].1 <= limit && best[1].1 - best[0].1 >= 0.3).then_some(best[0].0)
    })
}

/// Reduces English spelling to roughly one letter per sound; `S` is "sh".
fn sounds(text: &str) -> Vec<char> {
    const RULES: [(&str, &str); 21] = [
        ("tion", "Sn"), ("sch", "S"), ("sh", "S"), ("ch", "S"), ("igh", "i"), ("ough", "o"),
        ("ph", "f"), ("th", "d"), ("ck", "k"), ("wh", "w"), ("aw", "o"), ("au", "o"),
        ("ow", "o"), ("ou", "o"), ("oa", "o"), ("ore", "o"), ("ay", "e"), ("ai", "e"),
        ("ea", "i"), ("ee", "i"), ("qu", "kw"),
    ];
    let mut text: String =
        text.to_lowercase().chars().filter(char::is_ascii_alphabetic).collect();
    for (from, to) in RULES {
        text = text.replace(from, to);
    }
    let mut sounds: Vec<char> = text
        .chars()
        .map(|c| match c {
            'c' | 'q' | 'g' | 'x' => 'k',
            'z' | 'j' => 's',
            'y' => 'i',
            c => c,
        })
        .collect();
    sounds.dedup();
    sounds
}

/// Edit distance in which similar sounds, and vowels, count for less.
fn difference(a: &[char], b: &[char]) -> f32 {
    const NEAR: [&str; 10] = ["dt", "pb", "kg", "sS", "fv", "fp", "mn", "bf", "lr", "dl"];
    let soft = |c: char| "aeiouhwr".contains(c);
    let gap = |c: char| if soft(c) { 0.35 } else { 0.8 };
    let swap = |x: char, y: char| match (x, y) {
        _ if x == y => 0.0,
        _ if soft(x) && soft(y) => 0.35,
        _ if NEAR.iter().any(|n| n.contains(x) && n.contains(y)) => 0.3,
        _ => 1.0,
    };
    let mut row = vec![0.0_f32];
    for &y in b {
        row.push(row[row.len() - 1] + gap(y));
    }
    for &x in a {
        let mut next = vec![row[0] + gap(x)];
        for (j, &y) in b.iter().enumerate() {
            next.push((row[j + 1] + gap(x)).min(next[j] + gap(y)).min(row[j] + swap(x, y)));
        }
        row = next;
    }
    row[b.len()]
}

fn unpack(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
    // Never leave a half-written file: the engine crashes on those.
    let partial = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

/// What the listener is up to, for showing to the user.
#[derive(Clone, Default)]
pub struct Status {
    /// Every microphone, as (id, name).
    pub microphones: Vec<(String, String)>,
    pub error: Option<String>,
}

/// Listens in the background until dropped.
pub struct Listener {
    commands: Receiver<Command>,
    status: Arc<Mutex<Status>>,
    level: Arc<AtomicU32>,
    _stop: Sender<()>,
}

impl Listener {
    /// `microphone` is an id from `Status`, or `None` for the system's default.
    pub fn start(microphone: Option<String>, ctx: egui::Context) -> Self {
        let (tx, commands) = channel();
        let (stop, stopped) = channel();
        let status: Arc<Mutex<Status>> = Default::default();
        let level: Arc<AtomicU32> = Default::default();
        let (shared, meter) = (status.clone(), level.clone());
        // Starting up and opening devices is slow, so all of it happens off the main thread.
        std::thread::spawn(move || {
            let send = |command| {
                let _ = tx.send(command);
                ctx.request_repaint();
            };
            let mut recognizer = match Recognizer::new() {
                Ok(r) => r,
                Err(e) => {
                    shared.lock().unwrap().error = Some(e);
                    return;
                }
            };
            // Try again now and then, so a microphone can be plugged in later.
            loop {
                let error = listen(&microphone, &mut recognizer, &shared, &meter, &stopped, &send);
                let Err(error) = error else { return };
                meter.store(0, Ordering::Relaxed);
                shared.lock().unwrap().error = Some(explain(error));
                if stopped.recv_timeout(Duration::from_secs(3)) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { commands, status, level, _stop: stop }
    }

    pub fn poll(&self) -> Option<Command> {
        self.commands.try_recv().ok()
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Loudness from 0 to 1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

/// Says what to do about the one failure people are likely to meet.
fn explain(error: String) -> String {
    // Windows reports "access denied" when its privacy setting is off.
    if cfg!(windows) && (error.contains("-2147024891") || error.contains("Access is denied")) {
        "Blocked: turn on Windows Settings > Privacy > Microphone".into()
    } else {
        error
    }
}

/// Returns `Ok` when asked to stop, or an error if the microphone fails.
fn listen(
    wanted: &Option<String>,
    recognizer: &mut Recognizer,
    status: &Mutex<Status>,
    level: &AtomicU32,
    stopped: &Receiver<()>,
    send: &impl Fn(Command),
) -> Result<(), String> {
    let host = cpal::default_host();
    let mut microphones = Vec::new();
    let mut chosen = None;
    for device in host.input_devices().map_err(|e| e.to_string())? {
        let (Ok(id), Ok(about)) = (device.id(), device.description()) else { continue };
        let id = id.to_string();
        microphones.push((id.clone(), about.name().to_owned()));
        if Some(&id) == wanted.as_ref() {
            chosen = Some(device);
        }
    }
    status.lock().unwrap().microphones = microphones;
    let device = match wanted {
        Some(_) => chosen.ok_or("that microphone isn't connected")?,
        None => host.default_input_device().ok_or("no microphone found")?,
    };
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let rate = config.sample_rate();
    let (tx, sound) = channel();
    let stream = match config.sample_format() {
        SampleFormat::F32 => open::<f32>(&device, config, tx),
        SampleFormat::I16 => open::<i16>(&device, config, tx),
        SampleFormat::I32 => open::<i32>(&device, config, tx),
        SampleFormat::U16 => open::<u16>(&device, config, tx),
        SampleFormat::U8 => open::<u8>(&device, config, tx),
        other => return Err(format!("this microphone's format ({other}) isn't supported")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    let resampler = LinearResampler::create(rate as i32, RATE as i32)
        .ok_or("this microphone's sample rate isn't supported")?;
    status.lock().unwrap().error = None;

    let mut last_sound = Instant::now();
    loop {
        match stopped.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            _ => return Ok(()),
        }
        match sound.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(samples)) => {
                last_sound = Instant::now();
                let samples: Vec<f32> = samples;
                let peak = samples.iter().fold(0.0, |m: f32, s| m.max(s.abs()));
                let shown = f32::from_bits(level.load(Ordering::Relaxed)) * 0.9;
                level.store(shown.max(peak.sqrt().min(1.0)).to_bits(), Ordering::Relaxed);
                for text in recognizer.hear(&resampler.resample(&samples, false)) {
                    if let Some(command) = command(&text) {
                        send(command);
                    }
                }
            }
            Ok(Err(error)) => return Err(error),
            Err(RecvTimeoutError::Disconnected) => return Err("the microphone stopped".into()),
            Err(RecvTimeoutError::Timeout) if last_sound.elapsed() > Duration::from_secs(5) => {
                return Err("no sound from the microphone".into());
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Starts recording; sends mono sound, or an error if the device goes away.
fn open<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    tx: Sender<Result<Vec<f32>, String>>,
) -> Result<cpal::Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let channels = config.channels().max(1) as usize;
    let errors = tx.clone();
    device.build_input_stream(
        config.into(),
        move |data: &[T], _: &_| {
            let mono = data
                .chunks(channels)
                .map(|f| f.iter().map(|&s| f32::from_sample(s)).sum::<f32>() / channels as f32)
                .collect();
            let _ = tx.send(Ok(mono));
        },
        move |e: cpal::Error| {
            use cpal::ErrorKind::*;
            // These are only hiccups; anything else means the stream is dead.
            if !matches!(e.kind(), Xrun | RealtimeDenied | DeviceChanged) {
                let _ = errors.send(Err(e.to_string()));
            }
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_alikes() {
        for (text, want) in [
            ("Slideshow, pause.", Some(Command::Pause)),
            ("Slide show play!", Some(Command::Play)),
            ("Slight show back.", Some(Command::Back)),
            ("Slides your paws.", Some(Command::Pause)),
            ("Okay everyone, slideshow pause.", Some(Command::Pause)),
            ("Slideshow.", None),
            ("Pause.", None),
            ("Play it back.", None),
            ("Let's go back.", None),
            ("Who made this slideshow?", None),
            ("We looked at the slideshow in June.", None),
            ("", None),
        ] {
            assert_eq!(command(text), want, "{text}");
        }
    }

    /// Checks recordings named after what should be heard, such as `pause-anna.wav`,
    /// or `none-….wav` for other speech:
    /// `VOICES=/path cargo test --release voices -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a folder of recordings"]
    fn voices() {
        let mut files: Vec<_> = std::fs::read_dir(std::env::var("VOICES").unwrap())
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|f| f.extension().is_some_and(|e| e == "wav"))
            .collect();
        files.sort();
        assert!(!files.is_empty());
        let (mut right, mut missed, mut wrong) = (0, vec![], vec![]);
        let mut recognizer = Recognizer::new().unwrap();
        for f in files {
            let name = f.file_stem().unwrap().to_string_lossy().into_owned();
            let want = match name.split('-').next().unwrap() {
                "pause" => Some(Command::Pause),
                "play" => Some(Command::Play),
                "back" => Some(Command::Back),
                _ => None,
            };
            let wave = sherpa_onnx::Wave::read(f.to_str().unwrap()).unwrap();
            assert_eq!(wave.sample_rate() as u32, RATE);
            // A live microphone always has a moment of quiet before and after.
            let quiet = vec![0.0; RATE as usize];
            let samples = [&quiet, wave.samples(), &quiet].concat();
            let texts: Vec<_> = samples.chunks(512).flat_map(|c| recognizer.hear(c)).collect();
            let heard: Vec<_> = texts.iter().filter_map(|t| command(t)).collect();
            if heard == want.into_iter().collect::<Vec<_>>() {
                right += 1;
            } else if heard.is_empty() {
                missed.push((name, texts));
            } else {
                wrong.push((name, texts));
            }
        }
        println!("{right} right\nmissed {}: {missed:?}\nwrong {}: {wrong:?}", missed.len(), wrong.len());
        assert!(wrong.is_empty());
        assert!(missed.len() * 3 <= right, "missed too many");
    }
}
