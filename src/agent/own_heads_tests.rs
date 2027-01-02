use super::*;
use crate::config::{PersistenceConfig, TlsConfig};
use crate::knowledge::heads::{HeadCheckpoints, HeadVerdict, MemoryCheckpointStore, SignedHead};
use crate::knowledge::issuer::TrustedExternalIssuers;
use crate::knowledge::{IssuerId, RecordId};
use crate::{GossipAgent, GossipConfig};
use std::time::Duration;

fn head(node: &NodeId, stream: &str, seq: u64, prev: Option<&Head>) -> Head {
    let issuer = IssuerId::for_node(node);
    Head { stream: stream.into(), record: RecordId { issuer: issuer.clone(), digest: [seq as u8; 32] }, issuer, seq, prev: prev.map(Head::digest) }
}

fn agent(port: u16, dir: &Path, on_disk: bool) -> GossipAgent {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let mut tls = TlsConfig::default();
    tls.auto_cert_dir = dir.join("tls");
    cfg.tls = Some(tls);
    cfg.persistence = on_disk.then(|| PersistenceConfig::new(dir.join("data")));
    GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg)
}

fn fresh(name: &str, port: u16) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-own-heads-{name}-{port}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// What `a` gives, as a reader takes it that knows `a`'s present key alone.
fn read(a: &GossipAgent, heads: &[SignedHead]) -> Vec<HeadVerdict> {
    let mut keys = a.knowledge_member_keys();
    let present = a.identity_public_key().unwrap();
    keys.get_mut(a.node_id()).unwrap().retained = vec![present];
    let mut reader = HeadCheckpoints::open(MemoryCheckpointStore::new()).unwrap();
    heads.iter().map(|h| reader.offer(h, &[], a.fleet_id(), &keys, &TrustedExternalIssuers::new())).collect()
}

/// **A node gives its heads under the key it has now**, after a rotation and after a start, and only heads it made: one that lies in the
/// shared store in its name, signed with the key it had, is not among them.
#[tokio::test]
async fn a_node_signs_the_heads_it_holds_again_after_a_rotation_and_a_start() {
    let port = crate::test_util::alloc_port();
    let dir = fresh("again", port);
    let a = agent(port, &dir, true);
    a.start().await.unwrap();
    let me = a.node_id().clone();
    let first = head(&me, "s", 1, None);
    let second = head(&me, "s", 2, Some(&first));
    a.sign_knowledge_head(first).await.unwrap();
    let under_the_old = a.sign_knowledge_head(second.clone()).await.unwrap();
    let other = a.sign_knowledge_head(head(&me, "t/u", 7, None)).await.unwrap();
    // Made with the key before it is replaced, and put where a head would lie.
    let old = sig_key(&a);
    let planted = SignedHead::sign(head(&me, "s", 3, Some(&second)), &old, a.fleet_id()).unwrap();
    let _ = a.kv().set(planted.head.kv_key(), serde_json::to_vec(&planted).unwrap());

    a.rotate_identity(Duration::from_millis(50)).await.unwrap();
    let old_copy = read(&a, std::slice::from_ref(&under_the_old));
    let after_rotation = a.own_knowledge_heads().await.unwrap();
    let rotated = read(&a, &after_rotation);
    a.shutdown_with_timeout(Duration::from_secs(5)).await;
    drop(a);

    let a = agent(port, &dir, true);
    a.start().await.unwrap();
    let after_start = a.own_knowledge_heads().await.unwrap();
    let started = read(&a, &after_start);
    let goes_on = a.sign_knowledge_head(head(&me, "s", 3, Some(&second))).await.map(|h| h.head.seq);
    a.shutdown_with_timeout(Duration::from_secs(5)).await;
    let _ = std::fs::remove_dir_all(&dir);

    assert!(matches!(old_copy[..], [HeadVerdict::Unverifiable(_)]), "the premise: the reader knows the new key only: {old_copy:?}");
    let heads = [second, other.head];
    for (what, given, verdicts) in [("rotation", after_rotation, rotated), ("start", after_start, started)] {
        assert_eq!(given.iter().map(|h| h.head.clone()).collect::<Vec<_>>(), heads, "{what}");
        assert!(verdicts.iter().all(|v| matches!(v, HeadVerdict::Advanced { .. })), "{what}: {verdicts:?}");
    }
    assert_eq!(goes_on, Ok(3));
}

fn sig_key(a: &GossipAgent) -> mycelium_core::sig::SecretKey {
    mycelium_core::sig::SecretKey::ed25519(&a.task_ctx.tls.get().unwrap().signing_key())
}

/// **A node makes no fork of its own stream**, also after a restart. Without `[persistence]` a restart forgets.
#[tokio::test]
async fn a_head_that_does_not_continue_the_last_one_is_not_signed() {
    for on_disk in [true, false] {
        let port = crate::test_util::alloc_port();
        let dir = fresh("fork", port);
        let a = agent(port, &dir, on_disk);
        a.start().await.unwrap();
        let me = a.node_id().clone();
        let (first, elsewhere) = (head(&me, "s", 5, None), head(&me, "s", 4, None));
        a.sign_knowledge_head(first.clone()).await.unwrap();
        a.sign_knowledge_head(first.clone()).await.expect("the same one again");
        let mut foreign = head(&me, "s", 6, Some(&first));
        foreign.record.issuer = IssuerId::new("someone").unwrap();
        let another = Head { issuer: IssuerId::for_node(&NodeId::new("127.0.0.1", 1).unwrap()), ..first.clone() };
        let bad = [
            head(&me, "s", 5, Some(&elsewhere)),
            elsewhere.clone(),
            head(&me, "s", 6, None),
            head(&me, "s", 6, Some(&elsewhere)),
        ];
        let mut refused = Vec::new();
        for h in bad.clone() { refused.push(a.sign_knowledge_head(h).await.err()); }
        let (mismatched, not_mine) = (a.sign_knowledge_head(foreign).await.err(), a.sign_knowledge_head(another).await.err());
        a.shutdown_with_timeout(Duration::from_secs(5)).await;
        drop(a);
        let a = agent(port, &dir, on_disk);
        a.start().await.unwrap();
        let after = a.sign_knowledge_head(bad[1].clone()).await.err();
        a.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refused.iter().all(|r| *r == Some(SignAsMemberError::NotContinued { held: 5 })), "{refused:?}");
        assert_eq!(mismatched, Some(SignAsMemberError::MismatchedRecord));
        assert!(matches!(not_mine, Some(SignAsMemberError::NotThisMember { .. })), "{not_mine:?}");
        assert_eq!(after, on_disk.then_some(SignAsMemberError::NotContinued { held: 5 }), "on disk: {on_disk}");
    }
}

/// An own-heads journal that does not read refuses to sign: signing on from fewer heads than were signed would make a fork. One that is long
/// is cut down to each stream's newest.
#[tokio::test]
async fn the_journal_refuses_what_it_cannot_read_and_does_not_grow_for_ever() {
    let port = crate::test_util::alloc_port();
    let dir = fresh("journal", port);
    let me = NodeId::new("127.0.0.1", port).unwrap();
    let file = path(&dir, &me);
    let heads = OwnHeads::default();
    let mut last = head(&me, "s", 1, None);
    heads.take(Some(file.clone()), &last).await.unwrap();
    heads.take(Some(file.clone()), &head(&me, "t", 1, None)).await.unwrap();
    for seq in 2..=(SPARE as u64 + 2) {
        last = head(&me, "s", seq, Some(&last));
        heads.take(Some(file.clone()), &last).await.unwrap();
    }
    let long = read_journal(&file).unwrap().len();
    drop(heads);
    let heads = opened(&file).await;
    let (kept, short) = (heads.all(Some(file.clone())).await.unwrap(), read_journal(&file).unwrap().len());
    drop(heads);
    {
        let journal = reopen(&file).await;
        journal.append(b"no head".to_vec()).await.unwrap();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let refused = loop {
        match OwnHeads::default().all(Some(file.clone())).await {
            Err(SignAsMemberError::NotKept(e)) if e.contains("entry 2") => break e,
            // The last owner's lock may still be going.
            Err(e) => assert!(std::time::Instant::now() < deadline, "{e}"),
            Ok(heads) => panic!("read as {heads:?}"),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((long, short), (SPARE + 3, 2));
    assert_eq!(kept, [last, head(&me, "t", 1, None)]);
    assert!(refused.contains("own-heads.journal"), "{refused}");
}

/// The journal at `file`, once its last owner has let it go.
async fn reopen(file: &Path) -> Arc<Journal> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match Journal::open(file, STREAM) {
            Ok(journal) => return journal,
            Err(e) => assert!(std::time::Instant::now() < deadline, "{e}"),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn opened(file: &Path) -> OwnHeads {
    drop(reopen(file).await);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let heads = OwnHeads::default();
        match heads.all(Some(file.to_path_buf())).await {
            Ok(_) => return heads,
            Err(e) => assert!(std::time::Instant::now() < deadline, "{e}"),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// **A changed bit loses no head quietly.** In each part of the second of three entries' frame, above all its length, and in the last one's
/// length: the node signs nothing, and says which file. Read as a torn tail, it would have signed another head 2.
#[tokio::test]
async fn a_changed_byte_in_the_journal_refuses_to_sign() {
    let port = crate::test_util::alloc_port();
    let dir = fresh("damage", port);
    let me = NodeId::new("127.0.0.1", port).unwrap();
    let file = path(&dir, &me);
    let first = head(&me, "s", 1, None);
    let second = head(&me, "s", 2, Some(&first));
    let heads = OwnHeads::default();
    heads.take(Some(file.clone()), &first).await.unwrap();
    let one = std::fs::read(&file).unwrap().len();
    heads.take(Some(file.clone()), &second).await.unwrap();
    let two = std::fs::read(&file).unwrap().len();
    heads.take(Some(file.clone()), &head(&me, "s", 3, Some(&second))).await.unwrap();
    drop(heads);
    drop(reopen(&file).await);
    let whole = std::fs::read(&file).unwrap();
    let mut other = head(&me, "s", 2, Some(&first));
    other.record.digest = [66; 32];
    // The marker, the length (each end of it), the record's place in its group, the two checksums, the record; and the last entry's length.
    for at in [one + 2, one + 8, one + 11, one + 12, one + 17, one + 22, one + 40, two + 8, two + 11] {
        let mut hurt = whole.clone();
        hurt[at] ^= 0x40;
        std::fs::write(&file, &hurt).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let refused = loop {
            match OwnHeads::default().take(Some(file.clone()), &other).await {
                Err(SignAsMemberError::NotKept(e)) if e.contains("own-heads.journal") && !e.contains("lock") => break e,
                Err(e) => assert!(std::time::Instant::now() < deadline, "byte {at}: {e}"),
                Ok(()) => panic!("byte {at}: another head 2 was taken"),
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        assert_eq!(std::fs::read(&file).unwrap(), hurt, "byte {at}: the file is left as it is ({refused})");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A node started again over the same directory signs on, while the program still has the old agent**: `shutdown()` gives the
/// journal back. The old agent knows its heads, signs no more, and does not open the file either if it never had.
///
/// Seen failing first: the new agent was refused the journal, "owned by another handle or process".
#[tokio::test]
async fn a_shutdown_gives_the_journal_back_while_the_old_agent_is_kept() {
    let port = crate::test_util::alloc_port();
    let dir = fresh("kept", port);
    let old = agent(port, &dir, true);
    old.start().await.unwrap();
    let me = old.node_id().clone();
    let first = head(&me, "s", 1, None);
    let second = head(&me, "s", 2, Some(&first));
    old.sign_knowledge_head(first.clone()).await.unwrap();
    old.shutdown().await;

    let new = agent(port, &dir, true);
    new.start().await.unwrap();
    let goes_on = new.sign_knowledge_head(second.clone()).await.map(|h| h.head.seq);
    let refused = old.sign_knowledge_head(second).await.map(|h| h.head.seq);
    let known = old.own_knowledge_heads().await.map(|h| h.len());
    new.shutdown().await;

    let unused = OwnHeads::default();
    assert!(unused.close().await.is_none());
    let opened_late = unused.all(Some(path(&dir, &me))).await.map(|h| h.len());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(goes_on, Ok(2));
    assert!(matches!(refused, Err(SignAsMemberError::NotKept(_))), "{refused:?}");
    assert_eq!(known, Ok(1));
    assert!(matches!(opened_late, Err(SignAsMemberError::NotKept(_))), "{opened_late:?}");
}
