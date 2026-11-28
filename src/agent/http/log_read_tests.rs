//! The log **read** doors read application streams only (critique plan row CR1's follow-up, 2026-11-12),
//! mirroring the append and compact doors (#549) and the raw KV read doors (#774). Rule 1's enumeration, one test
//! per door: `GET /gateway/overlay/log/scan`, `/log/subscribe` (SSE) and `/log/group/subscribe` (SSE, a consensus
//! claim); the one table both directions classify by; and every door under a token model.

use crate::{GossipAgent, GossipConfig, NodeId};
use bytes::Bytes;
use std::{sync::Arc, time::Duration};

fn alloc_port() -> u16 { crate::test_util::alloc_port() }

/// The rows of `OWNED_LOG_STREAMS`: exactly these. A row added to the table fails the test below until it is
/// listed here, with its read named.
const OWNED: &[&str] = &["cn/", "wiki/", "reason/"];

/// Streams as their owners name them (`mycelium-commitment`, `mandate::restart::proposal_stream`,
/// `mycelium-reason`'s trace substream), each seeded with an entry.
const OWNED_STREAMS: &[&str] = &["cn/req-1/offers", "cn/req-1/closes", "cn/req-1/reports", "cn/req-1/assessments",
                                 "wiki/g/proposals", "reason/run-1/10.0.0.5:9000"];

/// Owned streams nothing was appended to, the bare names and a bare prefix: refused the same.
const OWNED_ABSENT: &[&str] = &["cn/absent/offers", "wiki/absent/proposals", "reason/absent/n", "cn", "wiki", "reason",
                                "cn/", "reason/", "cn//x"];

/// Names that are *not* a component's stream: the store compares bytes, so each of these is its own (application)
/// stream whose keys lie outside `log/cn/`, `log/wiki/` and `log/reason/`. None may be refused, and none may
/// return an owned stream's entries.
const LOOKALIKES: &[&str] = &["CN/req-1/offers", "Cn/req-1/offers", "/cn/req-1/offers", "//cn/req-1/offers",
                              " cn/req-1/offers", "cn%2Freq-1%2Foffers", "c", "cnx/req-1/offers", "reasons/run-1",
                              "wikis", "x/../cn/req-1/offers", "./cn/req-1/offers", ""];

async fn node(cfg_edit: impl FnOnce(&mut GossipConfig)) -> (Arc<GossipAgent>, String, reqwest::Client) {
    let gossip_port = alloc_port();
    let http_port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.http_addr = "127.0.0.1".to_string();
    cfg_edit(&mut cfg);
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));
    agent.start().await.unwrap();
    let base = format!("http://127.0.0.1:{http_port}");
    let client = reqwest::Client::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while client.get(format!("{base}/health")).send().await.is_err() {
        assert!(tokio::time::Instant::now() < deadline, "the gateway did not come up");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (agent, base, client)
}

/// An entry in every owned stream, as its component would have appended it, and one in an application stream.
fn seed(agent: &GossipAgent) {
    for stream in OWNED_STREAMS {
        agent.kv().append(stream, Bytes::from_static(b"owned"));
    }
    agent.kv().append("events", Bytes::from_static(b"application"));
}

/// A `GET` with the stream percent-encoded as a client library would send it.
fn url(base: &str, door: &str, stream: &str, extra: &str) -> String {
    let encoded: String = stream.bytes().map(|b| match b {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'/' | b':' => (b as char).to_string(),
        other => format!("%{other:02X}"),
    }).collect();
    format!("{base}/gateway/overlay/log/{door}?stream={encoded}{extra}")
}

struct Answer { status: u16, content_type: String, response: reqwest::Response }

async fn open(client: &reqwest::Client, url: String, bearer: Option<&str>) -> Answer {
    let mut r = client.get(url);
    if let Some(b) = bearer {
        r = r.bearer_auth(b);
    }
    let response = r.send().await.unwrap();
    let content_type = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    Answer { status: response.status().as_u16(), content_type, response }
}

async fn json(a: Answer) -> serde_json::Value {
    a.response.json().await.unwrap_or(serde_json::Value::Null)
}

/// The refusal, whole: 403, a JSON body (never an event stream), `protected_stream`, and no entry in it.
async fn assert_refused(a: Answer, what: &str) -> serde_json::Value {
    assert_eq!(a.status, 403, "{what}");
    assert!(a.content_type.starts_with("application/json"), "{what}: a JSON refusal, not {:?}", a.content_type);
    let body = json(a).await;
    assert_eq!(body["error"], "protected_stream", "{what}: {body}");
    assert_eq!(body["ok"], false, "{what}");
    let text = body.to_string();
    assert!(!text.contains("value_b64") && !text.contains("hlc"), "{what}: no entry in a refusal: {text}");
    body
}

/// The first SSE `data:` object of an open stream, or `None` if none arrives in `within`.
async fn first_event(mut a: Answer, within: Duration) -> Option<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + within;
    let mut text = String::new();
    loop {
        let chunk = tokio::time::timeout_at(deadline, a.response.chunk()).await.ok()?.ok()??;
        text.push_str(&String::from_utf8_lossy(&chunk));
        if let Some(line) = text.lines().find_map(|l| l.strip_prefix("data:"))
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim())
        {
            return Some(v);
        }
    }
}

/// One table, both directions, the rows pinned: every row is refused on write and on read by the one predicate,
/// its bare name with it; each row names its read; nothing that merely resembles a row is refused either way.
#[test]
fn the_log_doors_classify_by_the_one_table() {
    let rows: Vec<&str> = super::OWNED_LOG_STREAMS.iter().map(|p| p.prefix).collect();
    assert_eq!(rows, OWNED, "the owned streams: a new row is added here, with its read");
    for row in super::OWNED_LOG_STREAMS {
        assert!(row.prefix.ends_with('/') && row.prefix.len() > 1, "{}: a row is a prefix ending in `/`", row.prefix);
        assert!(!row.read_through.is_empty(), "{}: a row says how its stream is read", row.prefix);
        for stream in [format!("{}x", row.prefix), row.prefix.to_string(), row.prefix.trim_end_matches('/').to_string(),
                       format!("{}a/b/c", row.prefix)] {
            assert_eq!(super::owned_log_stream(&stream), Some(row), "{stream}");
            assert!(super::refuse_owned_stream(&stream).is_some(), "{stream} is refused on append and compact");
            assert!(super::refuse_owned_stream_read(&stream).is_some(), "{stream} is refused on scan and subscribe");
        }
    }
    for stream in OWNED_STREAMS.iter().chain(OWNED_ABSENT) {
        assert_eq!(super::refuse_owned_stream(stream).is_some(), super::refuse_owned_stream_read(stream).is_some(), "{stream}");
        assert!(super::refuse_owned_stream_read(stream).is_some(), "{stream}");
    }
    for stream in LOOKALIKES.iter().chain(&["events", "orders/42", "audit-log", "s13-observations"]) {
        assert!(super::refuse_owned_stream(stream).is_none(), "{stream:?} is an application stream (write)");
        assert!(super::refuse_owned_stream_read(stream).is_none(), "{stream:?} is an application stream (read)");
    }
    // The one stream with a route of its own is told it; the others are told there is none.
    let reason = super::owned_log_stream("reason/run-1/n").unwrap();
    assert!(reason.read_through.contains("GET /gateway/reason/trace/{run_id} (llm:read)"), "{}", reason.read_through);
    for stream in ["cn/r/offers", "wiki/g/proposals"] {
        let row = super::owned_log_stream(stream).unwrap();
        assert!(row.read_through.contains("no route reads them") && !row.read_through.contains("/gateway/"), "{stream}");
    }
}

/// The raw KV read refusal for a key under `log/` or `clog/` sends an application stream's reader to the scan
/// route, and an owned stream's reader where the scan route now sends it: not to a route that refuses it.
#[tokio::test]
async fn a_raw_kv_read_of_an_owned_streams_key_is_not_sent_to_the_scan_route() {
    let (agent, base, client) = node(|_| {}).await;
    for (key, to_scan) in [("log/events/0000000000000001/n", true), ("clog/events/workers/cursor", true),
                           ("log/cn/req-1/offers/0000000000000001/n", false), ("clog/cn/req-1/offers/g/cursor", false),
                           ("log/reason/run-1/n/0000000000000001/n", false), ("log/wiki/g/proposals/0000000000000001/n", false)] {
        let body = json(open(&client, format!("{base}/gateway/kv?key={key}"), None).await).await;
        assert_eq!(body["error"], "protected_key", "{key}: {body}");
        let message = body["message"].as_str().unwrap_or("");
        assert_eq!(message.contains("/gateway/overlay/log/scan"), to_scan, "{key}: {message}");
    }
    let body = json(open(&client, format!("{base}/gateway/kv?key=log/reason/run-1/n/1/n"), None).await).await;
    assert!(body["message"].as_str().unwrap_or("").contains("/gateway/reason/trace/{run_id}"), "{body}");
    agent.shutdown().await;
}

/// Door 1, `GET /gateway/overlay/log/scan`: an owned stream is 403 `protected_stream`, with entries or without,
/// in the same words; an application stream is read; a name that only resembles an owned stream reads its own
/// (empty) stream, never the owned one's entries.
#[tokio::test]
async fn log_scan_refuses_an_owned_stream_and_reads_an_application_stream() {
    let (agent, base, client) = node(|_| {}).await;
    seed(&agent);
    for stream in OWNED_STREAMS.iter().chain(OWNED_ABSENT) {
        assert_refused(open(&client, url(&base, "scan", stream, ""), None).await, &format!("scan {stream}")).await;
        // A window does not open it either.
        assert_refused(open(&client, url(&base, "scan", stream, "&from=0&to=1"), None).await, &format!("scan {stream} window")).await;
    }
    // The same answer whether or not the stream holds anything.
    for (present, absent) in [("cn/req-1/offers", "cn/absent/offers"), ("wiki/g/proposals", "wiki/absent/proposals"),
                              ("reason/run-1/10.0.0.5:9000", "reason/absent/n")] {
        let a = json(open(&client, url(&base, "scan", present, ""), None).await).await;
        let b = json(open(&client, url(&base, "scan", absent, ""), None).await).await;
        assert_eq!(a, b, "{present} and {absent}");
    }
    // A stream sent percent-encoded is the same stream: decoded before it is classified.
    let encoded = format!("{base}/gateway/overlay/log/scan?stream=cn%2Freq-1%2Foffers");
    assert_refused(open(&client, encoded, None).await, "scan cn%2Freq-1%2Foffers").await;
    let encoded = format!("{base}/gateway/overlay/log/scan?stream=%63%6E/req-1/offers");
    assert_refused(open(&client, encoded, None).await, "scan %63%6E/req-1/offers").await;
    // The refusal names the route that reads a trace, and says a commitment's records have none.
    let body = json(open(&client, url(&base, "scan", "reason/run-1/10.0.0.5:9000", ""), None).await).await;
    assert!(body["message"].as_str().unwrap_or("").contains("/gateway/reason/trace/{run_id}"), "{body}");
    let body = json(open(&client, url(&base, "scan", "cn/req-1/offers", ""), None).await).await;
    assert!(body["message"].as_str().unwrap_or("").contains("mycelium-commitment"), "{body}");

    // An application stream reads, as before.
    let a = open(&client, url(&base, "scan", "events", ""), None).await;
    assert_eq!(a.status, 200);
    let body = json(a).await;
    let entries = body.as_array().expect("an array of entries");
    assert_eq!(entries.len(), 1, "{body}");
    assert_eq!(entries[0]["value_b64"], "YXBwbGljYXRpb24=", "{body}");
    // A lookalike is its own stream: answered, and empty — no owned entry reaches it by case, a leading slash, a
    // double-encoded slash, a shorter prefix or a dot segment.
    for stream in LOOKALIKES {
        let a = open(&client, url(&base, "scan", stream, ""), None).await;
        assert_eq!(a.status, 200, "scan {stream:?}");
        assert_eq!(json(a).await, serde_json::json!([]), "scan {stream:?}");
    }
    // The two directions agree at the doors themselves: every stream the scan refuses, append and compact refuse.
    for stream in OWNED_STREAMS.iter().chain(OWNED_ABSENT) {
        let r = client.post(format!("{base}/gateway/overlay/log/append")).json(&serde_json::json!({"stream": stream, "value_b64": ""})).send().await.unwrap();
        assert_eq!(r.status(), 403, "append {stream}");
        let r = client.post(format!("{base}/gateway/overlay/log/compact")).json(&serde_json::json!({"stream": stream, "before_hlc": 1})).send().await.unwrap();
        assert_eq!(r.status(), 403, "compact {stream}");
    }
    // And the owned entries are where they were: a refusal reads and writes nothing.
    for stream in OWNED_STREAMS {
        assert_eq!(agent.kv().scan_log(stream, 0, u64::MAX).len(), 1, "{stream}");
    }
    agent.shutdown().await;
}

/// Door 2, `GET /gateway/overlay/log/subscribe` (SSE): an owned stream is refused with a JSON 403 — the stream is
/// never opened, so no event is sent — and an application stream opens and delivers.
#[tokio::test]
async fn log_subscribe_refuses_an_owned_stream_before_any_event() {
    let (agent, base, client) = node(|_| {}).await;
    seed(&agent);
    for stream in OWNED_STREAMS.iter().chain(OWNED_ABSENT) {
        assert_refused(open(&client, url(&base, "subscribe", stream, ""), None).await, &format!("subscribe {stream}")).await;
        assert_refused(open(&client, url(&base, "subscribe", stream, "&since=0"), None).await, &format!("subscribe {stream} since")).await;
    }
    let a = json(open(&client, url(&base, "subscribe", "cn/req-1/offers", ""), None).await).await;
    let b = json(open(&client, url(&base, "subscribe", "cn/absent/offers", ""), None).await).await;
    assert_eq!(a, b, "present and absent alike");

    let a = open(&client, url(&base, "subscribe", "events", ""), None).await;
    assert_eq!(a.status, 200);
    assert!(a.content_type.starts_with("text/event-stream"), "{:?}", a.content_type);
    let event = first_event(a, Duration::from_secs(10)).await.expect("the application stream's entry");
    assert_eq!((event["stream"].as_str(), event["value_b64"].as_str()), (Some("events"), Some("YXBwbGljYXRpb24=")), "{event}");
    // A lookalike opens its own stream and has nothing to deliver.
    for stream in ["CN/req-1/offers", "/cn/req-1/offers", "cn%2Freq-1%2Foffers", ""] {
        let a = open(&client, url(&base, "subscribe", stream, ""), None).await;
        assert_eq!(a.status, 200, "subscribe {stream:?}");
        assert!(first_event(a, Duration::from_millis(300)).await.is_none(), "subscribe {stream:?} delivered an entry");
    }
    agent.shutdown().await;
}

/// Door 3, `GET /gateway/overlay/log/group/subscribe` (SSE): refused the same, before the claim is proposed —
/// so a `consensus:read` caller writes no `clog/{owned stream}/…` claim or position — and an application
/// stream's group still takes its claim and delivers.
#[cfg(feature = "consensus")]
#[tokio::test]
async fn log_group_subscribe_refuses_an_owned_stream_before_the_claim() {
    let (agent, base, client) = node(|_| {}).await;
    seed(&agent);
    for stream in OWNED_STREAMS.iter().chain(OWNED_ABSENT) {
        assert_refused(open(&client, url(&base, "group/subscribe", stream, "&group=g"), None).await, &format!("group subscribe {stream}")).await;
    }
    // A group name cannot carry the stream: `stream` is what is classified, whatever `group` holds.
    assert_refused(open(&client, url(&base, "group/subscribe", "cn", "&group=req-1/offers"), None).await, "group subscribe cn + group").await;
    let a = json(open(&client, url(&base, "group/subscribe", "cn/req-1/offers", "&group=g"), None).await).await;
    let b = json(open(&client, url(&base, "group/subscribe", "cn/absent/offers", "&group=g"), None).await).await;
    assert_eq!(a, b, "present and absent alike");
    // Nothing was proposed or recorded for any of them. The control is an application stream's group, opened
    // *after* the refusals and taken through the same path: once ITS claim's keys are in the store (polled, not
    // slept for) a claim proposed for an owned stream before it would be there too.
    let a = open(&client, url(&base, "group/subscribe", "events", "&group=workers"), None).await;
    assert_eq!(a.status, 200);
    assert!(a.content_type.starts_with("text/event-stream"), "{:?}", a.content_type);
    let event = first_event(a, Duration::from_secs(30)).await.expect("the application stream's entry, once the claim is held");
    assert_eq!(event["value_b64"], "YXBwbGljYXRpb24=", "{event}");
    // What a claim and a delivery write — traced by moving the refusal after the proposal (the plant): the slot under
    // `consensus/{ballot,committed,decided,lease}/clog/…` and `sys/consensus-accepted/{node}/clog/…`, and the group's
    // position under `clog/…`. Every one holds `clog/`, so that is what the assertion below looks for.
    let control = "clog/events/workers/";
    let wanted = [format!("consensus/ballot/{control}claim"), format!("consensus/committed/{control}claim"),
                  format!("{control}cursor"), format!("{control}offset")];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let keys = loop {
        let keys: Vec<String> = agent.kv().keys().into_iter().map(|k| k.to_string()).collect();
        if wanted.iter().all(|w| keys.iter().any(|k| k.starts_with(w.as_str()))) {
            break keys;
        }
        assert!(tokio::time::Instant::now() < deadline, "the control group's claim and position never appeared; wanted {wanted:?}, have {keys:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    // Every key that names a consumer group — under `clog/` itself, or under any `consensus/…` family for a
    // `clog/…` slot — is the control's; none names an owned stream, under any family.
    let stray: Vec<&String> = keys.iter()
        .filter(|k| k.contains("clog/") && !k.contains(control))
        .chain(keys.iter().filter(|k| k.starts_with("consensus/") && OWNED.iter().any(|o| k.contains(&format!("/{o}")))))
        .collect();
    assert!(stray.is_empty(), "a refused group subscribe wrote {stray:?}");
    agent.shutdown().await;
}

/// The key **names** follow the same table (the maintainer's decision on #777, 2026-11-12): `GET /gateway/kv/keys`
/// leaves out every name under `log/{owned}` and `clog/{owned}` — which requirement or run, who wrote and when,
/// which group consumes — refuses a prefix inside one, and still lists an application stream's names.
#[tokio::test]
async fn the_raw_listing_hides_a_component_streams_key_names() {
    let (agent, base, client) = node(|_| {}).await;
    seed(&agent);
    // A consumer group's position for an owned stream, as an in-process `subscribe_log_group` would record it,
    // and one for an application stream.
    for key in ["clog/cn/req-1/offers/g/cursor", "clog/reason/run-1/n/g/offset", "clog/wiki/g/proposals/g/claim",
                "clog/events/workers/cursor", "log/cnx/1/n", "clog/cnx/g/cursor"] {
        let _ = agent.kv().set(key.to_string(), Bytes::from_static(b"x"));
    }
    let names = |body: &serde_json::Value| -> Vec<String> {
        body["keys"].as_array().expect("a keys array").iter().map(|k| k.as_str().unwrap().to_string()).collect()
    };
    let hidden = |k: &str| ["log/", "clog/"].iter().any(|ns| OWNED.iter().any(|o| k.starts_with(&format!("{ns}{o}"))));
    // The store holds them; the listing does not show them — unprefixed, or under a prefix that spans them.
    assert_eq!(agent.kv().keys().iter().filter(|k| hidden(k)).count(), OWNED_STREAMS.len() + 3, "seeded");
    for prefix in ["", "log/", "clog/", "log/c", "clog/r", "l"] {
        let a = open(&client, format!("{base}/gateway/kv/keys?prefix={prefix}"), None).await;
        assert_eq!(a.status, 200, "prefix {prefix:?}");
        let listed = names(&json(a).await);
        assert!(!listed.iter().any(|k| hidden(k)), "prefix {prefix:?} lists {listed:?}");
        if "log/events/".starts_with(prefix) {
            assert!(listed.iter().any(|k| k.starts_with("log/events/")), "prefix {prefix:?}: an application stream's entry is listed");
        }
        if "clog/events/workers/cursor".starts_with(prefix) {
            assert!(listed.iter().any(|k| k == "clog/events/workers/cursor"), "prefix {prefix:?}: an application group's position is listed");
        }
    }
    // A stream that only resembles an owned one keeps its names.
    let listed = names(&json(open(&client, format!("{base}/gateway/kv/keys?prefix=log/cnx/"), None).await).await);
    assert_eq!(listed, ["log/cnx/1/n"]);
    let listed = names(&json(open(&client, format!("{base}/gateway/kv/keys?prefix=clog/cnx/"), None).await).await);
    assert_eq!(listed, ["clog/cnx/g/cursor"]);
    // A prefix inside an owned stream's keys is refused, as one inside any names-hidden namespace is — the same
    // answer whether or not anything is there.
    for owned in OWNED {
        for prefix in [format!("log/{owned}"), format!("clog/{owned}"), format!("log/{owned}req-1/offers/"),
                       format!("clog/{owned}absent/g/"), format!("log/{owned}absent")] {
            let a = open(&client, format!("{base}/gateway/kv/keys?prefix={prefix}"), None).await;
            assert_eq!(a.status, 403, "prefix {prefix}");
            let body = json(a).await;
            assert_eq!(body["error"], "protected_key", "{prefix}: {body}");
            assert!(body.get("keys").is_none(), "{prefix}: {body}");
        }
    }
    // Derived from the one table: every row's two key spaces, and nothing else under `log/` or `clog/`.
    for row in super::OWNED_LOG_STREAMS {
        for ns in ["log/", "clog/"] {
            assert!(super::raw_kv_name_hidden(&format!("{ns}{}x/1/n", row.prefix)), "{ns}{}", row.prefix);
            assert!(super::refuse_hidden_prefix(&format!("{ns}{}", row.prefix)).is_some(), "{ns}{}", row.prefix);
        }
    }
    for key in ["log/events/1/n", "clog/events/g/cursor", "log/cnx/1/n", "log/CN/x/1/n", "log//cn/x/1/n", "logs/cn/x", "cn/r/award"] {
        assert!(!super::raw_kv_name_hidden(key), "{key} is listed");
        assert!(super::refuse_hidden_prefix(key).is_none(), "{key} is not inside a hidden key space");
    }
    agent.shutdown().await;
}

/// A component's stream is classified, not open by default — as far as this reaches (the table's doc says what
/// it does not). `src/lib.rs` § KV namespace ownership is where a new `log/{name}/…` family is recorded
/// (`scripts/check-kv-namespaces.sh` is what sends a new stream name there): every such family is a row of
/// `OWNED_LOG_STREAMS` or on the application list below, and every row is in the ownership table.
#[test]
fn every_log_stream_in_the_table_is_classified_for_the_log_routes() {
    /// `log/{name}/…` families the ownership table records that are an application's to read and write through
    /// the log routes. None today: adding one is a decision that the stream is open to `consensus:read`.
    const APPLICATION_LOG_STREAMS: &[&str] = &[];
    let table = include_str!("../../lib.rs");
    let mut families: Vec<String> = Vec::new();
    for line in table.lines().filter(|l| l.starts_with("//! | ")) {
        // Every backticked key on a table row, not only its first: `log/cn/…` sits third on the commitment's row.
        for (i, cell) in line.split('`').enumerate() {
            if i % 2 == 0 { continue; }
            let Some(rest) = cell.strip_prefix("log/") else { continue };
            let Some((name, _)) = rest.split_once('/') else { continue };
            // `log/{stream}/{hlc_hex}` is the generic row: a placeholder, not a family.
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-".contains(c)) {
                continue;
            }
            families.push(format!("{name}/"));
        }
    }
    families.sort();
    families.dedup();
    assert!(families.len() >= 3, "the ownership table was read: {families:?}");
    for family in &families {
        assert!(super::OWNED_LOG_STREAMS.iter().any(|p| p.prefix == family) || APPLICATION_LOG_STREAMS.contains(&family.as_str()),
            "log/{family} in src/lib.rs is neither a row of OWNED_LOG_STREAMS nor a stated application stream: the log routes would read and write it");
    }
    for row in super::OWNED_LOG_STREAMS {
        assert!(families.iter().any(|f| f == row.prefix), "OWNED_LOG_STREAMS row {} has no `log/{}…` key in src/lib.rs's ownership table", row.prefix, row.prefix);
    }
    for app in APPLICATION_LOG_STREAMS {
        assert!(super::owned_log_stream(app).is_none(), "{app} is on both lists");
    }
}

/// Every door under a token model: a `consensus:read`-only token and `"*"` are refused an owned stream 403
/// `protected_stream` — not for want of a scope — and still read and subscribe to an application stream; a token
/// without `consensus:read` is refused for the scope, in other words.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_consensus_read_token_reads_application_streams_only_at_every_log_door() {
    let (agent, base, client) = node(|cfg| {
        cfg.gateway_scoped_tokens = vec![
            crate::GatewayToken { token: "ro".into(), scopes: vec!["kv:read".into()] },
            crate::GatewayToken { token: "cons".into(), scopes: vec!["consensus:read".into()] },
            crate::GatewayToken { token: "super".into(), scopes: vec!["*".into()] },
        ];
    }).await;
    seed(&agent);
    let mut doors = vec![("scan", ""), ("subscribe", "")];
    if cfg!(feature = "consensus") {
        doors.push(("group/subscribe", "&group=g"));
    }
    for (door, extra) in &doors {
        for bearer in ["cons", "super"] {
            for stream in OWNED_STREAMS.iter().chain(OWNED_ABSENT) {
                assert_refused(open(&client, url(&base, door, stream, extra), Some(bearer)).await, &format!("{bearer} {door} {stream}")).await;
            }
            let a = open(&client, url(&base, door, "events", extra), Some(bearer)).await;
            assert_eq!(a.status, 200, "{bearer} {door} events");
            if *door == "scan" {
                assert_eq!(json(a).await.as_array().map(Vec::len), Some(1), "{bearer} scan events");
            } else {
                assert!(a.content_type.starts_with("text/event-stream"), "{bearer} {door}: {:?}", a.content_type);
                if *door == "subscribe" {
                    let event = first_event(a, Duration::from_secs(10)).await.expect("the entry");
                    assert_eq!(event["value_b64"], "YXBwbGljYXRpb24=", "{bearer} {door}");
                }
            }
        }
        // `kv:read` is not `consensus:read`: refused for the scope, owned stream or not, and not as a protected stream.
        for stream in ["cn/req-1/offers", "events"] {
            let a = open(&client, url(&base, door, stream, extra), Some("ro")).await;
            assert_eq!(a.status, 403, "ro {door} {stream}");
            assert_ne!(json(a).await["error"], "protected_stream", "ro {door} {stream}: a scope refusal");
        }
        // No token at all is not let in by the refusal either.
        let a = open(&client, url(&base, door, "cn/req-1/offers", extra), None).await;
        assert_eq!(a.status, 401, "no token on {door}");
    }
    // The raw KV routes do not hand the same entries over under `kv:read` (#774), nor under `"*"`.
    let key = agent.kv().scan_prefix("log/cn/req-1/offers/").into_iter().next().expect("the seeded offer's key").0;
    for bearer in ["ro", "super"] {
        let a = open(&client, format!("{base}/gateway/kv?key={key}"), Some(bearer)).await;
        assert_eq!(a.status, 403, "{bearer} GET {key}");
        assert_eq!(json(a).await["error"], "protected_key", "{bearer}");
    }
    agent.shutdown().await;
}

/// ER11: the log doors' writes — an append and a compaction's tombstones — are handed to the WAL, as
/// `KvHandle::append` and `compact_log` hand theirs. Before the fix the two routes applied and gossiped only, so a
/// node that exited without `shutdown()` restarted with neither the entries appended through the gateway nor the
/// deletes of a compaction. The on-disk receipt of a later write is the barrier (one WAL writer, in order).
#[cfg(unix)]
#[tokio::test]
async fn the_log_doors_writes_survive_an_abrupt_exit() {
    use crate::config::{OnUnreadable, PersistenceConfig, SyncMode};
    let base = std::env::temp_dir().join(format!("mycelium-er11-log-wal-{}", alloc_port()));
    let _ = std::fs::remove_dir_all(&base);
    let persistence = PersistenceConfig {
        base_path: base.clone(), sync_mode: SyncMode::Flush, snapshot_wal_threshold: 1_000,
        snapshot_interval_secs: 3_600, on_unreadable: OnUnreadable::Refuse,
    };
    let p = persistence.clone();
    let (agent, base_url, client) = node(move |c| c.persistence = Some(p)).await;
    let id = agent.node_id().clone();
    let dir = base.join(id.to_string()).join("kv");
    let mut stamps = Vec::new();
    for v in ["Zmlyc3Q=", "c2Vjb25k"] {
        let r = client.post(format!("{base_url}/gateway/overlay/log/append")).json(&serde_json::json!({"stream": "events", "value_b64": v})).send().await.unwrap();
        assert_eq!(r.status(), 200);
        stamps.push(r.json::<serde_json::Value>().await.unwrap()["hlc"].as_u64().unwrap());
    }
    let r = client.post(format!("{base_url}/gateway/overlay/log/compact")).json(&serde_json::json!({"stream": "events", "before_hlc": stamps[1]})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(agent.kv().scan_log("events", 0, u64::MAX).len(), 1, "the compaction left the second entry");
    let r = agent.kv().set_with_receipt(&crate::OperationId::new("er11-log-fence"), "er11/log-fence", "on-disk").await.unwrap();
    assert_eq!(r.local_durability, crate::LocalDurability::OnDisk);
    let crash = base.join("crash");
    std::fs::create_dir_all(&crash).unwrap();
    for f in ["snapshot.bin", "wal.bin"] {
        if dir.join(f).exists() { std::fs::copy(dir.join(f), crash.join(f)).unwrap(); }
    }
    agent.shutdown().await;
    for f in ["snapshot.bin", "wal.bin"] {
        let _ = std::fs::remove_file(dir.join(f));
        if crash.join(f).exists() { std::fs::copy(crash.join(f), dir.join(f)).unwrap(); }
    }
    let mut cfg = GossipConfig::default();
    cfg.bind_port = id.to_socket_addr().port();
    cfg.persistence = Some(persistence);
    let b = Arc::new(GossipAgent::new(id, cfg));
    b.start().await.unwrap();
    assert!(b.kv().get("er11/log-fence").is_some(), "the barrier replayed");
    let entries = b.kv().scan_log("events", 0, u64::MAX);
    assert_eq!(entries.iter().map(|e| e.value.as_ref().to_vec()).collect::<Vec<_>>(), [b"second".to_vec()],
        "the appended entry survives and the compacted one stays deleted");
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}
