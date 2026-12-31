//! Minimal HTTP/1.1 client for Concord's local Clash REST API.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Api {
    pub port: u16,
    pub secret: String,
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl Api {
    pub fn request(&self, method: &str, path: &str, body: Option<&str>) -> Result<Reply, String> {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port);
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500))
            .map_err(|e| format!("无法连接内核 API：{e}"))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let payload = body.unwrap_or("");
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n",
            self.port, self.secret
        );
        if !payload.is_empty() {
            req.push_str("Content-Type: application/json\r\n");
            req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("发送请求失败：{e}"))?;
        if !payload.is_empty() {
            stream
                .write_all(payload.as_bytes())
                .map_err(|e| format!("发送请求失败：{e}"))?;
        }
        let mut buf = Vec::new();
        stream
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取响应失败：{e}"))?;
        parse_reply(&buf)
    }

    pub fn get(&self, path: &str) -> Result<Value, String> {
        let reply = self.request("GET", path, None)?;
        if !(200..300).contains(&reply.status) {
            return Err(reply_error(&reply));
        }
        serde_json::from_str(&reply.body).map_err(|e| format!("解析响应失败：{e}"))
    }

    pub fn send(&self, method: &str, path: &str, body: Option<&str>) -> Result<(), String> {
        let reply = self.request(method, path, body)?;
        if !(200..300).contains(&reply.status) {
            return Err(reply_error(&reply));
        }
        Ok(())
    }

    pub fn version(&self) -> Result<String, String> {
        let value = self.get("/version")?;
        value
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "缺少 version 字段".to_string())
    }

    pub fn get_proxies(&self) -> Result<Value, String> {
        self.get("/proxies")
    }

    pub fn get_rules(&self) -> Result<Value, String> {
        self.get("/rules")
    }

    pub fn get_providers_rules(&self) -> Result<Value, String> {
        self.get("/providers/rules")
    }

    pub fn update_rule_provider(&self, name: &str) -> Result<(), String> {
        self.send(
            "PUT",
            &format!("/providers/rules/{}", encode_component(name)),
            None,
        )
    }

    pub fn patch_configs(&self, body: &str) -> Result<(), String> {
        self.send("PATCH", "/configs", Some(body))
    }

    pub fn put_configs(&self, body: &str) -> Result<(), String> {
        self.send("PUT", "/configs", Some(body))
    }

    pub fn select_proxy(&self, group: &str, node: &str) -> Result<(), String> {
        let body = serde_json::json!({ "name": node }).to_string();
        self.send(
            "PUT",
            &format!("/proxies/{}", encode_component(group)),
            Some(&body),
        )
    }

    pub fn unfix_proxy(&self, group: &str) -> Result<(), String> {
        self.send(
            "DELETE",
            &format!("/proxies/{}", encode_component(group)),
            None,
        )
    }

    pub fn close_connection(&self, id: &str) -> Result<(), String> {
        self.send(
            "DELETE",
            &format!("/connections/{}", encode_component(id)),
            None,
        )
    }

    pub fn close_all_connections(&self) -> Result<(), String> {
        self.send("DELETE", "/connections", None)
    }

    pub fn proxy_delay(&self, name: &str, timeout_ms: u32, url: &str) -> Result<Value, String> {
        let path = format!(
            "/proxies/{}/delay?timeout={timeout_ms}&url={}",
            encode_component(name),
            encode_component(url)
        );
        self.get(&path)
    }
}

fn reply_error(reply: &Reply) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(&reply.body)
        && let Some(message) = value.get("message").and_then(Value::as_str)
        && !message.is_empty()
    {
        return message.to_string();
    }
    let body = reply.body.trim();
    if !body.is_empty() && body.len() < 200 && !body.starts_with('{') {
        return body.to_string();
    }
    format!("HTTP {}", reply.status)
}

fn parse_reply(buf: &[u8]) -> Result<Reply, String> {
    let sep = find(buf, b"\r\n\r\n").ok_or_else(|| "无效的 HTTP 响应".to_string())?;
    let head = String::from_utf8_lossy(&buf[..sep]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| "无效的 HTTP 状态行".to_string())?;
    let mut chunked = false;
    for line in lines {
        if let Some((key, value)) = line.split_once(':')
            && key.trim().eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    let raw = &buf[sep + 4..];
    let body = if chunked {
        decode_chunked(raw)?
    } else {
        raw.to_vec()
    };
    Ok(Reply {
        status,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let line_end = find(data, b"\r\n").ok_or_else(|| "分块响应被截断".to_string())?;
        let line = String::from_utf8_lossy(&data[..line_end]);
        let size_text = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| "无效的分块长度".to_string())?;
        data = &data[line_end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err("分块响应被截断".to_string());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Percent-encodes a path segment or query value.
pub fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Decodes `%XX` sequences and `+` (for form-style names) in a header value.
pub fn decode_component(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    out.push(value);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_chunked_replies() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        let reply = parse_reply(plain).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, "{}");

        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
        let reply = parse_reply(chunked).unwrap();
        assert_eq!(reply.body, "abcde");
    }

    #[test]
    fn encodes_path_segments() {
        assert_eq!(encode_component("节点 选择"), "%E8%8A%82%E7%82%B9%20%E9%80%89%E6%8B%A9");
        assert_eq!(encode_component("http://a/b?c=d"), "http%3A%2F%2Fa%2Fb%3Fc%3Dd");
    }
}
