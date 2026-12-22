use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Error, ErrorKind};
use windows::Media::SpeechSynthesis::SpeechSynthesizer;
use windows::Storage::Streams::DataReader;
use windows::core::HSTRING;

use crate::capture;
use crate::dsp::{self, GATE, Queue, Resampler};

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

fn list(devices: Result<impl Iterator<Item = cpal::Device>, Error>) -> Vec<Device> {
    let devices = devices.into_iter().flatten();
    devices
        .filter_map(|d| {
            Some(Device {
                id: d.id().ok()?.to_string(),
                name: d.description().ok()?.name().to_string(),
            })
        })
        .collect()
}

pub fn input_devices() -> Vec<Device> {
    list(cpal::default_host().input_devices())
}

pub fn output_devices() -> Vec<Device> {
    list(cpal::default_host().output_devices())
}

fn pick(id: Option<&str>, default: Option<cpal::Device>) -> Option<cpal::Device> {
    id.and_then(|id| cpal::default_host().device_by_id(&id.parse().ok()?))
        .or(default)
}

fn plain(e: &Error, what: &str) -> String {
    match e.kind() {
        ErrorKind::PermissionDenied => format!(
            "OpenDive can't use the {what}. Allow it in Windows Settings, under Privacy & security, Microphone."
        ),
        ErrorKind::DeviceBusy => format!("The {what} is in use by another app."),
        ErrorKind::DeviceNotAvailable => format!("No {what} found."),
        _ => format!("OpenDive couldn't start the {what}."),
    }
}

fn device_gone(e: &Error) -> bool {
    matches!(e.kind(), ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated)
}

pub struct Player {
    _stream: cpal::Stream,
    queue: Arc<Mutex<Queue>>,
    lost: Arc<AtomicBool>,
}

impl Player {
    pub fn start(device: Option<&str>) -> Result<Player, String> {
        let device = pick(device, cpal::default_host().default_output_device()).ok_or("No speaker found.")?;
        let fail = |e: Error| plain(&e, "speaker");
        let queue = Arc::new(Mutex::new(Queue::default()));
        let source = queue.clone();
        let lost = Arc::new(AtomicBool::new(false));
        let gone = lost.clone();
        let config = cpal::StreamConfig {
            channels: 1,
            sample_rate: dsp::RATE,
            buffer_size: cpal::BufferSize::Default,
        };
        let stream = device
            .build_output_stream(
                config,
                move |out: &mut [i16], _: &_| {
                    if source.lock().unwrap().fill(out) {
                        GATE.playing(dsp::now());
                    }
                },
                move |e: Error| {
                    if device_gone(&e) {
                        gone.store(true, Ordering::SeqCst);
                    }
                },
                None,
            )
            .map_err(fail)?;
        stream.play().map_err(fail)?;
        if let Ok(id) = device.id() {
            capture::playing_on(&id.to_string());
        }
        Ok(Player {
            _stream: stream,
            queue,
            lost,
        })
    }

    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    pub fn push(&self, pcm: &[i16]) {
        if !pcm.is_empty() {
            GATE.playing(dsp::now());
            self.queue.lock().unwrap().push(pcm);
        }
    }

    pub fn clear(&self) {
        self.queue.lock().unwrap().clear();
        GATE.cleared(dsp::now());
    }

    pub fn pending(&self) -> std::time::Duration {
        self.queue.lock().unwrap().duration()
    }
}

pub fn voices() -> Vec<Device> {
    let Ok(all) = SpeechSynthesizer::AllVoices() else {
        return Vec::new();
    };
    all.into_iter()
        .filter_map(|v| {
            Some(Device {
                id: v.Id().ok()?.to_string(),
                name: v.DisplayName().ok()?.to_string(),
            })
        })
        .collect()
}

fn speech(text: &str, voice: Option<&str>, rate: f64) -> windows::core::Result<Vec<u8>> {
    let synth = SpeechSynthesizer::new()?;
    if let Some(id) = voice {
        for v in SpeechSynthesizer::AllVoices()? {
            if v.Id()? == id {
                synth.SetVoice(&v)?;
            }
        }
    }
    synth.Options()?.SetSpeakingRate(rate.clamp(0.5, 3.0))?;
    let stream = synth.SynthesizeTextToStreamAsync(&HSTRING::from(text))?.join()?;
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut wav = vec![0; size as usize];
    reader.ReadBytes(&mut wav)?;
    Ok(wav)
}

pub fn synthesize(text: &str, voice: Option<&str>, rate: f64) -> Result<Vec<i16>, String> {
    let wav = std::thread::scope(|s| s.spawn(|| speech(text, voice, rate)).join());
    let (from, pcm) = wav
        .ok()
        .and_then(Result::ok)
        .and_then(|wav| dsp::parse_wav(&wav))
        .ok_or("Windows couldn't read that aloud.")?;
    let mut to = Resampler::new(from, dsp::RATE);
    let mut out = Vec::new();
    for s in pcm {
        to.push(s as f32 / i16::MAX as f32, &mut out);
    }
    Ok(out)
}
