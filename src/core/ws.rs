//! Minimal WebSocket client for Concord's Clash WebSocket streams.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::http::Api;

const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// Connects to `path` and forwards every text message to `on_text`, reconnecting until `stop`
/// is set. Blocks the calling thread.
pub fn stream(api: Api, path: &str, stop: Arc<AtomicBool>, on_text: impl Fn(String)) {
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(stream) = connect(&api, path) {
            let _ = read_frames(stream, &stop, &on_text);
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        thread::sleep(Duration::from_millis(600));
    }
}

fn connect(api: &Api, path: &str) -> Result<TcpStream, String> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), api.port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500))
        .map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    let key = ws_key();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n",
        api.port, api.secret
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
        head.push(byte[0]);
        if head.len() > 8192 {
            return Err("握手响应过长".into());
        }
    }
    let head_text = String::from_utf8_lossy(&head);
    if !head_text.starts_with("HTTP/1.1 101") {
        let status = head_text.lines().next().unwrap_or("").to_string();
        return Err(format!("WebSocket 握手失败：{status}"));
    }
    Ok(stream)
}

fn read_frames(
    mut stream: TcpStream,
    stop: &AtomicBool,
    on_text: &impl Fn(String),
) -> Result<(), String> {
    let mut message = Vec::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut header = [0u8; 2];
        stream.read_exact(&mut header).map_err(|e| e.to_string())?;
        let fin = header[0] & 0x80 != 0;
        let opcode = header[0] & 0x0f;
        let masked = header[1] & 0x80 != 0;
        let len = match header[1] & 0x7f {
            126 => {
                let mut b = [0u8; 2];
                stream.read_exact(&mut b).map_err(|e| e.to_string())?;
                u16::from_be_bytes(b) as usize
            }
            127 => {
                let mut b = [0u8; 8];
                stream.read_exact(&mut b).map_err(|e| e.to_string())?;
                u64::from_be_bytes(b) as usize
            }
            n => n as usize,
        };
        if len > MAX_FRAME_BYTES {
            return Err("WebSocket 帧过大".into());
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            stream.read_exact(&mut m).map_err(|e| e.to_string())?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len];
        if len > 0 {
            stream
                .read_exact(&mut payload)
                .map_err(|e| e.to_string())?;
        }
        if let Some(mask) = mask {
            for (i, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[i % 4];
            }
        }
        match opcode {
            0x1 | 0x2 => {
                message.clear();
                message.extend_from_slice(&payload);
                if message.len() > MAX_MESSAGE_BYTES {
                    return Err("WebSocket 消息过大".into());
                }
                if fin {
                    on_text(String::from_utf8_lossy(&message).into_owned());
                    message.clear();
                }
            }
            0x0 => {
                message.extend_from_slice(&payload);
                if message.len() > MAX_MESSAGE_BYTES {
                    return Err("WebSocket 消息过大".into());
                }
                if fin {
                    on_text(String::from_utf8_lossy(&message).into_owned());
                    message.clear();
                }
            }
            0x8 => return Ok(()),
            0x9 => send_frame(&mut stream, 0xA, &payload)?,
            _ => {}
        }
    }
}

fn send_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> Result<(), String> {
    let mut frame = Vec::with_capacity(payload.len() + 8);
    frame.push(0x80 | (opcode & 0x0f));
    if payload.len() < 126 {
        frame.push(0x80 | payload.len() as u8);
    } else {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    }
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    frame.extend_from_slice(&mask);
    for (i, byte) in payload.iter().enumerate() {
        frame.push(byte ^ mask[i % 4]);
    }
    stream.write_all(&frame).map_err(|e| e.to_string())
}

fn ws_key() -> String {
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 32);
    let mut bytes = [0u8; 16];
    let mut state = seed | 1;
    for byte in &mut bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    base64(&bytes)
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18 & 63) as usize] as char);
        out.push(TABLE[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn rejects_oversized_frame_length() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut header = vec![0x81, 0xFF];
            header.extend_from_slice(&u64::MAX.to_be_bytes());
            let _ = sock.write_all(&header);
        });
        let client = TcpStream::connect(addr).unwrap();
        let stop = AtomicBool::new(false);
        let err = read_frames(client, &stop, &|_| {}).unwrap_err();
        assert!(err.contains("帧过大"));
        server.join().unwrap();
    }
}
