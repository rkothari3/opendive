use std::ffi::c_void;

use serde_json::json;
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows::core::{Error, HSTRING, PCWSTR, Result as Win, w};

const MODEL: &str = "gpt-4o-mini-tts";
const CHUNK: usize = 4_800;
const MOST: usize = 4_000;

pub struct Server<'a> {
    pub host: &'a str,
    pub port: u16,
    pub secure: bool,
}

pub const OPENAI: Server = Server {
    host: "api.openai.com",
    port: 443,
    secure: true,
};

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn handle(raw: *mut c_void) -> Win<Handle> {
    if raw.is_null() {
        Err(Error::from_thread())
    } else {
        Ok(Handle(raw))
    }
}

pub fn speech(
    server: &Server,
    key: &str,
    voice: &str,
    rate: f64,
    text: &str,
    play: &mut dyn FnMut(Vec<i16>) -> bool,
) -> Result<(), String> {
    if !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("the OpenAI key has unusual characters".into());
    }
    let body = json!({
        "model": MODEL,
        "input": text.chars().take(MOST).collect::<String>(),
        "voice": voice,
        "response_format": "pcm",
        "speed": rate.clamp(0.25, 4.0),
    })
    .to_string();
    let headers: Vec<u16> = format!("Authorization: Bearer {key}\r\nContent-Type: application/json")
        .encode_utf16()
        .collect();
    let open = || -> Win<(Handle, Handle, Handle, u32)> {
        unsafe {
            let session = handle(WinHttpOpen(
                w!("OpenDive"),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ))?;
            WinHttpSetTimeouts(session.0, 5_000, 5_000, 20_000, 20_000)?;
            let connection = handle(WinHttpConnect(session.0, &HSTRING::from(server.host), server.port, 0))?;
            let flags = if server.secure {
                WINHTTP_FLAG_SECURE
            } else {
                WINHTTP_OPEN_REQUEST_FLAGS(0)
            };
            let request = handle(WinHttpOpenRequest(
                connection.0,
                w!("POST"),
                w!("/v1/audio/speech"),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ))?;
            let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_le_bytes();
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never))?;
            let length = body.len() as u32;
            WinHttpSendRequest(request.0, Some(&headers), Some(body.as_ptr().cast()), length, length, 0)?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
            let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut status).cast()),
                &mut size,
                std::ptr::null_mut(),
            )?;
            Ok((session, connection, request, status))
        }
    };
    let (_session, _connection, request, status) = open().map_err(|e| e.message())?;
    if !(200..300).contains(&status) {
        return Err(format!("OpenAI answered {status}"));
    }
    let (mut pending, mut buffer, mut heard) = (Vec::new(), [0u8; CHUNK], false);
    loop {
        let mut read = 0;
        unsafe { WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), CHUNK as u32, &mut read) }
            .map_err(|e| e.message())?;
        if read == 0 {
            break;
        }
        pending.extend_from_slice(&buffer[..read as usize]);
        while pending.len() >= CHUNK {
            heard = true;
            if !play(crate::voice::samples(&pending[..CHUNK])) {
                return Ok(());
            }
            pending.drain(..CHUNK);
        }
    }
    if pending.len() >= 2 {
        play(crate::voice::samples(&pending));
    } else if !heard {
        return Err("OpenAI sent no audio".into());
    }
    Ok(())
}
