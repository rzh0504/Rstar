//! Appends kernel log lines to a rotating file under the config directory.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

const MAX_BYTES: u64 = 10 * 1024 * 1024;
const BACKUPS: usize = 3;

pub fn log_dir() -> PathBuf {
    crate::store::config_dir().join("logs")
}

pub fn default_path() -> PathBuf {
    log_dir().join("rstar.log")
}

pub struct LogFile {
    path: PathBuf,
    file: Option<File>,
    size: u64,
    max_bytes: u64,
    backups: usize,
}

impl LogFile {
    pub fn new(path: PathBuf) -> LogFile {
        LogFile::with_limits(path, MAX_BYTES, BACKUPS)
    }

    fn with_limits(path: PathBuf, max_bytes: u64, backups: usize) -> LogFile {
        LogFile {
            path,
            file: None,
            size: 0,
            max_bytes,
            backups,
        }
    }

    pub fn write_line(&mut self, date: &str, time: &str, level: &str, message: &str) {
        let line = format!("{date} {time} {level} {message}\n");
        if self.file.is_none() && !self.open() {
            return;
        }
        if self.size > 0 && self.size + line.len() as u64 > self.max_bytes {
            self.rotate();
        }
        if let Some(file) = self.file.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                self.size += line.len() as u64;
            } else {
                self.file = None;
            }
        }
    }

    fn open(&mut self) -> bool {
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let size = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            Ok(file) => {
                self.file = Some(file);
                self.size = size;
                true
            }
            Err(_) => false,
        }
    }

    fn rotate(&mut self) {
        self.file = None;
        if self.backups == 0 {
            let _ = fs::remove_file(&self.path);
        } else {
            for i in (1..self.backups).rev() {
                let from = self.backup_path(i);
                let to = self.backup_path(i + 1);
                let _ = fs::remove_file(&to);
                if from.exists() {
                    let _ = fs::rename(&from, &to);
                }
            }
            let first = self.backup_path(1);
            let _ = fs::remove_file(&first);
            if self.path.exists() {
                let _ = fs::rename(&self.path, &first);
            }
        }
        self.open();
    }

    fn backup_path(&self, index: usize) -> PathBuf {
        let mut name = self
            .path
            .file_name()
            .map(|name| name.to_os_string())
            .unwrap_or_default();
        name.push(format!(".{index}"));
        self.path.with_file_name(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn rotates_file_by_size() {
        let dir = std::env::temp_dir().join(format!(
            "rstar-log-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("rstar.log");
        {
            let mut log = LogFile::with_limits(path.clone(), 40, 2);
            for i in 0..6 {
                log.write_line("2026-01-01", "12:00:00", "INFO", &format!("line {i}"));
            }
        }
        let current = fs::read_to_string(&path).unwrap();
        assert!(current.contains("line 5"));
        let first = fs::read_to_string(path.with_file_name("rstar.log.1")).unwrap();
        assert!(first.contains("line 4"));
        let second = fs::read_to_string(path.with_file_name("rstar.log.2")).unwrap();
        assert!(second.contains("line 3"));
        assert!(!path.with_file_name("rstar.log.3").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
