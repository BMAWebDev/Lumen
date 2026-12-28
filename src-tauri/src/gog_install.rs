//! Installing a GOG game without GOG Galaxy: the offline installers of the account are downloaded
//! and run silently, into the user's game folder.
//!
//! The download is kept in `<game folder>\.lumen-downloads\<id>` until the installation succeeds, so
//! an interrupted one goes on where it stopped. The installer is only run when Windows says GOG signed it.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use crate::accounts::{self, send, Body};
use crate::jobs::{self, Handle};
use crate::{platform, space, util};

const DOWNLOADS: &str = ".lumen-downloads";

/// One file of an installer: the address that gives its real link, and its size.
#[derive(Debug, PartialEq)]
struct Part {
    link: String,
    size: u64,
}

/// The Windows installer in the wanted language, else the English one, else the first.
fn parse_installer(product: &Value, language: &str) -> Vec<Part> {
    let all = product["downloads"]["installers"].as_array().map(Vec::as_slice).unwrap_or_default();
    let windows: Vec<&Value> = all.iter().filter(|i| i["os"].as_str() == Some("windows")).collect();
    let by = |lang: &str| windows.iter().find(|i| i["language"].as_str() == Some(lang)).copied();
    let Some(installer) = by(language).or_else(|| by("en")).or_else(|| windows.first().copied()) else { return Vec::new() };
    let files = installer["files"].as_array().map(Vec::as_slice).unwrap_or_default();
    files
        .iter()
        .filter_map(|f| {
            let link = f["downlink"].as_str().filter(|l| l.starts_with("https://api.gog.com/"))?;
            Some(Part { link: link.to_string(), size: f["size"].as_u64().unwrap_or(0) })
        })
        .collect()
}

fn installer(id: &str) -> Result<Vec<Part>, String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(crate::t!("Invalid game.", "Joc invalid.").into());
    }
    let product = send("GET", &format!("https://api.gog.com/products/{id}?expand=downloads"), &[], Body::None).map_err(|e| e.message())?;
    let parts = parse_installer(&product, if util::is_ro() { "ro" } else { "en" });
    if parts.is_empty() {
        return Err(crate::t!("GOG has no Windows installer for this game.", "GOG nu are un installer de Windows pentru acest joc.").into());
    }
    Ok(parts)
}

/// How much has to be downloaded for a game (its installed size is larger).
pub fn download_size(id: &str) -> Option<u64> {
    let total: u64 = installer(id).ok()?.iter().map(|p| p.size).sum();
    (total > 0).then_some(total)
}

/// Starts downloading and installing in the background.
pub fn start(data_dir: &Path, id: &str, name: &str, folders: &[String]) -> Result<(), String> {
    let folder = folders.iter().map(PathBuf::from).find(|f| f.is_dir()).ok_or(crate::t!(
        "Add a game folder first (Settings → Game folders): GOG games are installed there.",
        "Adaugă întâi un folder de jocuri (Setări → Foldere cu jocuri): acolo se instalează jocurile GOG."
    ))?;
    let job_id = format!("gog:{id}");
    let (data_dir, id, name) = (data_dir.to_path_buf(), id.to_string(), name.to_string());
    jobs::start(&job_id, move |job| run(&data_dir, &id, &name, &folder, job));
    Ok(())
}

/// The file name of a download address: only an installer or one of its data files is accepted.
fn file_name(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let raw = path.rsplit('/').next()?.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let escaped = (raw[i] == b'%').then(|| raw.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match escaped {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(raw[i]);
                i += 1;
            }
        }
    }
    let name = String::from_utf8(out).ok()?;
    let safe = !name.starts_with('.') && !name.chars().any(|c| c.is_control() || r#"<>:"/\|?*'"#.contains(c));
    let lower = name.to_lowercase();
    (safe && (lower.ends_with(".exe") || lower.ends_with(".bin"))).then_some(name)
}

fn cancelled() -> String {
    "cancelled".into()
}

fn run(data_dir: &Path, id: &str, name: &str, folder: &Path, job: &Handle) -> Result<(), String> {
    let parts = installer(id)?;
    let total: u64 = parts.iter().map(|p| p.size).sum();
    let downloads = folder.join(DOWNLOADS).join(id);
    fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
    job.update(|p| p.total = total);

    let mut setup = None;
    let mut before = 0;
    let mut access = accounts::gog_access(data_dir)?;
    for (n, part) in parts.iter().enumerate() {
        // The access token lasts an hour: a later file gets a new one.
        if n > 0 {
            access = accounts::gog_access(data_dir)?;
        }
        let auth = format!("Bearer {access}");
        let answer = send("GET", &part.link, &[("Authorization", &auth)], Body::None).map_err(|e| e.message())?;
        let url = answer["downlink"].as_str().filter(|u| u.starts_with("https://")).ok_or(crate::t!("GOG did not give a download link.", "GOG nu a dat un link de descărcare."))?;
        let file = file_name(url).ok_or(crate::t!("GOG sent a file Lumen does not recognize.", "GOG a trimis un fișier pe care Lumen nu îl recunoaște."))?;
        let target = downloads.join(&file);
        if !target.is_file() {
            // Room for what is left to download and for the installed game.
            let needed = total.saturating_sub(before) + total;
            if space::free_bytes(folder).is_some_and(|free| free < needed) {
                return Err(crate::t!("Not enough free space on the drive of the game folder.", "Nu este destul spațiu liber pe discul folderului de jocuri.").into());
            }
            download(url, &target, job.cancel_flag(), |done| job.update(|p| p.done = before + done))?;
        }
        before += fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
        job.update(|p| p.done = before);
        if setup.is_none() && file.to_lowercase().ends_with(".exe") {
            setup = Some(target);
        }
    }
    if job.cancelled() {
        return Err(cancelled());
    }
    let setup = setup.ok_or(crate::t!("The download has no installer.", "Descărcarea nu conține un installer."))?;
    job.update(|p| p.installing = true);
    install(&setup, &folder.join(jobs::folder_name(name)))?;
    let _ = fs::remove_dir_all(&downloads);
    let _ = fs::remove_dir(folder.join(DOWNLOADS));
    Ok(())
}

/// Downloads to `<target>.part`, going on from where an earlier try stopped.
fn download(url: &str, target: &Path, cancel: &AtomicBool, report: impl Fn(u64)) -> Result<(), String> {
    let part = PathBuf::from(format!("{}.part", target.to_string_lossy()));
    let have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    // No limit on the whole request (games are large), only on a silent connection.
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(60)).build();
    let mut request = agent.get(url);
    if have > 0 {
        request = request.set("Range", &format!("bytes={have}-"));
    }
    let failed = || crate::t!("The download stopped. Try again: it goes on from where it was.", "Descărcarea s-a oprit. Încearcă din nou: continuă de unde a rămas.").to_string();
    let response = request.call().map_err(|_| failed())?;
    let resumed = response.status() == 206;
    let length: Option<u64> = response.header("Content-Length").and_then(|v| v.parse().ok());
    let mut done = if resumed { have } else { 0 };
    let expected = length.map(|l| l + done);
    let mut file = fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(&part).map_err(|e| e.to_string())?;
    let mut reader = response.into_reader();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        let n = reader.read(&mut buffer).map_err(|_| failed())?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        report(done);
    }
    if expected.is_some_and(|e| e != done) {
        return Err(failed());
    }
    drop(file);
    fs::rename(&part, target).map_err(|e| e.to_string())
}

/// Checks the signature, then runs the installer silently (Windows asks for permission) and waits.
fn install(setup: &Path, into: &Path) -> Result<(), String> {
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "''"));
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
         try {{\n\
           $s = Get-AuthenticodeSignature -LiteralPath {setup}\n\
           if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'GOG') {{ 'UNSIGNED'; exit }}\n\
           $a = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=\"' + {into} + '\"'\n\
           $p = Start-Process -FilePath {setup} -ArgumentList $a -Verb RunAs -Wait -PassThru\n\
           'EXIT:' + $p.ExitCode\n\
         }} catch {{ 'ERR:' + $_.Exception.Message }}",
        setup = quote(setup),
        into = quote(into),
    );
    let out = platform::powershell(&script)?;
    match out.trim() {
        "EXIT:0" => Ok(()),
        "UNSIGNED" => Err(crate::t!("The installer is not signed by GOG, so Lumen did not run it.", "Installerul nu este semnat de GOG, așa că Lumen nu l-a rulat.").into()),
        other => Err(format!("{} ({})", crate::t!("The installation did not finish.", "Instalarea nu s-a terminat."), other.trim_start_matches("ERR:"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_installer_of_the_language_is_chosen() {
        let installer = |os: &str, lang: &str, n: u64| serde_json::json!({ "os": os, "language": lang, "files": [{ "size": n, "downlink": format!("https://api.gog.com/products/1/downlink/installer/{n}") }] });
        let product = serde_json::json!({ "downloads": { "installers": [installer("mac", "ro", 1), installer("windows", "de", 2), installer("windows", "en", 3)] } });
        assert_eq!(parse_installer(&product, "ro")[0].size, 3);
        assert_eq!(parse_installer(&product, "de")[0].size, 2);
        assert!(parse_installer(&serde_json::json!({}), "en").is_empty());
    }

    #[test]
    fn only_installer_files_with_safe_names_are_accepted() {
        assert_eq!(file_name("https://cdn/x/setup_game_%281.0%29.exe?token=a/b").as_deref(), Some("setup_game_(1.0).exe"));
        assert_eq!(file_name("https://cdn/x/setup-1.bin").as_deref(), Some("setup-1.bin"));
        assert_eq!(file_name("https://cdn/x/..%5C..%5Cevil.exe"), None);
        assert_eq!(file_name("https://cdn/x/readme.txt"), None);
        assert_eq!(jobs::folder_name("The Witcher 3: Wild Hunt."), "The Witcher 3 Wild Hunt");
    }
}
