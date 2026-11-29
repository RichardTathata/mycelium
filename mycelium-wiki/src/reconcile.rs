//! The **curator's reconcile** (Phase 3) — how a batch of proposals for one section is combined with
//! the section's current text into its new curated form. The single-writer curator calls this once per
//! target section per drain (see [`crate::agent`]), so a same-section conflict is resolved by *one*
//! writer holding *all* the proposals — no CRDT, no lost update.
//!
//! Two implementations:
//! - [`DirectReconciler`] (always available) — a deterministic, **lossless append-merge**: no LLM, so
//!   the corpus grows uncurated but nothing a proposer wrote is dropped. This is the honest fallback,
//!   and it is *idempotent* (re-applying an already-merged proposal is a no-op), which is what lets the
//!   curator crash mid-drain and safely re-drain.
//! - [`LlmReconciler`] (feature `llm`) — a real 3-way merge: the LLM curates the **prose** (resolve
//!   conflicts, drop redundancy, keep meaning) while heading/attributes stay code-controlled. On any
//!   backend error it falls back to the append-merge — an LLM outage degrades curation, never writes.

use std::collections::BTreeMap;

use crate::model::{Section, SectionId};

/// One proposed edit to a single section — the reconcile input (the wire proposal, minus its routing).
#[derive(Debug, Clone)]
pub struct ProposalEdit {
    pub heading:    String,
    pub body:       String,
    pub attributes: BTreeMap<String, String>,
    /// The proposing node (provenance; an LLM reconciler may weigh it, the append-merge ignores it).
    pub author:     String,
}

/// The curated result for one section — what the curator writes back.
#[derive(Debug, Clone)]
pub struct Reconciled {
    pub heading:    String,
    pub body:       String,
    pub attributes: BTreeMap<String, String>,
}

/// How the curator merges a batch of proposals for one section. Called **only** by the single-writer
/// curator, one section at a time, with every pending proposal for that section in hand.
#[async_trait::async_trait]
pub trait Reconciler: Send + Sync {
    /// Merge `proposals` (all targeting `section` on `page`) against `current` (the section as it
    /// stands in the store, or `None` for a new section) into its new curated form.
    async fn reconcile(
        &self,
        page:      &str,
        section:   &SectionId,
        current:   Option<&Section>,
        proposals: &[ProposalEdit],
    ) -> Reconciled;
}

// ── heading / attribute merge (structural, shared by both reconcilers) ──────────

/// The new heading: the last proposal's (last-writer-wins), or the current one if the batch is empty.
fn merge_heading(current: Option<&Section>, proposals: &[ProposalEdit]) -> String {
    proposals.last().map(|p| p.heading.clone())
        .or_else(|| current.map(|s| s.heading.clone()))
        .unwrap_or_default()
}

/// Attributes are join-keys / scope tags, not prose — merge them structurally (last proposal wins per
/// key), never via the LLM. Starts from the current section's attributes.
fn merge_attributes(current: Option<&Section>, proposals: &[ProposalEdit]) -> BTreeMap<String, String> {
    let mut attrs = current.map(|s| s.attributes.clone()).unwrap_or_default();
    for p in proposals {
        for (k, v) in &p.attributes { attrs.insert(k.clone(), v.clone()); }
    }
    attrs
}

// ── the always-available fallback ───────────────────────────────────────────────

/// Deterministic, lossless append-merge — the no-LLM curator. Appends each proposal body that the current
/// text does not already hold **as whole paragraphs** (ER42: not a substring test, which dropped a proposal
/// quoted inside an earlier one), less its surrounding blank lines and nothing else (its indentation is
/// kept); **idempotent** (a re-drained proposal is already held, so nothing is appended twice), which is
/// what makes crash-mid-drain safe.
#[derive(Debug, Clone, Copy, Default)]
pub struct DirectReconciler;

impl DirectReconciler {
    /// The pure merge, exposed so [`LlmReconciler`] can reuse it as its own error fallback.
    fn merge(current: Option<&Section>, proposals: &[ProposalEdit]) -> Reconciled {
        let mut body = current.map(|s| s.body.clone()).unwrap_or_default();
        for p in proposals {
            // The text as the proposer wrote it, less the blank lines around it: a first line's indentation is
            // Markdown structure (a code block), not padding (ER42).
            let piece = strip_blank_lines(&p.body);
            // Idempotency + dedup: skip a blank proposal, and one the body already holds as whole paragraphs (a
            // crash-replayed or duplicate edit).
            if piece.trim().is_empty() || holds_edit(&body, piece) { continue; }
            if body.is_empty() { body = piece.to_string(); }
            else               { body.push_str("\n\n"); body.push_str(piece); }
        }
        Reconciled {
            heading:    merge_heading(current, proposals),
            body,
            attributes: merge_attributes(current, proposals),
        }
    }
}

/// Whether `body` already holds the edit `edit_body` — the append-merge's dedupe, and the curator's test
/// for "this create proposal was already applied" (ER40). **By whole paragraph** (ER42): the edit's
/// paragraphs must appear in `body` as a run of whole paragraphs, exactly. A substring test dropped any
/// proposal whose text occurred inside the body — a statement quoted in an earlier notice, "Open." inside
/// a longer sentence — while the drain reported it applied.
///
/// The comparison (only) ignores trailing whitespace on each line and a `\r\n` line end (review round 1), so a retry
/// that differs only there adds nothing — but a Markdown hard break (two or more trailing spaces) counts (round 3);
/// indentation counts, and the stored text is the proposer's as given.
pub(crate) fn holds_edit(body: &str, edit_body: &str) -> bool {
    let edit: Vec<String> = paragraphs(edit_body).into_iter().map(normalised).collect();
    if edit.is_empty() {
        return true; // nothing to add
    }
    let body: Vec<String> = paragraphs(body).into_iter().map(normalised).collect();
    body.windows(edit.len()).any(|run| run == edit.as_slice())
}

/// A paragraph as `holds_edit` compares it: each line without its trailing whitespace (`\r` included), joined by `\n`
/// — except that a line ending in two or more spaces (a Markdown hard break, review round 3) keeps one mark of it, so
/// `a  ` and `a` differ while `a  ` and `a   ` do not.
fn normalised(paragraph: &str) -> String {
    paragraph.split('\n').map(|line| {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let hard_break = line.ends_with("  ");
        let mut out = line.trim_end().to_string();
        if hard_break {
            out.push_str("  ");
        }
        out
    }).collect::<Vec<_>>().join("\n")
}

/// `text`'s paragraphs: maximal runs of non-blank lines (a blank line is empty or whitespace only), each
/// as its exact text, indentation included, without the line break that ends it.
fn paragraphs(text: &str) -> Vec<&str> {
    paragraph_spans(text).into_iter().map(|(from, to)| &text[from..to]).collect()
}

/// The byte spans of [`paragraphs`].
fn paragraph_spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let content = content.strip_suffix('\r').unwrap_or(content);
        if content.trim().is_empty() {
            out.extend(open.take());
        } else {
            let from = open.map_or(at, |(from, _)| from);
            open = Some((from, at + content.len()));
        }
        at += line.len();
    }
    out.extend(open);
    out
}

/// `text` without its leading and trailing blank lines — and nothing else: the first line keeps its
/// indentation and the last its trailing spaces (a Markdown hard break). Empty if `text` is blank.
fn strip_blank_lines(text: &str) -> &str {
    let spans = paragraph_spans(text);
    match (spans.first(), spans.last()) {
        (Some(&(from, _)), Some(&(_, to))) => &text[from..to],
        _ => "",
    }
}

#[async_trait::async_trait]
impl Reconciler for DirectReconciler {
    async fn reconcile(
        &self, _page: &str, _section: &SectionId, current: Option<&Section>, proposals: &[ProposalEdit],
    ) -> Reconciled {
        Self::merge(current, proposals)
    }
}

// ── the LLM curator (feature `llm`) ─────────────────────────────────────────────

/// A real 3-way merge via a [`mycelium::LlmBackend`]. The LLM curates the section **body**; the heading
/// and attributes are merged structurally (code-controlled — the model does not get to invent join
/// keys). Any backend error → [`DirectReconciler`]'s append-merge, so an LLM outage degrades curation
/// but never blocks a write or loses an edit.
#[cfg(feature = "llm")]
pub struct LlmReconciler {
    backend:    std::sync::Arc<dyn mycelium::LlmBackend>,
    max_tokens: u32,
}

#[cfg(feature = "llm")]
impl LlmReconciler {
    pub fn new(backend: std::sync::Arc<dyn mycelium::LlmBackend>) -> Self {
        Self { backend, max_tokens: 2048 }
    }
    #[deprecated(since = "2.33.0", note = "no caller, test, SDK or document in the repository references it (post-360 hardening row J, 2026-10-12); kept on the 2.x line — open an issue if you use it and it will be undeprecated")]
    pub fn with_max_tokens(mut self, n: u32) -> Self { self.max_tokens = n; self }

    /// The curator's system prompt — merge, don't rewrite; preserve meaning; body only.
    const SYSTEM: &'static str = "You are the curator of a group's shared wiki. You are given the \
        current text of one section and one or more proposed edits to it. Merge the proposals into the \
        current text: resolve conflicts in favour of the most specific and recent information, remove \
        redundancy, and preserve every distinct fact. Do not invent content. Return ONLY the merged \
        section body as plain prose — no preamble, no headings, no commentary.";

    fn user_prompt(section: &SectionId, current: Option<&Section>, proposals: &[ProposalEdit]) -> String {
        let mut s = String::new();
        s.push_str(&format!("SECTION: {section}\n\nCURRENT TEXT:\n"));
        s.push_str(current.map(|c| c.body.as_str()).unwrap_or("(new section — no current text)"));
        s.push_str("\n\nPROPOSED EDITS:\n");
        for (i, p) in proposals.iter().enumerate() {
            s.push_str(&format!("--- proposal {} (from {}) ---\n{}\n", i + 1, p.author, p.body));
        }
        s.push_str("\nReturn the merged body:");
        s
    }
}

#[cfg(feature = "llm")]
#[async_trait::async_trait]
impl Reconciler for LlmReconciler {
    async fn reconcile(
        &self, _page: &str, section: &SectionId, current: Option<&Section>, proposals: &[ProposalEdit],
    ) -> Reconciled {
        let user = Self::user_prompt(section, current, proposals);
        match self.backend.complete(Self::SYSTEM, &user, self.max_tokens, 0.2).await {
            Ok(r) => Reconciled {
                heading:    merge_heading(current, proposals),
                body:       strip_blank_lines(&r.output).to_string(), // as the append-merge stores (ER42)
                attributes: merge_attributes(current, proposals),
            },
            Err(e) => {
                tracing::warn!(section = %section, error = %e, "wiki: LLM reconcile failed — append-merge fallback");
                DirectReconciler::merge(current, proposals)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sec(id: &str, body: &str) -> Section {
        Section { id: id.into(), heading: "H".into(), body: body.into(), attributes: BTreeMap::new() }
    }
    fn edit(body: &str) -> ProposalEdit {
        ProposalEdit { heading: "H".into(), body: body.into(), attributes: BTreeMap::new(), author: "n1".into() }
    }

    #[tokio::test]
    async fn direct_new_section_takes_the_proposal_body() {
        let r = DirectReconciler.reconcile("p", &"s1".into(), None, &[edit("first fact")]).await;
        assert_eq!(r.body, "first fact");
    }

    #[tokio::test]
    async fn direct_appends_distinct_edits_without_loss() {
        let cur = sec("s1", "alpha");
        let r = DirectReconciler
            .reconcile("p", &"s1".into(), Some(&cur), &[edit("beta"), edit("gamma")]).await;
        assert_eq!(r.body, "alpha\n\nbeta\n\ngamma", "every distinct edit is preserved (lossless)");
    }

    #[tokio::test]
    async fn direct_is_idempotent_on_replay() {
        // A crash-replayed proposal (body already in the current text) must not be appended twice.
        let cur = sec("s1", "alpha\n\nbeta");
        let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&cur), &[edit("beta")]).await;
        assert_eq!(r.body, "alpha\n\nbeta", "re-applying a contained edit is a no-op");
    }

    #[tokio::test]
    async fn direct_merges_attributes_last_wins() {
        let mut cur = sec("s1", "x");
        cur.attributes.insert("scope".into(), "old".into());
        let mut e = edit("y");
        e.attributes.insert("scope".into(), "new".into());
        e.attributes.insert("unit".into(), "eng".into());
        let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&cur), &[e]).await;
        assert_eq!(r.attributes.get("scope").map(String::as_str), Some("new"));
        assert_eq!(r.attributes.get("unit").map(String::as_str), Some("eng"));
    }

    // The LLM path is wired to a real backend: with mycelium's EchoBackend (returns "echo: {user}")
    // we prove the curator calls the backend and writes its output as the section body — deterministic,
    // no network. `--features llm`.
    #[cfg(feature = "llm")]
    #[tokio::test]
    async fn llm_reconciler_uses_the_backend_output_as_the_body() {
        use std::sync::Arc;
        let recon = LlmReconciler::new(Arc::new(mycelium::EchoBackend));
        let cur = sec("s1", "current text");
        let out = recon.reconcile("p", &"s1".into(), Some(&cur), &[edit("please merge this")]).await;
        assert!(out.body.starts_with("echo: "), "the backend's completion becomes the body: {}", out.body);
        assert!(out.body.contains("please merge this"), "the proposal reached the prompt");
        assert!(out.body.contains("current text"), "the current text reached the prompt (3-way)");
    }

    // ── ER42: the append-merge drops nothing a proposer wrote ───────────────────────────────────────

    /// R27: a proposal whose text occurred inside the body (here inside a quotation) was dropped as "already
    /// contained". The dedupe is by whole paragraph now.
    #[tokio::test]
    async fn a_proposal_quoted_inside_an_earlier_paragraph_is_appended() {
        let quoted = "The previous notice read \u{201c}East desk open.\u{201d} That notice was withdrawn.";
        let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", quoted)), &[edit("East desk open.")]).await;
        assert_eq!(r.body, format!("{quoted}\n\nEast desk open."));
        // A retry of the standalone notice keeps one copy.
        let again = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", &r.body)), &[edit("East desk open.")]).await;
        assert_eq!(again.body, r.body);
        // The other order keeps both (a control: it passed before).
        let rev = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", "East desk open.")), &[edit(quoted)]).await;
        assert_eq!(rev.body, format!("East desk open.\n\n{quoted}"));
    }

    /// The wider form: a short statement that occurs inside a longer sentence, in one batch.
    #[tokio::test]
    async fn a_short_statement_inside_a_longer_one_in_the_same_batch_is_kept() {
        let r = DirectReconciler
            .reconcile("p", &"s1".into(), None, &[edit("The pool is open."), edit("open.")]).await;
        assert_eq!(r.body, "The pool is open.\n\nopen.");
    }

    /// A multi-paragraph proposal already in the body as a run of whole paragraphs is a re-drain, not new text; the
    /// same paragraphs in another order, or only part of the run, are new.
    #[tokio::test]
    async fn a_multi_paragraph_proposal_dedupes_as_a_run_of_whole_paragraphs() {
        let cur = sec("s1", "alpha\n\nbeta\n\ngamma");
        let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&cur), &[edit("beta\n\ngamma")]).await;
        assert_eq!(r.body, "alpha\n\nbeta\n\ngamma");
        let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&cur), &[edit("gamma\n\nbeta")]).await;
        assert_eq!(r.body, "alpha\n\nbeta\n\ngamma\n\ngamma\n\nbeta");
    }

    /// R27 (low): the body was stored trimmed, so a Markdown code block's first line lost its indentation.
    #[tokio::test]
    async fn a_proposals_leading_indentation_is_kept() {
        let listing = "    000  Atlas\n    001  Beacon";
        let r = DirectReconciler.reconcile("p", &"s1".into(), None, &[edit(listing)]).await;
        assert_eq!(r.body, listing);
        let again = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", &r.body)), &[edit(listing)]).await;
        assert_eq!(again.body, listing, "a repeat keeps one exact copy");
        // Blank lines around it are not part of the text; a blank-only proposal is still no edit.
        let framed = DirectReconciler.reconcile("p", &"s1".into(), None, &[edit(&format!("\n  \n{listing}\n\n"))]).await;
        assert_eq!(framed.body, listing);
        let blank = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", "x")), &[edit(" \n\t\n")]).await;
        assert_eq!(blank.body, "x");
    }

    /// The LLM reconciler's fallback is the same merge (the sibling the triage names).
    #[cfg(feature = "llm")]
    #[tokio::test]
    async fn the_llm_reconcilers_fallback_keeps_a_quoted_proposal() {
        use std::sync::Arc;
        struct Down;
        #[async_trait::async_trait]
        impl mycelium::LlmBackend for Down {
            async fn complete(&self, _: &str, _: &str, _: u32, _: f32) -> Result<mycelium::LlmResult, mycelium::LlmError> {
                Err(mycelium::LlmError::Http("down".into()))
            }
        }
        let quoted = "It read \"open.\" It was withdrawn.";
        let out = LlmReconciler::new(Arc::new(Down))
            .reconcile("p", &"s1".into(), Some(&sec("s1", quoted)), &[edit("open.")]).await;
        assert_eq!(out.body, format!("{quoted}\n\nopen."));
    }

    /// ER42 review round 1: the comparison ignores trailing whitespace on a line and a `\r\n` line end, so a retry
    /// that differs only there adds nothing; the text is stored as given.
    #[tokio::test]
    async fn a_retry_differing_only_in_trailing_whitespace_or_line_ends_adds_nothing() {
        for (cur, e) in [("foo", "foo "), ("a\nb", "a \nb"), ("a\nb", "a\r\nb"), ("a\r\nb", "a\nb")] {
            let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", cur)), &[edit(e)]).await;
            assert_eq!(r.body, cur, "{cur:?} + {e:?}");
        }
        // Indentation still counts, and a new paragraph is stored exactly.
        let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", "code")), &[edit("    code")]).await;
        assert_eq!(r.body, "code\n\n    code");
        let r = DirectReconciler.reconcile("p", &"s1".into(), None, &[edit("line one  \r\nline two")]).await;
        assert_eq!(r.body, "line one  \r\nline two");
    }

    /// ER42 review round 3: a Markdown hard break (two trailing spaces) is structure, so a line with one does not
    /// compare equal to the line without it; other trailing whitespace still does not count.
    #[tokio::test]
    async fn a_trailing_hard_break_counts_in_the_comparison() {
        let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", "a\nb")), &[edit("a  \nb")]).await;
        assert_eq!(r.body, "a\nb\n\na  \nb", "a hard break is new text");
        let r = DirectReconciler.reconcile("p", &"s1".into(), Some(&sec("s1", "a  \nb")), &[edit("a   \r\nb")]).await;
        assert_eq!(r.body, "a  \nb", "a wider hard break and a CRLF are the same break");
    }
}
