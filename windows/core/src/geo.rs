//! The country of this internet connection, from public "where am I" services (only asked when the sign-in screen
//! needs a guess). All are asked at once with short timeouts; the first two-letter answer wins.

use std::time::Duration;

/// ISO 3166-1 alpha-2 code (upper case) for this connection's public IP, or None when no service answers. All the
/// services are asked at once and the first good answer wins (typically ~100–300 ms); the rest are dropped.
pub async fn country_from_ip() -> Option<String> {
    let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(2)).timeout(Duration::from_secs(3)).build().ok()?;
    let mut set = tokio::task::JoinSet::new();
    let h = http.clone();
    // Cloudflare's trace: plain text lines, "loc=CA" (XX when unknown, T1 for Tor).
    set.spawn(async move { get(&h, "https://www.cloudflare.com/cdn-cgi/trace").await.and_then(|t| t.lines().find_map(|l| l.strip_prefix("loc=").and_then(code))) });
    let h = http.clone();
    // country.is: {"ip": "...", "country": "CA"}
    set.spawn(async move { get(&h, "https://api.country.is/").await.and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["country"].as_str().and_then(code)) });
    // ipinfo.io: "CA" and a newline
    set.spawn(async move { get(&http, "https://ipinfo.io/country").await.and_then(|t| code(&t)) });
    while let Some(r) = set.join_next().await {
        if let Ok(Some(c)) = r {
            return Some(c); // dropping the set aborts the others
        }
    }
    None
}

async fn get(http: &reqwest::Client, url: &str) -> Option<String> {
    let r = http.get(url).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.text().await.ok()
}

fn code(s: &str) -> Option<String> {
    let s = s.trim().to_ascii_uppercase();
    (s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase()) && s != "XX" && s != "T1").then_some(s)
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes() {
        assert_eq!(super::code(" ca\n").as_deref(), Some("CA"));
        assert_eq!(super::code("XX"), None);
        assert_eq!(super::code("T1"), None);
        assert_eq!(super::code("<html>"), None);
    }
}
