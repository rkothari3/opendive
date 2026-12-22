use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use opendive_voice::EchoMode;

use crate::cloud::{self, Server};
use crate::creds;
use crate::settings::Prefs;

const TICK: Duration = Duration::from_millis(50);
const RETRY: Duration = Duration::from_secs(2);
pub const CLOUD: &str = "openai:";

#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    Audio(Vec<u8>),
    End,
    Speaking(bool),
    TalkOver(bool),
    Problem(String),
}

pub type Report = Arc<dyn Fn(Heard) + Send + Sync>;

pub trait MicHandle {
    fn lost(&self) -> bool;
    fn echo_mode(&self) -> EchoMode;
    fn set_headphones(&self, on: bool);
}
pub trait PlayerHandle {
    fn lost(&self) -> bool;
    fn push(&self, pcm: &[i16]);
    fn clear(&self);
    fn pending(&self) -> Duration;
}

type OpenMic = Box<dyn Fn(Report) -> Result<Box<dyn MicHandle>, String> + Send>;
type Synthesize = Box<dyn Fn(&str, &mut dyn FnMut(Vec<i16>) -> bool) -> Result<(), String> + Send>;
type OpenPlayer = Box<dyn Fn() -> Result<Box<dyn PlayerHandle>, String> + Send>;

pub struct Devices {
    pub mic: OpenMic,
    pub player: OpenPlayer,
    pub synthesize: Synthesize,
}

impl MicHandle for opendive_voice::Mic {
    fn lost(&self) -> bool {
        opendive_voice::Mic::lost(self)
    }
    fn echo_mode(&self) -> EchoMode {
        opendive_voice::Mic::echo_mode(self)
    }
    fn set_headphones(&self, on: bool) {
        opendive_voice::Mic::set_headphones(self, on);
    }
}
impl PlayerHandle for opendive_voice::Player {
    fn lost(&self) -> bool {
        opendive_voice::Player::lost(self)
    }
    fn push(&self, pcm: &[i16]) {
        opendive_voice::Player::push(self, pcm);
    }
    fn clear(&self) {
        opendive_voice::Player::clear(self);
    }
    fn pending(&self) -> Duration {
        opendive_voice::Player::pending(self)
    }
}

struct Choice {
    microphone: Option<String>,
    voice: Option<String>,
    rate: f64,
}
static CHOICE: Mutex<Choice> = Mutex::new(Choice {
    microphone: None,
    voice: None,
    rate: 1.0,
});

pub fn choose(prefs: &Prefs) {
    let some = |id: &str| (!id.is_empty()).then(|| id.to_string());
    *CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = Choice {
        microphone: some(&prefs.microphone),
        voice: some(&prefs.voice),
        rate: prefs.voice_rate,
    };
}

pub fn system() -> Devices {
    Devices {
        mic: Box::new(|report| {
            let open = |id: Option<&str>| {
                let report = report.clone();
                opendive_voice::Mic::start(id, move |pcm| report(Heard::Audio(to_bytes(pcm))))
            };
            let chosen = CHOICE.lock().unwrap_or_else(|e| e.into_inner()).microphone.clone();
            let mic = match chosen.as_deref().map(|id| open(Some(id))) {
                Some(Ok(mic)) => mic,
                _ => open(None)?,
            };
            Ok(Box::new(mic))
        }),
        player: Box::new(|| Ok(Box::new(opendive_voice::Player::start(None)?))),
        synthesize: Box::new(|text, play| {
            let (voice, rate) = {
                let c = CHOICE.lock().unwrap_or_else(|e| e.into_inner());
                (c.voice.clone(), c.rate)
            };
            read_aloud(text, voice.as_deref(), rate, play)
        }),
    }
}

pub fn read_aloud(
    text: &str,
    voice: Option<&str>,
    rate: f64,
    play: &mut dyn FnMut(Vec<i16>) -> bool,
) -> Result<(), String> {
    let cloud = voice.is_some_and(|v| v.starts_with(CLOUD));
    let key = cloud.then(|| creds::key("OPENAI_API_KEY")).flatten();
    let windows = |v: Option<&str>| opendive_voice::synthesize(text, v, rate);
    speak(
        key.as_deref().map(|k| (&cloud::OPENAI, k)),
        voice,
        rate,
        text,
        windows,
        play,
    )
}

fn speak(
    cloud: Option<(&Server, &str)>,
    voice: Option<&str>,
    rate: f64,
    text: &str,
    windows: impl FnOnce(Option<&str>) -> Result<Vec<i16>, String>,
    play: &mut dyn FnMut(Vec<i16>) -> bool,
) -> Result<(), String> {
    let mut local = voice;
    if let Some(name) = voice.and_then(|v| v.strip_prefix(CLOUD)) {
        local = None;
        if let Some((server, key)) = cloud {
            let mut played = false;
            let done = cloud::speech(server, key, name, rate, text, &mut |pcm| {
                played = true;
                play(pcm)
            });
            let Err(why) = done else { return Ok(()) };
            eprintln!("opendive: cloud voice: {why}");
            if played {
                return Ok(());
            }
        }
    }
    play(windows(local)?);
    Ok(())
}

fn to_bytes(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

pub(crate) fn samples(pcm: &[u8]) -> Vec<i16> {
    pcm.as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b)).collect()
}

enum Order {
    Talk(bool),
    Live(bool),
    Headphones(bool),
    Play(Vec<u8>),
    Say(String),
    Spoken(u64, Result<Vec<i16>, String>),
    Quiet,
    Stop,
    Wake,
}

#[derive(Clone)]
pub struct Voice(Sender<Order>);

impl Voice {
    pub fn start(devices: Devices, report: Report) -> Self {
        let (orders, rx) = mpsc::channel();
        let (texts, to_speak) = mpsc::channel::<(u64, String)>();
        let synthesize = devices.synthesize;
        let spoken = orders.clone();
        let turn = Arc::new(AtomicU64::new(0));
        let current = turn.clone();
        std::thread::spawn(move || {
            while let Ok((asked, text)) = to_speak.recv() {
                let send = |speech| spoken.send(Order::Spoken(asked, speech)).is_ok();
                if let Err(why) = synthesize(&text, &mut |pcm| current.load(SeqCst) == asked && send(Ok(pcm))) {
                    send(Err(why));
                }
            }
        });
        let (open_mic, open_player) = (devices.mic, devices.player);
        std::thread::spawn(move || {
            let mut desk = Desk {
                open_mic,
                open_player,
                texts,
                report,
                mic: None,
                mic_tried: None,
                dead: Arc::default(),
                player: None,
                talking: false,
                live: false,
                headphones: false,
                talk_over: None,
                muted: false,
                turn,
                speaking: false,
            };
            loop {
                let wait = if desk.active() { TICK } else { Duration::from_secs(3600) };
                match rx.recv_timeout(wait) {
                    Ok(order) => desk.carry_out(order),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                desk.look_after();
            }
        });
        Self(orders)
    }

    fn send(&self, order: Order) {
        let _ = self.0.send(order);
    }
    pub fn talk(&self, on: bool) {
        self.send(Order::Talk(on));
    }
    pub fn live(&self, on: bool) {
        self.send(Order::Live(on));
    }
    pub fn headphones(&self, on: bool) {
        self.send(Order::Headphones(on));
    }
    pub fn play(&self, pcm: Vec<u8>) {
        self.send(Order::Play(pcm));
    }
    pub fn say(&self, text: String) {
        self.send(Order::Say(text));
    }
    pub fn quiet(&self) {
        self.send(Order::Quiet);
    }
    pub fn stop(&self) {
        self.send(Order::Stop);
    }
    pub fn wake(&self) {
        self.send(Order::Wake);
    }
}

const DEAD_BYTES: u64 = 24_000;
const HEARD: u64 = u64::MAX;
const NO_SOUND: &str =
    "No sound is coming from your microphone. Check that it is not muted, or pick another one in Settings.";

fn listening(report: Report, dead: Arc<AtomicU64>) -> Report {
    Arc::new(move |heard| {
        if let Heard::Audio(pcm) = &heard {
            let sound = pcm
                .as_chunks::<2>()
                .0
                .iter()
                .any(|s| i16::from_le_bytes(*s).unsigned_abs() > 8);
            let so_far = dead.load(SeqCst);
            if sound {
                dead.store(HEARD, SeqCst);
            } else if so_far != HEARD {
                dead.store(so_far + pcm.len() as u64, SeqCst);
            }
        }
        report(heard);
    })
}

struct Desk {
    open_mic: OpenMic,
    open_player: OpenPlayer,
    texts: Sender<(u64, String)>,
    report: Report,
    mic: Option<Box<dyn MicHandle>>,
    mic_tried: Option<Instant>,
    dead: Arc<AtomicU64>,
    player: Option<Box<dyn PlayerHandle>>,
    talking: bool,
    live: bool,
    headphones: bool,
    talk_over: Option<bool>,
    muted: bool,
    turn: Arc<AtomicU64>,
    speaking: bool,
}

impl Desk {
    fn active(&self) -> bool {
        self.talking || self.live || self.speaking
    }

    fn carry_out(&mut self, order: Order) {
        match order {
            Order::Talk(on) => {
                if on {
                    self.muted = false;
                    self.mic_tried = None;
                    self.dead.store(0, SeqCst);
                    self.silence();
                } else if self.talking && !self.live {
                    self.mic = None;
                    (self.report)(Heard::End);
                    if (DEAD_BYTES..HEARD).contains(&self.dead.load(SeqCst)) {
                        (self.report)(Heard::Problem(NO_SOUND.into()));
                    }
                }
                self.talking = on;
            }
            Order::Live(on) => {
                let ended = self.live && !on;
                self.live = on;
                self.talk_over = None;
                if on {
                    self.muted = false;
                    self.mic_tried = None;
                } else if ended {
                    self.silence();
                }
            }
            Order::Headphones(on) => {
                self.headphones = on;
                if let Some(mic) = &self.mic {
                    mic.set_headphones(on);
                }
            }
            Order::Play(pcm) if !self.muted => self.push(&samples(&pcm)),
            Order::Say(text) if !self.muted => {
                let _ = self.texts.send((self.turn.load(SeqCst), text));
            }
            Order::Spoken(asked, speech) if asked == self.turn.load(SeqCst) && !self.muted => match speech {
                Ok(pcm) => self.push(&pcm),
                Err(why) => eprintln!("opendive: speech: {why}"),
            },
            Order::Play(_) | Order::Say(_) | Order::Spoken(..) => {}
            Order::Quiet => self.silence(),
            Order::Stop => {
                (self.talking, self.live, self.muted) = (false, false, true);
                self.silence();
            }
            Order::Wake => self.muted = false,
        }
    }

    fn silence(&mut self) {
        self.turn.fetch_add(1, SeqCst);
        if let Some(p) = &self.player {
            p.clear();
        }
    }

    fn push(&mut self, pcm: &[i16]) {
        if self.player.as_ref().is_none_or(|p| p.lost()) {
            self.player = None;
            match (self.open_player)() {
                Ok(p) => self.player = Some(p),
                Err(why) => return eprintln!("opendive: player: {why}"),
            }
        }
        if let Some(p) = &self.player {
            p.push(pcm);
        }
    }

    fn look_after(&mut self) {
        if !self.talking && !self.live {
            self.mic = None;
        } else if self.mic.as_ref().is_none_or(|m| m.lost()) {
            self.mic = None;
            if self.mic_tried.is_none_or(|t| t.elapsed() >= RETRY) {
                let first = self.mic_tried.is_none();
                self.mic_tried = Some(Instant::now());
                match (self.open_mic)(listening(self.report.clone(), self.dead.clone())) {
                    Ok(mic) => {
                        mic.set_headphones(self.headphones);
                        self.mic = Some(mic);
                    }
                    Err(why) if first => (self.report)(Heard::Problem(why)),
                    Err(_) => {}
                }
            }
        }
        if self.live
            && let Some(mic) = &self.mic
        {
            let talk_over = Some(mic.echo_mode() != EchoMode::Gated);
            if talk_over != self.talk_over {
                self.talk_over = talk_over;
                (self.report)(Heard::TalkOver(talk_over == Some(true)));
            }
        }
        if self.player.as_ref().is_some_and(|p| p.lost()) {
            self.player = None;
        }
        let speaking = self.player.as_ref().is_some_and(|p| !p.pending().is_zero());
        if speaking != self.speaking {
            self.speaking = speaking;
            (self.report)(Heard::Speaking(speaking));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::sync::mpsc::Receiver;

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    #[derive(Clone, Default)]
    struct Fake {
        queue: Arc<Mutex<Vec<i16>>>,
        mic_lost: Arc<AtomicBool>,
        headphones: Arc<AtomicBool>,
    }
    impl MicHandle for Fake {
        fn lost(&self) -> bool {
            self.mic_lost.swap(false, SeqCst)
        }
        fn echo_mode(&self) -> EchoMode {
            if self.headphones.load(SeqCst) {
                EchoMode::Open
            } else {
                EchoMode::Gated
            }
        }
        fn set_headphones(&self, on: bool) {
            self.headphones.store(on, SeqCst);
        }
    }
    impl PlayerHandle for Fake {
        fn lost(&self) -> bool {
            false
        }
        fn push(&self, pcm: &[i16]) {
            self.queue.lock().unwrap().extend(pcm);
        }
        fn clear(&self) {
            self.queue.lock().unwrap().clear();
        }
        fn pending(&self) -> Duration {
            Duration::from_millis(self.queue.lock().unwrap().len() as u64)
        }
    }

    fn rig() -> (Voice, Fake, Receiver<Heard>, Sender<()>) {
        let fake = Fake::default();
        let (gate, wait) = mpsc::channel::<()>();
        let (m, p) = (fake.clone(), fake.clone());
        let devices = Devices {
            mic: Box::new(move |report| {
                report(Heard::Audio(vec![1, 0]));
                Ok(Box::new(m.clone()))
            }),
            player: Box::new(move || Ok(Box::new(p.clone()))),
            synthesize: Box::new(move |text, play| {
                let _ = wait.recv();
                play(vec![7; text.len()]);
                Ok(())
            }),
        };
        let (tx, heard) = mpsc::channel();
        let tx = Mutex::new(tx);
        let voice = Voice::start(devices, Arc::new(move |h| drop(tx.lock().unwrap().send(h))));
        (voice, fake, heard, gate)
    }

    #[test]
    fn push_to_talk_sends_audio_and_then_the_end() {
        let (voice, _, heard, _gate) = rig();
        voice.talk(true);
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Audio(vec![1, 0])));
        voice.talk(false);
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::End));
    }

    #[test]
    fn only_half_a_second_of_dead_silence_is_a_dead_microphone() {
        let dead = Arc::new(AtomicU64::new(0));
        let hear = listening(Arc::new(|_| {}), dead.clone());
        let is_dead = || (DEAD_BYTES..HEARD).contains(&dead.load(SeqCst));
        hear(Heard::Audio(vec![0; 20_000]));
        assert!(!is_dead(), "let go too soon to tell");
        hear(Heard::Audio(vec![0; 4_000]));
        assert!(is_dead());
        hear(Heard::Audio(vec![0, 1]));
        hear(Heard::Audio(vec![0; 48_000]));
        assert!(!is_dead(), "a pause after speech is not a dead microphone");
    }

    #[test]
    fn live_has_no_audio_end_and_opens_a_lost_microphone_again() {
        let (voice, fake, heard, _gate) = rig();
        voice.live(true);
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Audio(vec![1, 0])));
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::TalkOver(false)));
        voice.talk(true);
        voice.talk(false);
        fake.mic_lost.store(true, SeqCst);
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Audio(vec![1, 0])));
    }

    #[test]
    fn headphones_allow_talking_over_the_agent_and_outlive_a_lost_microphone() {
        let (voice, fake, heard, _gate) = rig();
        voice.live(true);
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Audio(vec![1, 0])));
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::TalkOver(false)));
        voice.headphones(true);
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::TalkOver(true)));
        fake.headphones.store(false, SeqCst);
        fake.mic_lost.store(true, SeqCst);
        while heard.recv_timeout(WAIT).unwrap() != Heard::Audio(vec![1, 0]) {}
        let until = Instant::now() + WAIT;
        while !fake.headphones.load(SeqCst) && Instant::now() < until {
            std::thread::sleep(TICK);
        }
        assert!(fake.headphones.load(SeqCst));
    }

    #[test]
    fn a_stop_silences_at_once_and_drops_what_arrives_late() {
        let (voice, fake, heard, gate) = rig();
        voice.play(vec![1, 0, 2, 0]);
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Speaking(true)));
        assert_eq!(*fake.queue.lock().unwrap(), [1, 2]);
        voice.say("late".into());
        voice.stop();
        voice.play(vec![3, 0]);
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Speaking(false)));
        voice.wake();
        gate.send(()).unwrap();
        assert!(heard.recv_timeout(Duration::from_millis(200)).is_err());
        voice.say("new".into());
        gate.send(()).unwrap();
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Speaking(true)));
        assert_eq!(*fake.queue.lock().unwrap(), [7, 7, 7]);
    }

    fn fake_openai(status: &str, heard: Receiver<()>) -> (u16, std::thread::JoinHandle<(String, bool)>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: 9600\r\nConnection: close\r\n\r\n");
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let (mut request, mut buffer) = (Vec::new(), [0; 1024]);
            while !request.ends_with(b"}") {
                let n = socket.read(&mut buffer).unwrap();
                assert!(n > 0, "the request was cut off");
                request.extend_from_slice(&buffer[..n]);
            }
            socket.write_all(head.as_bytes()).unwrap();
            let _ = socket.write_all(&[1; 4800]);
            let streamed = heard.recv_timeout(WAIT).is_ok();
            let _ = socket.write_all(&[2; 4800]);
            (String::from_utf8(request).unwrap(), streamed)
        });
        (port, server)
    }

    fn spoken_against(status: &str) -> (Vec<Vec<i16>>, String, bool) {
        let (first, heard) = mpsc::channel();
        let (port, server) = fake_openai(status, heard);
        let here = Server {
            host: "127.0.0.1",
            port,
            secure: false,
        };
        let mut played = Vec::new();
        let windows = |voice: Option<&str>| {
            assert_eq!(voice, None, "Windows has no voice of that name");
            Ok(vec![9])
        };
        speak(
            Some((&here, "test-key")),
            Some("openai:alloy"),
            1.5,
            "Done.",
            windows,
            &mut |pcm| {
                let _ = first.send(());
                played.push(pcm);
                true
            },
        )
        .unwrap();
        drop(first);
        let (request, streamed) = server.join().unwrap();
        (played, request, streamed)
    }

    #[test]
    fn an_openai_voice_plays_while_it_downloads() {
        let (played, request, streamed) = spoken_against("200 OK");
        assert_eq!(played, [vec![0x0101; 2400], vec![0x0202; 2400]]);
        assert!(streamed, "the first chunk waited for the last");
        assert!(request.starts_with("POST /v1/audio/speech HTTP/1.1\r\n"));
        assert!(request.contains("Authorization: Bearer test-key\r\n"));
        for part in [
            r#""model":"gpt-4o-mini-tts""#,
            r#""voice":"alloy""#,
            r#""input":"Done.""#,
        ] {
            assert!(request.contains(part), "{part}");
        }
        assert!(request.contains(r#""response_format":"pcm""#) && request.contains(r#""speed":1.5"#));
    }

    #[test]
    fn the_windows_voice_speaks_when_openai_fails_or_there_is_no_key() {
        assert_eq!(spoken_against("401 Unauthorized").0, [vec![9]]);
        let mut played = Vec::new();
        let windows = |_: Option<&str>| Ok(vec![9]);
        speak(None, Some("openai:alloy"), 1.0, "Done.", windows, &mut |pcm| {
            played.push(pcm);
            true
        })
        .unwrap();
        assert_eq!(played, [vec![9]]);
    }
}
