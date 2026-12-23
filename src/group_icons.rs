//! Asynchronous download and cache for proxy group icons.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use cpui::{Bitmap, Waker};

use crate::store;

const MAX_ICONS: usize = 128;
const MAX_ICON_BYTES: &str = "1048576";

enum Entry {
    Pending,
    Ready(Bitmap),
    Failed,
}

pub struct GroupIcons {
    entries: HashMap<String, Entry>,
    tx: Sender<(String, Result<Bitmap, String>)>,
    rx: Receiver<(String, Result<Bitmap, String>)>,
}

impl Default for GroupIcons {
    fn default() -> Self {
        let (tx, rx) = channel();
        GroupIcons {
            entries: HashMap::new(),
            tx,
            rx,
        }
    }
}

impl GroupIcons {
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok((url, result)) = self.rx.try_recv() {
            if !self.entries.get(&url).is_some_and(|e| matches!(e, Entry::Pending)) {
                continue;
            }
            let entry = match result {
                Ok(bitmap) => Entry::Ready(bitmap),
                Err(_) => Entry::Failed,
            };
            self.entries.insert(url, entry);
            changed = true;
        }
        changed
    }

    pub fn ensure(&mut self, urls: &[String], waker: &Waker, proxy_port: Option<u16>) {
        for url in urls {
            if url.is_empty()
                || self.entries.contains_key(url)
                || self.entries.len() >= MAX_ICONS
                || !(url.starts_with("http://") || url.starts_with("https://"))
            {
                continue;
            }
            self.entries.insert(url.clone(), Entry::Pending);
            let tx = self.tx.clone();
            let waker = waker.clone();
            let url = url.clone();
            thread::spawn(move || {
                let result = load_icon(&url, proxy_port);
                let _ = tx.send((url, result));
                waker.wake();
            });
        }
    }

    pub fn bitmap(&self, url: &str) -> Option<&Bitmap> {
        match self.entries.get(url)? {
            Entry::Ready(bitmap) => Some(bitmap),
            _ => None,
        }
    }
}

fn load_icon(url: &str, proxy_port: Option<u16>) -> Result<Bitmap, String> {
    let path = cache_path(url);
    if let Ok(bytes) = fs::read(&path) {
        if let Ok(bitmap) = Bitmap::from_png(&bytes) {
            return Ok(bitmap);
        }
        let _ = fs::remove_file(&path);
    }
    let bytes = match proxy_port {
        Some(port) => {
            fetch_icon(url, Some(port)).or_else(|_| fetch_icon(url, None))?
        }
        None => fetch_icon(url, None)?,
    };
    let bitmap = Bitmap::from_png(&bytes).map_err(|e| format!("图标解码失败：{e}"))?;
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(&path, &bytes);
    Ok(bitmap)
}

fn fetch_icon(url: &str, proxy_port: Option<u16>) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    if let Some(port) = proxy_port {
        cmd.arg("--proxy").arg(format!("http://127.0.0.1:{port}"));
    }
    cmd.args([
        "-fsSL",
        "--max-time",
        "10",
        "--connect-timeout",
        "5",
        "--max-filesize",
        MAX_ICON_BYTES,
        "--proto",
        "=http,https",
        "--proto-redir",
        "=http,https",
        "-A",
        "clash.meta",
        "--",
    ])
    .arg(url)
    .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("无法运行 curl 下载图标：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("图标下载失败：{}", stderr.trim()));
    }
    if output.stdout.is_empty() || output.stdout.len() > 1024 * 1024 {
        return Err("图标内容无效".into());
    }
    Ok(output.stdout)
}

fn cache_path(url: &str) -> PathBuf {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in url.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    store::config_dir()
        .join("icons")
        .join(format!("{hash:016x}.png"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_paths_are_stable_and_distinct() {
        let a = cache_path("https://example.com/a.png");
        let b = cache_path("https://example.com/b.png");
        assert_eq!(a, cache_path("https://example.com/a.png"));
        assert_ne!(a, b);
        assert_eq!(a.file_name().unwrap().to_string_lossy().len(), 20);
    }
}
