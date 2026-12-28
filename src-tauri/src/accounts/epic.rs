//! Epic Games Store: the account is connected with a one-time code from epicgames.com and the
//! library is read from Epic's library and catalog services, the same way the open-source
//! launchers (Legendary, Heroic) do it.
//!
//! The sign-in page shows the user a small JSON with an `authorizationCode`; Lumen exchanges it for
//! a refresh token, which is the only thing kept (sealed with DPAPI).

use std::collections::HashMap;

use serde_json::Value;

use super::{send, Body, Fields, HttpError, Outcome, Owned, Provider};
use crate::util;

const CLIENT_ID: &str = "34a02cf8f4414e29b15921876da36f9a";
const CLIENT_SECRET: &str = "daafbccc737745039dffe53d94fc76cf";
const TOKEN_URL: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/token";
const LIBRARY_URL: &str = "https://library-service.live.use1a.on.epicgames.com/library/api/public/items";
const CATALOG_BASE: &str = "https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace";
/// Opens the Epic sign-in and then shows the code: `…/id/api/redirect?clientId=…&responseType=code`.
const LOGIN_URL: &str = "https://www.epicgames.com/id/login?redirectUrl=https%3A%2F%2Fwww.epicgames.com%2Fid%2Fapi%2Fredirect%3FclientId%3D34a02cf8f4414e29b15921876da36f9a%26responseType%3Dcode";

/// How many catalog items are asked for in one request.
const CATALOG_BATCH: usize = 50;
/// How many catalog requests run at the same time.
const CATALOG_PARALLEL: usize = 8;

pub struct Epic;

fn basic() -> String {
    format!("Basic {}", util::base64(format!("{CLIENT_ID}:{CLIENT_SECRET}").as_bytes()))
}

fn token_request(form: &[(&str, &str)]) -> Result<Value, HttpError> {
    send("POST", TOKEN_URL, &[("Authorization", &basic())], Body::Form(form))
}

/// The page shows `{"authorizationCode":"…"}`; the user may paste all of it or just the code.
fn extract_code(input: &str) -> String {
    let t = input.trim();
    if t.starts_with('{') {
        if let Some(c) = serde_json::from_str::<Value>(t).ok().and_then(|v| v["authorizationCode"].as_str().map(str::to_owned)) {
            return c;
        }
    }
    t.trim_matches(|c: char| c == '"' || c.is_whitespace()).to_string()
}

/// Opens a session with the stored token; also returns the next token.
pub fn session(token: &str) -> Result<(super::EpicSession, Option<String>), String> {
    let res = token_request(&[("grant_type", "refresh_token"), ("refresh_token", token), ("token_type", "eg1")]).map_err(|e| {
        if e.status == 400 || e.status == 401 {
            crate::t!("The Epic sign-in expired. Connect the account again.", "Autentificarea Epic a expirat. Conectează din nou contul.").to_string()
        } else {
            e.message()
        }
    })?;
    let text = |k: &str| res[k].as_str().unwrap_or_default().to_string();
    let access = text("access_token");
    if access.is_empty() {
        return Err(crate::t!("Epic did not return a sign-in.", "Epic nu a returnat o autentificare.").into());
    }
    let rotated = res["refresh_token"].as_str().map(str::to_owned);
    Ok((super::EpicSession { access, account: text("account_id"), name: text("displayName") }, rotated))
}

impl Provider for Epic {
    fn id(&self) -> &'static str {
        "epic"
    }

    fn name(&self) -> &'static str {
        "Epic Games"
    }

    fn login_url(&self) -> Option<&'static str> {
        Some(LOGIN_URL)
    }

    fn login(&self, fields: &Fields) -> Result<Outcome, String> {
        let code = extract_code(fields.get("code").map(String::as_str).unwrap_or_default());
        if code.is_empty() {
            return Err(crate::t!("Enter the code from the Epic page.", "Introdu codul din pagina Epic.").into());
        }
        let res = token_request(&[("grant_type", "authorization_code"), ("code", &code), ("token_type", "eg1")]).map_err(|e| {
            if e.status == 400 || e.status == 401 {
                crate::t!("Epic did not accept the code. Codes work once and expire quickly: get a new one.", "Epic nu a acceptat codul. Un cod merge o singură dată și expiră repede: cere unul nou.").to_string()
            } else {
                e.message()
            }
        })?;
        let secret = res["refresh_token"].as_str().ok_or(crate::t!("Epic did not return a sign-in.", "Epic nu a returnat o autentificare.").to_string())?;
        let user = res["displayName"].as_str().unwrap_or("Epic").to_string();
        Ok(Outcome::Connected { user, secret: secret.to_string() })
    }

    fn library(&self, secret: &str) -> Result<(Vec<Owned>, Option<String>), String> {
        let res = token_request(&[("grant_type", "refresh_token"), ("refresh_token", secret), ("token_type", "eg1")]).map_err(|e| {
            if e.status == 400 || e.status == 401 {
                crate::t!("The Epic sign-in expired. Connect the account again.", "Autentificarea Epic a expirat. Conectează din nou contul.").to_string()
            } else {
                e.message()
            }
        })?;
        let access = res["access_token"].as_str().ok_or(crate::t!("Epic did not return a sign-in.", "Epic nu a returnat o autentificare.").to_string())?;
        // Epic hands out a new refresh token each time; the old one stops working.
        let rotated = res["refresh_token"].as_str().map(str::to_owned);
        let auth = format!("bearer {access}");

        let mut records = Vec::new();
        let mut cursor = String::new();
        // A guard against a server that keeps returning cursors.
        for _ in 0..100 {
            let url = if cursor.is_empty() { format!("{LIBRARY_URL}?includeMetadata=true") } else { format!("{LIBRARY_URL}?includeMetadata=true&cursor={cursor}") };
            let page = send("GET", &url, &[("Authorization", &auth)], Body::None).map_err(|e| e.message())?;
            records.extend(parse_records(&page));
            match page["responseMetadata"]["nextCursor"].as_str().filter(|c| !c.is_empty()) {
                Some(c) => cursor = c.to_string(),
                None => break,
            }
        }

        // The library only has ids; the titles and images are in the catalog.
        let mut assets: HashMap<String, Value> = HashMap::new();
        let mut first_error: Option<String> = None;
        let jobs = catalog_jobs(&records);
        // A few requests at a time: a library has many namespaces, one request each.
        for group in jobs.chunks(CATALOG_PARALLEL) {
            let answers: Vec<Result<Value, HttpError>> = std::thread::scope(|s| {
                let handles: Vec<_> = group.iter().map(|(ns, ids)| s.spawn(|| send("GET", &catalog_url(ns, ids), &[("Authorization", &auth)], Body::None))).collect();
                handles.into_iter().map(|h| h.join().unwrap_or(Err(HttpError { status: 0, body: String::new() }))).collect()
            });
            // One request failing must not hide the rest of the library.
            for a in answers {
                match a {
                    Ok(v) => collect_assets(&v, &mut assets),
                    Err(e) => {
                        first_error.get_or_insert_with(|| e.message());
                    }
                }
            }
        }
        if assets.is_empty() && !records.is_empty() {
            let why = first_error.unwrap_or_default();
            return Err(format!("{} {why}", crate::t!("Epic's catalog could not be read.", "Catalogul Epic nu a putut fi citit.")).trim().to_string());
        }
        Ok((build(&records, &assets), rotated))
    }
}

/// The catalog is asked one namespace at a time: `(namespace, item ids)`, at most `CATALOG_BATCH` ids each.
/// Ids that are not plain letters and digits are skipped, so nothing odd ends up in an address.
fn catalog_jobs(records: &[Record]) -> Vec<(String, Vec<String>)> {
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    let mut by_ns: Vec<(String, Vec<String>)> = Vec::new();
    for r in records.iter().filter(|r| plain(&r.namespace) && plain(&r.item)) {
        match by_ns.iter_mut().find(|(ns, _)| *ns == r.namespace) {
            Some((_, ids)) => {
                if !ids.contains(&r.item) {
                    ids.push(r.item.clone());
                }
            }
            None => by_ns.push((r.namespace.clone(), vec![r.item.clone()])),
        }
    }
    by_ns.into_iter().flat_map(|(ns, ids)| ids.chunks(CATALOG_BATCH).map(|c| (ns.clone(), c.to_vec())).collect::<Vec<_>>()).collect()
}

fn catalog_url(namespace: &str, ids: &[String]) -> String {
    let ids: String = ids.iter().map(|i| format!("id={i}&")).collect();
    format!("{CATALOG_BASE}/{namespace}/bulk/items?{ids}includeDLCDetails=true&includeMainGameDetails=true&country=US&locale=en-US")
}

#[derive(Debug, PartialEq)]
struct Record {
    app: String,
    item: String,
    namespace: String,
}

/// The library's records, without Unreal Engine assets (namespace `ue`) and repeated entries.
fn parse_records(page: &Value) -> Vec<Record> {
    page["records"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| {
                    let s = |k: &str| r[k].as_str().map(str::to_owned).filter(|s| !s.is_empty());
                    Some(Record { app: s("appName")?, item: s("catalogItemId")?, namespace: s("namespace")? })
                })
                .filter(|r| r.namespace != "ue")
                .collect()
        })
        .unwrap_or_default()
}

/// The catalog answers with maps of maps; every object that has an `id` and a `title` is an item.
fn collect_assets(v: &Value, out: &mut HashMap<String, Value>) {
    match v {
        Value::Object(m) => {
            if let (Some(id), true) = (m.get("id").and_then(Value::as_str), m.get("title").is_some_and(Value::is_string)) {
                out.insert(id.to_string(), v.clone());
            } else {
                m.values().for_each(|x| collect_assets(x, out));
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_assets(x, out)),
        _ => {}
    }
}

/// Games only: not add-ons, extras, editors or plugins.
fn is_game(asset: &Value) -> bool {
    let paths: Vec<String> = asset["categories"].as_array().map(|a| a.iter().filter_map(|c| c["path"].as_str().map(str::to_lowercase)).collect()).unwrap_or_default();
    let is_dlc = asset.get("mainGameItem").is_some_and(|m| !m.is_null());
    !is_dlc && paths.iter().any(|p| p == "games") && !paths.iter().any(|p| matches!(p.as_str(), "addons" | "digitalextras" | "editors" | "plugins") || p.starts_with("addons/"))
}

/// The first image of the wanted types, in that order.
fn image(asset: &Value, kinds: &[&str]) -> Vec<String> {
    let images = asset["keyImages"].as_array().cloned().unwrap_or_default();
    kinds
        .iter()
        .filter_map(|k| images.iter().find(|i| i["type"].as_str() == Some(k)).and_then(|i| i["url"].as_str()).map(str::to_owned))
        .collect()
}

fn build(records: &[Record], assets: &HashMap<String, Value>) -> Vec<Owned> {
    let mut seen = std::collections::HashSet::new();
    records
        .iter()
        .filter_map(|r| {
            let a = assets.get(&r.item).filter(|a| is_game(a))?;
            let name = a["title"].as_str()?.trim().to_string();
            if name.is_empty() || !seen.insert(r.app.clone()) {
                return None;
            }
            Some(Owned {
                id: r.app.clone(),
                name,
                // The launcher opens the game's page and starts the download.
                install_uri: format!("com.epicgames.launcher://apps/{}%3A{}%3A{}?action=install", r.namespace, r.item, r.app),
                cover: image(a, &["DieselGameBoxTall", "OfferImageTall", "Thumbnail"]),
                kind: String::new(),
                hero: image(a, &["DieselGameBox", "OfferImageWide"]),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_code_can_be_pasted_alone_or_inside_the_json() {
        assert_eq!(extract_code(r#"{"redirectUrl":"x","authorizationCode":"abc123","sid":null}"#), "abc123");
        assert_eq!(extract_code("  abc123\n"), "abc123");
        assert_eq!(extract_code("\"abc123\""), "abc123");
        assert_eq!(extract_code(""), "");
    }

    #[test]
    fn unreal_assets_are_left_out_of_the_records() {
        let page = json!({ "records": [
            { "appName": "Sugar", "catalogItemId": "i1", "namespace": "n1" },
            { "appName": "Asset", "catalogItemId": "i2", "namespace": "ue" },
            { "appName": "", "catalogItemId": "i3", "namespace": "n3" }
        ]});
        assert_eq!(parse_records(&page), vec![Record { app: "Sugar".into(), item: "i1".into(), namespace: "n1".into() }]);
    }

    #[test]
    fn catalog_requests_are_grouped_by_namespace_and_batched() {
        let rec = |ns: &str, item: &str| Record { app: item.into(), item: item.into(), namespace: ns.into() };
        let mut recs = vec![rec("a", "i1"), rec("b", "i2"), rec("a", "i3"), rec("a", "i1"), rec("bad ns", "i4"), rec("a", "bad&id")];
        let jobs = catalog_jobs(&recs);
        assert_eq!(jobs, vec![("a".to_string(), vec!["i1".to_string(), "i3".to_string()]), ("b".to_string(), vec!["i2".to_string()])]);
        recs = (0..120).map(|i| rec("big", &format!("i{i}"))).collect();
        assert_eq!(catalog_jobs(&recs).iter().map(|(_, ids)| ids.len()).collect::<Vec<_>>(), vec![50, 50, 20]);
        let url = catalog_url("a", &jobs[0].1);
        assert!(url.contains("/namespace/a/bulk/items?id=i1&id=i3&includeDLCDetails=true"));
    }

    #[test]
    fn catalog_answers_are_flattened_whatever_the_nesting() {
        let v = json!({ "n1": { "i1": { "id": "i1", "title": "Rocket League", "categories": [{"path": "games"}] } }, "other": [{ "id": "i9", "title": "X" }] });
        let mut m = HashMap::new();
        collect_assets(&v, &mut m);
        assert_eq!(m.len(), 2);
        assert!(m.contains_key("i1") && m.contains_key("i9"));
    }

    #[test]
    fn only_games_with_art_are_built() {
        let game = json!({ "id": "i1", "title": " Rocket League ", "categories": [{"path": "games"}, {"path": "applications"}],
            "keyImages": [{"type": "DieselGameBox", "url": "https://e/wide.jpg"}, {"type": "DieselGameBoxTall", "url": "https://e/tall.jpg"}] });
        let dlc = json!({ "id": "i2", "title": "Pack", "categories": [{"path": "games"}, {"path": "addons"}] });
        let child = json!({ "id": "i3", "title": "Child", "categories": [{"path": "games"}], "mainGameItem": { "id": "i1" } });
        let assets = HashMap::from([("i1".into(), game), ("i2".into(), dlc), ("i3".into(), child)]);
        let rec = |app: &str, item: &str| Record { app: app.into(), item: item.into(), namespace: "n".into() };
        let owned = build(&[rec("Sugar", "i1"), rec("Pack", "i2"), rec("Child", "i3"), rec("Ghost", "i4"), rec("Sugar", "i1")], &assets);
        assert_eq!(owned.len(), 1);
        assert_eq!((owned[0].id.as_str(), owned[0].name.as_str()), ("Sugar", "Rocket League"));
        assert_eq!(owned[0].cover, vec!["https://e/tall.jpg"]);
        assert_eq!(owned[0].hero, vec!["https://e/wide.jpg"]);
        assert!(owned[0].install_uri.ends_with("n%3Ai1%3ASugar?action=install"));
    }
}
