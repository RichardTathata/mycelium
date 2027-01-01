//! Engineering review ER26 (R9-01's remainder, R9-02) and decision D13 (R9-08), at the handlers: one reading of a
//! cancelled task, and a non-blocking send refused by name. The end-to-end halves — a send and a stream cancelled
//! while their skill runs at a provider, and a stream's `working` against a poll — are in `call_cancel_tests.rs`.

use super::*;
use crate::{GossipAgent, GossipConfig, NodeId};

fn state() -> A2aState {
    let agent = GossipAgent::new(NodeId::new("127.0.0.1", 0).unwrap(), GossipConfig::default());
    A2aState { task_ctx: Arc::clone(&agent.task_ctx), tasks: Arc::new(papaya::HashMap::new()) }
}

fn alice() -> ResolvedPrincipal {
    ResolvedPrincipal { principal: "token:gw/alice".into(), scopes: Vec::new(), subject_token: None }
}

/// **A cancelled task reads `canceled` wherever it is read** (ER26, R9-01's remainder). Alice's pre-0.2 task is
/// pending; her `tasks/cancel` answers `canceled`, and `tasks/get` afterwards reads the same, as does a second
/// cancel. Seen failing first on main (1d718dcc), where the cancel removed the record: `tasks/get` answered `-32001`
/// *task not found* — the third reading of one task.
#[tokio::test]
async fn a_cancelled_task_reads_canceled_at_tasks_get_and_at_a_second_cancel() {
    let state = state();
    let owner = task_owner(Some(&alice()));
    let reservation = reserve_task(&state, "t-1", "t-1", Generation::Legacy, &owner).expect("claimed");
    let v = handle_tasks_cancel(&state, Some(&alice()), Some(json!(1)), &json!({ "id": "t-1" }), None).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    drop(reservation);
    let v = handle_tasks_get(&state, Some(&alice()), Some(json!(2)), &json!({ "id": "t-1" }), None);
    assert_eq!(v["result"]["status"]["state"], "canceled", "the poll reads what the cancel answered: {v}");
    let v = handle_tasks_cancel(&state, Some(&alice()), Some(json!(3)), &json!({ "id": "t-1" }), None).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "a second cancel answers the same: {v}");
    // The record keeps its owner: another identity is still refused.
    let bob = ResolvedPrincipal { principal: "token:gw/bob".into(), scopes: Vec::new(), subject_token: None };
    assert_eq!(handle_tasks_get(&state, Some(&bob), None, &json!({ "id": "t-1" }), None)["error"]["code"], -32004);
}

/// **A send that ends after its task's cancel is answered `canceled`, and its answer does not replace the record**
/// (ER26): the reservation's settle returns what the record says — the cancel's, whether the send ended with an answer
/// or without one — and a send that ends with no cancel is answered its own. New API (`settle`), so it cannot run on
/// main; seen failing first against a plant of main's rule in `settle` (the send's own answer whatever the record
/// says): `Completed` where the record said `canceled`. Its end-to-end counterpart, which runs on main, is
/// `call_cancel_tests::a_cancelled_unary_send_is_answered_canceled_as_its_cancel_and_its_poll_are`.
#[tokio::test]
async fn a_send_that_ends_after_its_cancel_is_answered_canceled() {
    let state = state();
    let owner = task_owner(Some(&alice()));
    for (id, answer) in [("t-a", Some(completed_task("t-a".into(), Bytes::from_static(b"dispatched")))), ("t-b", None)] {
        let reservation = reserve_task(&state, id, id, Generation::Legacy, &owner).expect("claimed");
        let v = handle_tasks_cancel(&state, Some(&alice()), None, &json!({ "id": id }), None).await;
        assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
        match reservation.settle(answer.map_or(SendEnd::Failed, SendEnd::Answer)).await {
            Settled::Canceled(task) => assert_eq!(task.status.state, "canceled"),
            other => panic!("{id}: the send must read the cancel's record, not {other:?}"),
        }
        let v = handle_tasks_get(&state, Some(&alice()), None, &json!({ "id": id }), None);
        assert_eq!(v["result"]["status"]["state"], "canceled", "{id}: {v}");
    }
    // No cancel: the send's own answer is recorded and returned.
    let reservation = reserve_task(&state, "t-c", "t-c", Generation::Legacy, &owner).expect("claimed");
    assert!(matches!(reservation.settle(SendEnd::Answer(completed_task("t-c".into(), Bytes::from_static(b"ok")))).await, Settled::Completed(_)));
    let v = handle_tasks_cancel(&state, Some(&alice()), None, &json!({ "id": "t-c" }), None).await;
    assert_eq!(v["error"]["code"], -32002, "a completed task is not cancelled: {v}");
    // A cancelled pre-0.2 id is re-sent as a new task with a reservation of its own, which can be cancelled again.
    let again = reserve_task(&state, "t-a", "t-a", Generation::Legacy, &owner).expect("a cancelled id is re-sent");
    assert!(again.token.is_some(), "the re-send holds a reservation of its own");
}

/// **A stream says `working` once, and not over an `input-required`**, whichever comes first: the grant request of the serving node's agent, its
/// answer, or the moment `working` is due. Each order is made, not waited for, the two arriving together included; and after each step
/// the record reads what the stream said last. A request that another member wrote over and the agent wrote again is told again. Seen failing first, through the door and with this rule taken out: a request in the first
/// 100 ms was reported, and then `working` was, with the agent still waiting; one answered in that time had `working` twice.
#[cfg(feature = "tls")]
#[tokio::test]
async fn a_stream_says_working_once_and_never_while_a_grant_is_waited_for() {
    #[derive(Clone, Copy, PartialEq)]
    enum Now { Asked, Overwritten, Answered, Due }
    use Now::*;
    for (n, (steps, want)) in [
        (vec![vec![Due]], vec!["working"]),
        (vec![vec![Asked], vec![Due], vec![Answered]], vec!["input-required", "input-required", "working"]),
        (vec![vec![Asked], vec![Answered], vec![Due]], vec!["input-required", "working", "working"]),
        (vec![vec![Due], vec![Asked], vec![Answered]], vec!["working", "input-required", "working"]),
        (vec![vec![Due], vec![Asked], vec![Overwritten], vec![Asked], vec![Answered]], vec!["working", "input-required", "working", "input-required", "working"]),
        (vec![vec![Due, Asked], vec![Answered]], vec!["input-required", "working"]),
        (vec![vec![Asked, Answered], vec![Due]], vec!["submitted", "working"]),
    ].into_iter().enumerate() {
        let node = NodeId::new("127.0.0.1", n as u16 + 1).unwrap();
        let (tls, dir) = crate::lib_tests::test_tls_identity("er26", &node);
        let _ = std::fs::remove_dir_all(dir);
        let agent = GossipAgent::new(node, GossipConfig::default());
        assert!(agent.task_ctx.tls.set(tls).is_ok());
        let state = A2aState { task_ctx: Arc::clone(&agent.task_ctx), tasks: Arc::new(papaya::HashMap::new()) };
        let reservation = reserve_task(&state, "t-1", "t-1", Generation::Legacy, &None).expect("claimed");
        let req = SendRequest { task_id: "t-1".into(), context_id: "t-1".into(), skill_id: "depot/dispatch".into(), text: String::new(), meta: Value::Null, generation: Generation::Legacy };
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let prefix = format!("grant/node:127.0.0.1:{}/", n + 1);
        let telling = Telling { tc: Arc::clone(&state.task_ctx), prefix: prefix.clone(), id: None, req, mark: reservation.marker(), tx, shutdown: state.task_ctx.shutdown_tx.subscribe() };
        let (fire, due) = tokio::sync::oneshot::channel::<()>();
        let mut fire = Some(fire);
        let (requests, before) = telling.requests();
        let task = tokio::spawn(telling.while_it_runs(requests, before, async move { let _ = due.await; }));
        let (mut recorded, mut asked) = (Vec::new(), String::new());
        for step in steps {
            for now in step {
                match now {
                    Asked => asked = crate::agent::grant_requests::write_for_test(&agent.task_ctx, 1, json!({ "expires_at_ms": 4_000_000_000_000u64 })).unwrap(),
                    Overwritten => assert!(agent.kv().set(asked.clone(), b"{}".to_vec())),
                    Answered => assert!(agent.kv().set(format!("{asked}/consumed"), b"1".to_vec())),
                    Due => fire.take().unwrap().send(()).unwrap(),
                }
            }
            // One thread runs it all: the task has had its turns after these.
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
            recorded.push(state.tasks.pin().get("t-1").unwrap().task.status.state.clone());
        }
        task.abort();
        let _ = task.await;
        let mut events = Vec::new();
        while let Ok(Ok(event)) = rx.try_recv() {
            events.push(Ok::<_, Infallible>(event));
        }
        let body = axum::body::to_bytes(Sse::new(futures_util::stream::iter(events)).into_response().into_body(), 1 << 20).await.unwrap();
        let said: Vec<String> = String::from_utf8_lossy(&body).split("\"state\":\"").skip(1).map(|rest| rest.split('"').next().unwrap().to_string()).collect();
        assert_eq!(recorded, want, "case {n}: the record after each step");
        let mut each = want.clone();
        each.retain(|s| *s != "submitted");
        each.dedup();
        assert_eq!(said, each, "case {n}: the stream");
    }
}

/// **D13 (R9-08): a non-blocking send is refused by name.** Every task here is complete when its send returns, so a
/// send that asks to return first — 0.3's `configuration.blocking: false`, or `configuration.returnImmediately: true`
/// — is refused `-32004` naming the option, before anything is reserved or dispatched; asking to block, or saying
/// nothing, is a send as before. Seen failing first on main (1d718dcc): the option was read by nothing and the send
/// accepted.
#[test]
fn a_non_blocking_send_is_refused_by_name() {
    let state = state();
    let message = json!({ "messageId": "m-1", "role": "user", "parts": [{ "kind": "text", "text": "go" }] });
    let with = |configuration: Value| json!({ "message": message, "metadata": { "skillId": "depot/dispatch" }, "configuration": configuration });
    for (generation, configuration) in [
        (Generation::V03, json!({ "blocking": false })),
        (Generation::V10, json!({ "blocking": false })),
        (Generation::V03, json!({ "returnImmediately": true })),
        (Generation::V10, json!({ "returnImmediately": true })),
    ] {
        let refused = SendRequest::current(&state, &Some(json!(1)), &with(configuration.clone()), generation)
            .err()
            .unwrap_or_else(|| panic!("{generation:?} {configuration}: a non-blocking send was accepted"));
        assert_eq!(refused["error"]["code"], -32004, "{refused}");
        assert!(refused["error"]["message"].as_str().is_some_and(|m| m.contains("non-blocking")), "named: {refused}");
    }
    for configuration in [json!({ "blocking": true }), json!({ "returnImmediately": false }), json!({})] {
        assert!(SendRequest::current(&state, &Some(json!(1)), &with(configuration.clone()), Generation::V03).is_ok(), "{configuration}");
    }
    assert!(SendRequest::current(&state, &Some(json!(1)), &json!({ "message": message, "metadata": { "skillId": "depot/dispatch" } }), Generation::V10).is_ok());
}

/// **ER26's round 1, item 6: a pre-0.2 re-send writes only over the completed record it re-sends.** Alice's `t-x` is
/// completed and she re-sends it (no reservation: the completed record is replaced when the re-send answers). Before
/// it answers, the record is evicted (the sweep run with its clock past `A2A_TASK_TTL`), a new send claims `t-x`, and
/// that task is cancelled. The old re-send then ends: its answer does not overwrite the newer `canceled` record, and it
/// is answered `canceled`, as the record says. Seen failing first on f24de43d: the re-send inserted unconditionally,
/// and `tasks/get` read `completed`.
#[tokio::test]
async fn a_resend_does_not_overwrite_a_newer_cancelled_record() {
    let state = state();
    let owner = task_owner(Some(&alice()));
    let first = reserve_task(&state, "t-x", "t-x", Generation::Legacy, &owner).expect("claimed");
    let _ = first.settle(SendEnd::Answer(completed_task("t-x".into(), Bytes::from_static(b"one")))).await;
    let resend = reserve_task(&state, "t-x", "t-x", Generation::Legacy, &owner).expect("a completed task is re-sent");
    evict_stale_tasks(&state.tasks, Instant::now() + A2A_TASK_TTL + Duration::from_secs(1));
    assert!(state.tasks.pin().get("t-x").is_none(), "evicted");
    let newer = reserve_task(&state, "t-x", "t-x", Generation::Legacy, &owner).expect("a new task under the id");
    let v = handle_tasks_cancel(&state, Some(&alice()), None, &json!({ "id": "t-x" }), None).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    drop(newer);
    let settled = resend.settle(SendEnd::Answer(completed_task("t-x".into(), Bytes::from_static(b"two")))).await;
    assert!(matches!(settled, Settled::Canceled(_)), "the re-send reads the record: {settled:?}");
    let v = handle_tasks_get(&state, Some(&alice()), None, &json!({ "id": "t-x" }), None);
    assert_eq!(v["result"]["status"]["state"], "canceled", "the newer record stands: {v}");
}
