use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use std::sync::OnceLock;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

use crate::protocol::SESSION_PATH;

#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Text(String),
    Binary(Vec<u8>),
    Closed,
}

pub trait Transport {
    fn send_text(&mut self, text: String) -> Result<(), String>;
    fn send_binary(&mut self, bytes: Vec<u8>) -> Result<(), String>;
    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, String>;
}

pub fn loopback_addr(url: &str) -> Result<SocketAddr, String> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or("only ws:// to a local brain is supported")?;
    let (authority, path) = rest
        .split_once('/')
        .map(|(a, p)| (a, format!("/{p}")))
        .unwrap_or((rest, String::new()));
    if path != SESSION_PATH {
        return Err(format!("brain URL must end in {SESSION_PATH}"));
    }
    if authority.contains('@') {
        return Err("no credentials in the brain URL".into());
    }
    let addrs: Vec<SocketAddr> = authority
        .to_socket_addrs()
        .map_err(|e| format!("bad brain address: {e}"))?
        .collect();
    let addr = addrs.first().copied().ok_or("bad brain address")?;
    if !addrs.iter().all(|a| a.ip().is_loopback()) {
        return Err("the brain must be on this machine (loopback)".into());
    }
    Ok(addr)
}

pub struct Tokens {
    pub client: String,
    pub brain: String,
}

pub const CLIENT_TOKEN_ENV: &str = "OPENDIVE_SESSION_TOKEN";
pub const BRAIN_TOKEN_ENV: &str = "OPENDIVE_BRAIN_TOKEN";

static STARTED: OnceLock<Tokens> = OnceLock::new();

pub fn run_tokens() -> &'static Tokens {
    let random = || {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).expect("the OS has no randomness");
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    };
    STARTED.get_or_init(|| Tokens {
        client: random(),
        brain: random(),
    })
}

pub struct WsTransport {
    ws: WebSocket<TcpStream>,
}

impl WsTransport {
    pub fn connect(url: &str, timeout: Duration) -> Result<Self, String> {
        let by_hand = || {
            Some(Tokens {
                client: std::env::var(CLIENT_TOKEN_ENV).ok()?,
                brain: std::env::var(BRAIN_TOKEN_ENV).ok()?,
            })
        };
        match STARTED.get() {
            Some(tokens) => Self::connect_with(url, timeout, Some(tokens)),
            None => Self::connect_with(url, timeout, by_hand().as_ref()),
        }
    }

    fn connect_with(url: &str, timeout: Duration, tokens: Option<&Tokens>) -> Result<Self, String> {
        let addr = loopback_addr(url)?;
        let stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("cannot reach the brain: {e}"))?;
        stream.set_nodelay(true).ok();
        stream.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
        let mut request = url.into_client_request().map_err(|e| e.to_string())?;
        if let Some(t) = tokens {
            let bearer = format!("Bearer {}", t.client)
                .parse()
                .map_err(|_| "bad session token")?;
            request.headers_mut().insert("Authorization", bearer);
        }
        let (ws, response) =
            tungstenite::client::client(request, stream).map_err(|e| format!("handshake failed: {e}"))?;
        if let Some(t) = tokens
            && response.headers().get("X-OpenDive-Brain").and_then(|v| v.to_str().ok()) != Some(&t.brain)
        {
            return Err("the program on the brain's port is not the brain this app started".into());
        }
        Ok(WsTransport { ws })
    }
}

impl Transport for WsTransport {
    fn send_text(&mut self, text: String) -> Result<(), String> {
        self.ws.send(Message::text(text)).map_err(|e| e.to_string())
    }
    fn send_binary(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.ws.send(Message::binary(bytes)).map_err(|e| e.to_string())
    }
    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, String> {
        self.ws
            .get_mut()
            .set_read_timeout(Some(timeout.max(Duration::from_millis(1))))
            .map_err(|e| e.to_string())?;
        loop {
            return match self.ws.read() {
                Ok(Message::Text(t)) => Ok(Some(Incoming::Text(t.as_str().to_string()))),
                Ok(Message::Binary(b)) => Ok(Some(Incoming::Binary(b.to_vec()))),
                Ok(Message::Close(_)) => Ok(Some(Incoming::Closed)),
                Ok(_) => continue,
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    Ok(None)
                }
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    Ok(Some(Incoming::Closed))
                }
                Err(e) => Err(e.to_string()),
            };
        }
    }
}

pub struct MemTransport {
    tx: Sender<Incoming>,
    rx: Receiver<Incoming>,
}

pub fn mem_pair() -> (MemTransport, MemTransport) {
    let (a_tx, a_rx) = channel();
    let (b_tx, b_rx) = channel();
    (MemTransport { tx: a_tx, rx: b_rx }, MemTransport { tx: b_tx, rx: a_rx })
}

impl Transport for MemTransport {
    fn send_text(&mut self, text: String) -> Result<(), String> {
        self.tx.send(Incoming::Text(text)).map_err(|_| "peer gone".into())
    }
    fn send_binary(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.tx.send(Incoming::Binary(bytes)).map_err(|_| "peer gone".into())
    }
    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, String> {
        match self.rx.recv_timeout(timeout) {
            Ok(m) => Ok(Some(m)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Ok(Some(Incoming::Closed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_brain_that_has_the_token_is_accepted() {
        use tungstenite::handshake::server::{Request, Response};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/v1/session", listener.local_addr().unwrap());
        let brain = std::thread::spawn(move || {
            let mut shown = Vec::new();
            for proof in ["b", "someone else"] {
                let (stream, _) = listener.accept().unwrap();
                let _ = tungstenite::accept_hdr(stream, |req: &Request, mut res: Response| {
                    shown.push(req.headers()["Authorization"].to_str().unwrap().to_string());
                    res.headers_mut().insert("X-OpenDive-Brain", proof.parse().unwrap());
                    Ok(res)
                });
            }
            shown
        });
        let tokens = Tokens {
            client: "c".into(),
            brain: "b".into(),
        };
        let connect = || WsTransport::connect_with(&url, Duration::from_secs(5), Some(&tokens));
        assert!(connect().is_ok());
        assert!(connect().is_err());
        assert_eq!(brain.join().unwrap(), ["Bearer c", "Bearer c"]);
        assert_eq!(run_tokens().client.len(), 64);
    }

    #[test]
    fn only_loopback_brains() {
        assert!(loopback_addr("ws://127.0.0.1:8765/v1/session").is_ok());
        assert!(loopback_addr("ws://[::1]:8765/v1/session").is_ok());
        assert!(loopback_addr("ws://10.0.0.2:8765/v1/session").is_err());
        assert!(loopback_addr("ws://8.8.8.8:80/v1/session").is_err());
        assert!(loopback_addr("wss://127.0.0.1:8765/v1/session").is_err());
        assert!(loopback_addr("ws://127.0.0.1:8765/other").is_err());
        let with_credentials = format!("ws://user{}127.0.0.1:8765/v1/session", '@');
        assert!(loopback_addr(&with_credentials).is_err());
    }
}
