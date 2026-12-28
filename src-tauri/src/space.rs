//! What an installation needs and what the PC has: shown before a game is installed.
//!
//! The launchers don't publish the size of a game that is not installed, so it is the storage
//! requirement of the game's Steam page (also for the games of other stores that are on Steam):
//! an approximation. The answers are cached in `sizes.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::model::Game;
use crate::{accounts, art, epic_install, gog_install, platform, steam, store};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Space {
    /// `None` when the size is not known.
    pub size: Option<u64>,
    /// Free bytes on the drive the game is meant to go to.
    pub free: Option<u64>,
    /// That drive, as `D:`.
    pub drive: String,
}

/// `folders` are the game folders of the settings: the drive they are on is where the user keeps games.
/// Without any, the drive the store's launcher installs to is used.
pub fn of(game: &Game, data_dir: &Path, online: bool, folders: &[String]) -> Space {
    let target = chosen_folder(folders).unwrap_or_else(|| install_folder(&game.source));
    // GOG tells what has to be downloaded; better than nothing when the game has no Steam page.
    let download = || game.id.strip_prefix("gog:").filter(|_| online).and_then(gog_install::download_size);
    // Epic's manifest holds the exact installed size.
    let exact = || (game.source == "epic" && online).then(|| epic_install::installed_size(data_dir, &game.launch_uri)).flatten();
    Space { size: exact().or_else(|| size(game, data_dir, online)).or_else(download), free: free_bytes(&target), drive: drive(&target) }
}

fn size(game: &Game, data_dir: &Path, online: bool) -> Option<u64> {
    let app = match game.id.strip_prefix("steam:") {
        Some(id) => id.parse().ok()?,
        // A demo outside Steam is much smaller than the full game its name leads to.
        None if game.kind == "demo" => return None,
        None => art::steam_id(data_dir, &game.id)?,
    };
    let mut cache: HashMap<String, u64> = store::load(data_dir, "sizes.json");
    if let Some(n) = cache.get(&app.to_string()) {
        return Some(*n);
    }
    if !online {
        return None;
    }
    let text = accounts::get_text(&format!("https://store.steampowered.com/api/appdetails?appids={app}&filters=basic&l=english")).ok()?;
    let answer: serde_json::Value = serde_json::from_str(&text).ok()?;
    let found = requirement(answer[app.to_string()]["data"]["pc_requirements"]["minimum"].as_str()?)?;
    cache.insert(app.to_string(), found);
    store::save(data_dir, "sizes.json", &cache);
    Some(found)
}

/// The bytes named by the storage line of a Steam requirements list, e.g.
/// `<strong>Storage:</strong> 150 GB available space`.
fn requirement(html: &str) -> Option<u64> {
    let start = ["Storage:", "Hard Drive:", "Hard Disk Space:"].iter().find_map(|k| html.find(k).map(|at| at + k.len()))?;
    let rest = &html[start..];
    let line = &rest[..rest.find("<br").into_iter().chain(rest.find("</li>")).min().unwrap_or(rest.len())];
    // Tags are dropped, so only the words of the line are left.
    let mut text = String::new();
    let mut tag = false;
    for c in line.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            c if !tag => text.push(c.to_ascii_uppercase()),
            _ => {}
        }
    }
    [("TB", 1u64 << 40), ("GB", 1 << 30), ("MB", 1 << 20)].iter().find_map(|(unit, factor)| {
        let before = text[..text.find(unit)?].trim_end();
        let digits = before.len() - before.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ',').len();
        let n: f64 = before[before.len() - digits..].replace(',', ".").parse().ok()?;
        (n > 0.0).then(|| (n * *factor as f64) as u64)
    })
}

/// The first game folder that is on a drive present now.
fn chosen_folder(folders: &[String]) -> Option<PathBuf> {
    folders.iter().map(PathBuf::from).find(|f| free_bytes(f).is_some())
}

/// Where the launcher of a store installs by default (a folder or just its drive).
fn install_folder(source: &str) -> PathBuf {
    let system = || PathBuf::from(std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into()));
    match source {
        // Steam asks which library to use; the one with the most room is the best it can offer.
        "steam" => platform::steam_root().and_then(|root| steam::libraries(&root).into_iter().max_by_key(|l| free_bytes(l))).unwrap_or_else(system),
        "ubisoft" => ubisoft_folder().unwrap_or_else(system),
        _ => system(),
    }
}

/// `game_installation_path` of the Ubisoft Connect settings.
fn ubisoft_folder() -> Option<PathBuf> {
    let file = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Ubisoft Game Launcher\settings.yaml");
    let text = std::fs::read_to_string(file).ok()?;
    let value = text.lines().find_map(|l| l.trim().strip_prefix("game_installation_path:"))?.trim().trim_matches(['"', '\'']);
    (!value.is_empty()).then(|| PathBuf::from(value.replace('/', "\\")))
}

/// `D:` for `D:\Games`.
fn drive(path: &Path) -> String {
    path.to_string_lossy().chars().take(2).collect::<String>().to_uppercase()
}

#[cfg(windows)]
pub fn free_bytes(path: &Path) -> Option<u64> {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    // Asked for the root of the drive: the install folder may not exist yet.
    let root = HSTRING::from(format!("{}\\", drive(path)));
    let mut free = 0u64;
    unsafe { GetDiskFreeSpaceExW(&root, Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(not(windows))]
pub fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_requirement_is_read_from_the_store_page() {
        let html = "<ul><li><strong>Memory:</strong> 8 GB RAM<br></li><li><strong>Storage:</strong> 150 GB available space<br></li></ul>";
        assert_eq!(requirement(html), Some(150 << 30));
        assert_eq!(requirement("<strong>Hard Drive:</strong> 500 MB"), Some(500 << 20));
        assert_eq!(requirement("<strong>Storage:</strong> SSD 1,5 GB"), Some(3 << 29));
        assert_eq!(requirement("<strong>Memory:</strong> 8 GB RAM"), None);
    }

    #[test]
    fn without_game_folders_the_launcher_decides() {
        assert_eq!(chosen_folder(&[]), None);
    }

    #[test]
    fn drive_is_taken_from_the_path() {
        assert_eq!(drive(Path::new(r"d:\Games\Ubisoft")), "D:");
    }
}
