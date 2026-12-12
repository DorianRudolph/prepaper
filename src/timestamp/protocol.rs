//! RFC 3161 with a pinned DFN Community root. Use OpenSSL for both the
//! original nonce-bearing query and full CMS, chain, policy and nonce checks.
use std::fs;
use std::process::Command;
use std::time::Duration;

use chrono::NaiveDateTime;
use reqwest::Client;

const URL: &str = "https://zeitstempel.dfn.de/";
const POLICY: &str = "1.3.6.1.4.1.22177.300.22.1";
pub(super) const ROOT: &[u8] = include_bytes!("dfn-root.pem");
const MAX_REPLY: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Failure {
    Temporary,
    Configuration,
    Verification,
}

impl Failure {
    pub fn label(self) -> &'static str {
        match self {
            Self::Temporary => "DFN unavailable",
            Self::Configuration => "Check OpenSSL and DFN configuration",
            Self::Verification => "Invalid or untrusted DFN response",
        }
    }
}

pub(super) struct Stamp {
    pub at: i64,
    pub response: Vec<u8>,
}

fn openssl(args: &[&str], dir: &tempfile::TempDir) -> Result<std::process::Output, Failure> {
    Command::new("openssl")
        .arg("ts")
        .args(args)
        .env("LC_ALL", "C")
        .current_dir(dir.path())
        .output()
        .map_err(|_| Failure::Configuration)
}

fn query(imprint: &str) -> Result<(tempfile::TempDir, Vec<u8>), Failure> {
    let dir = tempfile::tempdir().map_err(|_| Failure::Configuration)?;
    let result = openssl(
        &["-query", "-sha256", "-digest", imprint, "-cert", "-tspolicy", POLICY],
        &dir,
    )?;
    if !result.status.success() || result.stdout.is_empty() {
        return Err(Failure::Configuration);
    }
    fs::write(dir.path().join("request.tsq"), &result.stdout).map_err(|_| Failure::Configuration)?;
    fs::write(dir.path().join("root.pem"), ROOT).map_err(|_| Failure::Configuration)?;
    Ok((dir, result.stdout))
}

async fn post(http: &Client, url: &str, body: Vec<u8>) -> Result<Vec<u8>, Failure> {
    let mut res = http
        .post(url)
        .timeout(Duration::from_secs(15))
        .header("Content-Type", "application/timestamp-query")
        .header("Accept", "application/timestamp-reply")
        .body(body)
        .send()
        .await
        .map_err(|_| Failure::Temporary)?;
    let status = res.status();
    if status.is_server_error() || matches!(status.as_u16(), 408 | 429) {
        return Err(Failure::Temporary);
    }
    if status != 200 {
        return Err(Failure::Configuration);
    }
    if !res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| {
            s.split(';')
                .next()
                .unwrap()
                .trim()
                .eq_ignore_ascii_case("application/timestamp-reply")
        })
    {
        return Err(Failure::Verification);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| Failure::Temporary)? {
        if bytes.len() + chunk.len() > MAX_REPLY {
            return Err(Failure::Verification);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn verify(dir: &tempfile::TempDir, response: Vec<u8>, now: i64) -> Result<Stamp, Failure> {
    fs::write(dir.path().join("response.tsr"), &response).map_err(|_| Failure::Configuration)?;
    let checked = openssl(
        &[
            "-verify",
            "-queryfile",
            "request.tsq",
            "-in",
            "response.tsr",
            "-CAfile",
            "root.pem",
        ],
        dir,
    )?;
    let decoded = openssl(&["-reply", "-in", "response.tsr", "-text"], dir)?;
    let text = String::from_utf8_lossy(&decoded.stdout);
    if !checked.status.success() {
        // Never accept text output on its own. Only classify failed responses.
        if text.contains("time source is not available")
            || text.contains("system failure")
            || text.contains("systemFailure")
            || text.contains("Status: Waiting")
        {
            return Err(Failure::Temporary);
        }
        if text.contains("Status: Rejected") {
            return Err(Failure::Configuration);
        }
        return Err(Failure::Verification);
    }
    let at = text
        .lines()
        .rev()
        .find_map(|s| s.strip_prefix("Time stamp: "))
        .and_then(|s| NaiveDateTime::parse_from_str(s, "%b %e %H:%M:%S%.f %Y GMT").ok())
        .map(|t| t.and_utc().timestamp())
        .ok_or(Failure::Verification)?;
    if !decoded.status.success() || at.abs_diff(now) > 300 {
        return Err(Failure::Verification);
    }
    Ok(Stamp { at, response })
}

pub(super) async fn request(http: &Client, imprint: String) -> Result<Stamp, Failure> {
    let (dir, body) = tokio::task::spawn_blocking(move || query(&imprint))
        .await
        .map_err(|_| Failure::Configuration)??;
    let bytes = post(http, URL, body).await?;
    tokio::task::spawn_blocking(move || verify(&dir, bytes, crate::db::now()))
        .await
        .map_err(|_| Failure::Configuration)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_replies_and_distinguishes_transient_tsa_failures() {
        let (dir, body) = query(&"aa".repeat(32)).unwrap();
        let (_, other) = query(&"aa".repeat(32)).unwrap();
        assert_ne!(body, other, "every attempt needs a new nonce");
        for (der, expected) in [
            ("300a30080201020303010002", Failure::Temporary), // timeNotAvailable
            ("300c300a02010203050600000040", Failure::Temporary), // systemFailure
            ("300a30080201020303000001", Failure::Configuration), // unacceptedPolicy
            ("010203", Failure::Verification),
        ] {
            assert_eq!(
                verify(&dir, hex::decode(der).unwrap(), crate::db::now()).err(),
                Some(expected)
            );
        }
    }

    #[tokio::test]
    async fn network_failure_is_retryable() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let client = Client::builder().no_proxy().build().unwrap();
        assert_eq!(post(&client, &url, vec![]).await, Err(Failure::Temporary));
    }

    #[tokio::test]
    #[ignore = "sends one synthetic fingerprint to DFN"]
    async fn dfn_interoperability() {
        let imprint = crate::util::sha256_hex(b"prepaper RFC 3161 interoperability check");
        let (dir, body) = query(&imprint).unwrap();
        let bytes = post(&Client::new(), URL, body).await.unwrap();
        let now = crate::db::now();
        assert!(verify(&dir, bytes.clone(), now).is_ok());
        let (different_nonce, _) = query(&imprint).unwrap();
        assert_eq!(
            verify(&different_nonce, bytes.clone(), now).err(),
            Some(Failure::Verification)
        );
        assert_eq!(verify(&dir, bytes, now + 600).err(), Some(Failure::Verification));
    }
}
