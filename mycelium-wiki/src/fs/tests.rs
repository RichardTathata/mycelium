//! `FsStore` contract tests — round-trip, manifest-authoritative reads (torn-write safety), edits,
//! attribute query, and the path-traversal guard. All on a tempdir; no cluster.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::FsStore;
use crate::model::{mint_section_id, Predicate, Section, SectionId, WikiError};
use crate::store::WikiStore;

fn store() -> (tempfile::TempDir, FsStore) {
    let dir = tempfile::tempdir().unwrap();
    let s = FsStore::open(dir.path(), "ops").unwrap();
    (dir, s)
}

fn attrs(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn sec(id: &str, heading: &str, body: &str, a: &[(&str, &str)]) -> Section {
    Section { id: Arc::from(id), heading: heading.into(), body: body.into(), attributes: attrs(a) }
}

#[test]
fn write_then_read_round_trips_in_order_with_attributes() {
    let (_d, s) = store();
    let sa = sec("s-a", "Symptoms", "gateway 503s", &[("node", "e_rl_rk")]);
    let sb = sec("s-b", "Resolution", "rolled cert", &[("node", "e_rl_rk"), ("topic", "resolution")]);
    s.write_page("incidents/cert-rotation", &[sa.clone(), sb.clone()], &attrs(&[("domain", "retail-lending")])).unwrap();

    let page = s.read("incidents/cert-rotation").unwrap().unwrap();
    assert_eq!(page.path, "incidents/cert-rotation");
    assert_eq!(page.attributes.get("domain").map(String::as_str), Some("retail-lending"));
    assert_eq!(page.sections, vec![sa, sb], "sections round-trip in manifest order");
    assert_eq!(s.read("nope").unwrap(), None, "absent page reads as None");
}

#[test]
fn read_is_manifest_authoritative_a_stray_section_is_invisible() {
    // Torn-write safety proxy: a section object present on disk but NOT in the manifest is never
    // returned — which is exactly why a reader entering via the manifest can't see a half-applied edit.
    let (_d, s) = store();
    let a = sec("s-a", "H", "b", &[]);
    s.write_page("p", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
    // Write a section object that no manifest references (an in-flight orphan — a section written
    // before its membership add commits).
    s.write_section("p", &sec("s-stray", "X", "y", &[]), None).unwrap();

    let page = s.read("p").unwrap().unwrap();
    assert_eq!(page.sections, vec![a], "only the manifest-referenced section is visible");
}

#[test]
fn editing_a_page_drops_removed_sections_from_the_read() {
    let (_d, s) = store();
    let a = sec("s-a", "A", "1", &[]);
    let b = sec("s-b", "B", "2", &[]);
    s.write_page("p", &[a.clone(), b.clone()], &BTreeMap::new()).unwrap();
    // Re-write the page WITHOUT section b (an edit that removed it).
    s.write_page("p", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
    let page = s.read("p").unwrap().unwrap();
    assert_eq!(page.sections, vec![a], "the dropped section is gone from the manifest → invisible");
}

#[test]
fn query_filters_sections_by_attribute_across_pages() {
    let (_d, s) = store();
    s.write_page("retail-lending/deps",
        &[sec("s1", "feature-data", "Central Data dependency", &[("node", "e_rl_rk"), ("topic", "coupling")])],
        &BTreeMap::new()).unwrap();
    s.write_page("retail-lending/risk",
        &[sec("s2", "sign-off gate", "Risk Lead authorises", &[("node", "risk"), ("topic", "governance")])],
        &BTreeMap::new()).unwrap();
    s.write_page("platform/compute",
        &[sec("s3", "compute", "shared platform", &[("node", "platform"), ("topic", "coupling")])],
        &BTreeMap::new()).unwrap();

    // By shared id (join key to the metrics store).
    let by_node = s.query(&Predicate::new().with("node", "e_rl_rk")).unwrap();
    assert_eq!(by_node.len(), 1);
    assert_eq!(&*by_node[0].id, "s1");
    assert_eq!(by_node[0].page, "retail-lending/deps");

    // By cross-cutting tag, across pages.
    let mut by_topic: Vec<String> = s.query(&Predicate::new().with("topic", "coupling")).unwrap()
        .into_iter().map(|r| r.id.to_string()).collect();
    by_topic.sort();
    assert_eq!(by_topic, ["s1", "s3"], "tag query spans pages");

    // Empty predicate matches all sections.
    assert_eq!(s.query(&Predicate::new()).unwrap().len(), 3);
}

#[test]
fn list_pages_returns_every_page_sorted() {
    let (_d, s) = store();
    s.write_page("b/second", &[sec("s1", "H", "x", &[])], &BTreeMap::new()).unwrap();
    s.write_page("a/first", &[sec("s2", "H", "y", &[])], &BTreeMap::new()).unwrap();
    assert_eq!(s.list_pages().unwrap(), vec!["a/first".to_string(), "b/second".to_string()]);
}

#[test]
fn page_path_traversal_is_rejected() {
    let (_d, s) = store();
    assert!(matches!(s.write_page("../escape", &[], &BTreeMap::new()), Err(WikiError::BadPath(_))));
    assert!(matches!(s.read("a/../../etc"), Err(WikiError::BadPath(_))));
    assert!(matches!(s.read("a//b"), Err(WikiError::BadPath(_))), "empty component rejected");
}

// ── compare-and-swap: the airtight concurrent-writer contract ───────────────────

#[test]
fn concurrent_curators_editing_different_sections_dont_clobber() {
    // The lost-update regression. With the old whole-page write, two curators (a transient
    // split-brain) that both read the same page and then wrote it back clobbered each other even on
    // DIFFERENT sections — the second writer's full-page snapshot reverted the first's section.
    // Section-granular CAS makes each section an independent slot, so this interleaving is lossless.
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "x0", &[]), sec("y", "Y", "y0", &[])], &BTreeMap::new()).unwrap();

    // Both curators read the SAME versioned snapshot (the pre-condition for the old clobber).
    let vp = s.read_versioned("p").unwrap().unwrap();
    let vx = vp.sections.get(&SectionId::from("x")).unwrap().0;
    let vy = vp.sections.get(&SectionId::from("y")).unwrap().0;

    // Curator A edits section x against its read version; curator B edits section y against its.
    s.write_section("p", &sec("x", "X", "x1", &[]), Some(vx)).unwrap();
    s.write_section("p", &sec("y", "Y", "y1", &[]), Some(vy)).unwrap();

    // Both edits survive — neither write clobbered the other.
    let page = s.read("p").unwrap().unwrap();
    let body = |id: &str| page.sections.iter().find(|s| &*s.id == id).map(|s| s.body.clone());
    assert_eq!(body("x").as_deref(), Some("x1"));
    assert_eq!(body("y").as_deref(), Some("y1"), "the different-section edit was NOT lost");
}

#[test]
fn same_section_stale_write_is_rejected_not_silently_lost() {
    // Two curators race the SAME section from the same base version. One commits; the other's write,
    // still carrying the stale base, must Conflict (not silently overwrite) — the signal the curator
    // uses to re-read and re-reconcile so no acknowledged edit is dropped.
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "x0", &[])], &BTreeMap::new()).unwrap();
    let base = s.read_versioned("p").unwrap().unwrap().sections.get(&SectionId::from("x")).unwrap().0;

    s.write_section("p", &sec("x", "X", "first", &[]), Some(base)).unwrap();
    let stale = s.write_section("p", &sec("x", "X", "second", &[]), Some(base));
    assert!(matches!(stale, Err(WikiError::Conflict)), "stale-based write conflicts: {stale:?}");

    // The committed value stands; the stale write did not shadow it.
    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "first");
    // …and re-reading gives a fresh version the loser can build on.
    let fresh = s.read_versioned("p").unwrap().unwrap().sections.get(&SectionId::from("x")).unwrap().0;
    assert!(fresh > base, "the committed write advanced the version");
    s.write_section("p", &sec("x", "X", "second-retried", &[]), Some(fresh)).unwrap();
    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "second-retried");
}

#[test]
fn creating_a_section_that_already_exists_conflicts() {
    // `expected = None` means "must not exist yet". A create that races a create loses cleanly.
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "x0", &[])], &BTreeMap::new()).unwrap();
    let dup = s.write_section("p", &sec("x", "X", "dupe", &[]), None);
    assert!(matches!(dup, Err(WikiError::Conflict)), "create-over-existing conflicts: {dup:?}");
    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "x0", "the existing value is untouched");
}

#[test]
fn manifest_membership_is_compare_and_swap() {
    // Adding a section to the order is a manifest CAS: a stale manifest version is rejected so two
    // concurrent membership adds serialise instead of one dropping the other's section.
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "x0", &[])], &BTreeMap::new()).unwrap();
    let vp = s.read_versioned("p").unwrap().unwrap();
    let mver = vp.manifest_version;
    let mut order = vp.order.clone();

    // Curator A splices in section y and commits the manifest.
    s.write_section("p", &sec("y", "Y", "y0", &[]), None).unwrap();
    let mut order_a = order.clone();
    order_a.push(SectionId::from("y"));
    s.update_manifest("p", &order_a, &vp.attributes, Some(mver)).unwrap();

    // Curator B, still holding the pre-add manifest version, tries to add z — Conflict.
    s.write_section("p", &sec("z", "Z", "z0", &[]), None).unwrap();
    order.push(SectionId::from("z"));
    let stale = s.update_manifest("p", &order, &vp.attributes, Some(mver));
    assert!(matches!(stale, Err(WikiError::Conflict)), "stale manifest add conflicts: {stale:?}");

    // B re-reads and re-adds z on top of A's manifest — now both y and z are members.
    let vp2 = s.read_versioned("p").unwrap().unwrap();
    let mut order2 = vp2.order.clone();
    order2.push(SectionId::from("z"));
    s.update_manifest("p", &order2, &vp2.attributes, Some(vp2.manifest_version)).unwrap();

    let ids: Vec<String> = s.read("p").unwrap().unwrap().sections.iter().map(|s| s.id.to_string()).collect();
    assert_eq!(ids, ["x", "y", "z"], "both concurrent membership adds survived");
}

#[test]
fn a_stale_write_into_a_gc_gap_is_rejected_not_shadowed() {
    // The subtle head-check branch. A slow writer holding a very old version can hard-link a version
    // number that was created then GC'd — a gap *below* the real head. That must Conflict: otherwise
    // its content would sit below the head, silently shadowed (a lost update the naive CAS would miss).
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "v0", &[])], &BTreeMap::new()).unwrap(); // section x at version 1
    let stale = s.read_versioned("p").unwrap().unwrap().sections.get(&SectionId::from("x")).unwrap().0;

    // Advance the section twice; the GC drops versions 1 and 2, leaving only the head.
    let v2 = s.write_section("p", &sec("x", "X", "a", &[]), Some(stale)).unwrap();
    let _head = s.write_section("p", &sec("x", "X", "b", &[]), Some(v2)).unwrap();

    // The slow writer, still on version 1, targets version 2 — now a GC gap below the head.
    let gap = s.write_section("p", &sec("x", "X", "shadow", &[]), Some(stale));
    assert!(matches!(gap, Err(WikiError::Conflict)), "a gap-fill below the head conflicts: {gap:?}");
    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "b", "the head is untouched, not shadowed");
}

#[test]
fn concurrent_idempotent_appends_deliver_every_edit_exactly_once() {
    // The airtightness proof, at the real contract. Many threads race the SAME section through the
    // curator's exact discipline: read_versioned → merge → CAS write_section → retry-on-conflict, with
    // an *idempotent* append (skip a line already present — the DirectReconciler rule). The store CAS is
    // **at-least-once, never-lose**: a version can be consumed by a follower and then re-applied on the
    // original writer's retry (see `exactly-once-effect.md` — the same contract the tuple space and
    // blackboard use). Exactly-once *effect* therefore comes from the append being idempotent. Assert
    // both edges: every edit present (**none lost**) and each present once (**the retries deduped**).
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
    s.write_page("p", &[sec("c", "Log", "", &[])], &BTreeMap::new()).unwrap();

    const THREADS: usize = 8;
    const LINES: usize = 25;
    std::thread::scope(|scope| {
        for t in 0..THREADS {
            let s = Arc::clone(&s);
            scope.spawn(move || {
                for l in 0..LINES {
                    let line = format!("t{t}-l{l}");
                    loop {
                        let vp = s.read_versioned("p").unwrap().unwrap();
                        let (ver, cur) = vp.sections.get(&SectionId::from("c")).cloned().unwrap();
                        if cur.body.lines().any(|x| x == line) { break; } // idempotent: already landed
                        let mut body = cur.body.clone();
                        if !body.is_empty() { body.push('\n'); }
                        body.push_str(&line);
                        match s.write_section("p", &sec("c", "Log", &body, &[]), Some(ver)) {
                            Ok(_)                    => break,      // committed
                            Err(WikiError::Conflict) => continue,   // lost the race — re-read and retry
                            Err(e)                   => panic!("unexpected store error: {e:?}"),
                        }
                    }
                }
            });
        }
    });

    let body = s.read("p").unwrap().unwrap().sections[0].body.clone();
    let mut lines: Vec<&str> = body.lines().collect();
    let total = lines.len();
    lines.sort_unstable();
    lines.dedup();
    assert_eq!(lines.len(), THREADS * LINES, "every edit landed — none lost under real thread contention");
    assert_eq!(total, THREADS * LINES, "no edit duplicated — the idempotent append deduped the at-least-once retries");
}

#[test]
fn many_threads_editing_different_sections_all_survive() {
    // The other side of contention: many writers on the SAME page but DISTINCT sections. With the old
    // whole-page write these clobbered each other; with per-section CAS slots they must not contend at
    // all — every section ends with its writer's value and the page carries all of them.
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
    const N: usize = 12;
    // Seed the page with N sections s0..sN-1.
    let seeds: Vec<Section> = (0..N).map(|i| sec(&format!("s{i}"), "H", "seed", &[])).collect();
    s.write_page("p", &seeds, &BTreeMap::new()).unwrap();

    std::thread::scope(|scope| {
        for i in 0..N {
            let s = Arc::clone(&s);
            scope.spawn(move || {
                let id = format!("s{i}");
                for r in 0..20 {
                    loop {
                        let vp = s.read_versioned("p").unwrap().unwrap();
                        let ver = vp.sections.get(&SectionId::from(id.as_str())).unwrap().0;
                        let next = sec(&id, "H", &format!("r{r}"), &[]);
                        match s.write_section("p", &next, Some(ver)) {
                            Ok(_)                    => break,
                            Err(WikiError::Conflict) => continue, // only ever conflicts with itself; bounded
                            Err(e)                   => panic!("unexpected store error: {e:?}"),
                        }
                    }
                }
            });
        }
    });

    let page = s.read("p").unwrap().unwrap();
    assert_eq!(page.sections.len(), N, "no section was dropped");
    for i in 0..N {
        let want = format!("s{i}");
        let body = page.sections.iter().find(|s| *s.id == want).map(|s| s.body.as_str());
        assert_eq!(body, Some("r19"), "section s{i} carries its final write, un-clobbered by its neighbours");
    }
}

#[test]
fn concurrent_creates_of_the_same_new_section_elect_exactly_one() {
    // Falsification probe (Run 44): the sequential create-conflict test proves the CAS *contract*;
    // this races two threads that both create the SAME brand-new section (expected = None) at once.
    // hard_link's create-exclusivity must give exactly one winner — no panic, no double-create, and
    // the survivor is one of the two written values (never a torn blend).
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
    s.write_page("p", &[sec("seed", "S", "s", &[])], &BTreeMap::new()).unwrap();

    let wins = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for who in ["A", "B"] {
            let s = Arc::clone(&s);
            let wins = Arc::clone(&wins);
            scope.spawn(move || {
                // expected = None ⇒ "this section must not exist yet"; exactly one create can win.
                match s.write_section("p", &sec("z", "Z", who, &[]), None) {
                    Ok(_) => { wins.fetch_add(1, Ordering::SeqCst); }
                    Err(WikiError::Conflict) => {} // lost the create race — correct
                    Err(e) => panic!("unexpected store error: {e:?}"),
                }
            });
        }
    });

    assert_eq!(wins.load(Ordering::SeqCst), 1, "exactly one create won the race");
    let body = s.read_versioned("p").unwrap().unwrap().sections.get(&SectionId::from("z")).map(|(_, sec)| sec.body.clone());
    assert!(matches!(body.as_deref(), Some("A") | Some("B")), "survivor is one clean value, not torn: {body:?}");
}

#[test]
fn section_ids_are_stable_opaque_and_unique() {
    let a = mint_section_id("ops", "p", 42, 7);
    assert_eq!(a, mint_section_id("ops", "p", 42, 7), "same coordinates → same id (stable)");
    assert_ne!(a, mint_section_id("ops", "p", 42, 8), "nonce differs");
    assert_ne!(a, mint_section_id("ops", "q", 42, 7), "page differs");
    assert_ne!(a, mint_section_id("dev", "p", 42, 7), "group differs");
    assert!(a.starts_with('s') && a.len() == 13, "opaque fixed-width id: {a}");
}

#[test]
fn remove_page_erases_it_and_leaves_sub_pages_standing() {
    let (_d, s) = store();
    s.write_page("gardens", &[sec("s-a", "Plots", "12 raised beds", &[("k", "v")])],
        &attrs(&[("steward", "aisha")])).unwrap();
    s.write_page("gardens/composting", &[sec("s-b", "Rota", "weekly turn", &[])], &BTreeMap::new()).unwrap();

    assert!(s.remove_page("gardens", "erasure request #7").unwrap(), "the page existed");
    assert_eq!(s.read("gardens").unwrap(), None, "erased page no longer served");
    assert!(s.read_versioned("gardens").unwrap().is_none());
    assert_eq!(s.list_pages().unwrap(), vec!["gardens/composting".to_string()],
        "the nested sub-page survives its parent's erasure");
    assert!(s.query(&Predicate::new().with("k", "v")).unwrap().is_empty(),
        "no query path serves the erased sections");
    // The bytes are gone, not just dereferenced: no object file under the page dir except sub-pages.
    let dir = _d.path().join("ops/pages/gardens");
    let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "composting")
        .collect();
    assert!(leftovers.is_empty(), "no manifest/section objects survive: {leftovers:?}");
}

#[test]
fn remove_page_is_idempotent_and_reports_absence() {
    let (_d, s) = store();
    assert!(!s.remove_page("never-written", "x").unwrap(), "removing an absent page is Ok(false)");
    s.write_page("p", &[sec("s-a", "H", "b", &[])], &BTreeMap::new()).unwrap();
    assert!(s.remove_page("p", "x").unwrap());
    assert!(!s.remove_page("p", "x").unwrap(), "a retry after success is a no-op, not an error");
    assert!(matches!(s.remove_page("../escape", "x"), Err(WikiError::BadPath(_))),
        "the path guard applies to erasure too");
}

#[test]
fn concurrent_erase_and_write_never_leave_a_torn_page() {
    // Erase-vs-write atomicity (the 360-review finding): a write_page racing a
    // remove_page must never leave a *persistent* torn state — a manifest that
    // survives the erasure pointing at deleted sections. The in-process
    // `mutate` lock serializes mutators; without it the eraser can interleave
    // between the writer's section publish and manifest publish (or delete the
    // `sec/` tree after a recreated manifest lands). A reader mid-erasure may
    // still transiently miss (manifest goes first, by design) — so the
    // tripwire asserts wholeness after each race round, not during it.
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
    for round in 0..25 {
        let writer = {
            let s = Arc::clone(&s);
            std::thread::spawn(move || {
                for i in 0..20 {
                    let body = format!("harvest round {round}.{i}");
                    s.write_page("orchard/plan", &[sec("s-a", "Plan", &body, &[])], &BTreeMap::new())
                        .unwrap();
                }
            })
        };
        let eraser = {
            let s = Arc::clone(&s);
            std::thread::spawn(move || {
                for _ in 0..20 {
                    s.remove_page("orchard/plan", "rotation").unwrap();
                }
            })
        };
        writer.join().unwrap();
        eraser.join().unwrap();
        // Whichever mutation landed last, the settled state is whole: absent,
        // or a page whose manifest resolves every section it references.
        match s.read("orchard/plan") {
            Ok(Some(p)) => assert_eq!(p.sections.len(), 1, "manifest must resolve its section"),
            Ok(None) => {}
            Err(e) => panic!("persistent torn page after round {round}: {e}"),
        }
    }
}

/// **Closure plan C6.** With an authority attached, every one of `FsStore`'s four mutations asks it
/// first; a refusal is `authority_refused`, and nothing is written or removed. The plant: the same
/// operations with the authority granting succeed, so the refusals are the authority's doing.
#[test]
fn every_mutation_asks_the_authority_and_a_refusal_writes_nothing() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Switch(AtomicBool);
    impl crate::store::WriteAuthority for Switch {
        fn authorize_write(&self) -> Result<(), String> {
            if self.0.load(Ordering::SeqCst) { Ok(()) } else { Err("revoked".into()) }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let switch = Arc::new(Switch(AtomicBool::new(true)));
    let s = FsStore::open(dir.path(), "testville").unwrap().with_authority(switch.clone() as _);
    let a = sec("s1", "H", "kept", &[]);
    s.write_page("p", std::slice::from_ref(&a), &BTreeMap::new()).expect("granted: the plant writes");
    let before = s.read("p").unwrap();

    switch.0.store(false, Ordering::SeqCst);
    let refused = |r: Result<(), WikiError>, what: &str| {
        let e = r.expect_err(what);
        assert_eq!(e.as_authority_refused(), Some("revoked"), "{what}: refused as an authority refusal: {e}");
    };
    refused(s.write_page("p", &[sec("s1", "H", "changed", &[])], &BTreeMap::new()).map(|_| ()), "write_page");
    refused(s.write_section("p", &sec("s2", "H", "new", &[]), None).map(|_| ()), "write_section");
    refused(s.update_manifest("p", &[SectionId::from("s1")], &BTreeMap::new(), None).map(|_| ()), "update_manifest");
    refused(s.remove_page("p", "erase").map(|_| ()), "remove_page");
    assert_eq!(s.read("p").unwrap(), before, "nothing was written or removed");

    switch.0.store(true, Ordering::SeqCst);
    assert!(s.remove_page("p", "erase").unwrap(), "granted again: the same removal proceeds");
}

// ── What a page read is, and what an identical rewrite records (engineering review ER30) ─────────────

#[test]
fn a_page_read_returns_each_section_at_its_newest_version_not_a_snapshot_across_sections() {
    // A pin of decision D6 (R6-01): the manifest names section ids, not versions, so a read resolves each id
    // to its newest committed object. A replacement of an existing section is visible as soon as it lands,
    // before (or without) any manifest write, and a page read can join sections from different revisions:
    // here `s-a` from the second and `s-b` from the first, under the first manifest. A revision-consistent
    // read is not built (`docs/features/wiki-substrate.md`).
    let (_d, s) = store();
    let a1 = sec("s-a", "A", "first", &[]);
    let b1 = sec("s-b", "B", "first", &[]);
    s.write_page("p", &[a1, b1.clone()], &BTreeMap::new()).unwrap();
    let vp = s.read_versioned("p").unwrap().unwrap();
    let manifest_before = vp.manifest_version;

    // The first section of a two-section rewrite lands; the second (and the manifest) do not — an
    // interrupted `write_page`, or a curator's per-section CAS between its two writes.
    let a2 = sec("s-a", "A", "second", &[]);
    s.write_section("p", &a2, Some(vp.sections["s-a"].0)).unwrap();

    let page = s.read("p").unwrap().unwrap();
    assert_eq!(page.sections, vec![a2.clone(), b1], "s-a at its newest version, s-b at its own: a mixed page");
    assert_eq!(s.read_versioned("p").unwrap().unwrap().manifest_version, manifest_before, "no manifest was written");
    let hits = s.query(&Predicate::default()).unwrap();
    assert!(hits.iter().any(|h| &*h.id == "s-a" && h.heading == "A"), "query resolves the same way");
}

#[test]
fn an_identical_rewrite_publishes_no_new_version() {
    // R6-09: `ingest` and `write_pages` promise that "an unchanged rewrite records nothing — already-applied
    // pages are no-ops", which `GitStore` kept and `FsStore` did not: every `write_page` published head+1 of
    // every object, identical or not, so a resubmitted batch moved every CAS token a curator held.
    let (_d, s) = store();
    let page = [sec("s-a", "A", "1", &[]), sec("s-b", "B", "2", &[])];
    let at = attrs(&[("k", "v")]);
    s.write_page("p", &page, &at).unwrap();
    let before = s.read_versioned("p").unwrap().unwrap();
    s.write_page("p", &page, &at).unwrap();
    let after = s.read_versioned("p").unwrap().unwrap();
    assert_eq!(after.manifest_version, before.manifest_version, "the manifest is not republished");
    let versions = |v: &crate::store::VersionedPage| v.sections.iter().map(|(k, (n, _))| (k.clone(), *n)).collect::<Vec<_>>();
    assert_eq!(versions(&after), versions(&before), "no section is republished");

    // A rewrite that changes one section publishes that section, and the manifest only if it changed.
    s.write_page("p", &[sec("s-a", "A", "changed", &[]), page[1].clone()], &at).unwrap();
    let changed = s.read_versioned("p").unwrap().unwrap();
    assert_eq!(changed.manifest_version, before.manifest_version, "same order and attributes: same manifest");
    assert_eq!(changed.sections["s-a"].0, before.sections["s-a"].0 + 1);
    assert_eq!(changed.sections["s-b"].0, before.sections["s-b"].0);
}

// ── ER41: a page and a page's section objects do not share a name ───────────────────────────────
//
// A page's sections live in `{page}/sec/`, and a page path could name `sec` as an ordinary component, so the two
// namespaces met: the walk skipped every `sec` directory (a page under one was missing from list and query), erasing
// page `a` erased every page under `a/sec/`, and rewriting page `x` garbage-collected page `x/sec`'s manifest as an
// orphan section named `manifest`. A `sec` component is now refused at write; a page written under one before (a
// "legacy" page, made here by moving a page's directory into place) is still read, listed, queried and erasable, and
// no deletion of another page touches it.

/// A page at `path` with the on-disk layout an older store wrote (it accepted `sec` as a component).
fn legacy_page(d: &tempfile::TempDir, s: &FsStore, path: &str, body: &str) {
    s.write_page("legacy-staging", &[sec("s-l", "Bulletin", body, &[("series", "bulletin")])], &BTreeMap::new())
        .unwrap();
    let pages = d.path().join("ops").join("pages");
    let to = pages.join(path);
    std::fs::create_dir_all(&to).unwrap(); // may already be another page's `sec` directory
    for e in std::fs::read_dir(pages.join("legacy-staging")).unwrap() {
        let e = e.unwrap();
        std::fs::rename(e.path(), to.join(e.file_name())).unwrap();
    }
    std::fs::remove_dir(pages.join("legacy-staging")).unwrap();
}

#[test]
fn a_sec_component_in_a_page_path_is_refused_at_write() {
    let (_d, s) = store();
    let a = sec("s-a", "H", "b", &[]);
    for page in ["regulators/sec/calendar", "sec", "x/sec"] {
        assert!(matches!(s.write_page(page, std::slice::from_ref(&a), &BTreeMap::new()), Err(WikiError::BadPath(_))),
            "write_page({page})");
        assert!(matches!(s.write_section(page, &a, None), Err(WikiError::BadPath(_))), "write_section({page})");
        assert!(matches!(s.update_manifest(page, std::slice::from_ref(&a.id), &BTreeMap::new(), None), Err(WikiError::BadPath(_))),
            "update_manifest({page})");
    }
    assert!(s.list_pages().unwrap().is_empty(), "nothing was written");
    // `secretary`, `sec.md`, `sections`: only the exact component is reserved.
    s.write_page("regulators/secretary", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
}

/// A component shaped like a stored object (`manifest.v1.json`) made its parent look like a page whose manifest is a
/// directory: the parent became unreadable.
#[test]
fn a_page_component_shaped_like_a_stored_object_is_refused() {
    let (_d, s) = store();
    let a = sec("s-a", "H", "b", &[]);
    s.write_page("a", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
    assert!(matches!(s.write_page("a/manifest.v9.json", std::slice::from_ref(&a), &BTreeMap::new()),
        Err(WikiError::BadPath(_))));
    assert!(s.read("a").unwrap().is_some(), "page a still reads");
}

#[test]
fn a_page_written_under_sec_before_the_refusal_is_listed_queried_and_read() {
    let (d, s) = store();
    s.write_page("regulators/fca/calendar", &[sec("s-f", "Bulletin", "fca", &[("series", "bulletin")])], &BTreeMap::new())
        .unwrap();
    legacy_page(&d, &s, "regulators/sec/calendar", "sec");
    let s = FsStore::open(d.path(), "ops").unwrap(); // a fresh reader
    assert_eq!(s.read("regulators/sec/calendar").unwrap().unwrap().sections[0].body, "sec");
    assert_eq!(s.list_pages().unwrap(), vec!["regulators/fca/calendar", "regulators/sec/calendar"]);
    let mut hits: Vec<String> =
        s.query(&Predicate::new().with("series", "bulletin")).unwrap().into_iter().map(|r| r.page).collect();
    hits.sort();
    assert_eq!(hits, vec!["regulators/fca/calendar", "regulators/sec/calendar"]);
}

#[test]
fn erasing_a_page_leaves_the_pages_under_its_sec_directory() {
    let (d, s) = store();
    s.write_page("regulators", &[sec("s-r", "Index", "the regulators", &[])], &BTreeMap::new()).unwrap();
    legacy_page(&d, &s, "regulators/sec/calendar", "sec bulletin");
    assert!(s.remove_page("regulators", "erasure").unwrap());
    assert_eq!(s.read("regulators").unwrap(), None);
    assert_eq!(s.read("regulators/sec/calendar").unwrap().expect("the nested page survives").sections[0].body,
        "sec bulletin");
    // The erased page's own section objects are gone.
    let sec_dir = d.path().join("ops/pages/regulators/sec");
    let files: Vec<String> = std::fs::read_dir(&sec_dir).unwrap()
        .filter_map(|e| e.ok()).filter(|e| e.file_type().unwrap().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(files.is_empty(), "the erased page's section objects remain: {files:?}");
    // And the legacy page itself is erasable by name.
    assert!(s.remove_page("regulators/sec/calendar", "erasure").unwrap());
    assert_eq!(s.read("regulators/sec/calendar").unwrap(), None);
}

#[test]
fn rewriting_a_page_keeps_the_page_named_after_its_sec_directory() {
    let (d, s) = store();
    s.write_page("x", &[sec("s-1", "One", "first", &[])], &BTreeMap::new()).unwrap();
    legacy_page(&d, &s, "x/sec", "the nested page");
    s.write_page("x", &[sec("s-2", "Two", "second", &[])], &BTreeMap::new()).unwrap(); // GC of x's sections runs
    assert_eq!(s.read("x/sec").unwrap().expect("x/sec survives x's rewrite").sections[0].body, "the nested page");
    let vp = s.read_versioned("x").unwrap().expect("x reads versioned");
    assert!(vp.sections.keys().all(|id| &**id != "manifest"), "x/sec's manifest is not one of x's sections");
}

#[test]
fn a_section_id_named_manifest_is_refused() {
    let (_d, s) = store();
    let m = sec("manifest", "H", "b", &[]);
    assert!(matches!(s.write_page("p", std::slice::from_ref(&m), &BTreeMap::new()), Err(WikiError::BadPath(_))));
    assert!(matches!(s.write_section("p", &m, None), Err(WikiError::BadPath(_))));
}

// ── found while building ER41: a section id is one path component ──────────────────────────────────────
//
// A section object is the file `{page}/sec/{id}.v{n}.json`, and the id was joined unchecked, so an id with `/` or
// `..` (a proposal's `section` is any member's to write) made the write link a file outside the page — `../manifest`
// a new version of the page's own manifest holding a section's bytes, or a path into another group's pages. The
// head check (which scans the page's own `sec/`) then rolled it back and answered `Conflict`, so nothing stayed, but a
// reader in between read the foreign file, and a proposal carrying such an id was retried at every drain.

#[test]
fn a_section_id_that_is_not_one_path_component_is_refused() {
    let (_d, s) = store();
    s.write_page("p", &[sec("s-a", "H", "b", &[])], &BTreeMap::new()).unwrap();
    for id in ["../manifest", "a/b", "..", ".", "", "a\\b"] {
        let bad = sec(id, "H", "x", &[]);
        assert!(matches!(s.write_section("p", &bad, Some(1)), Err(WikiError::BadPath(_))), "write_section({id:?})");
        assert!(matches!(s.write_page("q", std::slice::from_ref(&bad), &BTreeMap::new()), Err(WikiError::BadPath(_))),
            "write_page({id:?})");
        assert!(matches!(s.update_manifest("p", &[Arc::from(id)], &BTreeMap::new(), Some(1)), Err(WikiError::BadPath(_))),
            "update_manifest({id:?})");
    }
    assert_eq!(s.read("p").unwrap().expect("p still reads").sections.len(), 1);
}

/// A control (passes before and after): reads never left the page — an object is found by scanning the page's own
/// `sec/` for its name, so a manifest naming a path outside it reads nothing from there.
#[test]
fn a_manifest_naming_a_path_outside_the_page_reads_nothing_from_there() {
    let dir = tempfile::tempdir().unwrap();
    let other = FsStore::open(dir.path(), "other").unwrap();
    other.write_page("q", &[sec("s1", "Private", "the other group's text", &[("k", "v")])], &BTreeMap::new()).unwrap();
    let s = FsStore::open(dir.path(), "ops").unwrap();
    s.write_page("p", &[sec("s-a", "H", "b", &[])], &BTreeMap::new()).unwrap();
    // A manifest an older store would have accepted (through `update_manifest`), written in place.
    let m = serde_json::json!({ "order": ["s-a", "../../../../other/pages/q/sec/s1"], "attributes": {} });
    std::fs::write(dir.path().join("ops/pages/p/manifest.v2.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    let page = s.read("p").unwrap().unwrap();
    assert!(page.sections.iter().all(|x| x.body != "the other group's text"), "read: {page:?}");
    assert!(s.query(&Predicate::new().with("k", "v")).unwrap().is_empty(), "query");
}

/// ER41 review round 1: on a case-insensitive filesystem (APFS, NTFS by default) `x/SEC/y` is the directory
/// `x/sec/y` and `x/Sec`'s manifest lands in `x/sec/`, so the reserved names are refused in any case; a section
/// `Manifest` beside a nested page's `manifest` answered `Conflict` for ever.
#[test]
fn the_reserved_names_are_refused_in_any_case() {
    let (_d, s) = store();
    let a = sec("s-a", "H", "b", &[]);
    s.write_page("x", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
    for page in ["x/SEC/y", "x/Sec", "SEC", "x/Manifest.V1.JSON"] {
        assert!(matches!(s.write_page(page, std::slice::from_ref(&a), &BTreeMap::new()), Err(WikiError::BadPath(_))),
            "write_page({page})");
    }
    assert!(matches!(s.write_section("x", &sec("Manifest", "M", "m", &[]), None), Err(WikiError::BadPath(_))));
    assert_eq!(s.list_pages().unwrap(), vec!["x"]);
}

/// Found by the ER41 review (pre-existing): on a case-insensitive filesystem — macOS's default — pages `Notes` and
/// `notes` share one directory, and writing the second replaced the first. A write whose path differs only in ASCII
/// case from a page or directory already there is refused, on every filesystem, so a corpus behaves the same on each.
#[test]
fn a_page_path_that_differs_only_in_case_from_one_in_use_is_refused() {
    let (_d, s) = store();
    s.write_page("Notes", &[sec("s-1", "One", "upper", &[])], &BTreeMap::new()).unwrap();
    s.write_page("regulators/fca", &[sec("s-r", "R", "r", &[])], &BTreeMap::new()).unwrap();
    for page in ["notes", "NOTES/x", "Regulators/sec-2"] {
        assert!(matches!(s.write_page(page, &[sec("s-2", "Two", "lower", &[])], &BTreeMap::new()), Err(WikiError::BadPath(_))),
            "write_page({page})");
    }
    assert!(matches!(s.write_section("notes", &sec("s-2", "Two", "lower", &[]), None), Err(WikiError::BadPath(_))));
    assert_eq!(s.case_refusals(), 4);
    assert_eq!(s.read("Notes").unwrap().unwrap().sections[0].body, "upper", "the first page is untouched");
    // The same spelling is an ordinary rewrite; a new sibling of another name is an ordinary write.
    s.write_page("Notes", &[sec("s-1", "One", "upper, revised", &[])], &BTreeMap::new()).unwrap();
    s.write_page("regulators/pra", &[sec("s-p", "P", "p", &[])], &BTreeMap::new()).unwrap();
    assert_eq!(s.list_pages().unwrap(), vec!["Notes", "regulators/fca", "regulators/pra"]);
}

/// ER41 review round 1: `update_manifest` checked every id in the order, so on a page whose manifest an older store
/// wrote with an id now refused, the curator's section write landed and its manifest update was refused — an orphan
/// section, and a page no edit could reach. Ids already in the manifest are its own; only new ones are checked.
#[test]
fn a_manifest_holding_an_id_an_older_store_accepted_can_still_be_updated() {
    let (d, s) = store();
    s.write_page("p", &[sec("s-a", "H", "a", &[])], &BTreeMap::new()).unwrap();
    let legacy = serde_json::json!({ "order": ["s-a", "Manifest"], "attributes": {} });
    std::fs::write(d.path().join("ops/pages/p/manifest.v2.json"), serde_json::to_vec(&legacy).unwrap()).unwrap();
    s.write_section("p", &sec("s-b", "H", "b", &[]), None).unwrap();
    let order: Vec<SectionId> = ["s-a", "Manifest", "s-b"].into_iter().map(Arc::from).collect();
    s.update_manifest("p", &order, &BTreeMap::new(), Some(2)).expect("the legacy id is the manifest's own");
    // A new id that is not one path component is still refused.
    let bad: Vec<SectionId> = ["s-a", "Manifest", "s-b", "../x"].into_iter().map(Arc::from).collect();
    assert!(matches!(s.update_manifest("p", &bad, &BTreeMap::new(), Some(3)), Err(WikiError::BadPath(_))));
}

/// ER41 review round 3: on a case-sensitive filesystem (Linux) pages `Notes` and `notes` can both exist from before
/// the case refusal, and every write to either was then refused. A component is accepted when an entry of exactly
/// that name is there; only a case variant of a *different* entry is refused. **Skipped where the filesystem folds
/// case** (macOS's default, detected at run time: the two cannot coexist there, so there is nothing to test); its
/// evidence is the Linux CI run.
#[test]
fn pages_that_differ_only_in_case_and_both_exist_stay_writable() {
    let (d, s) = store();
    let pages = d.path().join("ops").join("pages");
    std::fs::create_dir_all(pages.join("probe")).unwrap();
    if pages.join("PROBE").exists() {
        eprintln!("skipped: this filesystem folds case, so `Notes` and `notes` cannot both exist");
        return;
    }
    std::fs::remove_dir(pages.join("probe")).unwrap();
    // The pair, as a store on a case-sensitive filesystem wrote it before the refusal.
    s.write_page("Notes", &[sec("s-1", "One", "upper", &[])], &BTreeMap::new()).unwrap();
    s.write_page("staging", &[sec("s-2", "Two", "lower", &[])], &BTreeMap::new()).unwrap();
    std::fs::rename(pages.join("staging"), pages.join("notes")).unwrap();

    s.write_page("Notes", &[sec("s-1", "One", "upper, revised", &[])], &BTreeMap::new()).expect("Notes stays writable");
    s.write_page("notes", &[sec("s-2", "Two", "lower, revised", &[])], &BTreeMap::new()).expect("notes stays writable");
    assert_eq!(s.read("Notes").unwrap().unwrap().sections[0].body, "upper, revised");
    assert_eq!(s.read("notes").unwrap().unwrap().sections[0].body, "lower, revised");
    // A third spelling is a case variant of entries that are not it: still refused.
    assert!(matches!(s.write_page("NOTES", &[sec("s-3", "T", "x", &[])], &BTreeMap::new()), Err(WikiError::BadPath(_))));
}
