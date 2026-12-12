//! ORCID iDs and the ORCID OAuth account linking flow (`/authenticate` scope).

use crate::config::Config;

/// Normalise `https://orcid.org/0000-...`, lowercase `x` and missing dashes.
pub fn normalize(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s
        .strip_prefix("https://orcid.org/")
        .or_else(|| s.strip_prefix("http://orcid.org/"))
        .or_else(|| s.strip_prefix("orcid.org/"))
        .unwrap_or(s);
    let digits: String = s.chars().filter(|c| *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    if digits.len() != 16 || !digits.as_bytes()[..15].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let last = digits.chars().last()?;
    if !(last.is_ascii_digit() || last == 'X') {
        return None;
    }
    Some(format!("{}-{}-{}-{}", &digits[0..4], &digits[4..8], &digits[8..12], &digits[12..16]))
}

/// ISO 7064 MOD 11-2 check digit, as used by ORCID.
pub(crate) fn check_digit(base: &str) -> char {
    let mut total: u32 = 0;
    for c in base.chars() {
        total = (total + c.to_digit(10).unwrap_or(0)) * 2;
    }
    let r = (12 - total % 11) % 11;
    if r == 10 { 'X' } else { char::from_digit(r, 10).unwrap() }
}

/// A well-formed ORCID iD in canonical form with a correct check digit.
pub fn is_valid(s: &str) -> bool {
    match normalize(s) {
        Some(n) if n == s => {
            let digits: String = n.chars().filter(|c| *c != '-').collect();
            check_digit(&digits[..15]) == digits.chars().last().unwrap()
        }
        _ => false,
    }
}

pub fn redirect_uri(cfg: &Config) -> String {
    format!("{}/auth/orcid/callback", cfg.base_url)
}

pub fn authorize_url(cfg: &Config, state: &str) -> String {
    let mut u = url::Url::parse(&cfg.orcid.authorize_url).expect("valid authorize_url");
    u.query_pairs_mut()
        .append_pair("client_id", &cfg.orcid.client_id)
        .append_pair("response_type", "code")
        .append_pair("scope", "/authenticate")
        .append_pair("redirect_uri", &redirect_uri(cfg))
        .append_pair("state", state);
    u.to_string()
}

/// Keep credentials and the response inside this operation. Even if the iD
/// is invalid or already taken, revoke the token pair before returning.
pub async fn exchange_code(http: &reqwest::Client, cfg: &Config, code: &str) -> anyhow::Result<String> {
    let client = &cfg.orcid;
    let post = |url: &str| http.post(url).header("Accept", "application/json");
    let id = ("client_id", client.client_id.as_str());
    let secret = ("client_secret", client.client_secret.as_str());
    let resp = post(&client.token_url)
        .form(&[
            id, secret, ("grant_type", "authorization_code"),
            ("code", code), ("redirect_uri", &redirect_uri(cfg)),
        ])
        .send().await?;
    anyhow::ensure!(resp.status().is_success(), "ORCID code exchange failed");
    // Parse the identifier only after revocation, even for a missing or
    // incorrectly typed field. Either token revokes the complete pair.
    let response: serde_json::Value = resp.json().await?;
    let token = ["access_token", "refresh_token"].into_iter()
        .filter_map(|field| response[field].as_str())
        .find(|token| !token.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("ORCID did not return a token"))?;
    let revoked = post(&client.revoke_url)
        .form(&[id, secret, ("token", token)])
        .send().await?;
    anyhow::ensure!(revoked.status().is_success(), "ORCID revocation failed");
    let orcid = response["orcid"].as_str().unwrap_or_default();
    anyhow::ensure!(is_valid(orcid), "ORCID returned a malformed iD");
    Ok(orcid.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_check_digit() {
        assert!(is_valid("0000-0002-1825-0097"));
        assert!(is_valid("0000-0000-0000-001X"));
        assert!(!is_valid("0000-0002-1825-0098"));
        assert_eq!(normalize("https://orcid.org/0000000218250097").as_deref(), Some("0000-0002-1825-0097"));
    }
}
