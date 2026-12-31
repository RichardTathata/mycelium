//! **What an authority said is kept, and nothing a member does takes it back** ([`super::standing`]): over a restart, a deletion
//! and junk; and only a key on the node's list brings anything in.

use super::*;
use crate::test_util::{alloc_port, authority_line, policy_by, removal_by};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

const OPERATOR: u8 = 11;
const NEXT: u8 = 12;

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-standing-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(port: u16, dir: &Path, bootstrap: Vec<NodeId>, authorities: &[u8]) -> GossipConfig {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = bootstrap;
    cfg.reconnect_backoff_secs = 1;
    cfg.health_check_interval_secs = 1;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.join("tls");
    cfg.tls = Some(tls);
    cfg.membership_authorities = authorities.iter().map(|a| authority_line(*a)).collect();
    cfg.capability_authorities = cfg.membership_authorities.clone();
    cfg
}

async fn started(cfg: GossipConfig) -> (NodeId, GossipAgent) {
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let a = GossipAgent::new(id.clone(), cfg);
    a.start().await.unwrap();
    (id, a)
}

async fn within(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let t = std::time::Instant::now();
    while !f() {
        if t.elapsed() > std::time::Duration::from_secs(secs) {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    true
}

fn fleet(a: &GossipAgent) -> mycelium_core::sig::FleetId {
    a.task_ctx.tls.get().unwrap().fleet()
}

fn path(node: &NodeId) -> String {
    format!("sys/membership/removed/{node}")
}

fn kept(dir: &Path) -> crate::config::PersistenceConfig {
    crate::config::PersistenceConfig::new(dir.join("data"))
}

/// **A removed member stays removed over a restart, though a member deleted the record from the store** — from the journal, before
/// the node takes its first connection. And taking the authority off the list takes the removal with it, the one way back.
///
/// Fails with the journal's entries left unread: the set of removed members then lives in memory, and comes back from the store alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_outlives_a_restart_and_its_deletion_from_the_store() {
    let dir = fresh("restart");
    let port = alloc_port();
    let gone: NodeId = "10.0.0.9:7000".parse().unwrap();
    let cfg = |authorities: &[u8]| {
        let mut cfg = config(port, &dir, vec![], authorities);
        cfg.persistence = Some(kept(&dir));
        cfg
    };
    let (id, a) = started(cfg(&[OPERATOR])).await;
    a.carry_standing_record(&removal_by(OPERATOR, fleet(&a), &gone, vec![[7; 32]]).to_text()).unwrap();
    let ledger = std::sync::Arc::clone(&a.task_ctx.identity_ledger);
    assert!(within(10, || ledger.standing.all_on_disk_for_test()).await, "setup: on disk");
    a.shutdown().await;
    // The store without it: what a member's delete marker leaves.
    let store = dir.join("data").join(id.to_string()).join("kv");
    let removed = ["wal.bin", "snapshot.bin"].into_iter().filter(|f| std::fs::remove_file(store.join(f)).is_ok()).count();
    assert!(removed > 0, "setup: the store was there to be emptied");
    let (_, a) = started(cfg(&[OPERATOR])).await;
    let (still, keys) = (a.removed_members(), a.task_ctx.removed.is_key_removed(&[7; 32]));
    let back = within(10, || a.kv().get(&path(&gone)).is_some()).await;
    a.shutdown().await;
    let (_, a) = started(cfg(&[NEXT])).await;
    let dropped = a.removed_members();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(still, [gone], "BACK: a removed member, after a restart");
    assert!(keys, "and its keys");
    assert!(back, "NOT YET: the record is in the store again for the others, from the start on");
    assert!(dropped.is_empty(), "its authority is on the list no more");
}

/// **A record deleted from the store, or overwritten there, is written again by a node that has counted it**, so that a node which
/// joins later learns of it; and meanwhile it counts where it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_record_is_written_again_and_reaches_a_newcomer() {
    let dir = fresh("deleted");
    let gone: NodeId = "10.0.0.9:7000".parse().unwrap();
    let (ia, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    let removal = removal_by(OPERATOR, fleet(&a), &gone, vec![]);
    let policy = policy_by(OPERATOR, fleet(&a), ("grid", "forecast"), &["operator"], 1_000);
    for r in [&removal, &policy] {
        a.carry_standing_record(&r.to_text()).unwrap();
    }
    let _ = a.kv().delete(path(&gone));
    let _ = a.kv().set(policy.statement.path(), b"junk".to_vec());
    let holds = a.removed_members();
    // What each round of the identity upkeep does, a minute apart.
    standing::republish(&a.task_ctx);
    let back = within(10, || a.kv().get(&path(&gone)).as_deref() == Some(&removal.encode()[..]) && a.kv().get(&policy.statement.path()).as_deref() == Some(&policy.encode()[..])).await;
    let (_, b) = started(config(alloc_port(), &dir, vec![ia], &[OPERATOR])).await;
    let learnt = within(20, || b.removed_members() == [gone.clone()]).await;
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(holds, std::slice::from_ref(&gone));
    assert!(back, "GONE: from the store, though this node has it");
    assert!(learnt, "a newcomer");
}

/// **A node that was away comes back with an old journal**: it learns of a removal made meanwhile, and what it puts back in the store
/// does not come over what an authority's next key said in the meantime. Here its own store is lost as well.
///
/// Fails with the old record put back under a new stamp: every store then holds the old key's removal, until another node's next round.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_that_was_away_learns_and_puts_nothing_old_over_the_new() {
    let dir = fresh("away");
    let (first, meanwhile): (NodeId, NodeId) = ("10.0.0.8:7000".parse().unwrap(), "10.0.0.9:7000".parse().unwrap());
    let (ia, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR, NEXT])).await;
    let mut cfg = config(alloc_port(), &dir, vec![ia], &[OPERATOR, NEXT]);
    cfg.persistence = Some(kept(&dir));
    let (ib, b) = started(cfg.clone()).await;
    a.carry_standing_record(&removal_by(OPERATOR, fleet(&a), &first, vec![]).to_text()).unwrap();
    let knew = within(20, || b.removed_members().contains(&first) && b.task_ctx.identity_ledger.standing.all_on_disk_for_test()).await;
    b.shutdown().await;
    drop(b);
    let store = dir.join("data").join(ib.to_string()).join("kv");
    let emptied = ["wal.bin", "snapshot.bin"].into_iter().filter(|f| std::fs::remove_file(store.join(f)).is_ok()).count();

    let crate::Statement::Removal(mut again) = removal_by(NEXT, fleet(&a), &first, vec![]).statement else { unreachable!() };
    again.issued_at_ms += 1;
    let again = crate::StandingRecord::sign(&crate::test_util::authority(NEXT), fleet(&a), crate::Statement::Removal(again)).unwrap();
    a.carry_standing_record(&again.to_text()).unwrap();
    a.carry_standing_record(&removal_by(NEXT, fleet(&a), &meanwhile, vec![]).to_text()).unwrap();
    let entry = |n: &GossipAgent| n.task_ctx.kv_state.store.pin().get(path(&first).as_str()).map(|e| (e.timestamp, e.data.clone()));
    let before = entry(&a);

    let (_, b) = started(cfg).await;
    let at_once = b.removed_members();
    let learnt = within(20, || b.removed_members().contains(&meanwhile) && entry(&b) == before).await;
    let after = entry(&a);
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(knew && emptied > 0, "setup");
    assert_eq!(before.as_ref().and_then(|(_, d)| d.as_deref()), Some(&again.encode()[..]), "setup: the new key's stands");
    assert!(at_once.contains(&first), "what its journal says");
    assert!(after == before, "BACK: the old key's record, over the new one, at a node that never left");
    assert!(learnt, "of the removal made while it was away, and of the new key's");
}

/// **A removal takes every key of the member that this node knows, wherever it knows it from**: one it was seen to use, one behind a
/// certificate, one that a fold counted, and those the removal names. A key left out would let it come back under its old name.
#[test]
fn a_removal_takes_every_key_this_node_knows_of_the_member() {
    let ctx = crate::agent::bare_task_ctx_for_tests();
    let gone: NodeId = "10.0.0.9:7000".parse().unwrap();
    let set = |k: u8| std::collections::HashSet::from([[k; 32]]);
    ctx.peer_keys.pin().insert(gone.clone(), std::iter::once([1; 32]).collect());
    ctx.peer_anchor_keys.pin().insert(gone.clone(), set(2));
    ctx.key_standing.set(&gone, mycelium_core::removal::NodeStanding { anchored: Some(set(3)), ended: Default::default() });
    standing::remove_member(&ctx, &gone, &[[4; 32]], "sold");
    let left: Vec<u8> = (1..=4).filter(|k| !ctx.removed.is_key_removed(&[*k; 32])).collect();
    assert!(ctx.removed.nodes() == [gone] && left.is_empty(), "LEFT: keys {left:?}");
}

/// **Junk hides no removal, and each value is checked once.** Records in the right form that no listed key signed, for hundreds of
/// names, one genuine among them, and forty copies of that under names that are not its own: a copy costs no signature at all, or
/// each would be checked at every pass, for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn junk_hides_no_removal_and_is_checked_once() {
    let dir = fresh("junk");
    let (_, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    let gone: NodeId = "10.0.0.9:7000".parse().unwrap();
    let genuine = removal_by(OPERATOR, fleet(&a), &gone, vec![]);
    let junk = removal_by(OPERATOR, fleet(&a), &"10.0.0.8:7000".parse().unwrap(), vec![]);
    for i in 0..400u32 {
        let mut forged = junk.clone();
        if let crate::Statement::Removal(r) = &mut forged.statement {
            r.node = NodeId::new("10.1.0.1", 1_000 + i as u16).unwrap();
        }
        let _ = a.kv().set(forged.statement.path(), forged.encode());
        if i == 200 {
            let _ = a.kv().set(path(&gone), genuine.encode());
        }
    }
    for i in 0..40u16 {
        let _ = a.kv().set(path(&NodeId::new("10.2.0.1", 1_000 + i).unwrap()), genuine.encode());
    }
    let counted = within(30, || a.removed_members() == [gone.clone()]).await;
    let checked = || a.task_ctx.identity_ledger.standing.checked.load(Relaxed);
    let all = within(30, || checked() >= 401).await;
    // Something new under the prefix makes the node read it all again.
    let _ = a.kv().set("sys/membership/removed/x", b"x".to_vec());
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let after = checked();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(counted, "HIDDEN: a genuine removal behind the junk");
    assert!(all, "every one is looked at");
    assert_eq!(after, 401, "TWICE, or a copy in another's place");
}

/// **What a node refuses to take in, it says by name**, and nothing of it reaches the store: another fleet's, one by a key it does
/// not list, an earlier policy than the one in force, one dated ahead, a 2.x file, and a file whose text was changed.
#[tokio::test]
async fn what_is_refused_at_the_door_is_named() {
    let dir = fresh("named");
    let (_, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    let other = mycelium_core::sig::FleetId::from_bytes([9; 32]).unwrap();
    let gone: NodeId = "10.0.0.9:7000".parse().unwrap();
    let cap = ("grid", "forecast");
    let now = mycelium_core::sim_seam::wall_now_ms();
    a.carry_standing_record(&policy_by(OPERATOR, fleet(&a), cap, &["operator"], 2_000).to_text()).unwrap();
    let genuine = removal_by(OPERATOR, fleet(&a), &gone, vec![]).to_text();
    for (what, text, says) in [
        ("another fleet's", removal_by(OPERATOR, other, &gone, vec![]).to_text(), "made for fleet"),
        ("an unlisted key's", removal_by(NEXT, fleet(&a), &gone, vec![]).to_text(), "does not list as an authority"),
        ("an earlier policy", policy_by(OPERATOR, fleet(&a), cap, &[], 1_999).to_text(), "a policy made later"),
        ("dated ahead", policy_by(OPERATOR, fleet(&a), cap, &[], now + 3_600_000).to_text(), "still to come"),
        ("2.x's", "{\"removal\":{},\"signature\":[]}".to_string(), "made by Mycelium 2.x"),
        ("a changed text", genuine.replacen("10.0.0.9", "10.0.0.8", 1), "not what the signed record"),
    ] {
        let why = a.carry_standing_record(&text).expect_err(what).to_string();
        assert!(why.contains(says), "{what}: {why}");
    }
    assert!(a.removed_members().is_empty() && a.kv().get(&path(&gone)).is_none());
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **An authority's key is replaced without a gap**: nodes list both, the next one signs again, and the old one goes. A removal both
/// signed stands under either.
#[tokio::test]
async fn a_second_authority_may_say_the_same_again() {
    let dir = fresh("again");
    let (_, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR, NEXT])).await;
    let (gone, cap): (NodeId, _) = ("10.0.0.9:7000".parse().unwrap(), ("grid", "forecast"));
    a.carry_standing_record(&removal_by(OPERATOR, fleet(&a), &gone, vec![]).to_text()).unwrap();
    a.carry_standing_record(&policy_by(OPERATOR, fleet(&a), cap, &["a"], 1_000).to_text()).unwrap();
    let crate::Statement::Removal(mut again) = removal_by(NEXT, fleet(&a), &gone, vec![]).statement else { unreachable!() };
    again.issued_at_ms += 1;
    let again = crate::StandingRecord::sign(&crate::test_util::authority(NEXT), fleet(&a), crate::Statement::Removal(again)).unwrap();
    a.carry_standing_record(&again.to_text()).expect("said again");
    a.carry_standing_record(&policy_by(NEXT, fleet(&a), cap, &["a"], 1_001).to_text()).unwrap();
    let held = a.kv().get(&path(&gone)).map(|b| crate::StandingRecord::decode(&b).unwrap().signer().unwrap().to_string());
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(held.map(|k| format!("pair:{k}")), Some(authority_line(NEXT)), "GAP: the old key's removal is the one kept, and falls with the old key");
}

/// A node's own key in the list, an id twice, or a list without `[tls]`: the start is refused, and says what to do.
#[tokio::test]
async fn a_list_that_names_no_authority_refuses_the_start() {
    let dir = fresh("list");
    let pair = authority_line(OPERATOR);
    for (list, says) in [(vec!["member:10.0.0.1:7000".to_string()], "mycelium authority keygen"), (vec![pair.clone(), pair.clone()], "listed twice")] {
        let mut cfg = config(alloc_port(), &dir, vec![], &[]);
        cfg.membership_authorities = list;
        let a = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg);
        let why = a.start().await.expect_err("refused").to_string();
        assert!(why.contains(says) && why.contains("membership_authorities"), "{why}");
    }
    let mut cfg = config(alloc_port(), &dir, vec![], &[OPERATOR]);
    cfg.tls = None;
    let a = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg);
    assert!(a.start().await.expect_err("refused").to_string().contains("[tls]"));
    let _ = std::fs::remove_dir_all(&dir);
}
