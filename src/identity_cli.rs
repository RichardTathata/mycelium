//! `mycelium identity revocations` and `mycelium identity revoke`: the keys a fleet's nodes have ended, and calling one of a
//! node's earlier keys stolen. Both ask a gateway; neither starts a node or holds a key.
//!
//! `revoke` asks first whose key it is given, so it can say so before anything is sent, and takes a key by either of its names.
//!
//! `revoke` needs the time of the theft and has no default for it. Both mistakes cost something, one of them where nobody can
//! see it, so the command says what each costs (`COST_OF_THE_TIME`) before it does anything.

pub use crate::cost_of_the_time::{parse_time, COST_OF_THE_TIME};
use mycelium_core::tls::utc;
use serde_json::{json, Value};

/// The most this reads of a gateway's answer.
const ANSWER_MAX: usize = 64 << 20;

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

    /// An answer that is a text, of any size: an audit evidence file.
    #[cfg(feature = "compliance")]
    pub(crate) async fn text(&self, path: &str, node: Option<&str>) -> Result<String, String> {
        let mut url = reqwest::Url::parse(&format!("{}/{path}", self.base)).map_err(|e| format!("{}: {e}", self.base))?;
        if let Some(node) = node {
            url.query_pairs_mut().append_pair("node", node);
        }
        let request = self.client.get(url).timeout(std::time::Duration::from_secs(600));
        let request = match &self.token {
            Some(t) => request.bearer_auth(t),
            None => request,
        };
        let answer = request.send().await.map_err(|e| format!("{}: {e}", self.base))?;
        let status = answer.status();
        let text = answer.text().await.map_err(|e| format!("{}: {e}", self.base))?;
        if status.is_success() { Ok(text) } else { Err(format!("{}: HTTP {}: {}", self.base, status.as_u16(), text.chars().take(400).collect::<String>())) }
    }

    #[cfg(feature = "compliance")]
    pub(crate) async fn post_empty(&self, path: &str) -> Result<Value, String> {
        self.ask(self.client.post(format!("{}/{path}", self.base))).await
    }

    #[cfg(feature = "compliance")]
    pub(crate) async fn post_json(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.ask(self.client.post(format!("{}/{path}", self.base)).json(body)).await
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

    /// The counted revocations, of every node or of `node`, with the fleet's id and the members removed
    /// (`GET /gateway/identity/revoked`). `records`: with each signed record.
    pub async fn revocations(&self, node: Option<&str>, records: bool) -> Result<Value, String> {
        let mut url = reqwest::Url::parse(&format!("{}/gateway/identity/revoked", self.base)).map_err(|e| format!("{}: {e}", self.base))?;
        if let Some(node) = node {
            url.query_pairs_mut().append_pair("node", node);
        }
        if records {
            url.query_pairs_mut().append_pair("records", "true");
        }
        let answer = self.ask(self.client.get(url)).await?;
        if answer["revocations"].is_array() { Ok(answer) } else { Err(format!("{}: the answer lists no revocations", self.base)) }
    }

    /// Hand `text`, a file `mycelium tls revoke` wrote, to the gateway's node; what it says, as the list has it.
    pub async fn carry(&self, text: String) -> Result<Value, String> {
        self.ask(self.client.post(format!("{}/gateway/identity/carry", self.base)).body(text)).await
    }

    /// Hand `text`, a file `mycelium authority` wrote, to the gateway's node; what it says.
    pub async fn carry_standing(&self, text: String) -> Result<Value, String> {
        self.ask(self.client.post(format!("{}/gateway/authority/carry", self.base)).body(text)).await
    }

    /// The keys of the gateway's own node (`GET /gateway/identity/revoke`).
    pub async fn own_keys(&self) -> Result<OwnKeys, String> {
        let answer = self.ask(self.client.get(format!("{}/gateway/identity/revoke", self.base))).await?;
        serde_json::from_value(answer).map_err(|e| format!("{}: the answer lists no keys: {e}", self.base))
    }

    /// Call `key`, an earlier key of the gateway's node, stolen since `since_ms`; the time that holds.
    pub async fn revoke(&self, key: &str, since_ms: u64, reason: Option<&str>) -> Result<u64, String> {
        let body = json!({ "revoked_key": key, "stolen_since_ms": since_ms, "reason": reason });
        let answer = self.ask(self.client.post(format!("{}/gateway/identity/revoke", self.base)).json(&body)).await?;
        answer["stolen_since_ms"].as_u64().ok_or_else(|| format!("{}: the answer names no time", self.base))
    }
}

/// A node's keys, the one in use first.
#[derive(Clone, Debug, serde::Deserialize)]
#[non_exhaustive]
pub struct OwnKeys {
    pub node: String,
    pub keys: Vec<OwnKey>,
}

/// One of them.
#[derive(Clone, Debug, serde::Deserialize)]
#[non_exhaustive]
pub struct OwnKey {
    /// What a revocation names: the Ed25519 half, 64 hex digits.
    pub revoked_key: String,
    /// The pair's id.
    #[serde(default)]
    pub key_id: Option<String>,
    pub first_issued_ms: u64,
    pub in_use: bool,
    #[serde(default)]
    pub cut_off_ms: Option<u64>,
    #[serde(default)]
    pub stolen_since_ms: Option<u64>,
}

impl OwnKey {
    /// Since when it stands, and what became of it.
    pub fn standing(&self) -> String {
        let now = match (self.in_use, self.stolen_since_ms, self.cut_off_ms) {
            (true, ..) => "IN USE NOW".to_string(),
            (_, Some(since), _) => format!("called stolen since {}", utc(since)),
            (_, _, Some(at)) => format!("replaced, and retired at {}", utc(at)),
            _ => "not in use".to_string(),
        };
        format!("certified {}, {now}", utc(self.first_issued_ms))
    }
}

impl OwnKeys {
    /// The key `text` names, by its public key or by its id.
    pub fn named(&self, text: &str) -> Option<&OwnKey> {
        self.keys.iter().find(|k| k.revoked_key == text || k.key_id.as_deref() == Some(text))
    }

    /// One line a key, each with what `--key` takes.
    pub fn text(&self) -> String {
        let mut out = format!("The keys of {}:\n", self.node);
        for k in &self.keys {
            out.push_str(&format!("  {}  {}\n", k.revoked_key, k.standing()));
        }
        out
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
        let by = if r["revoked_by"] == "ca" { ", by the fleet's CA" } else { "" };
        out.push_str(&format!("{}  {}  {what} {since}{by}", text("node"), text("revoked_key")));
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
