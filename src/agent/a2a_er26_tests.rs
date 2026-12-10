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
        match reservation.settle(answer).await {
            Settled::Canceled(task) => assert_eq!(task.status.state, "canceled"),
            other => panic!("{id}: the send must read the cancel's record, not {other:?}"),
        }
        let v = handle_tasks_get(&state, Some(&alice()), None, &json!({ "id": id }), None);
        assert_eq!(v["result"]["status"]["state"], "canceled", "{id}: {v}");
    }
    // No cancel: the send's own answer is recorded and returned.
    let reservation = reserve_task(&state, "t-c", "t-c", Generation::Legacy, &owner).expect("claimed");
    assert!(matches!(reservation.settle(Some(completed_task("t-c".into(), Bytes::from_static(b"ok")))).await, Settled::Completed(_)));
    let v = handle_tasks_cancel(&state, Some(&alice()), None, &json!({ "id": "t-c" }), None).await;
    assert_eq!(v["error"]["code"], -32002, "a completed task is not cancelled: {v}");
    // A cancelled pre-0.2 id is re-sent as a new task with a reservation of its own, which can be cancelled again.
    let again = reserve_task(&state, "t-a", "t-a", Generation::Legacy, &owner).expect("a cancelled id is re-sent");
    assert!(again.token.is_some(), "the re-send holds a reservation of its own");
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
