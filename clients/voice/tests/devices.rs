#![cfg(windows)]

use opendive_voice::{CHUNK, EchoMode, Mic, Player, RATE, synthesize, voices};

#[test]
fn windows_speech_gives_24k_pcm_and_rate_shortens_it() {
    if voices().is_empty() {
        eprintln!("skipped: no Windows voice installed");
        return;
    }
    let normal = synthesize("OpenDive reads this aloud.", None, 1.0).unwrap();
    let fast = synthesize("OpenDive reads this aloud.", None, 2.0).unwrap();
    assert!(normal.len() > RATE as usize / 2);
    assert!(fast.len() < normal.len());
    assert!(normal.iter().any(|s| s.unsigned_abs() > 1000));
    if let Some(path) = std::env::var_os("OPENDIVE_TTS_OUT") {
        let bytes: Vec<u8> = normal.iter().flat_map(|s| s.to_le_bytes()).collect();
        std::fs::write(path, bytes).unwrap();
    }
}

#[test]
fn real_microphone_gives_chunks() {
    if std::env::var("OPENDIVE_E2E_MIC").as_deref() != Ok("1") {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let mic = Mic::start(None, move |c| {
        let _ = tx.send(c.len());
    })
    .unwrap();
    let wait = std::time::Duration::from_secs(5);
    for _ in 0..10 {
        assert_eq!(rx.recv_timeout(wait).unwrap(), CHUNK);
    }
    eprintln!("echo mode: {:?}", mic.echo_mode());
    let player = Player::start(None).unwrap();
    player.push(&vec![0; RATE as usize / 2]);
    std::thread::sleep(std::time::Duration::from_secs(1));
    let mode = mic.echo_mode();
    eprintln!("echo mode while playing: {mode:?}");
    mic.set_headphones(true);
    let open = mic.echo_mode();
    assert_eq!(
        open,
        if mode == EchoMode::Cancelled {
            mode
        } else {
            EchoMode::Open
        }
    );
    eprintln!("mic level (0 would mean muted or no audio): {}", mic.level());
    assert!(!mic.lost());
}

#[test]
fn real_speaker_drains_silence_and_clears() {
    if std::env::var("OPENDIVE_E2E_MIC").as_deref() != Ok("1") {
        return;
    }
    let player = Player::start(None).unwrap();
    player.push(&vec![0; RATE as usize / 4]);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(player.pending().is_zero(), "{:?}", player.pending());
    player.push(&vec![0; RATE as usize * 10]);
    player.clear();
    assert!(player.pending().is_zero());
}
