//! Release check against GitHub Releases (overridable with `RSTAR_UPDATE_URL`).

use std::process::Command;

use serde_json::Value;

const DEFAULT_UPDATE_URL: &str = "https://api.github.com/repos/rzh0504/rstar/releases/latest";

pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    pub notes: String,
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn endpoint() -> String {
    std::env::var("RSTAR_UPDATE_URL").unwrap_or_else(|_| DEFAULT_UPDATE_URL.to_string())
}

pub fn check() -> Result<Option<UpdateInfo>, String> {
    let url = endpoint();
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args([
        "-fsSL",
        "--max-time",
        "15",
        "--connect-timeout",
        "8",
        "--proto",
        "=http,https",
        "--proto-redir",
        "=http,https",
        "-H",
        "User-Agent: Rstar",
        "-H",
        "Accept: application/vnd.github+json",
        "--",
    ])
    .arg(&url)
    .stdin(std::process::Stdio::null());
    quiet(&mut cmd);
    let output = cmd
        .output()
        .map_err(|e| format!("无法运行 curl：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let text = stderr.trim();
        return Err(if text.is_empty() {
            "请求更新信息失败".into()
        } else {
            format!("请求更新信息失败：{text}")
        });
    }
    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("解析更新信息失败：{e}"))?;
    let tag = value
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "更新响应缺少版本号".to_string())?;
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    let page = value
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or(&url)
        .to_string();
    let notes = value
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if version_newer(&version, current_version()) {
        Ok(Some(UpdateInfo {
            version,
            url: page,
            notes,
        }))
    } else {
        Ok(None)
    }
}

pub fn version_newer(latest: &str, current: &str) -> bool {
    let parts = |v: &str| -> ([u64; 3], bool) {
        let v = v.trim().trim_start_matches(['v', 'V']);
        let prerelease = v.split('+').next().unwrap_or(v).contains('-');
        let mut out = [0u64; 3];
        for (i, part) in v.split(['.', '-', '+']).take(3).enumerate() {
            out[i] = part.parse().unwrap_or(0);
        }
        (out, prerelease)
    };
    let (latest_parts, latest_pre) = parts(latest);
    let (current_parts, current_pre) = parts(current);
    latest_parts > current_parts || (latest_parts == current_parts && current_pre && !latest_pre)
}

fn quiet(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(test)]
mod tests {
    use super::version_newer;

    #[test]
    fn compares_versions() {
        assert!(version_newer("0.2.0", "0.1.0"));
        assert!(version_newer("v0.1.2", "0.1.1"));
        assert!(!version_newer("0.1.0", "0.1.0"));
        assert!(!version_newer("0.1.0", "0.2.0"));
    }

    #[test]
    fn stable_outranks_same_version_prerelease() {
        assert!(version_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!version_newer("1.0.0-rc.1", "1.0.0"));
        assert!(!version_newer("1.0.0-rc.1", "1.0.0-rc.1"));
        assert!(version_newer("1.0.1-beta.1", "1.0.0"));
        assert!(!version_newer("1.0.0+build.5", "1.0.0"));
    }
}
