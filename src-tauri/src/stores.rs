//! Importing the games installed through other launchers: Ubisoft Connect, Epic Games Store, GOG.
//!
//! Each launcher records its installed games in a well-known place (the registry or a manifest
//! folder), so no launcher has to be running. The games get the launcher's id as their `source`,
//! which is what the library's platform filters use.
//!
//! Only installed games can be read this way: the lists of owned games are either encrypted on
//! disk (Ubisoft Connect) or only kept on the launcher's servers (Epic, GOG).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::model::Game;
use crate::{platform, util};

const UBISOFT_KEY: &str = r"HKLM\SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs";
const GOG_KEY: &str = r"HKLM\SOFTWARE\WOW6432Node\GOG.com\Games";

/// The installed games of every supported launcher.
pub fn scan() -> Vec<Game> {
    let mut games = Vec::new();
    games.extend(ubisoft(&reg_query(UBISOFT_KEY)));
    games.extend(epic(&epic_manifests_dir()));
    games.extend(gog(&reg_query(GOG_KEY)));
    games
}

// ---------------------------------------------------------------------------
// Registry (read through `reg query`, like the rest of the project)
// ---------------------------------------------------------------------------

/// One registry key with its values; the value names are lowercase.
struct RegKey {
    /// The full path of the key.
    path: String,
    values: HashMap<String, String>,
}

impl RegKey {
    /// The last part of the path: the id of a game.
    fn leaf(&self) -> &str {
        self.path.rsplit('\\').next().unwrap_or_default()
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(|s| s.trim()).filter(|s| !s.is_empty())
    }
}

/// The key and all its subkeys, or nothing if the key doesn't exist.
fn reg_query(key: &str) -> String {
    platform::hidden("reg")
        .args(["query", key, "/s"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Reads the output of `reg query <key> /s`: a line with the path of a key, then its values
/// as `    Name    REG_SZ    data`.
fn parse_reg(text: &str) -> Vec<RegKey> {
    let mut keys: Vec<RegKey> = Vec::new();
    for line in text.lines() {
        if line.starts_with("HKEY_") {
            keys.push(RegKey { path: line.trim().to_string(), values: HashMap::new() });
        } else if let (Some(key), Some(at)) = (keys.last_mut(), line.find("    REG_")) {
            let name = line[..at].trim().to_lowercase();
            let rest = &line[at + 4..];
            let data = rest.find(char::is_whitespace).map(|i| rest[i..].trim()).unwrap_or_default();
            if !name.is_empty() {
                key.values.insert(name, data.to_string());
            }
        }
    }
    keys
}

/// Registry paths use `/` in some launchers and may end with a separator.
fn clean_path(p: &str) -> PathBuf {
    PathBuf::from(p.replace('/', "\\").trim_end_matches('\\'))
}

fn folder_name(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn is_numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

// ---------------------------------------------------------------------------
// Ubisoft Connect
// ---------------------------------------------------------------------------

/// `Installs\<id>` holds `InstallDir`; the registry has no title, so the game folder gives the name
/// (Ubisoft installs under `games\<Title>`).
fn ubisoft(reg: &str) -> Vec<Game> {
    parse_reg(reg)
        .iter()
        .filter(|k| is_numeric(k.leaf()))
        .filter_map(|k| {
            let dir = clean_path(k.value("installdir")?);
            let name = folder_name(&dir);
            if name.is_empty() || !dir.is_dir() {
                return None;
            }
            let id = k.leaf();
            Some(Game {
                id: format!("ubisoft:{id}"),
                source: "ubisoft".into(),
                installed: true,
                name,
                install_dir: dir.to_string_lossy().into_owned(),
                launch_uri: format!("uplay://launch/{id}/0"),
                launch_args: Vec::new(),
                cover: Vec::new(),
                hero: Vec::new(),
                logo: Vec::new(),
                size_bytes: 0,
                icon: None,
                kind: String::new(),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Epic Games Store
// ---------------------------------------------------------------------------

fn epic_manifests_dir() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("Epic")
        .join("EpicGamesLauncher")
        .join("Data")
        .join("Manifests")
}

/// Epic also lists DLC, engine versions and plugins in its manifests; they are not games.
fn epic_is_game(m: &serde_json::Value) -> bool {
    let text = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or_default();
    let app = text("AppName");
    let main = text("MainGameAppName");
    if !main.is_empty() && !main.eq_ignore_ascii_case(app) {
        return false;
    }
    let categories = m.get("AppCategories").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    !categories.iter().filter_map(|c| c.as_str()).any(|c| {
        let c = c.to_lowercase();
        c.starts_with("addons") || c.starts_with("plugins") || c.starts_with("engines") || c == "software"
    })
}

/// Every `*.item` manifest of the folder is one installed Epic app.
fn epic(manifests: &Path) -> Vec<Game> {
    let Ok(rd) = fs::read_dir(manifests) else { return Vec::new() };
    let mut games = Vec::new();
    for e in rd.flatten() {
        let path = e.path();
        if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("item")) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Ok(m) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { continue };
        if let Some(g) = epic_game(&m) {
            games.push(g);
        }
    }
    games
}

fn epic_game(m: &serde_json::Value) -> Option<Game> {
    let text = |k: &str| m.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let (name, app) = (text("DisplayName")?, text("AppName")?);
    let dir = clean_path(text("InstallLocation")?);
    if m.get("bIsIncompleteInstall").and_then(|v| v.as_bool()).unwrap_or(false) || !epic_is_game(m) || !dir.is_dir() {
        return None;
    }
    // The launcher addresses a game as `namespace:catalog item:app name`; the app name alone also works.
    let target = match (text("CatalogNamespace"), text("CatalogItemId")) {
        (Some(ns), Some(item)) => format!("{ns}%3A{item}%3A{app}"),
        _ => app.to_string(),
    };
    Some(Game {
        id: format!("epic:{app}"),
        source: "epic".into(),
        installed: true,
        name: name.to_string(),
        install_dir: dir.to_string_lossy().into_owned(),
        launch_uri: format!("com.epicgames.launcher://apps/{target}?action=launch&silent=true"),
        launch_args: Vec::new(),
        cover: Vec::new(),
        hero: Vec::new(),
        logo: Vec::new(),
        size_bytes: m.get("InstallSize").and_then(|v| v.as_u64()).unwrap_or(0),
        icon: None,
        kind: String::new(),
    })
}

// ---------------------------------------------------------------------------
// GOG
// ---------------------------------------------------------------------------

/// `Games\<id>` holds the title, the folder and the executable; DLC entries point at their base game
/// through `dependsOn`. GOG games run on their own, so the executable is started directly.
fn gog(reg: &str) -> Vec<Game> {
    parse_reg(reg)
        .iter()
        .filter(|k| is_numeric(k.leaf()) && k.value("dependson").is_none())
        .filter_map(|k| {
            let name = k.value("gamename")?;
            let dir = clean_path(k.value("path")?);
            let exe = clean_path(k.value("exe")?);
            if !dir.is_dir() || !exe.is_file() {
                return None;
            }
            let args = k.value("launchparam").map(|p| p.split_whitespace().map(str::to_owned).collect()).unwrap_or_default();
            Some(Game {
                id: format!("gog:{}", k.leaf()),
                source: "gog".into(),
                installed: true,
                name: name.trim_end_matches(['™', '®']).trim().to_string(),
                install_dir: dir.to_string_lossy().into_owned(),
                launch_uri: exe.to_string_lossy().into_owned(),
                launch_args: args,
                cover: Vec::new(),
                hero: Vec::new(),
                logo: Vec::new(),
                size_bytes: 0,
                icon: None,
                kind: String::new(),
            })
        })
        .collect()
}

/// Whether two game folders are the same place.
pub fn same_dir(a: &str, b: &str) -> bool {
    util::norm_path(a) == util::norm_path(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder that exists on any machine, standing in for a game's install folder.
    fn existing_dir() -> String {
        std::env::temp_dir().to_string_lossy().trim_end_matches(['\\', '/']).to_string()
    }

    #[test]
    fn registry_output_is_parsed_with_spaces_in_names_and_values() {
        let text = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\X\\Installs\r\n\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\X\\Installs\\720\r\n    InstallDir    REG_SZ    C:/Program Files (x86)/Ubi/games/Far Cry 5/\r\n    Some Name    REG_DWORD    0x1\r\n";
        let keys = parse_reg(text);
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[1].leaf(), "720");
        assert_eq!(keys[1].value("installdir"), Some("C:/Program Files (x86)/Ubi/games/Far Cry 5/"));
        assert_eq!(keys[1].value("some name"), Some("0x1"));
    }

    #[test]
    fn ubisoft_game_is_named_after_its_folder() {
        let dir = existing_dir();
        let text = format!("HKEY_LOCAL_MACHINE\\SOFTWARE\\X\\Installs\r\n\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\X\\Installs\\720\r\n    InstallDir    REG_SZ    {}/\r\n", dir.replace('\\', "/"));
        let games = ubisoft(&text);
        assert_eq!(games.len(), 1);
        let g = &games[0];
        assert_eq!((g.id.as_str(), g.source.as_str(), g.launch_uri.as_str()), ("ubisoft:720", "ubisoft", "uplay://launch/720/0"));
        assert_eq!(g.name, folder_name(Path::new(&dir)));
    }

    #[test]
    fn ubisoft_ignores_missing_folders_and_the_root_key() {
        let text = "HKEY_LOCAL_MACHINE\\SOFTWARE\\X\\Installs\r\n\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\X\\Installs\\1\r\n    InstallDir    REG_SZ    Z:/does/not/exist/Game/\r\n";
        assert!(ubisoft(text).is_empty());
        assert!(ubisoft("").is_empty());
    }

    #[test]
    fn epic_manifest_becomes_a_launchable_game() {
        let m = serde_json::json!({
            "DisplayName": "Rocket League", "AppName": "Sugar", "CatalogNamespace": "9773aa", "CatalogItemId": "cc9",
            "InstallLocation": existing_dir(), "InstallSize": 123, "AppCategories": ["public", "games", "applications"]
        });
        let g = epic_game(&m).expect("a game");
        assert_eq!(g.id, "epic:Sugar");
        assert_eq!(g.launch_uri, "com.epicgames.launcher://apps/9773aa%3Acc9%3ASugar?action=launch&silent=true");
        assert_eq!(g.size_bytes, 123);
    }

    #[test]
    fn epic_skips_dlc_engines_and_unfinished_installs() {
        let base = |extra: serde_json::Value| {
            let mut m = serde_json::json!({ "DisplayName": "X", "AppName": "X1", "InstallLocation": existing_dir() });
            m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            m
        };
        assert!(epic_game(&base(serde_json::json!({}))).is_some());
        assert!(epic_game(&base(serde_json::json!({ "MainGameAppName": "Other" }))).is_none());
        assert!(epic_game(&base(serde_json::json!({ "AppCategories": ["public", "addons"] }))).is_none());
        assert!(epic_game(&base(serde_json::json!({ "AppCategories": ["public", "engines"] }))).is_none());
        assert!(epic_game(&base(serde_json::json!({ "bIsIncompleteInstall": true }))).is_none());
    }

    #[test]
    fn gog_game_runs_its_executable_and_skips_dlc() {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap().to_string_lossy().into_owned();
        let key = |id: &str, extra: &str| {
            format!("HKEY_LOCAL_MACHINE\\SOFTWARE\\G\\Games\\{id}\r\n    gameName    REG_SZ    The Witcher®\r\n    path    REG_SZ    {dir}\r\n    exe    REG_SZ    {}\r\n{extra}", exe.display())
        };
        let text = format!("{}{}", key("1207", ""), key("1208", "    dependsOn    REG_SZ    1207\r\n"));
        let games = gog(&text);
        assert_eq!(games.len(), 1);
        assert_eq!((games[0].id.as_str(), games[0].name.as_str()), ("gog:1207", "The Witcher"));
        assert_eq!(games[0].launch_uri, exe.to_string_lossy());
    }

    #[test]
    fn same_dir_ignores_case_and_separators() {
        assert!(same_dir(r"D:\Games\Foo\", "d:/games/foo"));
        assert!(!same_dir(r"D:\Games\Foo", r"D:\Games\Bar"));
    }
}
