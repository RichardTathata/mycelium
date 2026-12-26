//! `mycelium identity revocations` and `mycelium identity revoke`: the keys a fleet's nodes have ended, and calling one of a
//! node's earlier keys stolen. Both ask a gateway; neither starts a node or holds a key.
//!
//! `revoke` needs the time of the theft and has no default for it. Both mistakes cost something, one of them where nobody can
//! see it, so the command says what each costs ([`COST_OF_THE_TIME`]) before it does anything.

use mycelium_core::tls::utc;
use serde_json::{json, Value};

/// What a wrong time costs, printed before a key is called stolen.
pub const COST_OF_THE_TIME: &str = "\
--stolen-since is the last moment the key was certainly safe. Both mistakes cost something:
  too late   what a thief signed between the theft and that time counts as the node's own, and nothing can show it
  too early  honest records the node signed with that key after it count for nothing; they can be made again
So in doubt give an early time: the last login or backup you are sure of, or the day before the first thing that looked
wrong. An earlier time can be given later. A later one changes nothing.";

/// The most this reads of a gateway's answer.
const ANSWER_MAX: usize = 64 << 20;

/// Read `text` as a time: milliseconds since 1970, or UTC as `2026-12-26`, `2026-12-26T09:30Z` or `2026-12-26T09:30:15Z`.
/// A local time is refused, since the operator's zone is not the reader's.
pub fn parse_time(text: &str) -> Result<u64, String> {
    let refused = || format!("`{text}` is not a time: give UTC as 2026-12-26T09:30Z, a date as 2026-12-26 (its first moment), or milliseconds since 1970");
    if text.len() > 10 && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().map_err(|_| refused());
    }
    let (date, clock) = text.split_once('T').map_or((text, None), |(d, c)| (d, Some(c)));
    let number = |s: &str, digits: usize| (s.len() == digits && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u64>().ok()).flatten();
    let mut parts = date.split('-');
    let (Some(y), Some(m), Some(d), None) = (
        parts.next().and_then(|s| number(s, 4)), parts.next().and_then(|s| number(s, 2)), parts.next().and_then(|s| number(s, 2)), parts.next(),
    ) else { return Err(refused()) };
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let length = [31, if leap(y) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if y < 1970 || !(1..=12).contains(&m) || d == 0 || d > length[m as usize - 1] {
        return Err(refused());
    }
    let seconds = match clock {
        None => 0,
        Some(c) => {
            let mut parts = c.strip_suffix('Z').ok_or_else(refused)?.split(':');
            let two = |s: Option<&str>| s.and_then(|s| number(s, 2));
            let (Some(h), Some(min)) = (two(parts.next()), two(parts.next())) else { return Err(refused()) };
            let sec = match parts.next() { None => 0, s => two(s).ok_or_else(refused)? };
            if h > 23 || min > 59 || sec > 59 || parts.next().is_some() {
                return Err(refused());
            }
            h * 3_600 + min * 60 + sec
        }
    };
    let days: u64 = (1970..y).map(|y| if leap(y) { 366 } else { 365 }).sum::<u64>() + length[..m as usize - 1].iter().sum::<u64>() + d - 1;
    Ok((days * 86_400 + seconds) * 1_000)
}

/// The gateway both commands ask.
pub struct Gateway {
    base: String,
    token: Option<String>,
    client: reqwest::Client,
}

impl Gateway {
    pub fn new(base: &str, token: Option<String>) -> Result<Self, String> {
        let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build().map_err(|e| e.to_string())?;
        Ok(Self { base: base.trim_end_matches('/').to_string(), token, client })
    }

    async fn ask(&self, request: reqwest::RequestBuilder) -> Result<Value, String> {
        let request = match &self.token {
            Some(t) => request.bearer_auth(t),
            None => request,
        };
        let mut answer = request.send().await.map_err(|e| format!("{}: {e}", self.base))?;
        let status = answer.status();
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(|e| format!("{}: {e}", self.base))? {
            if body.len() + chunk.len() > ANSWER_MAX {
                return Err(format!("{}: the answer is over {ANSWER_MAX} bytes; ask for one node with --node", self.base));
            }
            body.extend_from_slice(&chunk);
        }
        let read: Option<Value> = serde_json::from_slice(&body).ok();
        if status.is_success() {
            return read.ok_or_else(|| format!("{}: the answer is not JSON", self.base));
        }
        let why = read.as_ref().and_then(|v| v["error"].as_str()).map_or_else(|| String::from_utf8_lossy(&body).into_owned(), str::to_string);
        Err(format!("{}: HTTP {}: {why}", self.base, status.as_u16()))
    }

    /// The counted revocations, of every node or of `node` (`GET /gateway/identity/revoked`).
    pub async fn revocations(&self, node: Option<&str>) -> Result<Vec<Value>, String> {
        let mut url = reqwest::Url::parse(&format!("{}/gateway/identity/revoked", self.base)).map_err(|e| format!("{}: {e}", self.base))?;
        if let Some(node) = node {
            url.query_pairs_mut().append_pair("node", node);
        }
        let answer = self.ask(self.client.get(url)).await?;
        answer["revocations"].as_array().cloned().ok_or_else(|| format!("{}: the answer lists no revocations", self.base))
    }

    /// Call `key`, an earlier key of the gateway's node, stolen since `since_ms`; the time that holds.
    pub async fn revoke(&self, key: &str, since_ms: u64, reason: Option<&str>) -> Result<u64, String> {
        let body = json!({ "revoked_key": key, "stolen_since_ms": since_ms, "reason": reason });
        let answer = self.ask(self.client.post(format!("{}/gateway/identity/revoke", self.base)).json(&body)).await?;
        answer["stolen_since_ms"].as_u64().ok_or_else(|| format!("{}: the answer names no time", self.base))
    }
}

/// The list as text, one line a revocation.
pub fn list_text(revocations: &[Value]) -> String {
    if revocations.is_empty() {
        return "no key has been retired or called stolen\n".into();
    }
    let mut out = String::new();
    for r in revocations {
        let text = |field: &str| r[field].as_str().unwrap_or("?").to_string();
        let since = r["cut_off_ms"].as_u64().map_or_else(|| "?".into(), utc);
        let what = if r["kind"] == "stolen" { "stolen since" } else { "retired at" };
        out.push_str(&format!("{}  {}  {what} {since}", text("node"), text("revoked_key")));
        if let Some(why) = r["reason"].as_str() {
            // Another node's words: on one line, and no control character reaches the terminal.
            out.push_str(&format!("  \"{}\"", why.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>()));
        }
        out.push('\n');
    }
    out
}

/// The document `--format json` prints.
pub fn document(command: &str, fields: Value) -> Value {
    let mut doc = json!({ "schema": "mycelium.identity/1", "command": command });
    if let (Some(doc), Value::Object(fields)) = (doc.as_object_mut(), fields) {
        doc.extend(fields);
    }
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_back_as_it_is_shown() {
        for (text, ms) in [
            ("1970-01-01", 0),
            ("2000-02-29T00:00Z", 951_782_400_000),
            ("2026-12-26T09:30Z", 1_798_277_400_000),
            ("2026-12-26T09:30:15Z", 1_798_277_415_000),
            ("1798277415000", 1_798_277_415_000),
        ] {
            assert_eq!(parse_time(text), Ok(ms), "{text}");
            assert_eq!(parse_time(&utc(ms)), Ok(ms), "{text}");
        }
        for text in ["", "now", "2026-02-29", "2026-13-01", "2026-12-26T09:30", "2026-12-26T09:30+01:00", "2026-12-26 09:30Z", "2026-12-26T24:00Z", "20261226", "1969-12-31", "2026-12-26T09:30:15:01Z", "-1"] {
            assert!(parse_time(text).is_err(), "{text:?} was read as a time");
        }
        assert_eq!(utc(u64::MAX), format!("{} ms since 1970", u64::MAX));
    }

    #[test]
    fn a_reason_reaches_the_terminal_on_one_line() {
        let line = list_text(&[json!({ "node": "10.0.0.7:7946", "revoked_key": "ab", "kind": "stolen", "cut_off_ms": 0, "reason": "lost\n\u{1b}[2J laptop" })]);
        assert_eq!(line, "10.0.0.7:7946  ab  stolen since 1970-01-01T00:00:00Z  \"lost  [2J laptop\"\n");
    }
}
