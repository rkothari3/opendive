use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::HSTRING;

use crate::dsp::{self, EchoMode, GATE};

static PLAYBACK: Mutex<Option<String>> = Mutex::new(None);

fn endpoint(id: &str) -> &str {
    id.strip_prefix("wasapi:").unwrap_or(id)
}

pub(crate) fn playing_on(id: &str) {
    *PLAYBACK.lock().unwrap() = Some(endpoint(id).to_owned());
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    lost: AtomicBool,
    cancels: AtomicBool,
    headphones: AtomicBool,
    level: AtomicU32,
}

impl Shared {
    fn mode(&self) -> EchoMode {
        dsp::echo_mode(
            self.cancels.load(Ordering::SeqCst),
            self.headphones.load(Ordering::SeqCst),
        )
    }
}

pub struct Mic {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

struct Stream {
    devices: IMMDeviceEnumerator,
    client: IAudioClient2,
    capture: IAudioCaptureClient,
    reference: Option<(String, bool)>,
}

fn open(device: Option<&str>) -> windows::core::Result<Stream> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let saved = device.and_then(|id| {
            let d = devices.GetDevice(&HSTRING::from(endpoint(id))).ok()?;
            (d.GetState().ok()? == DEVICE_STATE_ACTIVE).then_some(d)
        });
        let device = match saved {
            Some(d) => d,
            None => devices.GetDefaultAudioEndpoint(eCapture, eConsole)?,
        };
        let client: IAudioClient2 = device.Activate(CLSCTX_ALL, None)?;
        let _ = client.SetClientProperties(&AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            eCategory: AudioCategory_Communications,
            ..Default::default()
        });
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: dsp::RATE,
            nAvgBytesPerSec: dsp::RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            2_000_000,
            0,
            &format,
            None,
        )?;
        let capture = client.GetService()?;
        client.Start()?;
        Ok(Stream {
            devices,
            client,
            capture,
            reference: None,
        })
    }
}

impl Stream {
    fn effect_on(&self) -> windows::core::Result<bool> {
        unsafe {
            let effects: IAudioEffectsManager = self.client.GetService()?;
            let (mut list, mut len) = (std::ptr::null_mut(), 0);
            effects.GetAudioEffects(&mut list, &mut len)?;
            if list.is_null() {
                return Ok(false);
            }
            let on = std::slice::from_raw_parts(list, len as usize)
                .iter()
                .find(|e| e.id == AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION)
                .is_some_and(|e| {
                    e.state == AUDIO_EFFECT_STATE_ON
                        || (e.canSetState.as_bool() && effects.SetAudioEffectState(e.id, AUDIO_EFFECT_STATE_ON).is_ok())
                });
            CoTaskMemFree(Some(list as *const _));
            Ok(on)
        }
    }

    fn hears_playback(&mut self) -> windows::core::Result<bool> {
        let default = unsafe {
            let id = self.devices.GetDefaultAudioEndpoint(eRender, eConsole)?.GetId()?;
            let text = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as *const _));
            text
        };
        let target = PLAYBACK.lock().unwrap().clone().unwrap_or(default.clone());
        if self.reference.as_ref().is_none_or(|(id, _)| *id != target) {
            let set = unsafe {
                self.client
                    .GetService::<IAcousticEchoCancellationControl>()
                    .and_then(|c| c.SetEchoCancellationRenderEndpoint(&HSTRING::from(&target)))
            };
            self.reference = Some((target.clone(), set.is_ok()));
        }
        Ok(self.reference.as_ref().is_some_and(|r| r.1) || target == default)
    }

    fn cancels(&mut self) -> bool {
        self.effect_on().unwrap_or(false) && self.hears_playback().unwrap_or(false)
    }

    fn run(mut self, shared: &Shared, chunks: mpsc::Sender<Vec<i16>>) -> windows::core::Result<()> {
        let mut buf = Vec::new();
        let mut checked = (Instant::now(), PLAYBACK.lock().unwrap().clone());
        while !shared.stop.load(Ordering::SeqCst) {
            let playback = PLAYBACK.lock().unwrap().clone();
            if playback != checked.1 || checked.0.elapsed() > Duration::from_millis(500) {
                shared.cancels.store(self.cancels(), Ordering::SeqCst);
                checked = (Instant::now(), playback);
            }
            unsafe {
                while self.capture.GetNextPacketSize()? > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                    self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                        buf.resize(buf.len() + frames as usize, 0);
                    } else {
                        let bytes = std::slice::from_raw_parts(data, frames as usize * 2);
                        buf.extend(bytes.as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b)));
                    }
                    self.capture.ReleaseBuffer(frames)?;
                }
            }
            dsp::frames(&mut buf, |chunk| {
                dsp::gate(chunk, shared.mode(), GATE.closed(dsp::now()));
                let _ = chunks.send(chunk.to_vec());
            });
            std::thread::sleep(Duration::from_millis(10));
        }
        unsafe { self.client.Stop() }
    }
}

fn plain(e: &windows::core::Error) -> String {
    match e.code() {
        E_ACCESSDENIED => {
            "OpenDive can't use the microphone. Allow it in Windows Settings, under Privacy & security, Microphone."
                .into()
        }
        AUDCLNT_E_DEVICE_IN_USE => "The microphone is in use by another app.".into(),
        c if c.0 as u32 == 0x8007_0490 => "No microphone found.".into(),
        _ => "OpenDive couldn't start the microphone.".into(),
    }
}

impl Mic {
    pub fn start(device: Option<&str>, mut on_chunk: impl FnMut(&[i16]) + Send + 'static) -> Result<Mic, String> {
        let device = device.map(str::to_owned);
        let shared = Arc::new(Shared::default());
        let (tx, rx) = mpsc::channel::<Vec<i16>>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let on_thread = shared.clone();
        let thread = std::thread::spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED);
            match open(device.as_deref()) {
                Ok(mut stream) => {
                    on_thread.cancels.store(stream.cancels(), Ordering::SeqCst);
                    let _ = ready_tx.send(Ok(()));
                    if stream.run(&on_thread, tx).is_err() {
                        on_thread.lost.store(true, Ordering::SeqCst);
                    }
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(plain(&e)));
                }
            }
            if com.is_ok() {
                CoUninitialize();
            }
        });
        ready_rx
            .recv()
            .map_err(|_| "OpenDive couldn't start the microphone.".to_owned())??;
        let meter = shared.clone();
        std::thread::spawn(move || {
            for chunk in rx {
                meter.level.store(dsp::level(&chunk).to_bits(), Ordering::Relaxed);
                on_chunk(&chunk);
            }
        });
        Ok(Mic {
            shared,
            thread: Some(thread),
        })
    }

    pub fn echo_mode(&self) -> EchoMode {
        self.shared.mode()
    }

    pub fn set_headphones(&self, headphones: bool) {
        self.shared.headphones.store(headphones, Ordering::SeqCst);
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }

    pub fn lost(&self) -> bool {
        self.shared.lost.load(Ordering::SeqCst)
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cpal_ids_become_endpoint_ids() {
        assert_eq!(super::endpoint("wasapi:{0.0.1}.{ab}"), "{0.0.1}.{ab}");
        assert_eq!(super::endpoint("{0.0.1}.{ab}"), "{0.0.1}.{ab}");
    }
}
