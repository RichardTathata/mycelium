//! Example — **card feed**: a fleet's copies report the card their agent runs.
//!
//! The co-op's procurement agent runs as several copies, and copies come and go. There is no
//! fixed address to fetch its card from, so the fleet reports it: one `agent_card` record per
//! copy, in one batch signed with the fleet's key, in the shape NovusLens reads (Agent Evidence
//! contract 1.6; Novus-i2/lens#425).
//!
//! Run with no arguments, it is the demo: it builds the report in both card formats NovusLens
//! reads, checks it, and explains what the receiver does with it. Nothing is sent.
//!
//!   cargo run -p mycelium-coop-examples --bin card_feed
//!
//! Run with arguments, it is the reporter. Name each running copy with `--instance`: NovusLens
//! counts the copies that report a card, so name only copies that run.
//!
//! ```text
//! cargo run -p mycelium-coop-examples --bin card_feed -- \
//!   --format a2a --org <org> --source <enrolled source> --subject <placement name> \
//!   --instance <copy> [--instance <copy>]... \
//!   --key <file holding the source's private key, base64> \
//!   [--out batch.json] [--url <NovusLens reasoning service> --viewer <operator>]
//! ```
//!
//! `--unsigned` leaves the card itself unsigned; the batch is always signed. The batch is always
//! written to a file (`--out`, or `card-batch-<time>.json` here), so a failed send can be retried.
//! To retry, resend that same batch: `--batch <file> --url … --viewer …`. A new run is a new
//! batch, and NovusLens would record it as a second report from the same copies.
//!
//! The reporter always reports the co-op's procurement agent: `--subject` is the placement name
//! that agent runs under, not a choice of agent.
//!
//! Before NovusLens takes a card, the operator enrols the source for the `agent_card` record type,
//! and a person turns on "Take cards from this source". `--url` reaches a development install,
//! where the reasoning service takes the viewer from the request. A customer install takes
//! requests only through the NovusLens UI: write the batch with `--out`, and the operator submits it.

use coop::card_feed::{self, CardFormat, Reporter};
use ed25519_dalek::SigningKey;
use serde_json::Value;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;

/// The demo's fixed key. Never enrol it anywhere but a sandbox: anyone can read it here.
const DEMO_KEY: [u8; 32] = [7u8; 32];
/// How long a send waits for NovusLens's answer.
const SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn demo_copies(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("buyer-copy-{i}")).collect()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after 1970")
        .as_millis() as u64
}

/// The checks the demo asserts, and the reporter runs before it writes or sends anything.
fn check(card: &card_feed::CardFile, batch: &Value, copies: &[String]) -> Result<(), String> {
    if !card_feed::verifies(batch) {
        return Err("the batch signature does not verify under the key it carries".into());
    }
    let records = batch["document"]["records"].as_array().ok_or("the batch has no records")?;
    if records.len() != copies.len() {
        return Err(format!("{} records for {} copies", records.len(), copies.len()));
    }
    let mut ids = std::collections::BTreeSet::new();
    for record in records {
        let p = &record["payload"];
        if p["card_digest"] != card.digest.as_str() {
            return Err(format!("record {} names another card", record["id"]));
        }
        let file = B64
            .decode(p["card"].as_str().ok_or("a record carries no card")?)
            .map_err(|e| format!("record {}: the card is not base64 ({e})", record["id"]))?;
        if file != card.bytes {
            return Err(format!("record {} carries other bytes than the card", record["id"]));
        }
        if !ids.insert(record["id"].to_string()) {
            return Err(format!("record id {} is used twice", record["id"]));
        }
    }
    let parsed: Value =
        serde_json::from_slice(&card.bytes).map_err(|e| format!("the card is not JSON ({e})"))?;
    let document = if card.signed {
        if !card_feed::verifies(&parsed) {
            return Err("the card's signature does not verify under the key it carries".into());
        }
        &parsed["document"]
    } else {
        &parsed
    };
    if card_feed::digest(document)? != card.digest {
        return Err("the digest is not the digest of the card document".into());
    }
    // NovusLens tells the formats apart by their fields: an AgentFacts document has agent_id at the
    // top; an A2A card has name and skills or capabilities, and never agent_id at the top.
    let is_facts = document.get("agent_id").is_some();
    let is_a2a = document.get("name").is_some()
        && (document.get("skills").is_some() || document.get("capabilities").is_some());
    match card.format {
        CardFormat::A2a if is_a2a && !is_facts => {
            let extensions = document["capabilities"]["extensions"]
                .as_array()
                .ok_or("the A2A card has no extensions")?;
            let ours = extensions.iter().filter(|e| e["uri"] == card_feed::NOVUSLENS_EXTENSION).count();
            if ours != 1 {
                return Err(format!("the A2A card carries {ours} NovusLens sections; it needs one"));
            }
        }
        CardFormat::AgentFacts if is_facts && !is_a2a => {}
        format => return Err(format!("the card does not read as {format}")),
    }
    Ok(())
}

fn demo() {
    println!("\n── card feed ──────────────────────────────────────────────────────────\n");
    println!("The co-op's procurement agent runs as three copies. They have no fixed address,");
    println!("so nobody can fetch the agent's card. The fleet reports it instead.\n");

    let agent = card_feed::procurement_agent();
    let key = SigningKey::from_bytes(&DEMO_KEY);
    let reporter = Reporter {
        org: "coop".into(),
        source: "coop-fleet".into(),
        subject: "coop-buyer".into(),
        at_ms: now_ms(),
    };
    let running = demo_copies(3);
    let mut digests = Vec::new();
    for format in [CardFormat::A2a, CardFormat::AgentFacts] {
        // ANCHOR: report
        let (card, batch) = card_feed::report(&agent, format, Some(&key), &reporter, &running, &key)
            .expect("the report builds");
        // ANCHOR_END: report
        check(&card, &batch, &running).expect("the report checks");
        let records = batch["document"]["records"].as_array().expect("records");
        let one: std::collections::BTreeSet<&str> =
            records.iter().filter_map(|r| r["payload"]["card_digest"].as_str()).collect();
        println!("  {format} card, signed by the fleet");
        println!("      records    : {} (one per copy)", records.len());
        println!("      card       : {} bytes, digest {}…", card.bytes.len(), &card.digest[..16]);
        println!("      digests    : {} across {} copies", one.len(), records.len());
        println!("      batch      : signed by {}, verifies: {}", reporter.source, card_feed::verifies(&batch));
        println!();
        // ANCHOR: one-card
        assert_eq!(one.len(), 1, "every copy names the same card");
        assert_eq!(records.len(), running.len(), "one record per copy");
        // ANCHOR_END: one-card
        digests.push(card.digest);
    }
    assert_ne!(digests[0], digests[1]);
    println!("  The two formats describe the same agent with different digests, so a fleet");
    println!("  sends one format. Mixing them would report two cards for one agent.\n");

    // ANCHOR: unsigned
    let (card, batch) = card_feed::report(&agent, CardFormat::A2a, None, &reporter, &running, &key)
        .expect("an unsigned card still travels in a signed batch");
    check(&card, &batch, &running).expect("the report checks");
    assert_eq!(card.digest, digests[0], "a card and its signed copy share a digest");
    // ANCHOR_END: unsigned
    println!("  Unsigned, the same card keeps its digest: {}…", &card.digest[..16]);
    println!("  A receiver set to take signed cards only refuses it; the batch stays signed.\n");

    // A card that is valid but large: many declared calls, each within NovusLens's name bounds.
    let many: Vec<String> =
        (0..400).map(|i| format!("tool:supplier_{i:03}_{}@procurement", "x".repeat(150))).collect();
    let big = card_feed::Agent { calls: many, ..agent.clone() };
    // ANCHOR: too-big
    let refused = card_feed::report(&big, CardFormat::A2a, None, &reporter, &running, &key)
        .expect_err("a card over the record bound is refused");
    assert!(refused.contains("upload it"), "the refusal names the fix: {refused}");
    // ANCHOR_END: too-big
    println!("  A card over the 64 KiB record bound is refused here, before it is sent:");
    println!("      {refused}\n");

    let twice = vec!["buyer-copy-1".to_string(), "buyer-copy-1".to_string()];
    let refused = card_feed::report(&agent, CardFormat::A2a, None, &reporter, &twice, &key)
        .expect_err("a copy named twice is refused");
    assert!(refused.contains("named twice"), "{refused}");

    // The reporter's own refusals, each naming its fix. Parsing only: nothing is read or sent.
    let build = "--org coop --source fleet --subject buyer --key k --instance a";
    for (args, fix) in [
        (format!("{build} --viewer v"), "only with --url"),
        (format!("{build} --url http://127.0.0.1:1/?x=1 --viewer v"), "without ? or #"),
        (format!("{build} --url http://elsewhere.example --viewer v"), "use an https address"),
        (format!("{build} --url http://localhost:80@elsewhere.example/ --viewer v"), "use an https address"),
        (format!("{build} --url https://lens.example"), "--url needs --viewer"),
        ("--batch b.json --url https://lens.example --viewer v --format a2a".into(), "give only --batch"),
        ("--batch b.json --url https://lens.example --viewer v --instance a".into(), "give only --batch"),
        ("--batch b.json".into(), "give --url and --viewer"),
        ("--org coop --source fleet --subject buyer --key k".into(), "name each running copy"),
    ] {
        let refused = parse(args.split(' ').map(str::to_string)).err().unwrap_or_default();
        assert!(refused.contains(fix), "`{args}` should be refused with \"{fix}\", got \"{refused}\"");
    }
    assert!(parse(format!("{build} --url https://lens.example --viewer v").split(' ').map(str::to_string)).is_ok());
    assert!(parse("--batch b.json --url http://[::1]:8080 --viewer v".split(' ').map(str::to_string)).is_ok());
    println!("  The reporter refuses a bad address, a stray --viewer, and building flags given");
    println!("  with --batch, each naming its fix. A batch is always written to a new file before");
    println!("  it is sent, and a failed send names the file to resend.\n");

    println!("── what the receiver does with it ──────────────────────────────────────\n");
    println!("  • It records every card report in a batch it accepts. One failing record,");
    println!("    or a source not enrolled for cards, refuses the whole batch.");
    println!("  • It takes the card only when that source's switch is on; otherwise the");
    println!("    report is recorded as not taken.");
    println!("  • A card it takes is held until a person accepts or declines it: one held");
    println!("    card, however many copies report it.");
    println!("  • It never changes the card in force because a fleet said so.\n");
    println!("── what this does not establish ───────────────────────────────────────\n");
    println!("  • That a copy behaves as its card says. The card is the fleet's own statement.");
    println!("  • That the receiver took or accepted it. A report is recorded, never applied.\n");
    println!("All assertions passed — one card from many copies, signed by the fleet, never applied by a report.\n");
}

struct Args {
    /// `None` until `--format` is given: A2A is the default, but naming it is a building flag.
    format: Option<CardFormat>,
    signed: bool,
    instances: Vec<String>,
    org: String,
    source: String,
    subject: String,
    key: Option<String>,
    out: Option<String>,
    url: Option<String>,
    viewer: Option<String>,
    batch: Option<String>,
}

fn parse(mut argv: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        format: None,
        signed: true,
        instances: Vec::new(),
        org: String::new(),
        source: String::new(),
        subject: String::new(),
        key: None,
        out: None,
        url: None,
        viewer: None,
        batch: None,
    };
    while let Some(flag) = argv.next() {
        let mut value = || argv.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--format" => a.format = Some(value()?.parse()?),
            "--unsigned" => a.signed = false,
            "--instance" => a.instances.push(value()?),
            "--org" => a.org = value()?,
            "--source" => a.source = value()?,
            "--subject" => a.subject = value()?,
            "--key" => a.key = Some(value()?),
            "--out" => a.out = Some(value()?),
            "--url" => a.url = Some(value()?),
            "--viewer" => a.viewer = Some(value()?),
            "--batch" => a.batch = Some(value()?),
            other => return Err(format!("unknown argument {other}; see the file's header for usage")),
        }
    }
    if let Some(url) = &a.url {
        local_or_https(url)?;
        if a.viewer.is_none() {
            return Err("--url needs --viewer: the operator NovusLens takes evidence from".into());
        }
    } else if a.viewer.is_some() {
        return Err("--viewer is used only with --url: give the address to send to, or drop --viewer".into());
    }
    if a.batch.is_some() {
        if a.url.is_none() {
            return Err("--batch resends a written batch: give --url and --viewer".into());
        }
        let building = !a.instances.is_empty()
            || [&a.org, &a.source, &a.subject].iter().any(|v| !v.is_empty())
            || a.key.is_some()
            || a.out.is_some()
            || !a.signed
            || a.format.is_some();
        if building {
            return Err("--batch resends a written batch unchanged: give only --batch, --url and \
                        --viewer; the other flags build a new batch"
                .into());
        }
        return Ok(a);
    }
    for (name, v) in [("--org", &a.org), ("--source", &a.source), ("--subject", &a.subject)] {
        if v.trim().is_empty() {
            return Err(format!("{name} is required when reporting"));
        }
    }
    if a.instances.is_empty() {
        return Err("name each running copy with --instance: NovusLens counts the copies that report".into());
    }
    if a.key.is_none() {
        return Err("--key is required: the file holding the source's private key (base64), \
                    whose public key the source's enrolment names"
            .into());
    }
    Ok(a)
}

fn read_key(path: &str) -> Result<SigningKey, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let bytes: [u8; 32] = B64
        .decode(text.trim())
        .map_err(|e| format!("{path}: not base64 ({e})"))?
        .try_into()
        .map_err(|_| format!("{path}: a private key is 32 bytes"))?;
    Ok(SigningKey::from_bytes(&bytes))
}

/// An https address, or http only to this machine. Read from the parsed host, so an address such
/// as `http://localhost:80@elsewhere.example/` is refused. The address is the service's base: the
/// ingest path is added to it, so a query or a fragment is refused.
fn local_or_https(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("{url}: not an address ({e})"))?;
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(format!("{url}: give the service's base address, without ? or #"));
    }
    let local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if local => Ok(()),
        _ => Err(format!("{url}: use an https address, or http only for this machine")),
    }
}

/// Sends the batch written at `file`. A failure names the retry: the same file, unchanged.
async fn send(url: &str, viewer: &str, batch: &Value, file: &str) -> Result<(), String> {
    let retry = format!(
        "the batch is in {file}; to retry, resend it unchanged: --batch {file} --url {url} --viewer {viewer}"
    );
    let org = batch["document"]["org"].as_str().ok_or("the batch names no organisation")?;
    let address = format!("{}/agent-evidence/ingest", url.trim_end_matches('/'));
    let body = serde_json::json!({ "viewer": viewer, "org": org, "signed": batch });
    // No redirects: a redirect could move an https send to plain http, or off this machine.
    let client = reqwest::Client::builder()
        .timeout(SEND_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("could not build the HTTP client: {e}"))?;
    let answer = client
        .post(&address)
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            format!("{address} could not be reached, or did not answer in time ({e}). The batch may \
                     or may not be stored; {retry}")
        })?;
    let status = answer.status();
    let answer_location = answer
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let said = answer
        .text()
        .await
        .map_err(|e| format!("{address} answered HTTP {status}, unreadable: {e}; {retry}"))?;
    if status.is_redirection() {
        let to = answer_location.as_deref().unwrap_or("no address");
        return Err(format!(
            "{address} answered HTTP {status}, a redirect to {to}, which is not followed: check \
             that address, then give it with --url; {retry}"
        ));
    }
    if !status.is_success() {
        return Err(format!("{address} answered HTTP {status}: {said}; {retry}"));
    }
    println!("{address} answered: {said}");
    println!("That answer says NovusLens stored the batch. A card it takes is held until a");
    println!("person accepts or declines it.");
    Ok(())
}

async fn run(a: Args) -> Result<(), String> {
    let (url, viewer) = (a.url.as_deref(), a.viewer.as_deref());
    if let Some(path) = &a.batch {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let batch: Value = serde_json::from_str(&text).map_err(|e| format!("{path}: not JSON ({e})"))?;
        if !card_feed::verifies(&batch) {
            return Err(format!(
                "{path}: the batch signature does not verify, so the file changed after it was \
                 written; build a new batch instead of resending this one"
            ));
        }
        return send(url.expect("checked in parse"), viewer.expect("checked in parse"), &batch, path).await;
    }
    let key = read_key(a.key.as_deref().expect("checked in parse"))?;
    let reporter = Reporter { org: a.org, source: a.source, subject: a.subject, at_ms: now_ms() };
    let agent = card_feed::procurement_agent();
    let (card, batch) =
        card_feed::report(
            &agent,
            a.format.unwrap_or(CardFormat::A2a),
            a.signed.then_some(&key),
            &reporter,
            &a.instances,
            &key,
        )?;
    check(&card, &batch, &a.instances)?;
    println!(
        "{} {} card from {} {}, digest {}",
        if card.signed { "signed" } else { "unsigned" },
        card.format,
        a.instances.len(),
        if a.instances.len() == 1 { "copy" } else { "copies" },
        card.digest
    );
    // Always written first, so a failed send can be retried with the same batch.
    let out = a.out.clone().unwrap_or_else(|| format!("card-batch-{}.json", reporter.at_ms));
    // Never overwrite: the file there may be a batch still waiting for a retry.
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&out).map_err(|e| {
        format!("{out}: {e}; it may hold a batch still to be resent: name another file with --out")
    })?;
    std::io::Write::write_all(&mut file, card_feed::canonical(&batch)?.as_bytes())
        .map_err(|e| format!("{out}: {e}"))?;
    println!("wrote the signed batch to {out}");
    if let (Some(url), Some(viewer)) = (url, viewer) {
        send(url, viewer, &batch, &out).await?;
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    let mut argv = std::env::args().skip(1).peekable();
    if argv.peek().is_none() {
        demo();
        return;
    }
    let outcome = match parse(argv) {
        Ok(a) => run(a).await,
        Err(e) => Err(e),
    };
    if let Err(e) = outcome {
        eprintln!("card_feed: {e}");
        std::process::exit(1);
    }
}
