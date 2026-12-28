//! Store accounts: connecting to a launcher's account to list the games the user owns, installed or not.
//!
//! The launchers don't keep that list on disk in a readable form, so each store gets a provider
//! (`epic.rs`, `ubisoft.rs`) that knows how to sign in and read the library. Adding a store means
//! writing one more provider and listing it in `PROVIDERS`: everything else (storage, caching, the
//! interface, the greyed-out games) is shared.
//!
//! What is kept on disk:
//! - `accounts.json`: the user name shown in Settings and the long-lived token of each account,
//!   encrypted with the Windows account (DPAPI). Passwords are never stored.
//! - `owned-<store>.json`: the last list read, so the library works offline and doesn't ask the
//!   store on every refresh.

pub mod epic;
pub mod gog;
pub mod ubisoft;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::model::Game;
use crate::{secret, store, util};

/// The fields the interface collected (`code`, `email`, `password`...).
pub type Fields = HashMap<String, String>;

/// What a sign-in step led to.
pub enum Outcome {
    /// Signed in: the name to show and the long-lived token to keep.
    Connected { user: String, secret: String },
    /// The store wants one more code (two-factor authentication); the provider remembers the rest.
    NeedsCode { note: String },
}

/// A game the account owns.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Owned {
    /// The store's id for the game; the library id is `<store>:<id>`.
    pub id: String,
    pub name: String,
    /// Opened to install the game (`""` when the store can only be opened).
    pub install_uri: String,
    pub cover: Vec<String>,
    pub hero: Vec<String>,
    /// As in `Game::kind`.
    pub kind: String,
}

pub trait Provider: Sync {
    /// Also the `source` of its games and the id of the platform in `platforms.rs`.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// A page that shows the user a one-time code to paste into Lumen. `None`: the store takes an
    /// e-mail and a password.
    fn login_url(&self) -> Option<&'static str> {
        None
    }
    fn login(&self, fields: &Fields) -> Result<Outcome, String>;
    /// Reads the library with the stored token. The second value is a new token when the store rotated it.
    fn library(&self, secret: &str) -> Result<(Vec<Owned>, Option<String>), String>;
}

static PROVIDERS: &[&dyn Provider] = &[&epic::Epic, &ubisoft::Ubisoft, &gog::Gog];

fn provider(id: &str) -> Result<&'static dyn Provider, String> {
    PROVIDERS.iter().copied().find(|p| p.id() == id).ok_or(crate::t!("Unknown store.", "Magazin necunoscut.").to_string())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Saved {
    user: String,
    /// The token, sealed with DPAPI (hex).
    secret: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Cache {
    /// When the list was read (seconds since 1970).
    at: u64,
    games: Vec<Owned>,
}

/// One refresh at a time: stores rotate their tokens, so two at once would invalidate each other.
static LOCK: Mutex<()> = Mutex::new(());

/// The list is read again when it is older than this (the Settings page can force it).
const STALE_AFTER: u64 = 6 * 3600;

fn saved_all(dir: &Path) -> HashMap<String, Saved> {
    store::load(dir, "accounts.json")
}

fn cache_name(id: &str) -> String {
    format!("owned-{id}.json")
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

pub enum Body<'a> {
    None,
    Form(&'a [(&'a str, &'a str)]),
    Json(&'a serde_json::Value),
}

#[derive(Debug)]
pub struct HttpError {
    /// The HTTP status, or 0 when the server could not be reached.
    pub status: u16,
    pub body: String,
}

impl HttpError {
    /// A message for the user. Never includes what was sent.
    pub fn message(&self) -> String {
        if self.status == 0 {
            return crate::t!("Could not reach the server. Check your internet connection.", "Nu s-a putut contacta serverul. Verifică conexiunea la internet.").into();
        }
        let detail = serde_json::from_str::<serde_json::Value>(&self.body)
            .ok()
            .and_then(|v| ["errorMessage", "message", "error_description", "error"].iter().find_map(|k| v[k].as_str().map(str::to_owned)))
            .unwrap_or_default();
        let detail: String = detail.chars().take(160).collect();
        crate::t!(format!("The server answered with error {}. {detail}", self.status), format!("Serverul a răspuns cu eroarea {}. {detail}", self.status)).trim().to_string()
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(40)).build()
}

/// Sends a request and reads the JSON answer (`null` when the answer has no body).
pub fn send(method: &str, url: &str, headers: &[(&str, &str)], body: Body) -> Result<serde_json::Value, HttpError> {
    let mut req = agent().request(method, url);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let res = match body {
        Body::None => req.call(),
        Body::Form(f) => req.send_form(f),
        Body::Json(v) => req.set("Content-Type", "application/json").send_string(&v.to_string()),
    };
    match res {
        Ok(r) => {
            let text = r.into_string().map_err(|e| HttpError { status: 0, body: e.to_string() })?;
            Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
        }
        Err(ureq::Error::Status(status, r)) => Err(HttpError { status, body: r.into_string().unwrap_or_default() }),
        Err(e) => Err(HttpError { status: 0, body: e.to_string() }),
    }
}

/// Downloads a small public text file.
pub fn get_text(url: &str) -> Result<String, HttpError> {
    match agent().get(url).call() {
        Ok(r) => r.into_string().map_err(|e| HttpError { status: 0, body: e.to_string() }),
        Err(ureq::Error::Status(status, r)) => Err(HttpError { status, body: r.into_string().unwrap_or_default() }),
        Err(e) => Err(HttpError { status: 0, body: e.to_string() }),
    }
}

// ---------------------------------------------------------------------------
// What the interface sees
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub id: String,
    pub name: String,
    /// Set for stores that sign in with a one-time code from a web page.
    pub login_url: Option<String>,
    pub connected: bool,
    pub user: String,
    pub synced_at: u64,
    pub count: usize,
}

pub fn list(dir: &Path) -> Vec<View> {
    let saved = saved_all(dir);
    PROVIDERS
        .iter()
        .map(|p| {
            let s = saved.get(p.id());
            let cache: Cache = store::load(dir, &cache_name(p.id()));
            View {
                id: p.id().into(),
                name: p.name().into(),
                login_url: p.login_url().map(str::to_owned),
                connected: s.is_some(),
                user: s.map(|s| s.user.clone()).unwrap_or_default(),
                synced_at: cache.at,
                count: cache.games.len(),
            }
        })
        .collect()
}

/// The page where the user gets the one-time code.
pub fn login_url(id: &str) -> Result<&'static str, String> {
    provider(id)?.login_url().ok_or(crate::t!("This store signs in with an e-mail and a password.", "Acest magazin cere e-mail și parolă.").to_string())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResult {
    /// `connected` or `needsCode`.
    pub status: &'static str,
    /// Asks for the extra code, or reports a problem reading the library right after connecting.
    pub note: String,
}

pub fn login(dir: &Path, id: &str, fields: &Fields) -> Result<LoginResult, String> {
    let p = provider(id)?;
    match p.login(fields)? {
        Outcome::NeedsCode { note } => Ok(LoginResult { status: "needsCode", note }),
        Outcome::Connected { user, secret: token } => {
            {
                let _g = lock();
                let mut all = saved_all(dir);
                all.insert(id.to_owned(), Saved { user, secret: secret::seal(&token)? });
                store::save(dir, "accounts.json", &all);
            }
            // The account is connected even if the first read of the library fails.
            let note = sync(dir, id).err().unwrap_or_default();
            Ok(LoginResult { status: "connected", note })
        }
    }
}

pub fn logout(dir: &Path, id: &str) -> Result<(), String> {
    provider(id)?;
    let _g = lock();
    let mut all = saved_all(dir);
    all.remove(id);
    store::save(dir, "accounts.json", &all);
    let _ = std::fs::remove_file(dir.join(cache_name(id)));
    Ok(())
}

/// Reads the library of a connected account and keeps it. Returns the number of games.
pub fn sync(dir: &Path, id: &str) -> Result<usize, String> {
    let p = provider(id)?;
    let _g = lock();
    let mut all = saved_all(dir);
    let saved = all.get(id).cloned().ok_or(crate::t!("This account is not connected.", "Contul nu este conectat.").to_string())?;
    let token = secret::open(&saved.secret).map_err(|_| {
        crate::t!("The saved sign-in can't be read on this account. Connect again.", "Autentificarea salvată nu poate fi citită. Conectează-te din nou.").to_string()
    })?;
    let (games, rotated) = p.library(&token)?;
    if let Some(new) = rotated {
        if let Some(s) = all.get_mut(id) {
            s.secret = secret::seal(&new)?;
        }
        store::save(dir, "accounts.json", &all);
    }
    let n = games.len();
    store::save(dir, &cache_name(id), &Cache { at: util::now(), games });
    Ok(n)
}

/// A short-lived GOG access token, for downloading. The stored token changes with every use.
pub fn gog_access(dir: &Path) -> Result<String, String> {
    let _g = lock();
    let mut all = saved_all(dir);
    let saved = all.get_mut("gog").ok_or(crate::t!("Connect your GOG account first (Settings → Accounts).", "Conectează întâi contul GOG (Setări → Conturi).").to_string())?;
    let token = secret::open(&saved.secret).map_err(|_| {
        crate::t!("The saved sign-in can't be read on this account. Connect again.", "Autentificarea salvată nu poate fi citită. Conectează-te din nou.").to_string()
    })?;
    let tokens = gog::refresh(&token)?;
    saved.secret = secret::seal(&tokens.refresh)?;
    store::save(dir, "accounts.json", &all);
    Ok(tokens.access)
}

/// A short-lived Epic session, for downloading and starting games.
pub struct EpicSession {
    pub access: String,
    pub account: String,
    pub name: String,
}

pub fn epic_session(dir: &Path) -> Result<EpicSession, String> {
    let _g = lock();
    let mut all = saved_all(dir);
    let saved = all.get_mut("epic").ok_or(crate::t!("Connect your Epic account first (Settings → Accounts).", "Conectează întâi contul Epic (Setări → Conturi).").to_string())?;
    let token = secret::open(&saved.secret).map_err(|_| {
        crate::t!("The saved sign-in can't be read on this account. Connect again.", "Autentificarea salvată nu poate fi citită. Conectează-te din nou.").to_string()
    })?;
    let (session, rotated) = epic::session(&token)?;
    if let Some(new) = rotated {
        saved.secret = secret::seal(&new)?;
        store::save(dir, "accounts.json", &all);
    }
    Ok(session)
}

/// Called by the library scan: reads again the accounts whose list is old. Returns a warning for each
/// account that could not be read (its last list stays in use).
pub fn refresh_stale(dir: &Path) -> Vec<String> {
    let saved = saved_all(dir);
    let mut warnings = Vec::new();
    for p in PROVIDERS {
        if !saved.contains_key(p.id()) {
            continue;
        }
        let cache: Cache = store::load(dir, &cache_name(p.id()));
        if util::now().saturating_sub(cache.at) < STALE_AFTER {
            continue;
        }
        if let Err(e) = sync(dir, p.id()) {
            warnings.push(format!("{}: {e}", p.name()));
        }
    }
    warnings
}

// ---------------------------------------------------------------------------
// Owned games in the library
// ---------------------------------------------------------------------------

/// Letters and digits, lowercase: "Assassin's Creed® Valhalla" → "assassinscreedvalhalla".
pub fn simplify(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The owned games of the connected accounts that are not installed (`installed` holds the games
/// already found on this PC, so nothing is listed twice).
pub fn owned_games(dir: &Path, installed: &[Game]) -> Vec<Game> {
    let saved = saved_all(dir);
    let mut out = Vec::new();
    for p in PROVIDERS {
        if !saved.contains_key(p.id()) {
            continue;
        }
        let cache: Cache = store::load(dir, &cache_name(p.id()));
        out.extend(not_installed(p.id(), cache.games, installed));
    }
    out
}

/// The number Ubisoft Connect knows a game by, taken from its install or launch link.
pub fn ubisoft_number(uri: &str) -> Option<&str> {
    let rest = uri.strip_prefix("uplay://install/").or_else(|| uri.strip_prefix("uplay://launch/"))?;
    rest.split('/').next().filter(|n| !n.is_empty())
}

/// Installed Ubisoft games don't say what kind of copy they are: the account's list does.
pub fn label_installed(dir: &Path, games: &mut [Game]) {
    let cache: Cache = store::load(dir, &cache_name("ubisoft"));
    for g in games.iter_mut().filter(|g| g.source == "ubisoft") {
        let Some(number) = ubisoft_number(&g.launch_uri) else { continue };
        if let Some(o) = cache.games.iter().find(|o| ubisoft_number(&o.install_uri) == Some(number)) {
            g.kind = o.kind.clone();
        }
    }
}

fn not_installed(source: &str, owned: Vec<Owned>, installed: &[Game]) -> Vec<Game> {
    let have: Vec<(&str, String)> = installed.iter().filter(|g| g.source == source).map(|g| (g.id.as_str(), simplify(&g.name))).collect();
    let numbers: Vec<&str> = installed.iter().filter(|g| g.source == source).filter_map(|g| ubisoft_number(&g.launch_uri)).collect();
    let mut seen = std::collections::HashSet::new();
    owned
        .into_iter()
        .filter(|o| !o.id.is_empty() && !o.name.is_empty())
        .filter(|o| {
            let id = format!("{source}:{}", o.id);
            let name = simplify(&o.name);
            let same_number = ubisoft_number(&o.install_uri).is_some_and(|n| numbers.contains(&n));
            !same_number && !have.iter().any(|(i, n)| *i == id || (o.kind.is_empty() && *n == name)) && seen.insert(id)
        })
        .map(|o| Game {
            id: format!("{source}:{}", o.id),
            source: source.into(),
            installed: false,
            kind: o.kind,
            name: o.name,
            install_dir: String::new(),
            launch_uri: o.install_uri,
            launch_args: Vec::new(),
            cover: o.cover,
            hero: o.hero,
            logo: Vec::new(),
            size_bytes: 0,
            icon: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(id: &str, name: &str) -> Owned {
        Owned { id: id.into(), name: name.into(), ..Default::default() }
    }

    fn installed(id: &str, name: &str) -> Game {
        Game {
            id: id.into(),
            source: "epic".into(),
            installed: true,
            name: name.into(),
            install_dir: String::new(),
            launch_uri: String::new(),
            launch_args: Vec::new(),
            cover: Vec::new(),
            hero: Vec::new(),
            logo: Vec::new(),
            size_bytes: 0,
            icon: None,
            kind: String::new(),
        }
    }

    #[test]
    fn owned_games_already_installed_are_not_listed_again() {
        let have = [installed("epic:Sugar", "Rocket League")];
        let list = not_installed("epic", vec![owned("Sugar", "Rocket League"), owned("Other", "rocket league®"), owned("Fortnite", "Fortnite")], &have);
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].id.as_str(), list[0].installed), ("epic:Fortnite", false));
    }

    #[test]
    fn duplicates_and_nameless_entries_are_dropped() {
        let list = not_installed("epic", vec![owned("a", "A"), owned("a", "A"), owned("", "No id"), owned("b", "")], &[]);
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn http_errors_show_the_server_message_but_not_the_request() {
        let e = HttpError { status: 401, body: r#"{"errorMessage":"Wrong login"}"#.into() };
        assert!(e.message().contains("401") && e.message().contains("Wrong login"));
        assert!(HttpError { status: 0, body: "dns".into() }.message().contains("internet"));
    }

    #[test]
    fn unknown_store_is_rejected() {
        assert!(provider("nope").is_err());
        assert!(login_url("ubisoft").is_err()); // signs in with e-mail and password
        assert!(login_url("epic").is_ok());
    }
}
