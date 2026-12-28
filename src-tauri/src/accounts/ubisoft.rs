//! Ubisoft Connect: the account is connected with the e-mail and password (sent once to Ubisoft's
//! sign-in service, never stored) and, if the account has two-factor authentication, a code.
//! Ubisoft answers with a "remember me" ticket, which is the only thing kept (sealed with DPAPI);
//! it opens new sessions without asking for the password again.
//!
//! The library is the account's entitlements (its PC licenses), which is what Ubisoft Connect shows
//! under "My games": each one can be installed, by the number the license carries. Their names come
//! from the GraphQL service. Ubisoft's list of "owned" games is not used: it includes games with no
//! PC license (which can't be installed) and leaves out some that have one.
//!
//! To those are added the games anyone can download (free to play, trials, demos), from the public
//! file Ubisoft Connect fills its "Free games" page with.

use std::sync::Mutex;

use serde_json::{json, Value};

use super::{get_text, send, Body, Fields, HttpError, Outcome, Owned, Provider};
use crate::util;

const SESSIONS_URL: &str = "https://public-ubiservices.ubi.com/v3/profiles/sessions";
const GRAPHQL_URL: &str = "https://public-ubiservices.ubi.com/v1/profiles/me/uplay/graphql";
const ENTITLEMENTS_URL: &str = "https://public-ubiservices.ubi.com/v1/profiles/me/global/ubiconnect/entitlement/api/entitlements";
const FREE_GAMES_URL: &str = "https://static3.cdn.ubi.com/orbit/uplay_launcher_14_0/free_games";
const APP_ID: &str = "f68a4bb5-608a-4ff2-8123-be8ef797e0a6";
const USER_AGENT: &str = "Massgate";

pub struct Ubisoft;

/// The ticket Ubisoft gave for the two-factor step, kept between the password and the code.
/// It lives in memory only.
static PENDING: Mutex<Option<String>> = Mutex::new(None);

/// The useful part of the answer to a sign-in.
#[derive(Debug, Default)]
struct Session {
    ticket: Option<String>,
    session_id: Option<String>,
    remember: Option<String>,
    two_factor: Option<String>,
    user: String,
}

fn parse_session(v: &Value) -> Session {
    let s = |k: &str| v[k].as_str().map(str::to_owned).filter(|s| !s.is_empty());
    Session { ticket: s("ticket"), session_id: s("sessionId"), remember: s("rememberMeTicket"), two_factor: s("twoFactorAuthenticationTicket"), user: s("nameOnPlatform").unwrap_or_default() }
}

/// One request to the sessions endpoint; `authorization` decides which kind of sign-in it is.
fn open_session(authorization: &str, code: Option<&str>) -> Result<Value, HttpError> {
    let mut headers = vec![
        ("Ubi-AppId", APP_ID),
        ("User-Agent", USER_AGENT),
        ("Ubi-RequestedPlatformType", "uplay"),
        ("Authorization", authorization),
    ];
    if let Some(c) = code {
        headers.push(("Ubi-2FACode", c));
    }
    send("POST", SESSIONS_URL, &headers, Body::Json(&json!({ "rememberMe": true })))
}

fn pending() -> std::sync::MutexGuard<'static, Option<String>> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner())
}

impl Provider for Ubisoft {
    fn id(&self) -> &'static str {
        "ubisoft"
    }

    fn name(&self) -> &'static str {
        "Ubisoft Connect"
    }

    fn login(&self, fields: &Fields) -> Result<Outcome, String> {
        let get = |k: &str| fields.get(k).map(|s| s.trim()).unwrap_or_default();
        let code = get("code");

        let ticket = pending().clone();
        let res = if let (false, Some(t)) = (code.is_empty(), ticket) {
            // The second step: the code from the authenticator app or the e-mail.
            open_session(&format!("ubi_2fa_v1 t={t}"), Some(code))
        } else {
            let (email, password) = (get("email"), fields.get("password").map(String::as_str).unwrap_or_default());
            if email.is_empty() || password.is_empty() {
                return Err(crate::t!("Enter the e-mail and the password.", "Introdu e-mailul și parola.").into());
            }
            open_session(&format!("Basic {}", util::base64(format!("{email}:{password}").as_bytes())), None)
        }
        .map_err(|e| {
            if e.status == 401 || e.status == 403 {
                crate::t!("Ubisoft did not accept the sign-in. Check the e-mail, the password and the code.", "Ubisoft nu a acceptat autentificarea. Verifică e-mailul, parola și codul.").to_string()
            } else if e.status == 429 {
                crate::t!("Too many attempts. Wait a few minutes and try again.", "Prea multe încercări. Așteaptă câteva minute și încearcă din nou.").to_string()
            } else {
                e.message()
            }
        })?;

        let s = parse_session(&res);
        if s.ticket.is_none() {
            if let Some(t) = s.two_factor {
                *pending() = Some(t);
                return Ok(Outcome::NeedsCode { note: crate::t!("Ubisoft sent a verification code. Enter it to finish.", "Ubisoft a trimis un cod de verificare. Introdu-l ca să termini.").into() });
            }
        }
        *pending() = None;
        let remember = s.remember.ok_or(crate::t!("Ubisoft did not return a saved sign-in.", "Ubisoft nu a returnat o autentificare salvată.").to_string())?;
        Ok(Outcome::Connected { user: if s.user.is_empty() { "Ubisoft".into() } else { s.user }, secret: remember })
    }

    fn library(&self, secret: &str) -> Result<(Vec<Owned>, Option<String>), String> {
        let res = open_session(&format!("rm_v1 t={secret}"), None).map_err(|e| {
            if e.status == 401 || e.status == 403 {
                crate::t!("The Ubisoft sign-in expired. Connect the account again.", "Autentificarea Ubisoft a expirat. Conectează din nou contul.").to_string()
            } else {
                e.message()
            }
        })?;
        let s = parse_session(&res);
        let (Some(ticket), Some(session)) = (s.ticket, s.session_id) else {
            return Err(crate::t!("Ubisoft did not open a session.", "Ubisoft nu a deschis o sesiune.").into());
        };
        let auth = format!("Ubi_v1 t={ticket}");
        let headers = [("Authorization", auth.as_str()), ("Ubi-SessionId", session.as_str()), ("Ubi-AppId", APP_ID), ("User-Agent", USER_AGENT)];
        let graphql = |name: &str, query: &str| send("POST", GRAPHQL_URL, &headers, Body::Json(&json!({ "operationName": name, "variables": {}, "query": query }))).map_err(|e| e.message());

        // Any failure here is an error: a shorter list would replace the complete one kept on disk.
        let licenses = parse_licenses(&send("GET", ENTITLEMENTS_URL, &headers, Body::None).map_err(|e| e.message())?);
        let mut games = Vec::new();
        if !licenses.is_empty() {
            let answer = graphql("Names", &names_query(&licenses))?;
            games = parse_named(&answer, &licenses);
            if games.is_empty() {
                return Err(crate::t!("Ubisoft refused to list the games.", "Ubisoft a refuzat să listeze jocurile.").into());
            }
        }
        let free = parse_free(&free_games()?);
        add_free(&mut games, free);
        Ok((games, s.remember))
    }
}

/// The list of games anyone can download: a version number, then the file of that version.
fn free_games() -> Result<Value, String> {
    let version = get_text(&format!("{FREE_GAMES_URL}/latest.txt")).map_err(|e| e.message())?;
    let version = version.trim();
    let unreadable = || crate::t!("Ubisoft's free games list could not be read.", "Lista de jocuri gratuite Ubisoft nu a putut fi citită.").to_string();
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit()) {
        return Err(unreadable());
    }
    let text = get_text(&format!("{FREE_GAMES_URL}/{version}/free_game_configs.json")).map_err(|e| e.message())?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| unreadable())
}

/// The kind of copy and the plain title: "Far Cry 6 - Trial" is the trial of "Far Cry 6".
fn plain_title(name: &str) -> &str {
    const ENDINGS: &[&str] = &[" - Trial Version", " Trial Version", " - Trial", " Trial", " - Demo", " Demo", " - Free To Play"];
    let name = name.trim();
    ENDINGS.iter().find_map(|e| name.strip_suffix(e)).unwrap_or(name)
}

/// A downloadable game of the free games file, with the numbers it can have in a license.
struct Free {
    game: Owned,
    numbers: Vec<u64>,
}

fn parse_free(answer: &Value) -> Vec<Free> {
    let names = &answer["localizations"]["default"];
    // Some texts are keys into the localizations, others are the text itself.
    let text = |v: &Value| v.as_str().map(|k| names[k].as_str().unwrap_or(k).to_string());
    let entries = answer["root"].as_array().map(Vec::as_slice).unwrap_or_default();
    entries
        .iter()
        .filter(|e| e["platform"].as_str() == Some("Install"))
        // Entries offered only in particular countries are regional editions.
        .filter(|e| e["availability"].as_array().is_none_or(|a| a.iter().any(|x| x["region"].is_string())))
        .filter_map(|e| {
            let kind = match e["type"].as_str()? {
                "freetoplay" => "free",
                "trial" => "trial",
                "demo" => "demo",
                _ => return None,
            };
            let number = e["after_activation_product_id"].as_u64().filter(|n| *n > 0)?;
            let id = e["space_id"].as_str().filter(|s| !s.is_empty())?.to_string();
            let name = plain_title(&text(&e["name"])?).to_string();
            let cover = text(&e["thumb_url"]).and_then(|u| u.strip_prefix("http://").map(|rest| format!("https://{rest}")));
            // A launch link, unlike an install one, also works before the account has the license.
            let game = Owned { id, name, kind: kind.into(), install_uri: format!("uplay://launch/{number}/0"), hero: cover.into_iter().collect(), ..Default::default() };
            Some(Free { game, numbers: [Some(number), e["product_id"].as_u64()].into_iter().flatten().collect() })
        })
        .collect()
}

/// Labels the licensed games that are free, trial or demo copies, and adds the other downloadable ones.
fn add_free(games: &mut Vec<Owned>, free: Vec<Free>) {
    for Free { game, numbers } in free {
        let licensed = |g: &&mut Owned| numbers.iter().any(|n| g.install_uri == format!("uplay://install/{n}"));
        if let Some(g) = games.iter_mut().find(licensed) {
            g.kind = game.kind;
        } else if games.iter().all(|g| g.id != game.id) {
            games.push(game);
        }
    }
}

/// A game the account has a license for.
#[derive(Debug, PartialEq)]
struct License {
    space_id: String,
    /// The number Ubisoft Connect knows this edition of the game by.
    product: u64,
}

/// The owned games among the entitlements (the rest are add-ons, packages and bundles), one license
/// per game.
fn parse_licenses(answer: &Value) -> Vec<License> {
    // The id ends up in a query, so only letters, digits and dashes are accepted.
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let entries = answer["entitlements"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    entries
        .iter()
        .filter(|e| e["type"].as_str() == Some("game") && e["accessLevel"].as_str() == Some("owned"))
        .filter_map(|e| {
            let space_id = e["spaceId"].as_str().filter(|s| plain(s))?.to_string();
            Some(License { space_id, product: e["productId"].as_u64().filter(|n| *n > 0)? })
        })
        .filter(|l| seen.insert(l.space_id.clone()))
        .collect()
}

/// One `game` field per license, each under its own alias (`g0`, `g1`...).
fn names_query(licenses: &[License]) -> String {
    let fields: String = licenses.iter().enumerate().map(|(i, l)| format!("g{i}: game(spaceId: \"{}\") {{ name }} ", l.space_id)).collect();
    format!("query Names {{ {fields}}}")
}

/// The games named by the answer to `names_query`; one without a name is left out.
fn parse_named(answer: &Value, licenses: &[License]) -> Vec<Owned> {
    licenses
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            let name = answer["data"][format!("g{i}")]["name"].as_str()?.trim();
            (!name.is_empty()).then(|| Owned { id: l.space_id.clone(), name: name.to_string(), install_uri: format!("uplay://install/{}", l.product), ..Default::default() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_answer_is_read() {
        let s = parse_session(&json!({ "ticket": "t", "sessionId": "s", "rememberMeTicket": "r", "twoFactorAuthenticationTicket": null, "nameOnPlatform": "Ana" }));
        assert_eq!((s.ticket.as_deref(), s.session_id.as_deref(), s.remember.as_deref(), s.user.as_str()), (Some("t"), Some("s"), Some("r"), "Ana"));
        assert!(s.two_factor.is_none());
        let tfa = parse_session(&json!({ "ticket": null, "twoFactorAuthenticationTicket": "2fa" }));
        assert!(tfa.ticket.is_none() && tfa.two_factor.as_deref() == Some("2fa"));
    }

    #[test]
    fn only_owned_games_count_as_licenses() {
        let answer = json!({ "entitlements": [
            { "type": "game", "accessLevel": "owned", "spaceId": "sp-1", "productId": 7080 },
            { "type": "addon", "accessLevel": "owned", "spaceId": "sp-2", "productId": 1 },
            { "type": "game", "accessLevel": "trial", "spaceId": "sp-3", "productId": 2 },
            { "type": "game", "accessLevel": "owned", "spaceId": "", "productId": 3 }
        ] });
        assert_eq!(parse_licenses(&answer), vec![License { space_id: "sp-1".into(), product: 7080 }]);
    }

    #[test]
    fn each_licensed_game_gets_its_name_and_install_link() {
        let license = |s: &str, product| License { space_id: s.into(), product };
        let licenses = [license("sp1", 274), license("sp2", 9)];
        assert!(names_query(&licenses).contains(r#"g1: game(spaceId: "sp2") { name }"#));
        let games = parse_named(&json!({ "data": { "g0": { "name": "WATCH_DOGS" }, "g1": null } }), &licenses);
        assert_eq!(games.len(), 1);
        assert_eq!((games[0].id.as_str(), games[0].name.as_str(), games[0].install_uri.as_str()), ("sp1", "WATCH_DOGS", "uplay://install/274"));
    }

    #[test]
    fn free_games_are_labeled_and_added_once() {
        let entry = |name: &str, kind: &str, space: &str, before: u64, after: u64| json!({ "name": name, "type": kind, "space_id": space, "product_id": before, "after_activation_product_id": after, "platform": "Install" });
        let answer = json!({ "localizations": { "default": { "key": "Far Cry 6 - Trial" } }, "root": [
            entry("key", "trial", "trial-space", 62303, 61402),
            entry("Rayman Legends Demo", "demo", "demo-space", 13026, 411),
            entry("Rocksmith+", "freetoplay", "owned-space", 59372, 5763),
            { "name": "In a browser", "type": "freetoplay", "space_id": "b", "after_activation_product_id": 1, "platform": "Browser" }
        ] });
        let mut games = vec![
            Owned { id: "owned-space".into(), install_uri: "uplay://install/5095".into(), ..Default::default() },
            Owned { id: "demo-space".into(), install_uri: "uplay://install/411".into(), ..Default::default() },
        ];
        add_free(&mut games, parse_free(&answer));
        let got: Vec<_> = games.iter().map(|g| (g.id.as_str(), g.kind.as_str(), g.install_uri.as_str())).collect();
        assert_eq!(got, vec![("owned-space", "", "uplay://install/5095"), ("demo-space", "demo", "uplay://install/411"), ("trial-space", "trial", "uplay://launch/61402/0")]);
        assert_eq!(games[2].name, "Far Cry 6");
    }

    #[test]
    fn credentials_are_required() {
        let mut f = Fields::new();
        f.insert("email".into(), "a@b.c".into());
        assert!(Ubisoft.login(&f).is_err()); // no password: nothing is sent
    }
}
