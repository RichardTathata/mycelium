//! `GitStore` contract tests — the `FsStore` contract suite (`src/fs/tests.rs`) mirrored onto the
//! git-as-truth store, plus git-specific properties (history retention, scoped commits, the
//! two-instance ref-CAS race, the unborn branch). Two deliberate adaptations from the FsStore
//! suite, both consequences of **content-hash version tokens** (equality-only, unordered):
//! - "the committed write advanced the version" becomes `fresh != base` (tokens don't order);
//! - the FsStore GC-gap test has no analogue (there are no version-numbered objects to gap) — the
//!   equivalent guarantee (a two-generations-stale writer conflicts) is asserted directly.
//!
//! Contention constants are smaller than FsStore's: every committed write is a real git commit
//! (~6 subprocesses), so the same properties are proved at lower volume.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use mycelium_wiki::{GitStore, GitStoreConfig, Predicate, Section, SectionId, WikiError, WikiStore};

fn store() -> (tempfile::TempDir, GitStore) {
    let dir = tempfile::tempdir().unwrap();
    let s = GitStore::open({
        let mut store_cfg = GitStoreConfig::default();
        store_cfg.dir = dir.path().to_path_buf();
        store_cfg.subdir = "councils/testville".into();
        store_cfg.message_prefix = "wiki(testville)".into();
        store_cfg
    })
    .unwrap();
    (dir, s)
}

fn attrs(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn sec(id: &str, heading: &str, body: &str, a: &[(&str, &str)]) -> Section {
    Section { id: Arc::from(id), heading: heading.into(), body: body.into(), attributes: attrs(a) }
}

/// Test-harness git runner (read-side assertions only).
fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// ── the FsStore contract, mirrored ──────────────────────────────────────────────

#[test]
fn write_then_read_round_trips_in_order_with_attributes() {
    let (_d, s) = store();
    let sa = sec("s-a", "Symptoms", "gateway 503s", &[("node", "e_rl_rk")]);
    let sb = sec("s-b", "Resolution", "rolled cert", &[("node", "e_rl_rk"), ("topic", "resolution")]);
    s.write_page("incidents/cert-rotation", &[sa.clone(), sb.clone()], &attrs(&[("domain", "retail-lending")]))
        .unwrap();

    let page = s.read("incidents/cert-rotation").unwrap().unwrap();
    assert_eq!(page.path, "incidents/cert-rotation");
    assert_eq!(page.attributes.get("domain").map(String::as_str), Some("retail-lending"));
    assert_eq!(page.sections, vec![sa, sb], "sections round-trip in manifest order");
    assert_eq!(s.read("nope").unwrap(), None, "absent page reads as None");
}

#[test]
fn bodies_round_trip_byte_exactly() {
    // The char-exact parser: tricky bodies (trailing newlines, leading blanks, '#' lines, '---'
    // lines, empty) survive the render→commit→parse cycle unchanged.
    let (_d, s) = store();
    let bodies = ["x", "x\n", "", "\nleading blank", "# looks like a heading\n---\nnot front-matter", "a\n\nb\n\n"];
    let sections: Vec<Section> =
        bodies.iter().enumerate().map(|(i, b)| sec(&format!("s{i}"), "H", b, &[])).collect();
    s.write_page("p", &sections, &BTreeMap::new()).unwrap();
    let page = s.read("p").unwrap().unwrap();
    for (i, b) in bodies.iter().enumerate() {
        assert_eq!(&page.sections[i].body, b, "body {i} must round-trip byte-exactly");
    }
}

#[test]
fn reserved_marker_in_a_body_is_refused_not_mangled() {
    let (_d, s) = store();
    let evil = sec("s1", "H", "text\n<!-- mycelium-section {} -->\nmore", &[]);
    let r = s.write_page("p", &[evil], &BTreeMap::new());
    assert!(matches!(r, Err(WikiError::Io(_))), "a body carrying the reserved marker is refused: {r:?}");
    assert_eq!(s.read("p").unwrap(), None, "nothing was written");
}

#[test]
fn read_is_manifest_authoritative_a_stray_section_is_invisible() {
    let (_d, s) = store();
    let a = sec("s-a", "H", "b", &[]);
    s.write_page("p", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
    // An in-flight orphan: a section written before its membership add commits.
    s.write_section("p", &sec("s-stray", "X", "y", &[]), None).unwrap();

    let page = s.read("p").unwrap().unwrap();
    assert_eq!(page.sections, vec![a], "only the manifest-referenced section is visible");
    // …but read_versioned (the curator's view) does see the orphan.
    let vp = s.read_versioned("p").unwrap().unwrap();
    assert!(vp.sections.contains_key(&SectionId::from("s-stray")), "the curator sees in-flight orphans");
}

#[test]
fn editing_a_page_drops_removed_sections_from_the_read() {
    let (_d, s) = store();
    let a = sec("s-a", "A", "1", &[]);
    let b = sec("s-b", "B", "2", &[]);
    s.write_page("p", &[a.clone(), b.clone()], &BTreeMap::new()).unwrap();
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

    let by_node = s.query(&Predicate::new().with("node", "e_rl_rk")).unwrap();
    assert_eq!(by_node.len(), 1);
    assert_eq!(&*by_node[0].id, "s1");
    assert_eq!(by_node[0].page, "retail-lending/deps");

    let mut by_topic: Vec<String> =
        s.query(&Predicate::new().with("topic", "coupling")).unwrap().into_iter().map(|r| r.id.to_string()).collect();
    by_topic.sort();
    assert_eq!(by_topic, ["s1", "s3"], "tag query spans pages");
    assert_eq!(s.query(&Predicate::new()).unwrap().len(), 3, "empty predicate matches all");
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
    assert!(matches!(s.read(".git/config"), Err(WikiError::BadPath(_))), ".git component rejected");
}

// ── compare-and-swap: the airtight concurrent-writer contract ───────────────────

#[test]
fn concurrent_curators_editing_different_sections_dont_clobber() {
    // The single-file twist on the FsStore lost-update test: both sections live in ONE file, yet a
    // commit that changed x leaves y's content-hash token valid — per-section independence
    // preserved through content-addressed versions.
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "x0", &[]), sec("y", "Y", "y0", &[])], &BTreeMap::new()).unwrap();

    let vp = s.read_versioned("p").unwrap().unwrap();
    let vx = vp.sections.get(&SectionId::from("x")).unwrap().0;
    let vy = vp.sections.get(&SectionId::from("y")).unwrap().0;

    s.write_section("p", &sec("x", "X", "x1", &[]), Some(vx)).unwrap();
    s.write_section("p", &sec("y", "Y", "y1", &[]), Some(vy)).unwrap(); // vy still valid post-x-commit

    let page = s.read("p").unwrap().unwrap();
    let body = |id: &str| page.sections.iter().find(|s| &*s.id == id).map(|s| s.body.clone());
    assert_eq!(body("x").as_deref(), Some("x1"));
    assert_eq!(body("y").as_deref(), Some("y1"), "the different-section edit was NOT lost");
}

#[test]
fn same_section_stale_write_is_rejected_not_silently_lost() {
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "x0", &[])], &BTreeMap::new()).unwrap();
    let base = s.read_versioned("p").unwrap().unwrap().sections.get(&SectionId::from("x")).unwrap().0;

    s.write_section("p", &sec("x", "X", "first", &[]), Some(base)).unwrap();
    let stale = s.write_section("p", &sec("x", "X", "second", &[]), Some(base));
    assert!(matches!(stale, Err(WikiError::Conflict)), "stale-based write conflicts: {stale:?}");

    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "first");
    let fresh = s.read_versioned("p").unwrap().unwrap().sections.get(&SectionId::from("x")).unwrap().0;
    // Content-hash tokens are equality-only (unordered) — the FsStore suite's `fresh > base`
    // becomes inequality here, documented in the module docs.
    assert_ne!(fresh, base, "the committed write changed the token");
    s.write_section("p", &sec("x", "X", "second-retried", &[]), Some(fresh)).unwrap();
    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "second-retried");
}

#[test]
fn a_two_generations_stale_writer_still_conflicts() {
    // The GC-gap analogue: however far behind, a writer whose base content is no longer the
    // committed content must Conflict, never shadow.
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "v0", &[])], &BTreeMap::new()).unwrap();
    let stale = s.read_versioned("p").unwrap().unwrap().sections.get(&SectionId::from("x")).unwrap().0;
    let v2 = s.write_section("p", &sec("x", "X", "a", &[]), Some(stale)).unwrap();
    let _v3 = s.write_section("p", &sec("x", "X", "b", &[]), Some(v2)).unwrap();
    let gap = s.write_section("p", &sec("x", "X", "shadow", &[]), Some(stale));
    assert!(matches!(gap, Err(WikiError::Conflict)), "a two-generations-stale write conflicts: {gap:?}");
    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "b", "the head is untouched");
}

#[test]
fn creating_a_section_that_already_exists_conflicts() {
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "x0", &[])], &BTreeMap::new()).unwrap();
    let dup = s.write_section("p", &sec("x", "X", "dupe", &[]), None);
    assert!(matches!(dup, Err(WikiError::Conflict)), "create-over-existing conflicts: {dup:?}");
    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "x0");
}

#[test]
fn manifest_membership_is_compare_and_swap() {
    let (_d, s) = store();
    s.write_page("p", &[sec("x", "X", "x0", &[])], &BTreeMap::new()).unwrap();
    let vp = s.read_versioned("p").unwrap().unwrap();
    let mver = vp.manifest_version;
    let mut order = vp.order.clone();

    s.write_section("p", &sec("y", "Y", "y0", &[]), None).unwrap();
    let mut order_a = order.clone();
    order_a.push(SectionId::from("y"));
    s.update_manifest("p", &order_a, &vp.attributes, Some(mver)).unwrap();

    s.write_section("p", &sec("z", "Z", "z0", &[]), None).unwrap();
    order.push(SectionId::from("z"));
    let stale = s.update_manifest("p", &order, &vp.attributes, Some(mver));
    assert!(matches!(stale, Err(WikiError::Conflict)), "stale manifest add conflicts: {stale:?}");

    let vp2 = s.read_versioned("p").unwrap().unwrap();
    let mut order2 = vp2.order.clone();
    order2.push(SectionId::from("z"));
    s.update_manifest("p", &order2, &vp2.attributes, Some(vp2.manifest_version)).unwrap();

    let ids: Vec<String> = s.read("p").unwrap().unwrap().sections.iter().map(|s| s.id.to_string()).collect();
    assert_eq!(ids, ["x", "y", "z"], "both concurrent membership adds survived");
}

#[test]
fn concurrent_idempotent_appends_deliver_every_edit_exactly_once() {
    // The FsStore airtightness proof at reduced volume (every committed write is a real git
    // commit): threads race the SAME section via read → idempotent merge → CAS → retry. Every
    // edit lands exactly once.
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(
        GitStore::open({ let mut store_cfg = GitStoreConfig::default(); store_cfg.dir = dir.path().to_path_buf(); store_cfg }).unwrap(),
    );
    s.write_page("p", &[sec("c", "Log", "", &[])], &BTreeMap::new()).unwrap();

    const THREADS: usize = 4;
    const LINES: usize = 6;
    std::thread::scope(|scope| {
        for t in 0..THREADS {
            let s = Arc::clone(&s);
            scope.spawn(move || {
                for l in 0..LINES {
                    let line = format!("t{t}-l{l}");
                    loop {
                        let vp = s.read_versioned("p").unwrap().unwrap();
                        let (ver, cur) = vp.sections.get(&SectionId::from("c")).cloned().unwrap();
                        if cur.body.lines().any(|x| x == line) {
                            break;
                        }
                        let mut body = cur.body.clone();
                        if !body.is_empty() {
                            body.push('\n');
                        }
                        body.push_str(&line);
                        match s.write_section("p", &sec("c", "Log", &body, &[]), Some(ver)) {
                            Ok(_) => break,
                            Err(WikiError::Conflict) => continue,
                            Err(e) => panic!("unexpected store error: {e:?}"),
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
    assert_eq!(lines.len(), THREADS * LINES, "every edit landed — none lost");
    assert_eq!(total, THREADS * LINES, "no edit duplicated — idempotent merge deduped the retries");
}

#[test]
fn two_store_instances_race_the_ref_cas_not_each_other() {
    // The cross-instance backstop: two GitStore instances on ONE checkout (each with its own
    // internal mutex) race the same section from the same base — `update-ref <new> <old>` must
    // elect exactly one; the loser re-reads, sees moved content, and Conflicts.
    let dir = tempfile::tempdir().unwrap();
    let mk = || {
        GitStore::open({ let mut store_cfg = GitStoreConfig::default(); store_cfg.dir = dir.path().to_path_buf(); store_cfg }).unwrap()
    };
    let a = mk();
    let b = mk();
    a.write_page("p", &[sec("x", "X", "x0", &[])], &BTreeMap::new()).unwrap();
    let base = b.read_versioned("p").unwrap().unwrap().sections.get(&SectionId::from("x")).unwrap().0;

    let outcomes: Vec<Result<u64, WikiError>> = std::thread::scope(|scope| {
        let ha = scope.spawn(|| a.write_section("p", &sec("x", "X", "from-a", &[]), Some(base)));
        let hb = scope.spawn(|| b.write_section("p", &sec("x", "X", "from-b", &[]), Some(base)));
        vec![ha.join().unwrap(), hb.join().unwrap()]
    });
    let oks = outcomes.iter().filter(|r| r.is_ok()).count();
    let conflicts = outcomes.iter().filter(|r| matches!(r, Err(WikiError::Conflict))).count();
    assert_eq!((oks, conflicts), (1, 1), "exactly one instance won, the other Conflicted: {outcomes:?}");
    let body = a.read("p").unwrap().unwrap().sections[0].body.clone();
    assert!(body == "from-a" || body == "from-b", "survivor is one clean value: {body:?}");
}

// ── git-specific properties ─────────────────────────────────────────────────────

#[test]
fn history_is_retained_and_the_prior_text_is_recoverable() {
    // The property the whole design exists for: git show HEAD~1 recovers the pre-edit document.
    let (d, s) = store();
    s.write_page("minutes/2026-08", &[sec("s1", "Opening", "The meeting opened.", &[])], &BTreeMap::new())
        .unwrap();
    let v = s.read_versioned("minutes/2026-08").unwrap().unwrap();
    let ver = v.sections.get(&SectionId::from("s1")).unwrap().0;
    s.write_section("minutes/2026-08", &sec("s1", "Opening", "Amended text.", &[]), Some(ver)).unwrap();

    let old = git(d.path(), &["show", "HEAD~1:councils/testville/minutes/2026-08.md"]);
    assert!(old.contains("The meeting opened."), "history retains the pre-edit text");
    let new = git(d.path(), &["show", "HEAD:councils/testville/minutes/2026-08.md"]);
    assert!(new.contains("Amended text."));
    assert!(!new.contains("The meeting opened."));
}

#[test]
fn commits_are_scoped_and_carry_the_message_prefix() {
    // The scoped-commit discipline (councils/<slug>, never -A): each commit touches exactly the
    // written path, and messages carry the configured prefix.
    let (d, s) = store();
    s.write_page("a", &[sec("s1", "H", "x", &[])], &BTreeMap::new()).unwrap();
    s.write_page("b", &[sec("s2", "H", "y", &[])], &BTreeMap::new()).unwrap();

    let files = git(d.path(), &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files.trim(), "councils/testville/b.md", "the commit touches exactly the written path");
    let msg = git(d.path(), &["log", "-1", "--format=%s"]);
    assert_eq!(msg.trim(), "wiki(testville): replace b");
}

#[test]
fn an_idempotent_rewrite_makes_no_empty_commit() {
    let (d, s) = store();
    let a = sec("s1", "H", "x", &[]);
    s.write_page("p", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
    s.write_page("p", std::slice::from_ref(&a), &BTreeMap::new()).unwrap(); // byte-identical re-apply
    let count = git(d.path(), &["rev-list", "--count", "HEAD"]);
    assert_eq!(count.trim(), "1", "a no-op rewrite records nothing");
}

#[test]
fn the_unborn_branch_is_an_empty_store() {
    let (_d, s) = store();
    assert_eq!(s.read("p").unwrap(), None);
    assert_eq!(s.list_pages().unwrap(), Vec::<String>::new());
    assert_eq!(s.query(&Predicate::new()).unwrap(), vec![]);
    // …and the first write creates the root commit.
    s.write_page("p", &[sec("s1", "H", "x", &[])], &BTreeMap::new()).unwrap();
    assert_eq!(s.read("p").unwrap().unwrap().sections.len(), 1);
}

#[test]
fn the_worktree_mirrors_head_for_written_pages() {
    // Humans and external validators (the council-wiki Node validator) read files; the store syncs
    // each written page into the worktree, byte-equal to the committed blob.
    let (d, s) = store();
    s.write_page("m/note", &[sec("s1", "Heading", "Visible body.", &[])], &attrs(&[("k", "v")])).unwrap();
    let on_disk = std::fs::read_to_string(d.path().join("councils/testville/m/note.md")).unwrap();
    let committed = git(d.path(), &["show", "HEAD:councils/testville/m/note.md"]);
    assert_eq!(on_disk, committed, "worktree file equals the committed blob");
    assert!(on_disk.contains("# Heading"), "the document is real markdown: {on_disk}");
    assert!(!on_disk.contains("\"v\":"), "no version tokens in the document");
}

// ── the write gate (council-substrate Phase 3) ──────────────────────────────────

/// A stub validator: refuses any candidate containing "FORBIDDEN", with a finding on stdout —
/// the contract stand-in for the council-wiki Node validator.
fn gate_script(dir: &Path) -> Vec<String> {
    let script = dir.join("stub-validate.sh");
    // A file-LIST validator (P6.1: the gate receives the whole batch's paths as argv).
    std::fs::write(&script, "#!/bin/sh\nfor f in \"$@\"; do\n  if grep -q FORBIDDEN \"$f\"; then echo \"GATE001/forbidden-term: $f\"; exit 1; fi\ndone\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    vec!["/bin/sh".into(), script.to_string_lossy().into_owned()]
}

#[test]
fn the_write_gate_refuses_before_commit_and_leaves_no_residue() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let s = GitStore::open({
        let mut store_cfg = GitStoreConfig::default();
        store_cfg.dir = repo.clone();
        store_cfg.subdir = "councils/testville".into();
        store_cfg.validate_cmd = Some(gate_script(tmp.path()));
        store_cfg
    })
    .unwrap();

    // A clean write passes the gate and commits.
    s.write_page("p", &[sec("s1", "H", "wholesome text", &[])], &BTreeMap::new()).unwrap();
    assert_eq!(git(&repo, &["rev-list", "--count", "HEAD"]).trim(), "1");

    // A forbidden write is refused: the findings surface, no commit lands, the worktree is restored.
    let vp = s.read_versioned("p").unwrap().unwrap();
    let ver = vp.sections.get(&SectionId::from("s1")).unwrap().0;
    let refused = s.write_section("p", &sec("s1", "H", "FORBIDDEN text", &[]), Some(ver));
    let findings = match &refused {
        Err(e) => e.as_gate_refusal().map(str::to_owned),
        Ok(_)  => None,
    };
    assert!(findings.as_deref().is_some_and(|f| f.contains("GATE001/forbidden-term")),
        "the refusal carries the validator's finding: {refused:?}");
    assert_eq!(git(&repo, &["rev-list", "--count", "HEAD"]).trim(), "1", "no commit was created");
    let on_disk = std::fs::read_to_string(repo.join("councils/testville/p.md")).unwrap();
    assert!(on_disk.contains("wholesome text") && !on_disk.contains("FORBIDDEN"),
        "the worktree was restored to the committed state");

    // A refused NEW page leaves no file at all.
    let refused_new = s.write_page("q", &[sec("s2", "H", "also FORBIDDEN", &[])], &BTreeMap::new());
    assert!(matches!(&refused_new, Err(e) if e.as_gate_refusal().is_some()));
    assert!(!repo.join("councils/testville/q.md").exists(), "a refused create leaves no residue");

    // The store keeps working after refusals.
    s.write_section("p", &sec("s1", "H", "amended wholesome text", &[]), Some(ver)).unwrap();
    assert_eq!(s.read("p").unwrap().unwrap().sections[0].body, "amended wholesome text");
}

// ── bulk ingest (council-substrate Phase 4) ─────────────────────────────────────

use mycelium_wiki::{apply_batch, IngestBatch, IngestPage};

fn meeting_batch() -> IngestBatch {
    IngestBatch {
        source: "pipeline/run-42".into(),
        pages: vec![
            IngestPage {
                path: "minutes/2026-08-15/decisions".into(),
                attributes: attrs(&[("meeting", "2026-08-15")]),
                sections: vec![
                    sec("d1", "Retrofit approved", "RESOLVED: the retrofit scheme proceeds.", &[("decision-id", "TV-1")]),
                    sec("d2", "Budget noted", "The budget report was noted.", &[("decision-id", "TV-2")]),
                ],
            },
            IngestPage {
                path: "minutes/2026-08-15/statements".into(),
                attributes: attrs(&[("meeting", "2026-08-15")]),
                sections: vec![sec("s1", "Cllr Reed", "Spoke in support of the scheme.", &[])],
            },
        ],
    }
}

#[test]
fn ingest_is_byte_identical_to_the_serial_writer_and_lands_as_one_commit() {
    // The Phase-4 determinism gate, updated for P6.1: the same meeting applied (a) by a serial
    // per-page writer and (b) via apply_batch produces IDENTICAL git trees — and the batch lands
    // as ONE commit (the deployment's per-meeting boundary commit), while resubmitting records
    // nothing (idempotent recovery after a partial failure).
    let tmp = tempfile::tempdir().unwrap();
    let batch = meeting_batch();

    let serial_repo = tmp.path().join("serial");
    let serial = GitStore::open(GitStoreConfig::for_group(&serial_repo, "testville")).unwrap();
    for page in &batch.pages {
        serial.write_page(&page.path, &page.sections, &page.attributes).unwrap();
    }

    let ingest_repo = tmp.path().join("ingest");
    let ingest = GitStore::open(GitStoreConfig::for_group(&ingest_repo, "testville")).unwrap();
    let summary = apply_batch(&ingest, &batch).unwrap();
    assert_eq!((summary.applied, summary.refused), (2, 0));

    let tree = |repo: &Path| git(repo, &["rev-parse", "HEAD^{tree}"]).trim().to_string();
    assert_eq!(tree(&serial_repo), tree(&ingest_repo), "ingest is byte-identical to the serial writer");
    let count = |repo: &Path| git(repo, &["rev-list", "--count", "HEAD"]).trim().to_string();
    assert_eq!(count(&serial_repo), "2", "the serial per-page writer commits per page");
    assert_eq!(count(&ingest_repo), "1", "P6.1: the batch is ONE commit — per-meeting granularity");
    let msg = git(&ingest_repo, &["log", "-1", "--format=%s"]);
    assert_eq!(msg.trim(), "wiki(testville): batch(pipeline/run-42) — 2 page(s)", "batch provenance");

    // Resubmission: everything already applied → no new commits, tree unchanged.
    let again = apply_batch(&ingest, &batch).unwrap();
    assert_eq!(again.applied, 2, "re-applies report success (no-ops)");
    assert_eq!(count(&ingest_repo), "1", "an idempotent resubmit records nothing");
}

#[test]
fn a_gate_refusal_refuses_the_whole_batch_atomically() {
    // Phase 3 × P6.1 — the recorded semantics change from Phase 4: a gate refusal refuses the
    // WHOLE batch, and nothing commits. The repository only ever holds whole meetings — a batch
    // with one invalid page must not land a partial meeting (the deployment's crash invariant).
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let s = GitStore::open({ let mut store_cfg = GitStoreConfig::for_group(&repo, "testville"); store_cfg.validate_cmd = Some(gate_script(tmp.path())); store_cfg })
    .unwrap();

    let mut batch = meeting_batch();
    batch.pages.push(IngestPage {
        path: "minutes/2026-08-15/notes".into(),
        attributes: BTreeMap::new(),
        sections: vec![sec("n1", "Note", "FORBIDDEN claim.", &[])],
    });

    let summary = apply_batch(&s, &batch).unwrap();
    assert_eq!((summary.applied, summary.refused), (0, 3), "the whole batch is refused");
    assert!(summary.findings.iter().any(|f| f.contains("GATE001/forbidden-term")),
        "the gate's finding is carried: {:?}", summary.findings);
    assert_eq!(s.list_pages().unwrap(), Vec::<String>::new(), "NOTHING committed — no partial meeting");
    assert_eq!(s.read("minutes/2026-08-15/decisions").unwrap(), None, "clean pages did not land alone");

    // Fixing the batch (dropping the invalid page) applies wholly, as one commit.
    batch.pages.pop();
    let fixed = apply_batch(&s, &batch).unwrap();
    assert_eq!((fixed.applied, fixed.refused), (2, 0));
    assert_eq!(git(&repo, &["rev-list", "--count", "HEAD"]).trim(), "1", "one commit, whole meeting");
}

// ── the read plane at corpus scale (P6.2) ───────────────────────────────────────

#[test]
fn the_read_plane_scales_without_per_page_process_spawns() {
    // P6.2 gate: corpus-scale `list_pages` + `query` must not cost process spawns per page.
    // Pre-P6.2 each page read spawned `rev-parse` + `git show` (~3 spawns/page → tens of seconds
    // over 600 pages); with the persistent `cat-file --batch` child it is one `rev-parse` + one
    // `ls-tree` + pipe round-trips. The bound is generous for CI noise but far below pre-fix cost.
    use mycelium_wiki::PageWrite;
    let (_d, s) = store();
    for b in 0..3 {
        let pages: Vec<PageWrite> = (0..200)
            .map(|i| PageWrite {
                path: format!("m/{b}/{i}"),
                attributes: attrs(&[("meeting", "m")]),
                sections: vec![sec(
                    &format!("s{b}-{i}"),
                    "H",
                    &format!("body {b}-{i}"),
                    &[("topic", if i % 2 == 0 { "even" } else { "odd" })],
                )],
            })
            .collect();
        s.write_pages(&pages, &format!("bulk-{b}")).unwrap();
    }
    let t0 = std::time::Instant::now();
    assert_eq!(s.list_pages().unwrap().len(), 600);
    let hits = s.query(&Predicate::new().with("topic", "even")).unwrap();
    let elapsed = t0.elapsed();
    assert_eq!(hits.len(), 300, "the attribute query is correct at corpus scale");
    eprintln!("P6.2 measurement: list_pages + query over 600 pages in {elapsed:?}");
    assert!(elapsed < std::time::Duration::from_secs(10),
        "corpus-scale reads must not spawn per page: {elapsed:?}");
}

// ── the P6.4 measured contention run ────────────────────────────────────────────

/// The gate the hardening plan requires before ANY council-scale claim: ten councils writing
/// concurrent per-meeting batches, in **both** topologies, with **zero spurious failures** and the
/// throughput printed (recorded in `docs/plans/council-substrate-hardening.md`).
///
/// Topology (a) — the DISCOURAGED shape: ten groups' stores over ONE shared checkout. The branch
/// ref is the global serializer; the jittered backoff must queue the contention, never error.
/// Topology (b) — the DEPLOYED shape (P6.3): ten clones, one per "node", publishing to one bare
/// origin. No shared local ref; contention moves to push + worktree-free merge.
#[test]
fn ten_councils_contend_without_spurious_failures_measured() {
    use mycelium_wiki::PageWrite;
    const COUNCILS: usize = 10;
    const BATCHES: usize = 5;
    let meeting = |c: usize, b: usize| -> Vec<PageWrite> {
        (0..4)
            .map(|p| PageWrite {
                path: format!("minutes/2026-08-{:02}/page-{p}", b + 1),
                attributes: attrs(&[("council", &format!("c{c}"))]),
                sections: vec![sec(&format!("s{c}-{b}-{p}"), "H", &format!("body {c}/{b}/{p}"), &[])],
            })
            .collect()
    };

    // ── (a) shared checkout: the ceiling case ──
    let tmp = tempfile::tempdir().unwrap();
    let shared = tmp.path().join("shared");
    let t0 = std::time::Instant::now();
    // Stores construct serially (the realistic curator-startup shape; concurrent opens on one
    // fresh checkout race git-init — tolerated in open(), but startup is not the measurement).
    let stores: Vec<GitStore> =
        (0..COUNCILS).map(|c| GitStore::open(GitStoreConfig::for_group(&shared, &format!("c{c}"))).unwrap()).collect();
    std::thread::scope(|scope| {
        for (c, s) in stores.iter().enumerate() {
            let meeting = &meeting;
            scope.spawn(move || {
                for b in 0..BATCHES {
                    s.write_pages(&meeting(c, b), &format!("run-{b}")).unwrap(); // zero spurious failures
                }
            });
        }
    });
    let shared_elapsed = t0.elapsed();
    let commits: usize = git(&shared, &["rev-list", "--count", "HEAD"]).trim().parse().unwrap();
    assert_eq!(commits, COUNCILS * BATCHES, "every batch landed exactly once on the shared ref");

    // ── (b) clone-per-node publishing to one origin: the deployed case ──
    let origin = tmp.path().join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    let remote = origin.to_string_lossy().into_owned();
    let t1 = std::time::Instant::now();
    std::thread::scope(|scope| {
        for c in 0..COUNCILS {
            let remote = remote.clone();
            let clone_dir = tmp.path().join(format!("clone-{c}"));
            let meeting = &meeting;
            scope.spawn(move || {
                let s = GitStore::open(
                    GitStoreConfig::for_group(&clone_dir, &format!("c{c}")).with_remote(&remote),
                )
                .unwrap();
                for b in 0..BATCHES {
                    s.write_pages(&meeting(c, b), &format!("run-{b}")).unwrap();
                    // The curator's per-round publish semantic: retry a failed publish (bounded).
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                    loop {
                        match s.publish() {
                            Ok(()) => break,
                            Err(e) => assert!(
                                std::time::Instant::now() < deadline,
                                "publish never succeeded for c{c}/b{b}: {e}"
                            ),
                        }
                    }
                }
                assert_eq!(s.push_divergences(), 0, "tripwire quiet for c{c}");
            });
        }
    });
    let deployed_elapsed = t1.elapsed();

    // Every council's every meeting is present at the origin (verified through fresh clones).
    for c in 0..COUNCILS {
        let v = GitStore::open(
            GitStoreConfig::for_group(tmp.path().join(format!("verify-{c}")), &format!("c{c}"))
                .with_remote(&remote),
        )
        .unwrap();
        v.refresh().unwrap();
        for b in 0..BATCHES {
            assert!(
                v.read(&format!("minutes/2026-08-{:02}/page-0", b + 1)).unwrap().is_some(),
                "c{c} batch {b} reached the origin"
            );
        }
    }

    let per = |d: std::time::Duration| (COUNCILS * BATCHES) as f64 / d.as_secs_f64();
    eprintln!(
        "P6.4 measurement — {} councils × {} per-meeting batches:\n\
         (a) shared checkout: {shared_elapsed:?} ({:.1} batches/s)\n\
         (b) clone-per-node → one origin: {deployed_elapsed:?} ({:.1} batches/s)",
        COUNCILS, BATCHES, per(shared_elapsed), per(deployed_elapsed),
    );
    assert!(shared_elapsed.as_secs() < 120 && deployed_elapsed.as_secs() < 120, "no pathological stall");
}

// ── the pluggable page codec (P6.5) ─────────────────────────────────────────────

use mycelium_wiki::{Manifest, MyceliumFormat, PageFormat};

#[test]
fn the_default_format_round_trips_at_the_codec_level() {
    // The codec contract, tested directly: parse(render(m, b)) == (m, b) — including the
    // orphan-only shape (manifest None) the curator's two-step write depends on.
    let f = MyceliumFormat;
    let tricky = vec![
        sec("s1", "Heading", "plain", &[("k", "v")]),
        sec("s2", "H", "x\n", &[]),
        sec("s3", "H", "", &[]),
        sec("s4", "H", "# not a heading\n---\nnot front-matter", &[]),
    ];
    let manifest = Manifest {
        order:      vec![SectionId::from("s1"), SectionId::from("s2")], // s3/s4 stay orphans
        attributes: attrs(&[("meeting", "2026-08-15")]),
    };
    for (m, b) in [
        (Some(&manifest), &tricky),                 // manifest + orphans
        (None, &tricky),                            // orphan-only file (pre-membership)
        (Some(&manifest), &Vec::new()),             // manifest, no blocks yet
    ] {
        let text = f.render(m, b).unwrap();
        let (m2, b2) = f.parse(&text).unwrap();
        assert_eq!(m2.as_ref(), m, "manifest round-trips byte-exactly");
        assert_eq!(&b2, b, "blocks round-trip byte-exactly (orphans included)");
    }
}

#[test]
fn a_custom_page_format_plugs_in_end_to_end() {
    // The P6.5 gate: the codec is genuinely pluggable — a stand-in for the deployment's
    // CouncilWikiFormat. A JSON codec replaces the built-in; the store's whole contract (CAS,
    // manifest-authoritative reads, batch writes) holds unchanged, and the committed document on
    // disk is in the CUSTOM format.
    struct JsonFormat;
    impl PageFormat for JsonFormat {
        fn render(&self, manifest: Option<&Manifest>, blocks: &[Section]) -> Result<String, mycelium_wiki::WikiError> {
            Ok(serde_json::to_string_pretty(&(manifest, blocks))?)
        }
        fn parse(&self, text: &str) -> Result<(Option<Manifest>, Vec<Section>), mycelium_wiki::WikiError> {
            Ok(serde_json::from_str(text)?)
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let s = GitStore::open({ let mut store_cfg = GitStoreConfig::for_group(&repo, "testville"); store_cfg.format = std::sync::Arc::new(JsonFormat); store_cfg })
    .unwrap();

    let a = sec("s-a", "Symptoms", "gateway 503s", &[("node", "e_rl_rk")]);
    s.write_page("incidents/x", std::slice::from_ref(&a), &attrs(&[("domain", "retail")])).unwrap();

    // The full read contract holds under the custom codec…
    let page = s.read("incidents/x").unwrap().unwrap();
    assert_eq!(page.sections, vec![a.clone()]);
    // …CAS still conflicts on stale content…
    let ver = s.read_versioned("incidents/x").unwrap().unwrap().sections.get(&SectionId::from("s-a")).unwrap().0;
    s.write_section("incidents/x", &sec("s-a", "Symptoms", "resolved", &[("node", "e_rl_rk")]), Some(ver)).unwrap();
    let stale = s.write_section("incidents/x", &sec("s-a", "S", "stale", &[]), Some(ver));
    assert!(matches!(stale, Err(WikiError::Conflict)));
    // …and the committed document is in the CUSTOM format (JSON, not the mycelium markers).
    let doc = git(&repo, &["show", "HEAD:councils/testville/incidents/x.md"]);
    assert!(doc.trim_start().starts_with('['), "the on-disk document is the custom codec's: {doc}");
    assert!(!doc.contains("mycelium-section"), "no built-in markers leak into a custom format");
}

// ── the erase verb (redaction at tip; history retained by design) ───────────────

#[test]
fn remove_page_redacts_at_tip_and_history_retains_it() {
    let (d, s) = store();
    s.write_page("members/joined", &[sec("s-a", "Joined", "three new plot-holders", &[("k", "v")])],
        &attrs(&[("season", "spring")])).unwrap();
    s.write_page("minutes", &[sec("s-m", "Minutes", "agreed the seed swap", &[])], &BTreeMap::new()).unwrap();

    assert!(s.remove_page("members/joined", "erasure request #7").unwrap());
    // No read path serves the page from HEAD onward…
    assert_eq!(s.read("members/joined").unwrap(), None);
    assert!(s.read_versioned("members/joined").unwrap().is_none());
    assert_eq!(s.list_pages().unwrap(), vec!["minutes".to_string()]);
    assert!(s.query(&Predicate::new().with("k", "v")).unwrap().is_empty());
    // …the worktree copy is gone…
    assert!(!d.path().join("councils/testville/members/joined.md").exists(),
        "the worktree copy of a removed page must not linger");
    // …the removal is one commit with the erase provenance…
    let subject = git(d.path(), &["log", "-1", "--format=%s"]);
    assert_eq!(subject.trim(), "wiki(testville): erase members/joined (erasure request #7)");
    // …and HISTORY RETAINS the content (the honest ceiling: redaction, not erasure).
    let prior = git(d.path(), &["show", "HEAD~1:councils/testville/members/joined.md"]);
    assert!(prior.contains("three new plot-holders"), "git history keeps the record by design");
}

#[test]
fn remove_page_is_idempotent_and_absence_commits_nothing() {
    let (d, s) = store();
    assert!(!s.remove_page("never-written", "x").unwrap(), "unborn branch: nothing to remove");
    s.write_page("p", &[sec("s-a", "H", "b", &[])], &BTreeMap::new()).unwrap();
    assert!(s.remove_page("p", "x").unwrap());
    let head_after = git(d.path(), &["rev-parse", "HEAD"]);
    assert!(!s.remove_page("p", "x").unwrap(), "a retry is a no-op");
    assert!(!s.remove_page("also-never-written", "x").unwrap());
    assert_eq!(git(d.path(), &["rev-parse", "HEAD"]), head_after,
        "an absent-page removal records no commit (no empty commits)");
}

#[test]
fn concurrent_erase_and_batch_write_serialise_through_the_ref_cas() {
    // M2 Run-59 falsification probe, kept as a regression gate: two store instances on one
    // repo, one hammering whole-page batch writes while the other erases the page. The branch-ref
    // CAS must serialise them: neither errors, every observable state is either a complete page
    // or an absent one, and the final head agrees with what the store serves.
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        GitStore::open({
            let mut store_cfg = GitStoreConfig::default();
            store_cfg.dir = dir.path().to_path_buf();
            store_cfg.subdir = "councils/testville".into();
            store_cfg.message_prefix = "wiki(testville)".into();
            store_cfg
        })
        .unwrap()
    };
    let a = open();
    let b = open();
    a.write_page("roster", &[sec("s-0", "Roster", "seed", &[])], &BTreeMap::new()).unwrap();

    let writer = std::thread::spawn(move || {
        for i in 0..6 {
            let pages = vec![mycelium_wiki::PageWrite {
                path:       "roster".into(),
                attributes: BTreeMap::new(),
                sections:   vec![sec(&format!("s-{i}"), "Roster", &format!("round {i}"), &[])],
            }];
            a.write_pages(&pages, &format!("round-{i}")).unwrap();
        }
    });
    let eraser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        b.remove_page("roster", "probe").unwrap();
    });
    writer.join().unwrap();
    eraser.join().unwrap();

    // Whatever interleaving happened, the head state is coherent: a complete page or a clean
    // absence — and a fresh instance agrees with itself between read() and list_pages().
    let s = open();
    let read = s.read("roster").unwrap();
    let listed = s.list_pages().unwrap().contains(&"roster".to_string());
    assert_eq!(read.is_some(), listed, "read() and list_pages() must agree at head");
    if let Some(p) = read {
        assert_eq!(p.sections.len(), 1, "every committed state is a whole batch");
    }
    // And erasure still completes deterministically after the storm.
    s.remove_page("roster", "probe-final").unwrap();
    assert_eq!(s.read("roster").unwrap(), None);
    assert!(!s.list_pages().unwrap().contains(&"roster".to_string()));
}

// ── The mandate fence names its own refusal (v3 item 5, 2026-09-19) ─────────────────────────
//
// The fence's unit tests check the *transaction text*; these are its first end-to-end exercise,
// and they exist because building item 5's demonstration found the fence reporting a revoked
// appointment as `Conflict` — which tells a curator who has been replaced to "re-read and retry",
// advice that will refuse forever. A conflict and a revocation have opposite remedies, so the
// store must tell them apart.

fn fenced(dir: &Path, expected: &str, author: &str) -> GitStore {
    GitStore::open({
        let mut store_cfg = GitStoreConfig::default();
        store_cfg.dir = dir.to_path_buf();
        store_cfg.subdir = "councils/testville".into();
        store_cfg.message_prefix = "wiki(testville)".into();
        store_cfg.author_name = author.into();
        store_cfg.mandate = Some(mycelium_wiki::mandate_fence::MandateFence {
            refname: "refs/mycelium/mandate/testville".into(),
            expected: expected.into(),
        });
        store_cfg
    })
    .unwrap()
}

fn plain_store(dir: &Path) -> GitStore {
    GitStore::open({
        let mut store_cfg = GitStoreConfig::default();
        store_cfg.dir = dir.to_path_buf();
        store_cfg.subdir = "councils/testville".into();
        store_cfg.message_prefix = "wiki(testville)".into();
        store_cfg
    })
    .unwrap()
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn set_appointment(dir: &Path, oid: &str) {
    std::process::Command::new("git")
        .current_dir(dir)
        .args(["update-ref", "refs/mycelium/mandate/testville", oid])
        .status()
        .unwrap();
}

fn section_version(s: &GitStore, page: &str, id: &str) -> Option<u64> {
    s.read_versioned(page).unwrap().and_then(|p| p.sections.get(id).map(|(v, _)| *v))
}

fn minutes(body: &str) -> Section {
    Section {
        id: "minutes".into(),
        heading: "Minutes".into(),
        body: body.into(),
        attributes: BTreeMap::new(),
    }
}

/// A writer whose appointment moved is refused **as a revocation**, not as a conflict — and
/// nothing is written. The plant is the sibling test: a genuine CAS race still reports `Conflict`,
/// so this is not "every failure now says revoked".
#[test]
fn a_moved_appointment_is_refused_as_a_revocation_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    plain_store(dir.path())
        .write_page("minutes", &[minutes("formed")], &BTreeMap::new())
        .unwrap();

    let appointment = git_out(dir.path(), &["rev-parse", "HEAD"]);
    set_appointment(dir.path(), &appointment);

    // Appointed: the write lands.
    let curator = fenced(dir.path(), &appointment, "Curator A");
    let v = section_version(&curator, "minutes", "minutes");
    curator.write_section("minutes", &minutes("agreed"), v).expect("the appointed curator writes");

    // The appointment moves. The curator's store still expects the old one.
    let moved = git_out(dir.path(), &["rev-parse", "HEAD"]);
    assert_ne!(moved, appointment, "the re-appointment must actually change the ref");
    set_appointment(dir.path(), &moved);

    let before = curator.read("minutes").unwrap();
    let head_before = git_out(dir.path(), &["rev-parse", "HEAD"]);
    let v = section_version(&curator, "minutes", "minutes");
    let err = curator
        .write_section("minutes", &minutes("sell the hall"), v)
        .expect_err("a revoked curator must be refused");

    let revoked = err.as_mandate_revoked().expect("refused as a revocation, not as a conflict");
    assert_eq!(revoked.refname, "refs/mycelium/mandate/testville");
    assert_eq!(revoked.expected, appointment);
    assert_eq!(revoked.found.as_deref(), Some(moved.as_str()));
    assert!(!matches!(err, WikiError::Conflict), "a revocation is not a retry signal");

    // And nothing was written: the whole transaction aborted.
    assert_eq!(curator.read("minutes").unwrap(), before, "content unchanged");
    assert_eq!(git_out(dir.path(), &["rev-parse", "HEAD"]), head_before, "no commit landed");
}

/// The plant. A genuine compare-and-swap race — a stale version token, with the appointment
/// untouched — still reports `Conflict`, which *is* a retry signal. Without this, the test above
/// would pass on a store that had simply renamed every failure.
#[test]
fn a_stale_version_under_a_valid_appointment_is_still_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    plain_store(dir.path())
        .write_page("minutes", &[minutes("formed")], &BTreeMap::new())
        .unwrap();

    let appointment = git_out(dir.path(), &["rev-parse", "HEAD"]);
    set_appointment(dir.path(), &appointment);

    let curator = fenced(dir.path(), &appointment, "Curator A");
    let stale = section_version(&curator, "minutes", "minutes");
    // A write lands first, moving the section's version token.
    curator.write_section("minutes", &minutes("first"), stale).expect("the first write lands");

    // The appointment is untouched; only the version token is stale.
    let err = curator
        .write_section("minutes", &minutes("second"), stale)
        .expect_err("a stale version must be refused");
    assert!(err.as_mandate_revoked().is_none(), "the appointment is valid — this is not a revocation");
    assert!(matches!(err, WikiError::Conflict), "a lost CAS race is a retry signal: {err}");
}

// ── closure plan C9: the remote's own check ────────────────────────────────────────────────────

fn git_in(dir: &Path, args: &[&str], stdin: &str) -> String {
    use std::io::Write;
    let mut child = std::process::Command::new("git")
        .args(["-c", "user.name=operator", "-c", "user.email=operator@test.invalid"])
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// **The reference pre-receive hook refuses a push once the appointment has expired, by the
/// remote's clock** (closure plan C9). A curator's own store checks before it commits and pushes,
/// but a paused process acts late by the pause; this check sits where the write lands, on a clock
/// the curator does not control. The plant: a current appointment admits the same push.
#[test]
fn the_remote_hook_refuses_a_push_after_the_appointment_expired() {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    let hook = origin.join("hooks").join("pre-receive");
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("hooks/pre-receive-mandate-window"), &hook).unwrap();
    git(&origin, &["config", "mycelium.mandateRef", "refs/mycelium/mandate/c0"]);

    let appoint = |valid_until_ms: u64| {
        let blob = git_in(&origin, &["hash-object", "-w", "--stdin"], &format!("{{\"term\":\"t1\",\"valid_until_ms\":{valid_until_ms}}}"));
        let tree = git_in(&origin, &["mktree"], &format!("100644 blob {blob}\tappointment.json\n"));
        let commit = git_in(&origin, &["commit-tree", &tree, "-m", "appoint"], "");
        git_in(&origin, &["update-ref", "refs/mycelium/mandate/c0", &commit], "");
    };
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let remote = origin.to_string_lossy().into_owned();
    let store = GitStore::open(GitStoreConfig::for_group(tmp.path().join("clone"), "c0").with_remote(&remote)).unwrap();
    store.write_page("minutes", &[sec("s1", "H", "the council met", &[])], &BTreeMap::new()).unwrap();

    appoint(now_ms - 60_000);
    assert!(store.publish().is_err(), "an expired appointment: the remote refuses the push");
    assert_eq!(git(&origin, &["for-each-ref", "refs/heads"]).trim(), "", "nothing reached the remote's branches");

    appoint(now_ms + 3_600_000);
    store.publish().expect("a current appointment admits the same push");
    assert!(!git(&origin, &["for-each-ref", "refs/heads"]).trim().is_empty());
}

// ER30 review round 1 (D6): a curator's multi-section edit is one `write_section` commit per section (plus
// `update_manifest`), so a page read between two of them joins sections from different revisions, as on FsStore.
// GitStore is atomic per commit: a whole page for `write_page`, a whole batch for `write_pages`, one section for
// `write_section`. A pin of that behaviour (the reviewer's test, its assertion stating what happens).
#[test]
fn a_page_read_between_two_curator_section_writes_is_half_applied() {
    let (_d, s) = store();
    let a1 = sec("s-a", "A", "first", &[]);
    let b1 = sec("s-b", "B", "first", &[]);
    s.write_page("p", &[a1, b1.clone()], &BTreeMap::new()).unwrap();
    let vp = s.read_versioned("p").unwrap().unwrap();
    let a2 = sec("s-a", "A", "second", &[]);
    s.write_section("p", &a2, Some(vp.sections[&SectionId::from("s-a")].0)).unwrap();
    // The second section's write of the same edit has not landed yet.
    let page = s.read("p").unwrap().unwrap();
    assert_eq!(page.sections, vec![a2, b1], "s-a from the edit, s-b from before it: half-applied");
}


// ── ER39: a concurrent publisher does not undo this store's removals ───────────────────────────
//
// `publish`'s non-fast-forward retry builds a tree from the remote head and lays this store's files over it. Laying
// files can only add or replace, so a page this store removed (`remove_page`, the erasure verb) survived in the remote's
// copy whenever another writer published first, and the merged tip served it again. The reviewer's six histories
// (R23): the north group creates, revises or retires a page; in one history of each pair the south group publishes an
// edit of its own first; a fresh reader then reads the shared branch for both groups.

fn bare_origin(tmp: &Path) -> String {
    let origin = tmp.join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    origin.to_string_lossy().into_owned()
}

fn fresh_reader(tmp: &Path, name: &str, cfg: impl FnOnce(std::path::PathBuf) -> GitStoreConfig) -> GitStore {
    let r = GitStore::open(cfg(tmp.join(name))).unwrap();
    r.refresh().unwrap();
    r
}

#[derive(Clone, Copy, Debug)]
enum NorthChange { Create, Revise, Retire }

fn north_history(change: NorthChange, south_first: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let remote = bare_origin(tmp.path());
    let north = GitStore::open(GitStoreConfig::for_group(tmp.path().join("north"), "north").with_remote(&remote)).unwrap();
    let south = GitStore::open(GitStoreConfig::for_group(tmp.path().join("south"), "south").with_remote(&remote)).unwrap();
    let series = attrs(&[("series", "timetable")]);

    north.write_page("timetable/winter", &[sec("s-w", "Winter", "buses hourly", &[("series", "timetable")])], &series)
        .unwrap();
    north.write_page("map", &[sec("s-m", "Map", "stops", &[])], &BTreeMap::new()).unwrap();
    north.publish().unwrap();
    south.write_page("hours", &[sec("s-h", "Hours", "open 9-5", &[])], &BTreeMap::new()).unwrap();
    south.publish().unwrap();
    north.refresh().unwrap(); // caught up: without a later south publish, north's next push is a fast-forward

    match change {
        NorthChange::Create => north
            .write_page("timetable/spring", &[sec("s-s", "Spring", "buses half-hourly", &[("series", "timetable")])], &series)
            .unwrap(),
        NorthChange::Revise => north
            .write_page("timetable/winter", &[sec("s-w", "Winter", "buses every 20 min", &[("series", "timetable")])], &series)
            .unwrap(),
        NorthChange::Retire => assert!(north.remove_page("timetable/winter", "retired").unwrap()),
    }
    if south_first {
        south.write_page("hours", &[sec("s-h", "Hours", "open 8-6", &[])], &BTreeMap::new()).unwrap();
        south.publish().unwrap();
    }
    north.publish().unwrap();

    let what = format!("{change:?}, south first: {south_first}");
    let n = fresh_reader(tmp.path(), "n-reader", |d| GitStoreConfig::for_group(d, "north").with_remote(&remote));
    let s = fresh_reader(tmp.path(), "s-reader", |d| GitStoreConfig::for_group(d, "south").with_remote(&remote));
    let listed = n.list_pages().unwrap();
    let hits: Vec<String> =
        n.query(&Predicate::new().with("series", "timetable")).unwrap().into_iter().map(|r| r.page).collect();
    let winter = n.read("timetable/winter").unwrap();
    match change {
        NorthChange::Create => {
            assert_eq!(listed, vec!["map", "timetable/spring", "timetable/winter"], "{what}");
            assert!(n.read("timetable/spring").unwrap().is_some(), "{what}");
            assert!(hits.contains(&"timetable/spring".to_string()), "{what}");
        }
        NorthChange::Revise => {
            assert_eq!(winter.expect("revised page present").sections[0].body, "buses every 20 min", "{what}");
        }
        NorthChange::Retire => {
            assert_eq!(winter, None, "{what}: a retired page is not served by a direct read");
            assert_eq!(listed, vec!["map"], "{what}: nor listed");
            assert!(hits.is_empty(), "{what}: nor returned by a query: {hits:?}");
        }
    }
    assert!(n.read("map").unwrap().is_some(), "{what}: an untouched sibling survives");
    let hours = if south_first { "open 8-6" } else { "open 9-5" };
    assert_eq!(s.read("hours").unwrap().expect("south's page").sections[0].body, hours, "{what}: south's edit survives");
}

#[test]
fn a_page_created_by_one_group_survives_a_concurrent_publish() {
    north_history(NorthChange::Create, false);
    north_history(NorthChange::Create, true);
}

#[test]
fn a_page_revised_by_one_group_survives_a_concurrent_publish() {
    north_history(NorthChange::Revise, false);
    north_history(NorthChange::Revise, true);
}

#[test]
fn a_page_retired_by_one_group_stays_retired_after_a_concurrent_publish() {
    north_history(NorthChange::Retire, false);
    north_history(NorthChange::Retire, true);
}

/// The whole-tree store (`subdir` empty) owns no subtree, so it cannot clear one: it carries what it changed since the
/// common ancestor, its removals included, and leaves every other file at the remote's version.
fn whole_tree_history() -> (tempfile::TempDir, GitStore) {
    let tmp = tempfile::tempdir().unwrap();
    let remote = bare_origin(tmp.path());
    let whole = |d: std::path::PathBuf| { let mut store_cfg = GitStoreConfig::default(); store_cfg.dir = d; store_cfg.subdir = String::new(); store_cfg }
        .with_remote(&remote);
    let a = GitStore::open(whole(tmp.path().join("a"))).unwrap();
    a.write_page("notice", &[sec("s-n", "Notice", "closed monday", &[])], &BTreeMap::new()).unwrap();
    a.write_page("rota", &[sec("s-r", "Rota", "ann, bo", &[])], &BTreeMap::new()).unwrap();
    a.publish().unwrap();
    let b = fresh_reader(tmp.path(), "b", whole);

    assert!(a.remove_page("notice", "erasure request").unwrap());
    b.write_page("rota", &[sec("s-r", "Rota", "ann, bo, cy", &[])], &BTreeMap::new()).unwrap();
    b.publish().unwrap();
    a.publish().unwrap();
    let r = fresh_reader(tmp.path(), "reader", whole);
    (tmp, r)
}

#[test]
fn a_whole_tree_store_carries_its_removals_through_a_concurrent_publish() {
    let (_tmp, r) = whole_tree_history();
    assert_eq!(r.read("notice").unwrap(), None, "the erased page stays erased at the tip");
    assert!(!r.list_pages().unwrap().contains(&"notice".to_string()));
}

/// The sibling of ER39 on the whole-tree store: the old splice laid every file this store holds over the remote's, so
/// another writer's later edit of a page this store never touched was reverted to this store's older copy.
#[test]
fn a_whole_tree_store_keeps_the_other_writers_edit_of_a_page_it_did_not_change() {
    let (_tmp, r) = whole_tree_history();
    assert_eq!(r.read("rota").unwrap().unwrap().sections[0].body, "ann, bo, cy");
}

/// Erasure under contention, the case the trait's contract names: "no read or query path serves it from HEAD onward".
/// Several other groups publish between this group's erasure commit and its push.
#[test]
fn an_erasure_holds_at_the_tip_when_several_groups_publish_first() {
    let tmp = tempfile::tempdir().unwrap();
    let remote = bare_origin(tmp.path());
    let me = GitStore::open(GitStoreConfig::for_group(tmp.path().join("me"), "me").with_remote(&remote)).unwrap();
    me.write_page("members/joined", &[sec("s-a", "Joined", "a plot-holder's name", &[])], &BTreeMap::new()).unwrap();
    me.publish().unwrap();
    assert!(me.remove_page("members/joined", "erasure request #7").unwrap());
    for g in ["g1", "g2", "me-annex"] {
        let o = GitStore::open(GitStoreConfig::for_group(tmp.path().join(g), g).with_remote(&remote)).unwrap();
        o.refresh().unwrap();
        o.write_page("minutes", &[sec("s", "M", g, &[])], &BTreeMap::new()).unwrap();
        o.publish().unwrap();
    }
    me.publish().unwrap();
    let r = fresh_reader(tmp.path(), "reader", |d| GitStoreConfig::for_group(d, "me").with_remote(&remote));
    assert_eq!(r.read("members/joined").unwrap(), None);
    for g in ["g1", "g2", "me-annex"] {
        let o = fresh_reader(tmp.path(), &format!("{g}-reader"), |d| GitStoreConfig::for_group(d, g).with_remote(&remote));
        assert_eq!(o.read("minutes").unwrap().unwrap().sections[0].body, g, "{g}'s page survives");
    }
}

// ── found while building ER41: a GitStore page and a directory of pages must not share a file name ──────────
//
// Page `x` is the file `x.md`; page `x.md/y` needs a directory `x.md`. Writing the second committed the directory in
// place of the file — page `x` was gone from HEAD — and then answered `Err` (the worktree sync hit the old file).
#[test]
fn a_page_whose_directory_would_replace_another_page_is_refused() {
    let (_d, s) = store();
    let a = sec("s-a", "H", "the page x", &[]);
    s.write_page("x", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
    for page in ["x.md/y", "notes/x.md/y"] {
        assert!(matches!(s.write_page(page, std::slice::from_ref(&a), &BTreeMap::new()), Err(WikiError::BadPath(_))),
            "write_page({page})");
        assert!(matches!(s.write_section(page, &a, None), Err(WikiError::BadPath(_))), "write_section({page})");
        let batch = [mycelium_wiki::PageWrite { path: page.into(), attributes: BTreeMap::new(), sections: vec![a.clone()] }];
        assert!(matches!(s.write_pages(&batch, "b"), Err(WikiError::BadPath(_))), "write_pages({page})");
    }
    assert_eq!(s.read("x").unwrap().expect("page x is still there").sections[0].body, "the page x");
    assert_eq!(s.list_pages().unwrap(), vec!["x"]);
    // A final component may end in `.md`: its file is `x.md.md`, beside the directory of no page.
    s.write_page("notes/readme.md", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
}

/// ER39 review round 1: two writers to one scoped subtree (a curator that lost its appointment, and its successor), no
/// fence configured. Clearing the subtree before laying ours removed the other writer's new pages from the tip for
/// good — its proposals had been tombstoned after apply, so nothing re-drained them. With a common ancestor a scoped
/// store carries only what it changed since then, as a whole-tree store does; clear-and-lay is for unrelated roots.
#[test]
fn a_stale_same_scope_writer_does_not_remove_its_successors_pages() {
    let tmp = tempfile::tempdir().unwrap();
    let remote = bare_origin(tmp.path());
    let north = |d: std::path::PathBuf| GitStoreConfig::for_group(d, "north").with_remote(&remote);
    let old = GitStore::open(north(tmp.path().join("old"))).unwrap();
    old.write_page("base", &[sec("s-b", "Base", "b", &[])], &BTreeMap::new()).unwrap();
    old.publish().unwrap();
    let new = fresh_reader(tmp.path(), "new", north);
    new.write_page("successor-page", &[sec("s-s", "S", "written by the successor", &[])], &BTreeMap::new()).unwrap();
    new.publish().unwrap();
    old.write_page("stale-page", &[sec("s-o", "O", "late round", &[])], &BTreeMap::new()).unwrap();
    old.publish().unwrap();
    let r = fresh_reader(tmp.path(), "r", north);
    assert_eq!(r.list_pages().unwrap(), vec!["base", "stale-page", "successor-page"], "after the stale publish");
    new.write_page("successor-2", &[sec("s-2", "S2", "x", &[])], &BTreeMap::new()).unwrap();
    new.publish().unwrap();
    let r2 = fresh_reader(tmp.path(), "r2", north);
    assert_eq!(r2.list_pages().unwrap(), vec!["base", "stale-page", "successor-2", "successor-page"],
        "after the successor's next publish");
}

/// A control for the FsStore case refusal: a Git store's truth is the tree, which is case-sensitive, so pages `Notes`
/// and `notes` stay apart at HEAD (only the best-effort worktree copy can fold on a case-insensitive filesystem).
#[test]
fn a_git_store_keeps_pages_that_differ_only_in_case_apart() {
    let (_d, s) = store();
    s.write_page("Notes", &[sec("s-1", "One", "upper", &[])], &BTreeMap::new()).unwrap();
    s.write_page("notes", &[sec("s-2", "Two", "lower", &[])], &BTreeMap::new()).unwrap();
    assert_eq!(s.read("Notes").unwrap().unwrap().sections[0].body, "upper");
    assert_eq!(s.read("notes").unwrap().unwrap().sections[0].body, "lower");
    assert_eq!(s.list_pages().unwrap(), vec!["Notes", "notes"]);
}

/// ER41 review round 1: the reverse of the `.md` directory collision. A page `x.md/y` an older store wrote makes a
/// directory where page `x`'s file would be; a write of `x` is refused by name, and `x.md/y` survives — through the
/// single-page and the batch paths alike.
#[test]
fn a_page_whose_file_would_replace_a_directory_of_pages_is_refused() {
    let (d, s) = store();
    let a = sec("s-a", "H", "nested", &[]);
    // The layout an older store accepted, committed by hand.
    std::fs::create_dir_all(d.path().join("councils/testville/x.md")).unwrap();
    s.write_page("staging", std::slice::from_ref(&a), &BTreeMap::new()).unwrap();
    git(d.path(), &["reset", "-q"]); // the store commits through a private index; bring the user's index to HEAD
    git(d.path(), &["mv", "councils/testville/staging.md", "councils/testville/x.md/y.md"]);
    git(d.path(), &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "legacy x.md/y"]);
    assert!(s.read("x.md/y").unwrap().is_some());
    assert!(matches!(s.write_page("x", std::slice::from_ref(&a), &BTreeMap::new()), Err(WikiError::BadPath(_))));
    let batch = [mycelium_wiki::PageWrite { path: "x".into(), attributes: BTreeMap::new(), sections: vec![a.clone()] }];
    assert!(matches!(s.write_pages(&batch, "b"), Err(WikiError::BadPath(_))), "write_pages");
    assert!(matches!(s.write_section("x", &a, None), Err(WikiError::BadPath(_))), "write_section");
    assert_eq!(s.read("x.md/y").unwrap().expect("the nested page survives").sections[0].body, "nested");
}
