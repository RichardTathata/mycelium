//! **A grant request counts only as the node that asked signed it** ([`grant_requests`](crate::agent::grant_requests)). A child of
//! `client_grant_tests`, for its fleet and decision helpers.

use super::*;
use crate::agent::grant_requests;

const B_ASKS: &str = "weather at the allotments";

fn base_of(holder: &str, request: &str) -> String {
    format!("grant/{}/{request}", crate::agent::gateway_authority::grant_holder_segment(holder))
}

/// The requests `http_port`'s node lists, as `(holder, asked by, request)`, and the list.
async fn listed(http_port: u16) -> (Vec<(String, String, String)>, serde_json::Value) {
    let pending = http(http_port, "treasurer-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await.1["pending"].clone();
    let text = |r: &serde_json::Value, field: &str| r[field].as_str().unwrap_or_default().to_string();
    (pending.as_array().unwrap().iter().map(|r| (text(r, "agent"), text(r, "asked_by"), text(r, "request"))).collect(), pending)
}

/// **Another member asks in nobody's name but its own.** A is a gateway with three requests of the forecaster; B, a member, writes:
/// one for A's agent, and one for the forecaster, each signed with B's key; A's first request again under B's own name, which would leave
/// a person's tool with two requests of one id; one without a signature; it changes A's second request, and in the third it writes the
/// end as a float, which the signature does not see. A's list holds the first
/// request and the one B makes for its own agent, each with the node that asked; the others are counted, answered `404`, and not issued.
/// The forecaster is told of the changed ones at its next read, and asks again. With B named as a gateway, its request for the forecaster
/// stands too. Seen failing first: every one was listed.
#[tokio::test]
async fn a_request_counts_only_as_the_node_that_asked_signed_it() {
    for b_is_named in [false, true] {
        let (dir_a, dir_b) = (scratch("asked-a"), scratch("asked-b"));
        let (certs, http_a, b_port) = (dir_a.join("tls"), alloc_port(), alloc_port());
        let (id, mut cfg) = config(&dir_a, http_a, &Node { certs: certs.clone(), bootstrap: vec![], authority: true, port: None });
        cfg.gateways = Some(if b_is_named { vec![NodeId::new("127.0.0.1", b_port).unwrap()] } else { vec![] });
        let a = Arc::new(GossipAgent::new(id, cfg));
        a.start().await.expect("A starts");
        grant_test_signer::register(&a, &certs);
        let tool = a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), |_| async { Ok(serde_json::json!("sunny")) });
        let (b, _) = started_as(&dir_b, alloc_port(), &Node { certs: certs.clone(), bootstrap: vec![a.node_id().clone()], authority: false, port: Some(b_port) }, false).await;
        let _ = forecaster_key_in(&a, &certs, &dir_a.join("client"));
        let ask = async |n: u64| http(http_a, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Lyon", "n": n}}))).await.1;
        let floated = ask(2).await["request"].as_str().unwrap().to_string();
        let (kept, changed) = (ask(0).await["request"].as_str().unwrap().to_string(), ask(1).await["request"].as_str().unwrap().to_string());
        let (node_a, node_b) = (crate::agent::gateway_caller::node_principal(a.node_id()), crate::agent::gateway_caller::node_principal(b.node_id()));
        let genuine = |r: &str| -> serde_json::Value { serde_json::from_slice(&mycelium_core::ops::kv_get(&a.task_ctx, &base_of(FORECASTER, r)).unwrap()).unwrap() };

        let of_b = |tick: u64| grant_requests::id(tick, b.node_id(), "t");
        let as_b = |holder: &str, request: &str| {
            let mut r = genuine(&kept);
            (r["agent"], r["request"], r["arguments_class"]) = (holder.into(), request.into(), B_ASKS.into());
            grant_requests::signed(&b.task_ctx, r).unwrap()
        };
        let mut unsigned = genuine(&kept);
        unsigned["request"] = "r-unsigned".into();
        unsigned.as_object_mut().unwrap().remove("sig");
        let mut altered = genuine(&changed);
        altered["arguments"]["city"] = "another".into();
        let (third, until_ms) = (genuine(&floated), genuine(&floated)["expires_at_ms"].to_string());
        let with_float = third.to_string().replace(&until_ms, &format!("{until_ms}.0"));
        assert_ne!(with_float, third.to_string());
        let mut writes: Vec<(String, Vec<u8>)> = vec![
            (base_of(&node_a, &of_b(1)), as_b(&node_a, &of_b(1))),
            (base_of(FORECASTER, &of_b(2)), as_b(FORECASTER, &of_b(2))),
            (base_of(&node_b, &kept), as_b(&node_b, &kept)),
            (base_of(FORECASTER, "r-unsigned"), serde_json::to_vec(&unsigned).unwrap()),
            (base_of(FORECASTER, &changed), serde_json::to_vec(&altered).unwrap()),
            (base_of(&node_b, &of_b(3)), as_b(&node_b, &of_b(3))),
            (base_of(FORECASTER, &floated), with_float.into_bytes()),
        ];
        writes.sort();
        for (key, value) in &writes {
            assert!(b.kv().set(key.clone(), bytes::Bytes::from(value.clone())));
        }
        let arrived = until(|| writes.iter().all(|(k, v)| mycelium_core::ops::kv_get(&a.task_ctx, k).as_deref() == Some(v.as_slice())), Duration::from_secs(15)).await;

        let (mut rows, pending) = listed(http_a).await;
        let counted = http(http_a, "treasurer-secret", reqwest::Method::GET, "/stats", None).await.1["grant_requests_unverified"].as_u64();
        let mut answers = Vec::new();
        for (holder, request) in [(node_a.as_str(), of_b(1)), (FORECASTER, of_b(2)), (FORECASTER, changed.clone())] {
            let shown = serde_json::json!(crate::Shown::from_record(&genuine(&kept)).unwrap());
            let path = format!("/gateway/grants/{}/{}", segment(holder), segment(&request));
            let (status, body) = http(http_a, "treasurer-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": "issue", "ttl_secs": 60, "shown": shown}))).await;
            answers.push((status, body["error"].as_str().unwrap_or("issued").to_string()));
        }
        let status = async |r: &str| http(http_a, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(r)), None).await;
        let (told, told_of_the_float) = (status(&changed).await, status(&floated).await);
        let again = ask(1).await;
        b.shutdown().await;
        a.shutdown().await;
        drop(tool);
        for d in [&dir_a, &dir_b] {
            let _ = std::fs::remove_dir_all(d);
        }

        assert!(arrived, "B's writes reached A");
        let mut want = vec![(FORECASTER.to_string(), node_a.clone(), kept.clone()), (node_b.clone(), node_b.clone(), of_b(3))];
        if b_is_named {
            want.push((FORECASTER.to_string(), node_b.clone(), of_b(2)));
        }
        rows.sort();
        want.sort();
        assert_eq!(rows, want, "b_is_named={b_is_named}");
        assert!(pending.as_array().unwrap().iter().all(|r| r.get("sig").is_none()));
        assert!(counted.is_some_and(|n| n >= if b_is_named { 5 } else { 6 }), "{counted:?}");
        #[cfg(unix)]
        assert_eq!(crate::dev_consent::PromptRecord::find(&pending, &kept).map(|r| r.asked_by), Ok(Some(node_a.clone())), "one request of this id, and who asked");
        let unknown = (404, "unknown_request".to_string());
        let for_the_client = if b_is_named { (200, "issued".to_string()) } else { unknown.clone() };
        assert_eq!(answers, [unknown.clone(), for_the_client, unknown]);
        assert_eq!(code(&told_of_the_float), (404, Some("unknown_request".into())), "{}", told_of_the_float.1);
        assert_eq!(code(&told), (404, Some("unknown_request".into())), "{}", told.1);
        assert!(again["reused"] == false && again["request"] != changed.as_str(), "{again}");
    }
}

/// **A flood of records that are no requests costs the list no signature checks, and one for each that pretends to a signature.** 5,000
/// records without a signature and 200 with A's name and a wrong one, beside one genuine request: three readings of the list check 201
/// signatures between them.
#[tokio::test]
async fn a_flood_of_records_without_a_signature_costs_no_signature_checks() {
    let (dir, http_port, a, _ran, _treasurer, requests) = decision_fleet("request-flood", 1).await;
    let ctx = &a.task_ctx;
    let genuine: serde_json::Value = serde_json::from_slice(&mycelium_core::ops::kv_get(ctx, &base_of(FORECASTER, &requests[0])).unwrap()).unwrap();
    for n in 0..5_200u64 {
        let mut r = genuine.clone();
        let request = grant_requests::id(n, a.node_id(), "flood");
        r["request"] = request.as_str().into();
        if n < 5_000 {
            r.as_object_mut().unwrap().remove("sig");
        }
        let value = serde_json::to_vec(&r).unwrap().into();
        crate::store::apply_and_notify(&ctx.kv_state, &crate::framing::make_gossip_update(&ctx.node_id, 1, base_of(FORECASTER, &request).into(), value, false, &ctx.hlc));
    }
    let mut took = Vec::new();
    for _ in 0..3 {
        let t = std::time::Instant::now();
        assert_eq!(grant_requests::open(ctx, "grant/", ctx.hlc.decision_now_ms()).len(), 1);
        took.push(t.elapsed());
    }
    let (rows, _) = listed(http_port).await;
    let checked = ctx.grant_request_verdicts.len();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    println!("5,201 records, one a request: {took:?}");
    assert_eq!((rows.len(), checked), (1, 201));
}
