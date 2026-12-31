use std::path::PathBuf;
use std::process::Command;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/rstar.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let ico = manifest.join("assets/rstar.ico").display().to_string().replace('\\', "/");
    let rc_src = out_dir.join("rstar-icon.rc");
    let res = out_dir.join("rstar-icon.res");
    std::fs::write(&rc_src, format!("1 ICON \"{ico}\"\n")).unwrap();

    let rc = find_rc().expect("Windows SDK rc.exe not found");
    let status = Command::new(rc)
        .arg("/nologo")
        .arg(format!("/fo{}", res.display()))
        .arg(&rc_src)
        .status()
        .expect("failed to run rc.exe");
    assert!(status.success(), "rc.exe failed: {status}");

    println!("cargo:rustc-link-arg={}", res.display());
}

fn find_rc() -> Option<PathBuf> {
    if let Some(rc) = std::env::var_os("RC").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(rc);
    }
    for root in kits_roots() {
        let bin = root.join("bin");
        let candidates: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(&bin)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter_map(|dir| {
                let ver = dir
                    .file_name()?
                    .to_str()?
                    .split('.')
                    .map(|s| s.parse::<u32>().ok())
                    .collect::<Option<Vec<_>>>()?;
                let rc = dir.join("x64/rc.exe");
                (ver.len() == 4 && rc.is_file()).then_some((ver, rc))
            })
            .collect();
        if let Some((_, rc)) = candidates.into_iter().max_by(|a, b| a.0.cmp(&b.0)) {
            return Some(rc);
        }
    }
    Some(PathBuf::from("rc.exe"))
}

fn kits_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(out) = Command::new("reg")
        .args(["query", r"HKLM\SOFTWARE\Microsoft\Windows Kits\Installed Roots", "/v", "KitsRoot10"])
        .output()
        && out.status.success()
        && let Some(line) = String::from_utf8_lossy(&out.stdout)
            .lines()
            .find(|l| l.contains("KitsRoot10"))
        && let Some(path) = line.split_whitespace().last()
    {
        roots.push(PathBuf::from(path));
    }
    for key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(dir) = std::env::var_os(key).map(PathBuf::from) {
            roots.push(dir.join("Windows Kits/10"));
        }
    }
    roots.retain(|p| p.join("bin").is_dir());
    roots.dedup();
    roots
}
