//! GOG: the account is connected with the code of GOG's sign-in page (the address the browser ends on).
//! Only the refresh token is kept (sealed with DPAPI). The sign-in uses the public client of GOG
//! Galaxy, like other open-source launchers do; GOG publishes no API for third parties.

use serde_json::Value;

use super::{send, Body, Fields, HttpError, Outcome, Owned, Provider};

const CLIENT_ID: &str = "46899977096215655";
const CLIENT_SECRET: &str = "9d85c43b1482497dbbce61f6e4aa173a433796eeae2ca8c5f6129f2dc4de46d9";
const REDIRECT: &str = "https%3A%2F%2Fembed.gog.com%2Fon_login_success%3Forigin%3Dclient";
const LOGIN_URL: &str = "https://auth.gog.com/auth?client_id=46899977096215655&redirect_uri=https%3A%2F%2Fembed.gog.com%2Fon_login_success%3Forigin%3Dclient&response_type=code&layout=client2";
const LIBRARY_URL: &str = "https://embed.gog.com/account/getFilteredProducts?mediaType=1";
const USER_URL: &str = "https://embed.gog.com/userData.json";

pub struct Gog;

/// What a token request gives: a short-lived access token and the next refresh token.
pub struct Tokens {
    pub access: String,
    pub refresh: String,
}

fn token_request(grant: &str) -> Result<Tokens, HttpError> {
    let url = format!("https://auth.gog.com/token?client_id={CLIENT_ID}&client_secret={CLIENT_SECRET}&{grant}");
    let res = send("GET", &url, &[], Body::None)?;
    match (res["access_token"].as_str(), res["refresh_token"].as_str()) {
        (Some(a), Some(r)) => Ok(Tokens { access: a.into(), refresh: r.into() }),
        _ => Err(HttpError { status: 400, body: String::new() }),
    }
}

/// Only characters that can't change the meaning of an address.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Opens a new session with the stored token.
pub fn refresh(token: &str) -> Result<Tokens, String> {
    let expired = || crate::t!("The GOG sign-in expired. Connect the account again.", "Autentificarea GOG a expirat. Conectează din nou contul.").to_string();
    if !plain(token) {
        return Err(expired());
    }
    token_request(&format!("grant_type=refresh_token&refresh_token={token}")).map_err(|e| if e.status == 400 || e.status == 401 { expired() } else { e.message() })
}

/// The user pastes the address of the page they end on (`...&code=XYZ`) or just the code.
fn extract_code(input: &str) -> String {
    let t = input.trim().trim_matches('"');
    let code = t.split_once("code=").map_or(t, |(_, rest)| rest.split('&').next().unwrap_or_default());
    if plain(code) { code.to_string() } else { String::new() }
}

/// One page of the account's games, as Windows games only.
fn parse_products(page: &Value) -> Vec<Owned> {
    let products = page["products"].as_array().map(Vec::as_slice).unwrap_or_default();
    products
        .iter()
        .filter(|p| p["isGame"].as_bool() != Some(false) && p["worksOn"]["Windows"].as_bool() != Some(false))
        .filter_map(|p| {
            let id = p["id"].as_u64()?.to_string();
            let name = p["title"].as_str()?.trim().trim_end_matches(['™', '®']).to_string();
            // Image addresses come without the protocol and the extension.
            let hero = p["image"].as_str().filter(|i| i.starts_with("//")).map(|i| format!("https:{i}.jpg"));
            Some(Owned { id, name, hero: hero.into_iter().collect(), ..Default::default() })
        })
        .collect()
}

impl Provider for Gog {
    fn id(&self) -> &'static str {
        "gog"
    }

    fn name(&self) -> &'static str {
        "GOG"
    }

    fn login_url(&self) -> Option<&'static str> {
        Some(LOGIN_URL)
    }

    fn login(&self, fields: &Fields) -> Result<Outcome, String> {
        let code = extract_code(fields.get("code").map(String::as_str).unwrap_or_default());
        if code.is_empty() {
            return Err(crate::t!("Paste the address of the GOG page you ended on.", "Lipește adresa paginii GOG la care ai ajuns.").into());
        }
        let tokens = token_request(&format!("grant_type=authorization_code&code={code}&redirect_uri={REDIRECT}")).map_err(|e| {
            if e.status == 400 || e.status == 401 {
                crate::t!("GOG did not accept the code. Codes work once and expire quickly: get a new one.", "GOG nu a acceptat codul. Un cod merge o singură dată și expiră repede: cere unul nou.").to_string()
            } else {
                e.message()
            }
        })?;
        // The name is only for show: connecting does not depend on it.
        let auth = format!("Bearer {}", tokens.access);
        let user = send("GET", USER_URL, &[("Authorization", &auth)], Body::None).ok().and_then(|v| v["username"].as_str().map(str::to_owned));
        Ok(Outcome::Connected { user: user.unwrap_or_else(|| "GOG".into()), secret: tokens.refresh })
    }

    fn library(&self, secret: &str) -> Result<(Vec<Owned>, Option<String>), String> {
        let tokens = refresh(secret)?;
        let auth = format!("Bearer {}", tokens.access);
        let mut games = Vec::new();
        let mut page = 1;
        loop {
            let answer = send("GET", &format!("{LIBRARY_URL}&page={page}"), &[("Authorization", &auth)], Body::None).map_err(|e| e.message())?;
            if !answer["products"].is_array() {
                return Err(crate::t!("GOG refused to list the games.", "GOG a refuzat să listeze jocurile.").into());
            }
            games.extend(parse_products(&answer));
            // The limit guards against a server that keeps announcing pages.
            if page >= answer["totalPages"].as_u64().unwrap_or(1).min(100) {
                break;
            }
            page += 1;
        }
        Ok((games, Some(tokens.refresh)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_is_taken_from_the_address_or_typed_alone() {
        assert_eq!(extract_code("https://embed.gog.com/on_login_success?origin=client&code=Ab_c-1&x=2"), "Ab_c-1");
        assert_eq!(extract_code(" Ab_c-1 "), "Ab_c-1");
        assert_eq!(extract_code("not a code"), "");
    }

    #[test]
    fn only_windows_games_are_listed() {
        let page = serde_json::json!({ "products": [
            { "id": 1207658924, "title": "The Witcher®", "image": "//images-1.gog-statics.com/abc", "isGame": true, "worksOn": { "Windows": true } },
            { "id": 2, "title": "A movie", "isGame": false },
            { "id": 3, "title": "Mac only", "isGame": true, "worksOn": { "Windows": false } }
        ] });
        let games = parse_products(&page);
        assert_eq!(games.len(), 1);
        assert_eq!((games[0].id.as_str(), games[0].name.as_str(), games[0].hero[0].as_str()), ("1207658924", "The Witcher", "https://images-1.gog-statics.com/abc.jpg"));
    }
}
