//! **What an authority said is kept, and nothing a member does takes it back** ([`super::standing`]): over a restart, a deletion
//! and junk; and only a key on the node's list brings anything in.

use super::*;
use crate::test_util::{alloc_port, authority_line, policy_by, removal_by};
#[cfg(feature = "compliance")]
use std::collections::HashSet;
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
    // A build that does not enforce policies refuses a list of who may sign them.
    #[cfg(feature = "compliance")]
    {
        cfg.capability_authorities = cfg.membership_authorities.clone();
    }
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

/// The records about `node`'s removal that the store of `a` holds.
fn stored(a: &GossipAgent, node: &NodeId) -> Vec<crate::StandingRecord> {
    let place = format!("sys/membership/removed/{node}/");
    crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &place).iter().filter_map(|(_, b)| crate::StandingRecord::decode(b).ok()).collect()
}

/// As a member writes it: `value`, or a delete marker, at `key` with any stamp.
fn planted(nodes: &[&GossipAgent], key: &str, value: Option<&[u8]>, stamp: u64) {
    let member = NodeId::new("127.0.0.1", 1).unwrap();
    for a in nodes {
        let u = crate::framing::make_gossip_update_stamped(&member, 5, Arc::from(key), Bytes::from(value.unwrap_or_default().to_vec()), value.is_none(), stamp);
        crate::store::apply_and_notify(&a.task_ctx.kv_state, &u);
    }
}

/// A removal dated `at`.
fn removal_at(by: u8, a: &GossipAgent, node: &NodeId, at: u64) -> crate::StandingRecord {
    let crate::Statement::Removal(mut r) = removal_by(by, fleet(a), node, vec![]).statement else { unreachable!() };
    r.issued_at_ms = at;
    crate::StandingRecord::sign(&crate::test_util::authority(by), fleet(a), crate::Statement::Removal(r)).unwrap()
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
    let back = within(10, || !stored(&a, &gone).is_empty()).await;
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
#[cfg(feature = "compliance")]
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
    let _ = a.kv().delete(removal.path());
    let _ = a.kv().set(policy.path(), b"junk".to_vec());
    let holds = a.removed_members();
    // What each round of the identity upkeep does, a minute apart.
    standing::republish(&a.task_ctx);
    let back = within(10, || a.kv().get(&removal.path()).as_deref() == Some(&removal.encode()[..]) && a.kv().get(&policy.path()).as_deref() == Some(&policy.encode()[..])).await;
    let (_, b) = started(config(alloc_port(), &dir, vec![ia], &[OPERATOR])).await;
    let learnt = within(20, || b.removed_members() == [gone.clone()]).await;
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(holds, std::slice::from_ref(&gone));
    assert!(back, "GONE: from the store, though this node has it");
    assert!(learnt, "a newcomer");
}

/// **A node that was away comes back with an old journal**: it learns of a removal made meanwhile and of what an authority's next key
/// said in the meantime, and what it puts back in the store takes nothing away from that. Here its own store is lost as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_that_was_away_learns_and_puts_nothing_old_over_the_new() {
    let dir = fresh("away");
    let (first, meanwhile): (NodeId, NodeId) = ("10.0.0.8:7000".parse().unwrap(), "10.0.0.9:7000".parse().unwrap());
    let (ia, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR, NEXT])).await;
    let mut cfg = config(alloc_port(), &dir, vec![ia], &[OPERATOR, NEXT]);
    cfg.persistence = Some(kept(&dir));
    let (ib, b) = started(cfg.clone()).await;
    let old = removal_by(OPERATOR, fleet(&a), &first, vec![]);
    a.carry_standing_record(&old.to_text()).unwrap();
    let knew = within(20, || b.removed_members().contains(&first) && b.task_ctx.identity_ledger.standing.all_on_disk_for_test()).await;
    b.shutdown().await;
    drop(b);
    let store = dir.join("data").join(ib.to_string()).join("kv");
    let emptied = ["wal.bin", "snapshot.bin"].into_iter().filter(|f| std::fs::remove_file(store.join(f)).is_ok()).count();
    let (again, other) = (removal_at(NEXT, &a, &first, 1_001), removal_by(NEXT, fleet(&a), &meanwhile, vec![]));
    for r in [&again, &other] {
        a.carry_standing_record(&r.to_text()).unwrap();
    }

    let (_, b) = started(cfg).await;
    let at_once = b.removed_members();
    let holds = |n: &GossipAgent| [&old, &again, &other].iter().all(|r| n.kv().get(&r.path()).as_deref() == Some(&r.encode()[..]));
    let learnt = within(20, || b.removed_members().contains(&meanwhile) && holds(&b)).await;
    let untouched = holds(&a);
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(knew && emptied > 0, "setup");
    assert!(at_once.contains(&first), "what its journal says");
    assert!(untouched, "GONE: a record of a node that never left");
    assert!(learnt, "of the removal made while it was away, and of the new key's");
}

/// **Nobody can keep a removal from the others by writing first, nor by deleting it with a stamp that nothing gets past.** Before it is
/// made its key is not known; afterwards a copy goes beside it, and a node that joins then learns of it from that. One copy is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_reaches_the_others_whatever_was_written_at_its_place() {
    let dir = fresh("occupied");
    let gone: NodeId = "10.0.0.9:7000".parse().unwrap();
    let (ia, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    let (_, b) = started(config(alloc_port(), &dir, vec![ia.clone()], &[OPERATOR])).await;
    let met = within(20, || a.peers().len() == 1 && b.peers().len() == 1).await;
    for key in [format!("sys/membership/removed/{gone}"), format!("sys/membership/removed/{gone}/")] {
        planted(&[&a, &b], &key, None, u64::MAX);
    }
    let removal = removal_by(OPERATOR, fleet(&a), &gone, vec![]);
    let said = a.carry_standing_record(&removal.to_text()).unwrap();
    let learnt = within(10, || b.removed_members().contains(&gone)).await;
    // Now its key is known.
    planted(&[&a, &b], &removal.path(), None, u64::MAX);
    let emptied = stored(&a, &gone).is_empty();
    let (first, second) = (standing::republish(&a.task_ctx), standing::republish(&a.task_ctx));
    let (_, c) = started(config(alloc_port(), &dir, vec![ia], &[OPERATOR])).await;
    let newcomer = within(20, || c.removed_members().contains(&gone)).await;
    // A copy that another node wrote in the same round.
    let _ = a.kv().set(format!("{}/ffffffffffffffff", removal.path()), removal.encode());
    let two = stored(&a, &gone).len();
    standing::republish(&a.task_ctx);
    let left = stored(&a, &gone);
    for n in [&a, &b, &c] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && emptied && two == 2, "setup: {met} {emptied} {two}");
    assert!(said.in_force && said.stored && learnt, "KEPT FROM THE OTHERS: {said:?}");
    assert_eq!((first, second), (1, 0), "a copy beside it, once");
    assert!(newcomer, "KEPT FROM A NEWCOMER");
    assert_eq!(left, [removal], "one copy is left");
}

/// **A removal counts within a few passes, whatever else is written, and so does a policy**: with 100, 250 and 2,000 others of each that are
/// new at every pass and sort just before it, and with junk and long values beside them.
///
/// **The limit.** At every pass the record has one chance in four at least, whichever came before: a pass checks 64 of those that wait, or
/// a quarter of the pile where that is more. So one of the two is not counted after 60 passes with a chance below 2 * (3/4)^60, 7 in 10^8.
#[test]
fn a_stream_of_new_values_holds_up_no_removal_and_no_policy() {
    let f = mycelium_core::sig::FleetId::from_bytes([3; 32]).unwrap();
    let id = *crate::test_util::authority(OPERATOR).secret().public().id();
    let gone: NodeId = "99.0.0.9:7000".parse().unwrap();
    let (removal, policy) = (removal_by(OPERATOR, f, &gone, vec![]), policy_by(OPERATOR, f, ("zzz", "zzz"), &["a"], 1_000));
    // In the right form, by the listed key as they say, and with a signature over something else. Each sorts after the one before.
    let forged = |n: u32| {
        let (mut r, mut p) = (removal.clone(), policy.clone());
        if let crate::Statement::Removal(s) = &mut r.statement {
            s.node = NodeId::new(&format!("98.{}.{}.{}", 100 + n / 22_500, 100 + n / 150 % 150, 100 + n % 150), 7000).unwrap();
        }
        if let crate::Statement::Policy(s) = &mut p.statement {
            s.namespace = format!("zzy{n:08}");
        }
        [r, p]
    };
    let (first, second) = (forged(149), forged(150));
    assert!(first[0].path() < second[0].path() && second[0].path() < removal.path() && first[1].path() < second[1].path() && second[1].path() < policy.path(), "setup");
    let long = vec![7u8; 200_000];
    for each_pass in [100u32, 250, 2_000] {
        let ctx = crate::agent::bare_task_ctx_for_tests();
        ctx.identity_ledger.standing.lists_for_test(f, &[id], &[id]);
        let put = |key: &str, value: Vec<u8>| {
            let _ = mycelium_core::ops::kv_set(&ctx, Arc::from(key), Bytes::from(value));
        };
        for r in [&removal, &policy] {
            put(&r.path(), r.encode());
        }
        let checked = || ctx.identity_ledger.standing.checked.load(Relaxed);
        let mut last: Vec<String> = Vec::new();
        let passes = (1..=60u32).find(|pass| {
            for path in std::mem::take(&mut last) {
                let _ = mycelium_core::ops::kv_delete(&ctx, path.into());
            }
            for i in 0..each_pass {
                let n = pass * each_pass + i;
                if i < 50 {
                    put(&format!("sys/membership/removed/!{i:03}"), n.to_le_bytes().to_vec());
                    put(&format!("sys/capauthz/!{i:03}/x"), n.to_le_bytes().to_vec());
                }
                for r in forged(n) {
                    put(&r.path(), r.encode());
                    last.push(r.path());
                }
            }
            put("sys/membership/removed/!long", [&pass.to_le_bytes()[..], &long].concat());
            let before = checked();
            standing::ingest(&ctx);
            assert!(checked() - before >= 2 * u64::from((each_pass / 4).max(64)), "FEWER than a quarter of each pile in one pass");
            // Policies are read only in a build that enforces them.
            #[cfg(feature = "compliance")]
            let policy_counts = standing::policy(&ctx, "zzz", "zzz") == standing::Policy::Roles(vec!["a".into()]);
            #[cfg(not(feature = "compliance"))]
            let policy_counts = true;
            ctx.removed.is_node_removed(&gone) && policy_counts
        });
        assert!(passes.is_some(), "HELD UP: after 60 passes with {each_pass} others of each new at every one");
    }
}

/// **Copies that a member wrote at the last stamp there is are cleared once, and stay away.**
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copies_at_the_last_stamp_are_cleared_once() {
    let dir = fresh("copies");
    let gone: NodeId = "10.0.0.9:7000".parse().unwrap();
    let (_, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    let removal = removal_by(OPERATOR, fleet(&a), &gone, vec![]);
    a.carry_standing_record(&removal.to_text()).unwrap();
    for i in 0..50 {
        planted(&[&a], &format!("{}/{i:05}", removal.path()), Some(&removal.encode()), u64::MAX);
    }
    let there = stored(&a, &gone).len();
    standing::republish(&a.task_ctx);
    let left = stored(&a, &gone).len();
    // He writes one again.
    planted(&[&a], &format!("{}/00007", removal.path()), Some(&removal.encode()), u64::MAX);
    let again = stored(&a, &gone).len();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((there, left, again), (51, 1, 1), "(copies planted, left after a round, after he writes one again)");
}

/// **What one key signed does not hang on another's.** The old key's holder dates a removal far ahead: refused from the store as at the
/// door, by name. He dates one later than the new key's: each is kept for itself, and when the old key goes off the list the new one's
/// still stands over a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_keys_removal_is_kept_for_itself() {
    let dir = fresh("each");
    let (gone, ahead): (NodeId, NodeId) = ("10.0.0.9:7000".parse().unwrap(), "10.0.0.8:7000".parse().unwrap());
    let port = alloc_port();
    let cfg = |list: &[u8]| {
        let mut cfg = config(port, &dir, vec![], list);
        cfg.persistence = Some(kept(&dir));
        cfg
    };
    let now = mycelium_core::sim_seam::wall_now_ms();
    let (_, a) = started(cfg(&[OPERATOR, NEXT])).await;
    let (early, later, new) = (removal_at(OPERATOR, &a, &ahead, now + 86_400_000), removal_at(OPERATOR, &a, &gone, now), removal_at(NEXT, &a, &gone, 2_000));
    for r in [&early, &later] {
        let _ = a.kv().set(r.path(), r.encode());
    }
    let counted = within(10, || a.removed_members() == [gone.clone()]).await;
    let said = a.carry_standing_record(&new.to_text()).unwrap();
    let older = a.carry_standing_record(&removal_at(NEXT, &a, &gone, 1_999).to_text()).unwrap();
    let ledger = Arc::clone(&a.task_ctx.identity_ledger);
    let on_disk = within(10, || ledger.standing.all_on_disk_for_test()).await;
    let only = a.removed_members();
    a.shutdown().await;
    let (_, a) = started(cfg(&[NEXT])).await;
    let after = a.removed_members();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(counted && on_disk, "setup: {counted} {on_disk}");
    assert_eq!(only, std::slice::from_ref(&gone), "TAKEN: one dated ahead, from the store");
    assert!(said.in_force, "its own key's latest");
    assert!(!older.in_force, "an earlier one of the same key, and it says so");
    assert_eq!(after, [gone], "BACK: the new key's removal went with the old key");
}

/// **When an authority's key goes off the list, a capability it had closed stays closed** at a node that had counted that, over a restart,
/// until a listed key has spoken: not opened in the gap, and not by what a member writes. One that the old key had opened, and one
/// that only junk speaks of, are open. A node without that journal knows nothing of it, and there it is open.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_policy_by_a_key_that_is_off_the_list_keeps_its_capability_closed() {
    use standing::Policy;
    let dir = fresh("lapsed");
    let port = alloc_port();
    let cfg = |list: &[u8]| {
        let mut cfg = config(port, &dir, vec![], list);
        cfg.persistence = Some(kept(&dir));
        cfg
    };
    let (ia, a) = started(cfg(&[OPERATOR])).await;
    for (name, roles, at) in [("closed", &["cook"][..], 1_000), ("opened", &["cook"][..], 1_000), ("opened", &[][..], 1_001)] {
        a.carry_standing_record(&policy_by(OPERATOR, fleet(&a), ("grid", name), roles, at).to_text()).unwrap();
    }
    let ledger = Arc::clone(&a.task_ctx.identity_ledger);
    let on_disk = within(10, || ledger.standing.all_on_disk_for_test()).await;
    a.shutdown().await;

    let of = |n: &GossipAgent, name: &str| standing::policy(&n.task_ctx, "grid", name);
    let (_, a) = started(cfg(&[NEXT])).await;
    let _ = a.kv().set("sys/capauthz/grid/junk/x", b"junk".to_vec());
    let _ = a.kv().set("sys/capauthz/grid/closed/x", b"junk".to_vec());
    let junk = within(10, || of(&a, "junk") == Policy::Ignored).await;
    let gap = (of(&a, "closed"), of(&a, "opened"));
    let (_, b) = started(config(alloc_port(), &dir, vec![ia], &[NEXT])).await;
    let met = within(20, || of(&b, "junk") == Policy::Ignored).await;
    let elsewhere = of(&b, "closed");
    let again = policy_by(NEXT, fleet(&a), ("grid", "closed"), &["driver"], 1_002);
    a.carry_standing_record(&again.to_text()).unwrap();
    let said = of(&a, "closed");
    let everywhere = within(20, || of(&b, "closed") == Policy::Roles(vec!["driver".into()])).await;
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(on_disk && met, "setup: {on_disk} {met}");
    assert!(junk, "CLOSED, or not counted: by junk alone");
    assert_eq!(gap, (Policy::Closed, Policy::Ignored), "(what the old key had closed, what it had opened): the old records are still in the store");
    assert_eq!(elsewhere, Policy::Ignored, "a node that never counted it");
    assert_eq!(said, Policy::Roles(vec!["driver".into()]), "once the next key has spoken");
    assert!(everywhere);
}

/// **A member that deletes a policy and writes junk in its place gains what a deletion gains, and no more.** He does both again and again,
/// at every copy he sees. At the node that knows the policy it holds all the time. A newcomer is open for as long as he catches every
/// copy before it is read there; when he stops, the next round closes it.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_policy_deleted_and_replaced_by_junk_comes_back_with_the_next_round() {
    use standing::Policy;
    let dir = fresh("pair");
    let (ia, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    let policy = policy_by(OPERATOR, fleet(&a), ("grid", "forecast"), &["cook"], 1_000);
    a.carry_standing_record(&policy.to_text()).unwrap();
    let stands = Policy::Roles(vec!["cook".into()]);
    let of = |n: &GossipAgent| standing::policy(&n.task_ctx, "grid", "forecast");
    let strike = |nodes: &[&GossipAgent]| {
        for n in nodes {
            for (path, bytes) in crate::store::scan_kv_prefix(&n.task_ctx.kv_state, "sys/capauthz/grid/forecast/") {
                if bytes.len() > 10 {
                    planted(nodes, &path, None, u64::MAX);
                }
            }
        }
        planted(nodes, "sys/capauthz/grid/forecast/x", Some(b"junk"), crate::hlc::pack(mycelium_core::sim_seam::wall_now_ms(), 0));
    };
    strike(&[&a]);
    let (_, b) = started(config(alloc_port(), &dir, vec![ia], &[OPERATOR])).await;
    let junk_there = within(20, || of(&b) == Policy::Ignored).await;
    let (mut held, mut rounds, mut learnt) = (true, 0, false);
    while rounds < 20 && !learnt {
        rounds += 1;
        standing::republish(&a.task_ctx);
        for _ in 0..100 {
            strike(&[&a, &b]);
            held &= of(&a) == stands;
            learnt |= of(&b) == stands;
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    }
    println!("under his hand: the newcomer learnt it: {learnt}, after {rounds} rounds (a minute apart in life)");
    standing::republish(&a.task_ctx);
    let after = within(20, || of(&b) == stands).await;
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(junk_there, "setup: the newcomer is open, and counts the junk");
    assert!(held, "OPENED: at the node that knows it");
    assert!(after, "STILL OPEN: a round after he stopped");
}

/// **A node that lost its journal** has a policy again from its own store, before it takes a connection; one that lost both has it from the
/// first member it reaches, and is open until then.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_without_its_journal_has_the_policy_from_a_copy() {
    use standing::Policy;
    let dir = fresh("no-journal");
    let (ia, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    let mut cfg = config(alloc_port(), &dir, vec![ia], &[OPERATOR]);
    cfg.persistence = Some(kept(&dir));
    let (ib, b) = started(cfg.clone()).await;
    a.carry_standing_record(&policy_by(OPERATOR, fleet(&a), ("grid", "forecast"), &["cook"], 1_000).to_text()).unwrap();
    let stands = Policy::Roles(vec!["cook".into()]);
    let of = |n: &GossipAgent| standing::policy(&n.task_ctx, "grid", "forecast");
    let knew = within(20, || of(&b) == stands && b.task_ctx.identity_ledger.standing.all_on_disk_for_test()).await;
    b.shutdown().await;
    drop(b);
    let (journal, store) = (dir.join("data/identity/revocations.journal"), dir.join("data").join(ib.to_string()).join("kv"));
    let lost = std::fs::remove_file(&journal).is_ok();
    // What it has when its start returns, with no member to ask.
    let mut alone = cfg.clone();
    alone.bootstrap_peers = vec![];
    a.shutdown().await;
    let (_, b) = started(alone.clone()).await;
    let from_its_store = of(&b);
    b.shutdown().await;
    drop(b);

    let both = std::fs::remove_file(&journal).is_ok() && ["wal.bin", "snapshot.bin"].into_iter().filter(|f| std::fs::remove_file(store.join(f)).is_ok()).count() > 0;
    let (ic, c) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    c.carry_standing_record(&policy_by(OPERATOR, fleet(&c), ("grid", "forecast"), &["cook"], 1_000).to_text()).unwrap();
    cfg.bootstrap_peers = vec![ic];
    let began = std::time::Instant::now();
    let (_, b) = started(cfg).await;
    let at_once = of(&b);
    let again = within(20, || of(&b) == stands).await;
    println!("without journal and store: at the start {at_once:?}, in force after {:?}", began.elapsed());
    b.shutdown().await;
    c.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(knew && lost && both, "setup: {knew} {lost} {both}");
    assert_eq!(from_its_store, stands, "OPEN at its start, with the record in its own store");
    assert!(again, "never from a member");
}

/// **Nodes that list different keys do not write over each other**, and a store that is full says so instead of keeping it quiet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_lists_do_not_fight_and_a_full_store_says_so() {
    let dir = fresh("two-lists");
    let gone: NodeId = "10.0.0.9:7000".parse().unwrap();
    let (ia, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR])).await;
    let (_, b) = started(config(alloc_port(), &dir, vec![ia], &[NEXT])).await;
    let met = within(20, || a.peers().len() == 1 && b.peers().len() == 1).await;
    a.carry_standing_record(&removal_by(OPERATOR, fleet(&a), &gone, vec![]).to_text()).unwrap();
    b.carry_standing_record(&removal_by(NEXT, fleet(&a), &gone, vec![]).to_text()).unwrap();
    let both = within(20, || stored(&a, &gone).len() == 2 && stored(&b, &gone).len() == 2).await;
    let rounds: Vec<usize> = (0..3).flat_map(|_| [standing::republish(&a.task_ctx), standing::republish(&b.task_ctx)]).collect();
    let mut cfg = config(alloc_port(), &dir, vec![], &[OPERATOR]);
    cfg.max_store_entries = 300;
    let (_, full) = started(cfg).await;
    for i in 0..600 {
        planted(&[&full], &format!("junk/{i}"), Some(b"x"), crate::hlc::pack(mycelium_core::sim_seam::wall_now_ms(), 0));
    }
    let said = full.carry_standing_record(&removal_by(OPERATOR, fleet(&full), &gone, vec![]).to_text()).unwrap();
    for n in [&a, &b, &full] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && both, "setup: {met} {both}");
    assert_eq!(rounds, [0; 6], "OVER AND OVER: written back though each has its own");
    assert!(said.in_force && !said.stored, "QUIET: {said:?}");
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
        let _ = a.kv().set(forged.path(), forged.encode());
        if i == 200 {
            let _ = a.kv().set(genuine.path(), genuine.encode());
        }
    }
    for i in 0..40u16 {
        let _ = a.kv().set(format!("sys/membership/removed/10.2.0.1:{}/{i}", 1_000 + i), genuine.encode());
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
#[cfg(feature = "compliance")]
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
    assert!(a.removed_members().is_empty() && stored(&a, &gone).is_empty());
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **An authority's key is replaced without a gap**: nodes list both, the next one signs again, and the old one goes. Each thing said is
/// then there under either key, and a policy's later one is in force.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_second_authority_may_say_the_same_again() {
    let dir = fresh("again");
    let (_, a) = started(config(alloc_port(), &dir, vec![], &[OPERATOR, NEXT])).await;
    let (gone, cap): (NodeId, _) = ("10.0.0.9:7000".parse().unwrap(), ("grid", "forecast"));
    for r in [removal_by(OPERATOR, fleet(&a), &gone, vec![]), policy_by(OPERATOR, fleet(&a), cap, &["a"], 1_000), removal_at(NEXT, &a, &gone, 1_001), policy_by(NEXT, fleet(&a), cap, &["a"], 1_001)] {
        a.carry_standing_record(&r.to_text()).expect("said, and said again");
    }
    let by = stored(&a, &gone).iter().map(|r| format!("pair:{}", r.signer().unwrap())).collect::<HashSet<_>>();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(by, HashSet::from([authority_line(OPERATOR), authority_line(NEXT)]), "GAP: the removal falls with the old key");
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
