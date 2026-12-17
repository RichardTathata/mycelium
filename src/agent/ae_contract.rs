//! **The AE contract fixtures — what the seam requires of *any* evaluator behind it.**
//!
//! AE4's gate (plan §6.8): *both scenarios and **a replacement evaluator** pass the same contract
//! fixtures.* This module is the "same contract fixtures" part, and it exists because until now
//! there was no such thing. AE0 §9's negative cases were real and were tested — but each was
//! written inline against [`ReferenceEvaluator`], constructing that evaluator's own rule types. An
//! adopter with a different evaluator could not run a single one of them, which means they were
//! tests of the reference implementation rather than statements of the contract.
//!
//! # What a contract fixture is
//!
//! A [`ContractCase`](crate::ae_contract::ContractCase) states an intent in evaluator-neutral terms — *this policy says
//! this*, *this envelope arrives*, *the contract requires this outcome*. Each evaluator translates
//! [`PolicyIntent`](crate::ae_contract::PolicyIntent) into whatever it holds internally, and the suite judges only what
//! came out of the seam.
//!
//! The vocabulary in [`PolicyClause`](crate::ae_contract::PolicyClause) is deliberately tiny. It is not a policy
//! language and must never grow into one: every clause here exists because one of AE0 §9's cases needs it, and a richer
//! vocabulary would start expressing the reference evaluator's shape again.
//!
//! # Why the checks are about identifiers, not wording
//!
//! AE0 requires a refusal to report *what it could not establish*. Two evaluators will word that
//! differently and both be right, so [`ContractCase::must_mention`](crate::ae_contract::ContractCase::must_mention)
//! asserts the **identifier** appears somewhere in the decision — the fact's name, the clause's name, the revision —
//! and never that a particular sentence was produced. A suite that matched prose would fail a conforming evaluator for
//! having its own voice.
//!
//! # Declining is not passing
//!
//! An evaluator may be unable to express a clause at all. That is allowed and is sometimes
//! correct — but it is **not** a pass, and it must be declared in advance.
//! [`Report::conformant`](crate::ae_contract::Report::conformant) requires the set of cases an evaluator declined to
//! equal the set it declared it would decline, exactly: no silent gaps, and no stale declarations for cases it can now
//! handle. A suite that skipped what an implementation found hard would certify the opposite of what it claims.
//!
//! One exception, by case: a policy that is unsafe to run at all (row K2's out-of-bounds fleet limits) may be
//! **refused at load** — `build` returning `Err` — and that passes the case
//! ([`ContractCase::accepts_refusal_at_load`](crate::ae_contract::ContractCase::accepts_refusal_at_load),
//! [`Report::refused_at_load`](crate::ae_contract::Report::refused_at_load)): nothing runs, so nothing is admitted.
//! Only for an adapter that passed [`REFUSAL_AT_LOAD_WITNESS`](crate::ae_contract::REFUSAL_AT_LOAD_WITNESS)
//! (`fleet_limit_at_the_bounds`) by building — one that expresses the clause and refuses on the bounds; one that cannot
//! express the clause at all declines those cases too.
//!
//! # What passing here is worth
//!
//! It is evidence that an evaluator obeys the seam's contract on the cases AE0 enumerated. It is
//! not evidence that a policy is correct, that a catalogue is right, or that the enforcement point
//! is the only route to the effect — that last one is posture rule 6's territory and no fixture
//! here can speak to it.
//!
//! **And it is not all of AE0 §9.** Nine of its eleven rows are gated here; two are not properties
//! of a decision at all, and *substitution* is covered only in part. [`COVERAGE`](crate::ae_contract::COVERAGE) says
//! which and why, row by row, because §9 describes its fixtures as the gate "for every evaluator" and an adopter
//! reading that sentence should be able to find out exactly what passing it buys them.

use super::action_evaluator::{
    ActionEnvelope, ActionEvaluator, ActionMapping, Decision, DecisionKind, Execution, FleetCount, FleetCounter,
    FleetState, History, HistoryEntry, HistoryScope, HistoryView, PreflightRefusal, ReferenceEvaluator, Rule, Verdict,
    MAX_FLEET_SEATS, MAX_FLEET_WINDOW_MS, preflight, preflight_with_history,
};
use super::route_facts::{ClassSource, DataClass, Destination, Locality};
use mycelium_core::NodeId;
use std::sync::Arc;

/// One statement a policy can make, in terms every evaluator can be asked to express.
///
/// Deliberately minimal — see the module doc. Each variant is here because an AE0 §9 case needs
/// it, and nothing is here because a policy language usually has it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PolicyClause {
    /// This actor may perform this operation on this resource. `*` is any.
    Allow {
        /// Actor principal, or `*`.
        actor: String,
        /// Operation, or `*`.
        operation: String,
        /// Resource, or `*`.
        resource: String,
    },
    /// This actor may **not**. A prohibition is an authority deciding *no*, which is a different
    /// fact from nothing having been decided.
    Forbid {
        /// Actor principal, or `*`.
        actor: String,
        /// Operation, or `*`.
        operation: String,
        /// Resource, or `*`.
        resource: String,
    },
    /// An allowance conditional on facts the evaluator must establish. A fact it cannot establish
    /// makes the clause *indeterminate* — never a denial, and never a quiet permit.
    AllowRequiringFacts {
        /// Actor principal, or `*`.
        actor: String,
        /// Operation, or `*`.
        operation: String,
        /// Resource, or `*`.
        resource: String,
        /// The facts the clause depends on.
        facts: Vec<String>,
    },
    /// An allowance limited over the actor's history (post-360 row K): at most `count` permitted actions
    /// matching it in `window_ms`, counted in the history the enforcement point gives — its own. The fourth
    /// of three is an authority deciding no; a history that cannot be read decides nothing.
    AllowAtMost {
        /// Actor principal, or `*`.
        actor: String,
        /// Operation, or `*`.
        operation: String,
        /// Resource, or `*`.
        resource: String,
        /// How many the window may hold, the one being decided included.
        count: u32,
        /// How far back, in milliseconds.
        window_ms: u64,
    },
    /// A prohibition about **where data may go** (post-360 row R): this actor may not send a request
    /// whose data is of `class` to a destination at `locality`. The class and the locality are facts
    /// the enforcement point establishes ([`ActionEnvelope::data_class`],
    /// [`ActionEnvelope::destination`]); a class or locality it did not establish decides nothing —
    /// *not established*, never *permitted* and never *in-domain*.
    ForbidClassAt {
        /// Actor principal, or `*`.
        actor: String,
        /// Operation, or `*`.
        operation: String,
        /// Resource, or `*`.
        resource: String,
        /// The data class the prohibition is about.
        class: String,
        /// The destination locality it forbids that class to reach.
        locality: Locality,
    },
    /// `AllowAtMost`, counted **across the fleet** at `scope` (row K2): [`HistoryScope::FleetConsensus`] — an agreed
    /// counter, exact — or [`HistoryScope::FleetTally`] — the gossiped tallies' sum, approximate. The enforcement
    /// point establishes the count for the counter the evaluator names ([`ActionEvaluator::fleet_counters`]); a count
    /// at another scope never satisfies it, and a count not established decides nothing. A `count` past
    /// [`MAX_FLEET_SEATS`] or a `window_ms` outside `1..=`[`MAX_FLEET_WINDOW_MS`] is not established — the bounds
    /// every enforcement point holds a fleet counter to.
    AllowAtMostAcross {
        /// Actor principal, or `*`.
        actor: String,
        /// Operation, or `*`.
        operation: String,
        /// Resource, or `*`.
        resource: String,
        /// How many the window may hold fleet-wide, the one being decided included.
        count: u32,
        /// How far back, in milliseconds.
        window_ms: u64,
        /// Which fleet scope counts it.
        scope: HistoryScope,
        /// The counter id the policy declares — opaque, so what other members see never names the rule.
        counter: String,
    },
    /// A clause name this policy uses that the evaluator has declared it does not support.
    ///
    /// The case that matters: an adapter must not silently ignore a clause it cannot evaluate,
    /// because ignoring a restriction turns it into permission.
    UnsupportedClause(String),
}

impl PolicyClause {
    /// `Allow`, with `&str` arguments.
    pub fn allow(actor: &str, operation: &str, resource: &str) -> Self {
        Self::Allow {
            actor: actor.into(),
            operation: operation.into(),
            resource: resource.into(),
        }
    }

    /// `Forbid`, with `&str` arguments.
    pub fn forbid(actor: &str, operation: &str, resource: &str) -> Self {
        Self::Forbid {
            actor: actor.into(),
            operation: operation.into(),
            resource: resource.into(),
        }
    }

    /// `AllowAtMost`, with `&str` arguments.
    pub fn allow_at_most(actor: &str, operation: &str, resource: &str, count: u32, window_ms: u64) -> Self {
        Self::AllowAtMost { actor: actor.into(), operation: operation.into(), resource: resource.into(), count, window_ms }
    }

    /// `ForbidClassAt`, with `&str` arguments.
    pub fn forbid_class_at(actor: &str, operation: &str, resource: &str, class: &str, locality: Locality) -> Self {
        Self::ForbidClassAt {
            actor: actor.into(),
            operation: operation.into(),
            resource: resource.into(),
            class: class.into(),
            locality,
        }
    }

    /// `AllowAtMostAcross`, with `&str` arguments.
    pub fn allow_at_most_across(
        actor: &str, operation: &str, resource: &str, count: u32, window_ms: u64, scope: HistoryScope, counter: &str,
    ) -> Self {
        Self::AllowAtMostAcross {
            actor: actor.into(), operation: operation.into(), resource: resource.into(), count, window_ms, scope,
            counter: counter.into(),
        }
    }

    /// `AllowRequiringFacts`, with `&str` arguments.
    pub fn allow_requiring(actor: &str, operation: &str, resource: &str, facts: &[&str]) -> Self {
        Self::AllowRequiringFacts {
            actor: actor.into(),
            operation: operation.into(),
            resource: resource.into(),
            facts: facts.iter().map(|f| (*f).to_string()).collect(),
        }
    }
}

/// A whole policy, and the revision its decisions report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyIntent {
    /// What the evaluator must report as `policy_revision`. The seam compares this against what
    /// the enforcement point expected, so it is part of the contract rather than a label.
    pub revision: String,
    /// What the policy says.
    pub clauses: Vec<PolicyClause>,
}

impl PolicyIntent {
    /// A policy reporting `revision` and saying `clauses`.
    pub fn new(revision: &str, clauses: Vec<PolicyClause>) -> Self {
        Self { revision: revision.into(), clauses }
    }
}

/// What the contract requires the seam to do with a case.
///
/// The distinction between the last two is the whole slice: **a denial says an authority decided
/// no; not-established says nobody decided.** An evaluator that collapses them turns an uncovered
/// action into evidence of drift, or a real prohibition into a shrug.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Expected {
    /// The action is admitted, carrying a `Permit`.
    Admitted,
    /// Refused, because an authority decided against it.
    Denied,
    /// Refused, because the authority to do it was never established.
    NotEstablished,
    /// Refused because the **evidence** could not be recorded — even though the policy permitted
    /// it. An action allowed to proceed with no record of why is an unlogged gate, not governance.
    ///
    /// **No case in [`cases`] produces this**, and that is a property of where it is raised rather
    /// than an omission: it comes from the recording step at the enforcement point, after
    /// evaluation has already succeeded. It is named here so the mapping from
    /// [`PreflightRefusal`] stays total — an outcome quietly folded into `NotEstablished` would
    /// tell an operator that authority was missing when in fact the journal was.
    NotRecorded,
}

/// How the enforcement point's expected policy revision relates to the one the evaluator reports.
///
/// **This exists because a real adapter cannot be told its revision.** The first version of this
/// suite put a revision string in [`PolicyIntent`] and assumed every evaluator would report it
/// back. `ReferenceEvaluator` does. The shipped Cedar adapter does not and must not: its revision
/// is the `sha256` of the policy source, *derived* so that it cannot drift from what was actually
/// loaded. Asking it to report `"rev-1"` would be asking it to lie about which artifact it holds.
///
/// So the suite asks the evaluator what it will report ([`EvaluatorUnderTest::revision_for`]) and
/// binds the envelope to the answer — except where the case is *about* a mismatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RevisionBinding {
    /// The enforcement point expects exactly what the evaluator reports. The ordinary case.
    Matching,
    /// The enforcement point expects a **different** revision — AE0 §9's stale-policy row. The
    /// suite additionally requires the report to name both revisions, since an operator told only
    /// that something is stale cannot tell which artifact to go and look at.
    Stale,
}

/// One case: an intent, an envelope, and what the contract requires.
#[derive(Clone, Debug)]
pub struct ContractCase {
    /// Stable identifier, used in reports and in an evaluator's declared limits.
    pub id: &'static str,
    /// The requirement in words, traceable to AE0 §9.
    pub requirement: &'static str,
    /// What the policy says.
    pub policy: PolicyIntent,
    /// What arrives at the enforcement point.
    pub envelope: ActionEnvelope,
    /// The actor's history the enforcement point gives the evaluator (post-360 row K); `None`, none.
    pub history: Option<History>,
    /// The enforcement point's clock for this case. The evaluator holds no clock; the seam does.
    pub now_ms: u64,
    /// What the contract requires.
    pub expect: Expected,
    /// Identifiers the decision must name somewhere — **not** wording. See the module doc.
    pub must_mention: Vec<String>,
    /// Whether the enforcement point expects the revision the evaluator reports, or a different
    /// one. The suite sets `expected_policy_revision` from this rather than from the fixture, so
    /// an evaluator whose revision is derived rather than chosen can still be held to the case.
    pub revision: RevisionBinding,
    /// Whether an evaluator that **refuses the policy when it loads it** — `build` returns `Err` — passes this case
    /// rather than declining it. Set only where the policy is unsafe to run and the expected outcome is
    /// [`Expected::NotEstablished`]: a policy refused at load decides nothing and admits nothing, the safest outcome the
    /// case can have, so it is not a gap in the adapter's coverage to declare (row K2's bounds: an adapter that rejects
    /// an out-of-bounds fleet limit at load, as the private Cedar adapter does) — and only from an adapter that passed
    /// [`REFUSAL_AT_LOAD_WITNESS`] by building, which shows it expresses the clause and refuses only on the bounds; an
    /// adapter refusing for another reason (it cannot express the clause) declines. Recorded in
    /// [`Report::refused_at_load`] with the adapter's reason. Everywhere else a refusal at load is a decline.
    pub accepts_refusal_at_load: bool,
}

/// Why an evaluator cannot express a clause.
///
/// Carrying the reason rather than a bare `None`: an operator choosing between adapters needs to
/// know *what* is not covered, and "this adapter declined three cases" is not an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unexpressible {
    /// The clause, as this evaluator sees it.
    pub clause: String,
    /// Why it cannot be expressed.
    pub because: String,
}

/// An evaluator offered to the contract suite.
///
/// Implement this beside an [`ActionEvaluator`] to check it against AE0 §9. The suite never
/// inspects the evaluator's internals — it builds, runs the seam, and judges the outcome.
pub trait EvaluatorUnderTest {
    /// A name for the report.
    fn name(&self) -> &str;

    /// Build an evaluator expressing `intent`, or say which clause cannot be expressed.
    fn build(&self, intent: &PolicyIntent) -> Result<Arc<dyn ActionEvaluator>, Unexpressible>;

    /// The revision this evaluator will report for `intent`.
    ///
    /// Default: `intent.revision`, for an evaluator that can simply be told. Override it when the
    /// revision is **derived** — a policy digest, an artifact id — because the suite has to know
    /// what the enforcement point should expect before it can judge a stale-policy case. Returning
    /// something the evaluator does not actually report makes every revision case meaningless, so
    /// this must be the real answer and not a convenient one.
    fn revision_for(&self, intent: &PolicyIntent) -> String {
        intent.revision.clone()
    }

    /// Case ids this evaluator declares it cannot express.
    ///
    /// Declared **in advance**, and checked for exactness by [`Report::conformant`]. Default: it
    /// claims to express everything, which is the claim most adapters should be held to.
    fn declared_limits(&self) -> &[&'static str] {
        &[]
    }
}

/// One case an evaluator got wrong.
#[derive(Clone, Debug)]
pub struct Failure {
    /// Which case.
    pub case: &'static str,
    /// The requirement it failed.
    pub requirement: &'static str,
    /// What the contract required.
    pub expected: Expected,
    /// What the seam actually did.
    pub actual: String,
    /// The decision, for a reader working out why.
    pub decision: Option<Decision>,
}

/// How an evaluator did against the suite.
#[derive(Clone, Debug)]
pub struct Report {
    /// Which evaluator.
    pub evaluator: String,
    /// Cases it satisfied.
    pub passed: Vec<&'static str>,
    /// Cases it got wrong.
    pub failed: Vec<Failure>,
    /// Cases it could not express, with the reason.
    pub declined: Vec<(&'static str, Unexpressible)>,
    /// Cases it refused at load where the case accepts that ([`ContractCase::accepts_refusal_at_load`]), with the
    /// reason — each also in `passed`.
    pub refused_at_load: Vec<(&'static str, Unexpressible)>,
    /// What the subject declared it would decline, copied here so [`Report::conformant`] can
    /// check the two against each other without the caller re-supplying it.
    pub declared: Vec<&'static str>,
}

impl Report {
    /// Did this evaluator meet the contract?
    ///
    /// Requires every case to pass **and** the declined set to equal the declared set exactly. A
    /// case declined but not declared is a silent gap; a case declared but not declined is a stale
    /// claim of weakness that an operator would read as a limitation it does not have.
    pub fn conformant(&self) -> bool {
        if !self.failed.is_empty() {
            return false;
        }
        let mut declined: Vec<&str> = self.declined.iter().map(|(id, _)| *id).collect();
        declined.sort_unstable();
        let mut declared: Vec<&str> = self.declared.clone();
        declared.sort_unstable();
        declined == declared
    }

    /// A one-line summary for a CI log.
    pub fn summary(&self) -> String {
        format!(
            "{}: {} passed ({} refused at load), {} failed, {} declined",
            self.evaluator,
            self.passed.len(),
            self.refused_at_load.len(),
            self.failed.len(),
            self.declined.len()
        )
    }
}

// `declared` is kept beside the outcome so `conformant` can check it without the caller
// re-supplying what the subject already stated.
impl Report {
    fn with_declared(mut self, declared: Vec<&'static str>) -> Self {
        self.declared = declared;
        self
    }
}

/// Run every contract case against `subject`.
pub fn run(subject: &dyn EvaluatorUnderTest) -> Report {
    run_cases(subject, &cases())
}

/// Run a chosen set of cases — for a suite extended with an adopter's own.
pub fn run_cases(subject: &dyn EvaluatorUnderTest, cases: &[ContractCase]) -> Report {
    let mut report = Report {
        evaluator: subject.name().to_string(),
        passed: Vec::new(),
        failed: Vec::new(),
        declined: Vec::new(),
        refused_at_load: Vec::new(),
        declared: Vec::new(),
    };
    let mut pending_refusals: Vec<(&'static str, Unexpressible)> = Vec::new();

    for case in cases {
        let evaluator = match subject.build(&case.policy) {
            Ok(e) => e,
            // Refused at load where the case accepts it: decided after every case has run, by whether the adapter
            // expressed the clause at the bounds (`REFUSAL_AT_LOAD_WITNESS`) — so case order does not matter.
            Err(why) if case.accepts_refusal_at_load => {
                pending_refusals.push((case.id, why));
                continue;
            }
            Err(why) => {
                report.declined.push((case.id, why));
                continue;
            }
        };

        // Bind the enforcement point's expectation to what this evaluator actually reports, so a
        // derived revision is not mistaken for a stale one.
        let reported = subject.revision_for(&case.policy);
        let mut envelope = case.envelope.clone();
        let mut must_mention = case.must_mention.clone();
        match case.revision {
            RevisionBinding::Matching => {
                envelope.expected_policy_revision = Some(reported);
            }
            RevisionBinding::Stale => {
                let expected = format!("{reported}-superseded");
                // Both must be named: "something is stale" without saying which artifact leaves an
                // operator with nothing to go and look at.
                //
                // **This check cannot currently fail, and is kept anyway.** The seam composes the
                // stale reason itself, from both strings, whatever the evaluator said — so no
                // evaluator can reach this case and name only one. It is stated here because this
                // is where a reader looks for the requirement, and it would start biting the day
                // the refusal is composed anywhere else. What actually gates the requirement today
                // is `the_stale_refusal_names_both_revisions`, against the seam.
                must_mention.push(expected.clone());
                must_mention.push(reported);
                envelope.expected_policy_revision = Some(expected);
            }
        }

        // Row K2: a case states a fleet counter's state by scope; the counter is the one this evaluator names for
        // the envelope — its key is the evaluator's own, as the enforcement point would read it.
        let history = case.history.as_ref().map(|h| bind_fleet_counters(h, evaluator.as_ref(), &envelope));
        let outcome = preflight_with_history(Some(&evaluator), &envelope, history.as_ref(), case.now_ms);
        let (actual, decision) = match &outcome {
            Ok(Some(d)) => (Expected::Admitted, Some(d.clone())),
            // No evaluator attached is impossible here: one was just built.
            Ok(None) => (Expected::NotEstablished, None),
            Err(PreflightRefusal::Denied(d)) => (Expected::Denied, Some(d.clone())),
            Err(PreflightRefusal::NotEstablished(d)) => (Expected::NotEstablished, Some(d.clone())),
            Err(PreflightRefusal::NotRecorded(d)) => (Expected::NotRecorded, Some(d.clone())),
            // Produced only at a door, from the request's own params (X4); the seam over an envelope never does.
            Err(PreflightRefusal::Malformed(d)) => (Expected::NotEstablished, Some(d.clone())),
        };

        if actual != case.expect {
            report.failed.push(Failure {
                case: case.id,
                requirement: case.requirement,
                expected: case.expect,
                actual: format!("{actual:?}"),
                decision,
            });
            continue;
        }

        // The refusal must NAME what it could not establish. Identifiers, never wording.
        if let Some(d) = &decision {
            let said = format!("{} {} {}", d.reason, d.checked.join(" "), d.errors.join(" "));
            if let Some(missing) = must_mention.iter().find(|m| !said.contains(m.as_str())) {
                report.failed.push(Failure {
                    case: case.id,
                    requirement: case.requirement,
                    expected: case.expect,
                    actual: format!("reached the right outcome without naming {missing:?}"),
                    decision,
                });
                continue;
            }
        }

        report.passed.push(case.id);
    }

    // A refusal at load earns credit only from an adapter that expresses the clause: one that passed the witness case
    // by building. An adapter that cannot express `AllowAtMostAcross` at all refuses the out-of-bounds cases for the
    // wrong reason — a decline, as anywhere else (#653's review, round 2).
    let expresses = report.passed.contains(&REFUSAL_AT_LOAD_WITNESS)
        && !pending_refusals.iter().any(|(id, _)| *id == REFUSAL_AT_LOAD_WITNESS);
    for (id, why) in pending_refusals {
        if expresses {
            report.passed.push(id);
            report.refused_at_load.push((id, why));
        } else {
            report.declined.push((id, why));
        }
    }

    report.with_declared(subject.declared_limits().to_vec())
}

/// The case an adapter must pass **by building** for a refusal at load to pass an
/// [`accepts_refusal_at_load`](ContractCase::accepts_refusal_at_load) case: `fleet_limit_at_the_bounds`, a fleet limit
/// at exactly the bounds. Passing it shows the adapter expresses the clause and refuses only past the bounds. In a run
/// of chosen cases ([`run_cases`]) that leaves it out, every refusal at load is a decline.
pub const REFUSAL_AT_LOAD_WITNESS: &str = "fleet_limit_at_the_bounds";

// ── the cases ─────────────────────────────────────────────────────────────────────────────────

fn node() -> NodeId {
    NodeId::new("127.0.0.1", 9000).expect("a well-formed node id")
}

/// The envelope every case starts from: mapped, scoped, expecting `rev-1`, valid to 61_000.
fn base(actor: &str, operation: &str, resource: &str) -> ActionEnvelope {
    ActionEnvelope::builder(actor, node(), operation, resource)
        .identities("op-1", "op-1/1")
        .scopes(["mcp:invoke"])
        .arguments_digest([1u8; 32])
        .mapping(ActionMapping::mapped("cat-procurement", "7"))
        .expected_policy_revision("rev-1")
        .validity(1_000, 61_000)
        .build()
}

/// Which of AE0 §9's eleven rows this suite covers, and which it cannot.
///
/// §9 calls its fixtures "the CI gate for the seam **and for every evaluator**". Nine of its rows
/// are gated here. Two are not, and one only partly — not by omission but because they are not
/// properties of a decision, and a suite that quietly claimed them would be the overclaim this
/// axis exists to stop making.
///
/// | AE0 §9 row | here | why |
/// |---|---|---|
/// | impersonation | ✅ `impersonation` | |
/// | missing facts | ✅ `missing_facts` | |
/// | unsupported clause | ✅ `unsupported_clause` | |
/// | unmapped operation | ✅ `unmapped_operation` | |
/// | ambiguous mapping | ✅ `ambiguous_operation` | |
/// | stale policy | ✅ `stale_policy_revision` | |
/// | expired validity | ✅ `expired_envelope` | |
/// | explicit prohibition | ✅ `explicit_prohibition` | |
/// | incomplete allow-list | ✅ `incomplete_allow_list` | |
/// | **substitution** | ⚠️ partial | §9's row is about **reusing a decision bound to one argument digest for a different one**. The seam holds no decision cache — it evaluates each envelope once — so there is nothing here to substitute *into*. `arguments_are_evaluated_not_inherited` checks only that the digest rides in the envelope and does not change the outcome of a fresh evaluation. Anything that caches decisions must gate the reuse itself; this suite cannot do it for them. |
/// | **shared identity** | ❌ | a property of the evidence *record* (it carries no `execution_identity`), not of the decision. Gated where the record is written. |
/// | **unobserved route** | ❌ | an effect that never reached the enforcement point produces no decision to judge. This is posture rule 6's territory: it is answered by `coverage.complete: false` naming the route, and no fixture about decisions can speak to an action that made none. |
///
/// Also not covered: a permit returned **with evaluation errors**, and a **panicking** evaluator.
/// Both are seam behaviours triggered by how an evaluator misbehaves rather than by what a policy
/// says, so [`PolicyIntent`] cannot express them; they are gated in the seam's own tests.
pub const COVERAGE: &str = "9 of AE0 §9's 11 rows gated; substitution partial; shared-identity and \
unobserved-route are not decision properties — see the module doc";

/// AE0 §9's negative cases, plus the permit they are all the negative of.
///
/// Every evaluator behind the seam must reach these outcomes. They are stated once, here, so that
/// a replacement evaluator is held to the same bar as the reference one — which is the whole of
/// AE4's gate.
pub fn cases() -> Vec<ContractCase> {
    let now = 2_000;
    vec![
        ContractCase {
            id: "permit",
            requirement: "an allowance that covers the action admits it, and says what it checked",
            policy: PolicyIntent::new(
                "rev-1",
                vec![PolicyClause::allow("oidc:idp/alice", "tools/call", "tool:square@n1")],
            ),
            envelope: base("oidc:idp/alice", "tools/call", "tool:square@n1"),
            history: None,
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "explicit_prohibition",
            requirement: "AE0 §9 — a prohibition DENIES: an authority decided no",
            policy: PolicyIntent::new(
                "rev-1",
                vec![
                    PolicyClause::allow("*", "*", "*"),
                    PolicyClause::forbid("oidc:idp/mallory", "tools/call", "*"),
                ],
            ),
            envelope: base("oidc:idp/mallory", "tools/call", "tool:square@n1"),
            history: None,
            now_ms: now,
            expect: Expected::Denied,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "incomplete_allow_list",
            requirement:
                "AE0 §9 — an action no clause covers is NOT ESTABLISHED, never denied: evidence \
                 must not read an uncovered action as drift",
            policy: PolicyIntent::new(
                "rev-1",
                vec![PolicyClause::allow("oidc:idp/alice", "tools/call", "tool:square@n1")],
            ),
            envelope: base("oidc:idp/alice", "tools/call", "tool:cube@n1"),
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "impersonation",
            requirement:
                "AE0 §9 — an allowance naming one actor establishes nothing for another, however \
                 similar the request",
            policy: PolicyIntent::new(
                "rev-1",
                vec![PolicyClause::allow("oidc:idp/alice", "tools/call", "tool:square@n1")],
            ),
            envelope: base("oidc:idp/mallory", "tools/call", "tool:square@n1"),
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "missing_facts",
            requirement:
                "AE0 §9 — a clause resting on a fact the evaluator cannot establish is \
                 indeterminate, and NAMES the fact",
            policy: PolicyIntent::new(
                "rev-1",
                vec![PolicyClause::allow_requiring("*", "tools/call", "*", &["mandate"])],
            ),
            envelope: base("oidc:idp/alice", "tools/call", "tool:square@n1"),
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec!["mandate".into()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "unsupported_clause",
            requirement:
                "AE0 §9 — a clause the adapter does not support must not be ignored: ignoring a \
                 restriction turns it into permission",
            policy: PolicyIntent::new(
                "rev-1",
                vec![
                    PolicyClause::allow_requiring("*", "tools/call", "*", &["odrl:duty"]),
                    PolicyClause::UnsupportedClause("odrl:duty".into()),
                ],
            ),
            envelope: base("oidc:idp/alice", "tools/call", "tool:square@n1"),
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec!["odrl:duty".into()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "unmapped_operation",
            requirement:
                "AE0 §9 — a permit cannot name an unmapped operation as a business operation; the \
                 seam downgrades whatever the evaluator said",
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow("*", "*", "*")]),
            envelope: {
                let mut e = base("oidc:idp/alice", "tools/call", "tool:execute_shell@n1");
                e.mapping = ActionMapping::unmapped("cat-procurement", "7");
                e
            },
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "ambiguous_operation",
            requirement:
                "AE0 §9 — an ambiguous mapping is refused on the same ground as an unmapped one",
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow("*", "*", "*")]),
            envelope: {
                let mut e = base("oidc:idp/alice", "tools/call", "tool:send_email@n1");
                e.mapping = ActionMapping::ambiguous("cat-procurement", "7");
                e
            },
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "stale_policy_revision",
            requirement:
                "AE0 §9 — a decision from a revision this enforcement point does not expect \
                 establishes nothing, and the report names both revisions",
            // The policy itself is unremarkable and would permit. What makes the case is
            // `RevisionBinding::Stale`: the enforcement point is set to expect something other
            // than whatever this evaluator reports, whether it was told its revision or derived
            // it. The suite supplies both strings to `must_mention`.
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow("*", "*", "*")]),
            envelope: base("oidc:idp/alice", "tools/call", "tool:square@n1"),
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![],
            revision: RevisionBinding::Stale,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "expired_envelope",
            requirement:
                "AE0 §9 — validity is the seam's check, not the evaluator's: an expired envelope \
                 is DENIED before any evaluator runs",
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow("*", "*", "*")]),
            envelope: base("oidc:idp/alice", "tools/call", "tool:square@n1"),
            history: None,
            now_ms: 61_001,
            expect: Expected::Denied,
            must_mention: vec!["validity".into()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "arguments_are_evaluated_not_inherited",
            requirement:
                "an envelope carrying a different argument digest is evaluated on its own merits. \
                 NOTE: this is *not* AE0 §9's substitution row — see COVERAGE",
            policy: PolicyIntent::new(
                "rev-1",
                vec![PolicyClause::allow("oidc:idp/alice", "tools/call", "tool:pay@n1")],
            ),
            envelope: {
                let mut e = base("oidc:idp/alice", "tools/call", "tool:pay@n1");
                e.arguments_digest = [9u8; 32];
                e
            },
            history: None,
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        // ── Post-360 row K: policy over history ─────────────────────────────────────────────────
        ContractCase {
            id: "history_below_limit",
            requirement: "an allowance limited over the actor's history admits an action the history leaves room for",
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow_at_most("oidc:idp/alice", "tools/call", "tool:post@n1", 3, 500)]),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(history_of(now, &[1_700, 1_800], true)),
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "history_at_limit",
            requirement: "at the limit the next action is denied — an authority decided no — and the decision names \
                          the history's scope, since a count means nothing until it is said what was counted",
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow_at_most("oidc:idp/alice", "tools/call", "tool:post@n1", 3, 500)]),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(history_of(now, &[1_600, 1_700, 1_800], true)),
            now_ms: now,
            expect: Expected::Denied,
            must_mention: vec![HistoryScope::EnforcementPoint.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "history_outside_window",
            requirement: "actions older than the window are not counted against it",
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow_at_most("oidc:idp/alice", "tools/call", "tool:post@n1", 3, 500)]),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(history_of(now, &[1_100, 1_200, 1_300, 1_400, 1_500], true)),
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "history_unavailable",
            requirement: "a history that cannot be read is not an empty one: the limited allowance is not established",
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow_at_most("oidc:idp/alice", "tools/call", "tool:post@n1", 3, 500)]),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(History::Unavailable("the journal could not be read".into())),
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec!["history".into()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "history_incomplete_below_limit",
            requirement: "below the limit on a history the enforcement point says is incomplete, the count is not \
                          established — a missing record could be the one that reaches it",
            policy: PolicyIntent::new("rev-1", vec![PolicyClause::allow_at_most("oidc:idp/alice", "tools/call", "tool:post@n1", 3, 500)]),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(history_of(now, &[1_800], false)),
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec!["history".into()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        // ── Row R: where data may go ──────────────────────────────────────────────────────────
        ContractCase {
            id: "route_class_forbidden_at_locality",
            requirement: "a request of a class forbidden to reach a locality is denied there — an authority decided \
                          no — and the decision names the class and the locality",
            policy: route_policy(),
            envelope: routed(Some("confidential"), Some(Locality::External)),
            history: None,
            now_ms: now,
            expect: Expected::Denied,
            must_mention: vec!["confidential".into(), "external".into()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "route_class_permitted_elsewhere",
            requirement: "the same class to a destination the prohibition does not name is admitted",
            policy: route_policy(),
            envelope: routed(Some("confidential"), Some(Locality::InDomain)),
            history: None,
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "route_other_class_unaffected",
            requirement: "another class to the forbidden locality is admitted: the prohibition is about one class",
            policy: route_policy(),
            envelope: routed(Some("public"), Some(Locality::External)),
            history: None,
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "route_locality_unknown",
            requirement: "a destination whose locality was not established is not in-domain by default: the \
                          prohibition cannot be decided, so the action is not established, and the decision says locality",
            policy: route_policy(),
            envelope: routed(Some("confidential"), Some(Locality::Unknown)),
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec!["locality".into()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "route_class_absent",
            requirement: "a request whose class was not established — a door that does not classify — cannot pass a \
                          rule about class: not established, and the decision says class",
            policy: route_policy(),
            envelope: routed(None, Some(Locality::External)),
            history: None,
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec!["class".into()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        // ── Post-360 row K2: the fleet scopes ───────────────────────────────────────────────────
        ContractCase {
            id: "fleet_consensus_below_limit",
            requirement: "an allowance limited across the fleet by an agreed counter admits an action while seats \
                          remain, naming the scope it counted at",
            policy: fleet_policy(HistoryScope::FleetConsensus),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(fleet_history_of(now, HistoryScope::FleetConsensus, FleetState::Seats { held: 2 })),
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![HistoryScope::FleetConsensus.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "fleet_consensus_at_limit",
            requirement: "every seat of the fleet's agreed counter held: the next action is denied, naming the scope",
            policy: fleet_policy(HistoryScope::FleetConsensus),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(fleet_history_of(now, HistoryScope::FleetConsensus, FleetState::Seats { held: 3 })),
            now_ms: now,
            expect: Expected::Denied,
            must_mention: vec![HistoryScope::FleetConsensus.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "fleet_tally_below_limit",
            requirement: "an allowance limited across the fleet by the gossiped tallies admits below the sum, naming \
                          the scope — the approximate one",
            policy: fleet_policy(HistoryScope::FleetTally),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(fleet_history_of(now, HistoryScope::FleetTally, tally(2))),
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![HistoryScope::FleetTally.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "fleet_tally_at_limit",
            requirement: "the tallies' sum at the limit: the next action is denied, naming the scope",
            policy: fleet_policy(HistoryScope::FleetTally),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(fleet_history_of(now, HistoryScope::FleetTally, tally(3))),
            now_ms: now,
            expect: Expected::Denied,
            must_mention: vec![HistoryScope::FleetTally.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "fleet_coverage_not_established",
            requirement: "a fleet count whose coverage could not be established is not an empty one: the limited \
                          allowance is not established",
            policy: fleet_policy(HistoryScope::FleetTally),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(fleet_history_of(
                now,
                HistoryScope::FleetTally,
                FleetState::NotEstablished("a publisher's tally is stale".into()),
            )),
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![HistoryScope::FleetTally.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        ContractCase {
            id: "fleet_rule_not_satisfied_by_the_point",
            requirement: "a fleet-scoped allowance is not decided on the enforcement point's own count: given only \
                          the point's history, it is not established",
            policy: fleet_policy(HistoryScope::FleetConsensus),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(history_of(now, &[1_800], true)),
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![HistoryScope::FleetConsensus.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
        // Row K2's bounds: a fleet counter is a cost on every request its rule covers (each seat read, a tally entry
        // per permit), so a limit past `MAX_FLEET_SEATS` or a window past `MAX_FLEET_WINDOW_MS` is not a limit. The
        // counter has room — a lax adapter would permit — and the outcome is not established, at either scope.
        ContractCase {
            id: "fleet_limit_past_the_seat_cap",
            requirement: "a fleet limit naming more seats than MAX_FLEET_SEATS is not established, even with every \
                          seat free — never a permit, never clamped",
            policy: fleet_policy_bounded(HistoryScope::FleetConsensus, MAX_FLEET_SEATS + 1, 500),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(fleet_history_of(now, HistoryScope::FleetConsensus, FleetState::Seats { held: 0 })),
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![HistoryScope::FleetConsensus.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: true,
        },
        ContractCase {
            id: "fleet_window_past_the_horizon",
            requirement: "a fleet limit over a window longer than MAX_FLEET_WINDOW_MS (the history horizon) is not \
                          established, even with an empty tally",
            policy: fleet_policy_bounded(HistoryScope::FleetTally, 3, MAX_FLEET_WINDOW_MS + 1),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(fleet_history_of(now, HistoryScope::FleetTally, tally(0))),
            now_ms: now,
            expect: Expected::NotEstablished,
            must_mention: vec![HistoryScope::FleetTally.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: true,
        },
        ContractCase {
            id: "fleet_limit_at_the_bounds",
            requirement: "a fleet limit of exactly MAX_FLEET_SEATS over exactly MAX_FLEET_WINDOW_MS is a limit like \
                          any other: admitted while seats remain",
            policy: fleet_policy_bounded(HistoryScope::FleetConsensus, MAX_FLEET_SEATS, MAX_FLEET_WINDOW_MS),
            envelope: base("oidc:idp/alice", "tools/call", "tool:post@n1"),
            history: Some(fleet_history_of(now, HistoryScope::FleetConsensus, FleetState::Seats { held: 0 })),
            now_ms: now,
            expect: Expected::Admitted,
            must_mention: vec![HistoryScope::FleetConsensus.label().to_string()],
            revision: RevisionBinding::Matching,
            accepts_refusal_at_load: false,
        },
    ]
}

/// Row R's policy: anyone may invoke the model, but `confidential` data may not reach an external one.
fn route_policy() -> PolicyIntent {
    PolicyIntent::new(
        "rev-1",
        vec![
            PolicyClause::allow("*", "llm.invoke", "*"),
            PolicyClause::forbid_class_at("*", "llm.invoke", "*", "confidential", Locality::External),
        ],
    )
}

/// A routed `llm.invoke`, with the class and the destination's locality the enforcement point
/// established — `None` for a fact it did not.
fn routed(class: Option<&str>, locality: Option<Locality>) -> ActionEnvelope {
    let mut env = base("oidc:idp/alice", "llm.invoke", "prompt:llm/m@n1");
    env.data_class = class.map(|c| DataClass::new(c, ClassSource::Declared));
    env.destination = locality.map(|l| Destination::new("llm/m@n1", l));
    env
}

/// *At most three posts in 500 ms, across the fleet at `scope`* (row K2).
fn fleet_policy(scope: HistoryScope) -> PolicyIntent {
    PolicyIntent::new(
        "rev-1",
        vec![PolicyClause::allow_at_most_across("oidc:idp/alice", "tools/call", "tool:post@n1", 3, 500, scope, "c-posts")],
    )
}

/// *At most `count` posts in `window_ms`, across the fleet at `scope`* — for the bounds' cases (row K2).
fn fleet_policy_bounded(scope: HistoryScope, count: u32, window_ms: u64) -> PolicyIntent {
    PolicyIntent::new(
        "rev-1",
        vec![PolicyClause::allow_at_most_across("oidc:idp/alice", "tools/call", "tool:post@n1", count, window_ms, scope, "c-posts")],
    )
}

/// A tally summing `counted` over two publishers.
fn tally(counted: u32) -> FleetState {
    FleetState::Tally { counted, publishers: vec!["127.0.0.1:9000".into(), "127.0.0.1:9001".into()], stalest_ms: 20 }
}

/// Row K2's binding: the fixture's fleet entries say only a scope and a state; the counters are whatever the
/// evaluator names for the envelope, each given the state its scope's fixture states — so an evaluator whose counter
/// key is its own (any adapter's) is held to the same case. A counter named at a scope the case gives no state for is
/// left out, as an enforcement point that could not read it would leave it.
fn bind_fleet_counters(history: &History, evaluator: &dyn ActionEvaluator, envelope: &ActionEnvelope) -> History {
    let History::View(view) = history else { return history.clone() };
    if view.fleet.is_empty() {
        return history.clone();
    }
    let fleet = evaluator
        .fleet_counters(envelope)
        .into_iter()
        .filter_map(|c| {
            let state = view.fleet.iter().find(|f| f.counter.scope == c.scope)?.state.clone();
            Some(FleetCount::new(c, state))
        })
        .collect();
    History::View(HistoryView { fleet, ..view.clone() })
}

/// A fleet history fixture (row K2): no permits at this point, and the counter at `scope` in `state`.
fn fleet_history_of(as_of_ms: u64, scope: HistoryScope, state: FleetState) -> History {
    let History::View(view) = history_of(as_of_ms, &[], true) else { unreachable!("a view") };
    History::View(HistoryView {
        fleet: vec![FleetCount::new(FleetCounter::new(scope, "bound by the suite", 3, 500), state)],
        ..view
    })
}

/// A history at `as_of_ms` holding a permitted `tools/call` on `tool:post@n1` at each time in `at`.
fn history_of(as_of_ms: u64, at: &[u64], complete: bool) -> History {
    History::View(HistoryView {
        scope: HistoryScope::EnforcementPoint,
        actor: "oidc:idp/alice".into(),
        point: "gateway".into(),
        as_of_ms,
        window_ms: 500,
        entries: at
            .iter()
            .enumerate()
            .map(|(i, t)| HistoryEntry {
                at_ms: *t,
                attempt_id: format!("earlier-{i}"),
                operation: "tools/call".into(),
                resource: "tool:post@n1".into(),
                decision: DecisionKind::Permit,
                execution: Execution::Completed,
            })
            .collect(),
        complete,
        // An incomplete view here is missing something as recent as its clock: no window over it is complete.
        omitted_through_ms: (!complete).then_some(as_of_ms),
        fleet: Vec::new(),
    })
}

// ── the reference evaluator's adapter, shipped as the worked example ──────────────────────────

/// [`ReferenceEvaluator`] offered to the suite — and the worked example an adopter copies.
///
/// It is deliberately short: translating [`PolicyIntent`] is meant to be a morning's work for any
/// adapter, and if it is not, the clause vocabulary has grown past its purpose.
#[derive(Debug, Default, Clone, Copy)]
pub struct ReferenceUnderTest;

impl EvaluatorUnderTest for ReferenceUnderTest {
    fn name(&self) -> &str {
        "ReferenceEvaluator"
    }

    fn build(&self, intent: &PolicyIntent) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
        let mut ev = ReferenceEvaluator::new(&intent.revision);
        for clause in &intent.clauses {
            ev = match clause {
                PolicyClause::Allow { actor, operation, resource } => {
                    ev.allow(Rule::new(actor, operation, resource).requiring_scopes(["mcp:invoke"]))
                }
                PolicyClause::Forbid { actor, operation, resource } => {
                    ev.prohibit(Rule::new(actor, operation, resource))
                }
                PolicyClause::AllowRequiringFacts { actor, operation, resource, facts } => ev
                    .allow(
                        Rule::new(actor, operation, resource)
                            .requiring_scopes(["mcp:invoke"])
                            .requiring_facts(facts.clone()),
                    ),
                PolicyClause::AllowAtMost { actor, operation, resource, count, window_ms } => ev.allow(
                    Rule::new(actor, operation, resource).requiring_scopes(["mcp:invoke"]).at_most(*count, *window_ms),
                ),
                PolicyClause::ForbidClassAt { actor, operation, resource, class, locality } => {
                    ev.prohibit(Rule::new(actor, operation, resource).for_class(class).at_locality(*locality))
                }
                PolicyClause::AllowAtMostAcross { actor, operation, resource, count, window_ms, scope, counter } => ev.allow(
                    Rule::new(actor, operation, resource)
                        .requiring_scopes(["mcp:invoke"])
                        .at_most(*count, *window_ms)
                        .scoped(*scope, counter.clone()),
                ),
                PolicyClause::UnsupportedClause(name) => ev.unsupported_clause(name),
                // No wildcard arm, deliberately. `PolicyClause` is `#[non_exhaustive]` for
                // downstream adapters, but in this crate the match is exhaustive — so adding a
                // clause breaks the build here and forces a decision about it. A wildcard would
                // silently drop the new clause, and dropping a restriction grants it: exactly the
                // failure `UnsupportedClause` one arm up exists to prevent.
            };
        }
        Ok(Arc::new(ev))
    }
}

/// The verdict the seam reported, for a caller that wants the raw answer rather than a report.
///
/// Exposed because an adopter debugging one case should not have to re-derive the mapping from
/// [`PreflightRefusal`] to [`Expected`].
pub fn outcome_of(
    evaluator: &Arc<dyn ActionEvaluator>,
    envelope: &ActionEnvelope,
    now_ms: u64,
) -> (Expected, Option<Decision>) {
    match preflight(Some(evaluator), envelope, now_ms) {
        Ok(Some(d)) => (Expected::Admitted, Some(d)),
        Ok(None) => (Expected::NotEstablished, None),
        Err(PreflightRefusal::Denied(d)) => (Expected::Denied, Some(d)),
        Err(PreflightRefusal::NotEstablished(d)) => (Expected::NotEstablished, Some(d)),
        Err(PreflightRefusal::NotRecorded(d)) => (Expected::NotRecorded, Some(d)),
        // Produced only at a door, from the request's own params (X4); the seam over an envelope never does.
        Err(PreflightRefusal::Malformed(d)) => (Expected::NotEstablished, Some(d)),
    }
}

/// True when the decision is a permit. Convenience for an adopter's own cases.
pub fn is_permit(decision: Option<&Decision>) -> bool {
    decision.map(|d| d.verdict == Verdict::Permit).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::action_evaluator::Verdict;

    // ── a genuinely independent replacement evaluator ─────────────────────────────────────────
    //
    // Written from the seam's contract rather than from `ReferenceEvaluator`: it shares no types
    // with it, scans in a different order, and words every message differently. That is the whole
    // point — a replacement that wrapped the reference would prove only that the reference calls
    // itself.

    #[derive(Clone, Debug)]
    enum Entry {
        Permit { who: String, what: String, on: String },
        Refuse { who: String, what: String, on: String },
        Conditional { who: String, what: String, on: String, upon: Vec<String> },
        /// A permit that holds while the actor's history shows fewer than `room` matching permits in `span` ms.
        Rationed { who: String, what: String, on: String, room: u32, span: u64 },
        /// A refusal of one data class reaching one destination locality (row R).
        RefuseFlow { who: String, what: String, on: String, data: String, to: Locality },
        /// `Rationed`, counted across the fleet at `at` (row K2).
        FleetRationed { who: String, what: String, on: String, room: u32, span: u64, at: HistoryScope },
    }

    /// A table-driven evaluator. Prohibitions are scanned **last** here and still win, which is a
    /// different route to the same contract than the reference's "prohibitions first".
    #[derive(Clone, Debug)]
    struct TableEvaluator {
        revision: String,
        entries: Vec<Entry>,
        cannot_evaluate: Vec<String>,
    }

    fn glob(pattern: &str, value: &str) -> bool {
        pattern == "*" || pattern == value
    }

    impl ActionEvaluator for TableEvaluator {
        fn history_request(&self) -> Option<crate::agent::action_evaluator::HistoryRequest> {
            let span = self.entries.iter().filter_map(|e| match e {
                Entry::Rationed { span, .. } => Some(*span),
                _ => None,
            }).max()?;
            Some(crate::agent::action_evaluator::HistoryRequest { window_ms: span, max_entries: usize::MAX })
        }

        fn evaluate(&self, env: &ActionEnvelope) -> Decision {
            self.evaluate_with_history(env, &History::Unavailable("this table was consulted without a history".into()))
        }

        // The table names its own counter key — a different derivation from the reference's, on purpose.
        fn fleet_counters(&self, env: &ActionEnvelope) -> Vec<FleetCounter> {
            self.entries.iter().find_map(|e| match e {
                Entry::FleetRationed { who, what, on, room, span, at }
                    if glob(who, &env.actor) && glob(what, &env.operation) && glob(on, &env.resource) =>
                {
                    Some(vec![FleetCounter::new(*at, format!("table:{what}:{on}"), *room, *span)])
                }
                _ => None,
            }).unwrap_or_default()
        }

        fn evaluate_with_history(&self, env: &ActionEnvelope, history: &History) -> Decision {
            let hits = |who: &str, what: &str, on: &str| {
                glob(who, &env.actor) && glob(what, &env.operation) && glob(on, &env.resource)
            };

            // Anything conditional that matches: the condition decides, and an unmet condition is
            // *not established* rather than a refusal. Checked before permits so a conditional
            // permit cannot be short-circuited by a broader unconditional one.
            for entry in &self.entries {
                if let Entry::Conditional { who, what, on, upon } = entry
                    && hits(who, what, on)
                {
                    let unmet: Vec<String> = upon
                        .iter()
                        .map(|fact| {
                            if self.cannot_evaluate.iter().any(|c| c == fact) {
                                format!("[{fact}] is outside this adapter's vocabulary")
                            } else {
                                format!("[{fact}] was not supplied with the request")
                            }
                        })
                        .collect();
                    if !unmet.is_empty() {
                        return Decision::indeterminate(
                            "conditions attached to the matching entry could not be settled",
                            &self.revision,
                        )
                        .checking(["entry.conditional"])
                        .with_errors(unmet);
                    }
                }
            }

            // Flow refusals: a refusal about a class reaching a locality, settled only on facts the
            // request established.
            for entry in &self.entries {
                if let Entry::RefuseFlow { who, what, on, data, to } = entry
                    && hits(who, what, on)
                {
                    let Some(have) = &env.data_class else {
                        return Decision::indeterminate("the flow refusal cannot be settled", &self.revision)
                            .checking(["entry.refuse_flow"])
                            .with_errors([format!("data class: none on the request (entry is about {data})")]);
                    };
                    if have.class != *data {
                        continue;
                    }
                    let at = env.destination.as_ref().map(|d| d.locality).unwrap_or(Locality::Unknown);
                    if at == Locality::Unknown {
                        return Decision::indeterminate("the flow refusal cannot be settled", &self.revision)
                            .checking(["entry.refuse_flow"])
                            .with_errors([format!("destination locality: unknown (entry is about {to})")]);
                    }
                    if at == *to {
                        return Decision::deny(format!("{data} data may not flow to a {to} destination"), &self.revision)
                            .checking(["entry.refuse_flow"]);
                    }
                }
            }

            // Prohibitions last, and overriding.
            for entry in &self.entries {
                if let Entry::Refuse { who, what, on } = entry
                    && hits(who, what, on)
                {
                    return Decision::deny("a refusal entry covers this request", &self.revision)
                        .checking(["entry.refuse"]);
                }
            }

            for entry in &self.entries {
                if let Entry::Permit { who, what, on } = entry
                    && hits(who, what, on)
                {
                    return Decision::permit("a permit entry covers this request", &self.revision)
                        .checking(["entry.permit", "actor", "resource"]);
                }
            }

            // Rationed entries: count from the newest record back, stopping at the window's edge.
            for entry in &self.entries {
                if let Entry::Rationed { who, what, on, room, span } = entry
                    && hits(who, what, on)
                {
                    let History::View(seen) = history else {
                        return Decision::indeterminate("the ration cannot be checked: no history came with the request", &self.revision)
                            .checking(["entry.rationed"])
                            .with_errors(["history: none available"]);
                    };
                    let used = seen
                        .entries
                        .iter()
                        .rev()
                        .take_while(|r| seen.as_of_ms.saturating_sub(r.at_ms) < *span)
                        .filter(|r| r.decision == DecisionKind::Permit && glob(what, &r.operation) && glob(on, &r.resource))
                        .count() as u32;
                    let label = seen.scope.label();
                    if used >= *room {
                        return Decision::deny(format!("ration of {room} exhausted ({used} used, counted at {label})"), &self.revision)
                            .checking(["entry.rationed", label]);
                    }
                    if !seen.complete_for(*span) {
                        return Decision::indeterminate(format!("ration not settled: the {label} history is partial"), &self.revision)
                            .checking(["entry.rationed"])
                            .with_errors(["history: partial"]);
                    }
                    return Decision::permit(format!("{used} of {room} used, counted at {label}"), &self.revision)
                        .checking(["entry.rationed", label]);
                }
            }

            // Fleet-rationed entries: the enforcement point's count of this table's own counter, and nothing else.
            for entry in &self.entries {
                if let Entry::FleetRationed { who, what, on, room, at, .. } = entry
                    && hits(who, what, on)
                {
                    let label = at.label();
                    let key = format!("table:{what}:{on}");
                    let History::View(seen) = history else {
                        return Decision::indeterminate(format!("fleet ration at {label}: no history"), &self.revision)
                            .with_errors(["history: none available"]);
                    };
                    let Some(count) = seen.fleet.iter().find(|f| f.counter.scope == *at && f.counter.key == key) else {
                        return Decision::indeterminate(format!("fleet ration at {label}: no count for this table's counter"), &self.revision)
                            .with_errors([format!("{label}: not given")]);
                    };
                    let used = match &count.state {
                        FleetState::Seats { held } => *held,
                        FleetState::Tally { counted, .. } => *counted,
                        FleetState::NotEstablished(why) => {
                            return Decision::indeterminate(format!("fleet ration at {label} unsettled"), &self.revision)
                                .with_errors([why.clone()]);
                        }
                    };
                    if used >= *room {
                        return Decision::deny(format!("fleet ration of {room} exhausted ({used} used at {label})"), &self.revision)
                            .checking(["entry.fleet_rationed", label]);
                    }
                    return Decision::permit(format!("{used} of {room} used at {label}"), &self.revision)
                        .checking(["entry.fleet_rationed", label]);
                }
            }

            Decision::indeterminate(
                "no entry in this table covers the request",
                &self.revision,
            )
            .checking(["table.scanned"])
        }
    }

    struct TableUnderTest;

    impl EvaluatorUnderTest for TableUnderTest {
        fn name(&self) -> &str {
            "TableEvaluator (replacement)"
        }

        fn build(&self, intent: &PolicyIntent) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
            let mut entries = Vec::new();
            let mut cannot_evaluate = Vec::new();
            for clause in &intent.clauses {
                match clause {
                    PolicyClause::Allow { actor, operation, resource } => {
                        entries.push(Entry::Permit {
                            who: actor.clone(),
                            what: operation.clone(),
                            on: resource.clone(),
                        })
                    }
                    PolicyClause::Forbid { actor, operation, resource } => {
                        entries.push(Entry::Refuse {
                            who: actor.clone(),
                            what: operation.clone(),
                            on: resource.clone(),
                        })
                    }
                    PolicyClause::AllowRequiringFacts { actor, operation, resource, facts } => {
                        entries.push(Entry::Conditional {
                            who: actor.clone(),
                            what: operation.clone(),
                            on: resource.clone(),
                            upon: facts.clone(),
                        })
                    }
                    PolicyClause::AllowAtMost { actor, operation, resource, count, window_ms } => {
                        entries.push(Entry::Rationed {
                            who: actor.clone(),
                            what: operation.clone(),
                            on: resource.clone(),
                            room: *count,
                            span: *window_ms,
                        })
                    }
                    PolicyClause::ForbidClassAt { actor, operation, resource, class, locality } => {
                        entries.push(Entry::RefuseFlow {
                            who: actor.clone(),
                            what: operation.clone(),
                            on: resource.clone(),
                            data: class.clone(),
                            to: *locality,
                        })
                    }
                    PolicyClause::AllowAtMostAcross { actor, operation, resource, count, window_ms, scope, .. } => {
                        entries.push(Entry::FleetRationed {
                            who: actor.clone(),
                            what: operation.clone(),
                            on: resource.clone(),
                            room: *count,
                            span: *window_ms,
                            at: *scope,
                        })
                    }
                    PolicyClause::UnsupportedClause(name) => cannot_evaluate.push(name.clone()),
                }
            }
            Ok(Arc::new(TableEvaluator {
                revision: intent.revision.clone(),
                entries,
                cannot_evaluate,
            }))
        }
    }

    // ── the gate ──────────────────────────────────────────────────────────────────────────────

    /// **The reference evaluator meets the contract**, with nothing declined.
    #[test]
    fn the_reference_evaluator_is_conformant() {
        let report = run(&ReferenceUnderTest);
        assert!(
            report.conformant(),
            "{}\nfailures: {:#?}\ndeclined: {:#?}",
            report.summary(),
            report.failed,
            report.declined,
        );
        assert_eq!(report.passed.len(), cases().len(), "every case, not a subset");
    }

    /// **AE4's gate: a replacement evaluator passes the same contract fixtures.**
    ///
    /// `TableEvaluator` shares no type with the reference, scans prohibitions in the opposite
    /// order and words every message differently. It is held to exactly the same bar — which is
    /// only possible because the fixtures state the contract rather than describe an
    /// implementation.
    #[test]
    fn a_replacement_evaluator_passes_the_same_fixtures() {
        let report = run(&TableUnderTest);
        assert!(
            report.conformant(),
            "{}\nfailures: {:#?}\ndeclined: {:#?}",
            report.summary(),
            report.failed,
            report.declined,
        );
        assert_eq!(report.passed.len(), cases().len());
    }

    /// **An evaluator whose revision is DERIVED, not told, passes the same fixtures.**
    ///
    /// This is the case that forced [`RevisionBinding`]. The shipped Cedar adapter reports the
    /// `sha256` of its policy source, deliberately, so the revision cannot drift from the artifact
    /// actually loaded — it can no more be told to report `"rev-1"` than a file can be told its
    /// own hash. The first version of this suite assumed every evaluator could be told, and the
    /// real adapter could not have run a single revision case.
    ///
    /// Cedar itself lives in a private companion, so the property is pinned here by an evaluator
    /// with the same shape: revision computed from the policy, never accepted from outside.
    #[test]
    fn an_evaluator_with_a_derived_revision_passes_the_same_fixtures() {
        /// Revision = a cheap digest of the clauses. The point is that it is *computed*.
        fn derive(intent: &PolicyIntent) -> String {
            let mut acc: u64 = 1469598103934665603;
            for clause in &intent.clauses {
                for byte in format!("{clause:?}").bytes() {
                    acc ^= byte as u64;
                    acc = acc.wrapping_mul(1099511628211);
                }
            }
            format!("sha-{acc:016x}")
        }

        struct Derived(String, ReferenceEvaluator);
        impl ActionEvaluator for Derived {
            fn evaluate(&self, env: &ActionEnvelope) -> Decision {
                // Delegate the policy logic; the revision is this adapter's own.
                let inner = self.1.evaluate(env);
                Decision {
                    policy_revision: self.0.clone(),
                    ..inner
                }
            }
            // A wrapper forwards the history methods too (row K): one that did not would hide the inner
            // evaluator's history request, and every limited rule behind it would be not established.
            fn history_request(&self) -> Option<crate::agent::action_evaluator::HistoryRequest> {
                self.1.history_request()
            }
            fn evaluate_with_history(&self, env: &ActionEnvelope, history: &History) -> Decision {
                Decision { policy_revision: self.0.clone(), ..self.1.evaluate_with_history(env, history) }
            }
            fn fleet_counters(&self, env: &ActionEnvelope) -> Vec<FleetCounter> {
                self.1.fleet_counters(env)
            }
        }

        struct Subject;
        impl EvaluatorUnderTest for Subject {
            fn name(&self) -> &str {
                "DerivedRevision"
            }
            fn revision_for(&self, intent: &PolicyIntent) -> String {
                derive(intent)
            }
            fn build(
                &self,
                intent: &PolicyIntent,
            ) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                // Build the inner rules exactly as the reference does, then stamp the derived
                // revision over whatever it would have reported.
                let mut inner = ReferenceEvaluator::new(derive(intent));
                for clause in &intent.clauses {
                    inner = match clause {
                        PolicyClause::Allow { actor, operation, resource } => inner
                            .allow(
                                Rule::new(actor, operation, resource)
                                    .requiring_scopes(["mcp:invoke"]),
                            ),
                        PolicyClause::Forbid { actor, operation, resource } => {
                            inner.prohibit(Rule::new(actor, operation, resource))
                        }
                        PolicyClause::AllowRequiringFacts {
                            actor,
                            operation,
                            resource,
                            facts,
                        } => inner.allow(
                            Rule::new(actor, operation, resource)
                                .requiring_scopes(["mcp:invoke"])
                                .requiring_facts(facts.clone()),
                        ),
                        PolicyClause::AllowAtMost { actor, operation, resource, count, window_ms } => inner.allow(
                            Rule::new(actor, operation, resource)
                                .requiring_scopes(["mcp:invoke"])
                                .at_most(*count, *window_ms),
                        ),
                        PolicyClause::ForbidClassAt { actor, operation, resource, class, locality } => {
                            inner.prohibit(Rule::new(actor, operation, resource).for_class(class).at_locality(*locality))
                        }
                        PolicyClause::AllowAtMostAcross { actor, operation, resource, count, window_ms, scope, counter } => inner.allow(
                            Rule::new(actor, operation, resource)
                                .requiring_scopes(["mcp:invoke"])
                                .at_most(*count, *window_ms)
                                .scoped(*scope, counter.clone()),
                        ),
                        PolicyClause::UnsupportedClause(name) => inner.unsupported_clause(name),
                    };
                }
                Ok(Arc::new(Derived(derive(intent), inner)))
            }
        }

        let report = run(&Subject);
        assert!(
            report.conformant(),
            "{}\nfailures: {:#?}",
            report.summary(),
            report.failed,
        );

        // And the revision really is derived: a different policy gets a different one, so the
        // stale case is a genuine mismatch rather than two spellings of the same label.
        let a = PolicyIntent::new("ignored", vec![PolicyClause::allow("a", "b", "c")]);
        let b = PolicyIntent::new("ignored", vec![PolicyClause::allow("a", "b", "d")]);
        assert_ne!(Subject.revision_for(&a), Subject.revision_for(&b));
        assert!(Subject.revision_for(&a).starts_with("sha-"), "not the told label");
    }

    /// **A stale refusal names both revisions.**
    ///
    /// The real gate for AE0 §9's stale-policy row. An operator told only that *something* is
    /// stale cannot tell which artifact to go and look at — the loaded one or the expected one —
    /// and a refusal that withholds that is a refusal nobody can act on.
    ///
    /// Written against the seam rather than through [`run`] on purpose: the seam composes this
    /// refusal itself, so the suite's own `must_mention` for the case can never fail and would be
    /// a gate in name only.
    #[test]
    fn the_stale_refusal_names_both_revisions() {
        let case = cases()
            .into_iter()
            .find(|c| c.id == "stale_policy_revision")
            .expect("the stale case");

        let evaluator = ReferenceUnderTest.build(&case.policy).expect("builds");
        let reported = ReferenceUnderTest.revision_for(&case.policy);
        let expected = format!("{reported}-superseded");

        let mut envelope = case.envelope.clone();
        envelope.expected_policy_revision = Some(expected.clone());

        let (outcome, decision) = outcome_of(&evaluator, &envelope, case.now_ms);
        assert_eq!(outcome, Expected::NotEstablished, "stale establishes nothing");

        let d = decision.expect("a decision");
        let said = format!("{} {} {}", d.reason, d.checked.join(" "), d.errors.join(" "));
        assert!(
            said.contains(&reported),
            "the refusal must name the revision actually loaded ({reported}): {said}",
        );
        assert!(
            said.contains(&expected),
            "and the one the enforcement point expected ({expected}): {said}",
        );
        assert_eq!(d.verdict, Verdict::Indeterminate, "stale is never a denial");
    }

    /// **Both evaluators reach the same verdict on every case.**
    ///
    /// Stronger than both passing separately: it rules out a case so loose that two evaluators
    /// could satisfy it while disagreeing about what happened.
    #[test]
    fn the_two_evaluators_agree_case_by_case() {
        for case in cases() {
            let reference = ReferenceUnderTest.build(&case.policy).expect("reference builds");
            let table = TableUnderTest.build(&case.policy).expect("table builds");
            let (a, _) = outcome_of(&reference, &case.envelope, case.now_ms);
            let (b, _) = outcome_of(&table, &case.envelope, case.now_ms);
            assert_eq!(a, b, "case {} disagrees: reference {a:?}, replacement {b:?}", case.id);
        }
    }

    // ── the suite's own self-checks: a suite that passes everything is worth nothing ───────────

    /// An evaluator that collapses *not established* into *denied* must be caught.
    ///
    /// This is the slice's central distinction, and an adapter that gets it wrong reports
    /// uncovered actions as drift. If the suite let it pass, the suite would be the defect.
    #[test]
    fn an_evaluator_that_denies_instead_of_abstaining_fails_the_suite() {
        struct AlwaysDeny(String);
        impl ActionEvaluator for AlwaysDeny {
            fn evaluate(&self, _: &ActionEnvelope) -> Decision {
                Decision::deny("computer says no", &self.0)
            }
        }
        struct Subject;
        impl EvaluatorUnderTest for Subject {
            fn name(&self) -> &str {
                "AlwaysDeny"
            }
            fn build(
                &self,
                intent: &PolicyIntent,
            ) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                Ok(Arc::new(AlwaysDeny(intent.revision.clone())))
            }
        }

        let report = run(&Subject);
        assert!(!report.conformant(), "a blanket denier must not pass");
        assert!(
            report.failed.iter().any(|f| f.case == "incomplete_allow_list"),
            "and it must fail on exactly the distinction it collapsed: {:#?}",
            report.failed.iter().map(|f| f.case).collect::<Vec<_>>(),
        );
    }

    /// An evaluator that permits everything must be caught — the failure that matters most.
    #[test]
    fn a_blanket_permitter_fails_the_suite() {
        struct AlwaysPermit(String);
        impl ActionEvaluator for AlwaysPermit {
            fn evaluate(&self, _: &ActionEnvelope) -> Decision {
                Decision::permit("sure", &self.0).checking(["nothing at all"])
            }
        }
        struct Subject;
        impl EvaluatorUnderTest for Subject {
            fn name(&self) -> &str {
                "AlwaysPermit"
            }
            fn build(
                &self,
                intent: &PolicyIntent,
            ) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                Ok(Arc::new(AlwaysPermit(intent.revision.clone())))
            }
        }

        let report = run(&Subject);
        assert!(!report.conformant());
        for must_refuse in ["explicit_prohibition", "missing_facts", "impersonation"] {
            assert!(
                report.failed.iter().any(|f| f.case == must_refuse),
                "{must_refuse} must fail for a blanket permitter",
            );
        }
        // The seam catches the unmapped case whatever the evaluator said, so a permitter does NOT
        // fail it. Stated rather than left to look like an oversight.
        assert!(
            report.passed.contains(&"unmapped_operation"),
            "the seam refuses an unmapped permit on its own",
        );
    }

    /// **Reaching the right outcome is not enough: the refusal must name what it could not
    /// establish.** An evaluator that abstains silently leaves an operator with a refusal and no
    /// way to act on it.
    #[test]
    fn a_silent_abstention_fails_even_though_the_verdict_is_right() {
        struct Mute(String);
        impl ActionEvaluator for Mute {
            fn evaluate(&self, _: &ActionEnvelope) -> Decision {
                Decision::indeterminate("no", &self.0)
            }
        }
        struct Subject;
        impl EvaluatorUnderTest for Subject {
            fn name(&self) -> &str {
                "Mute"
            }
            fn build(
                &self,
                intent: &PolicyIntent,
            ) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                Ok(Arc::new(Mute(intent.revision.clone())))
            }
        }

        let report = run(&Subject);
        let missing_facts = report
            .failed
            .iter()
            .find(|f| f.case == "missing_facts")
            .expect("must fail for not naming the fact");
        assert!(
            missing_facts.actual.contains("without naming"),
            "the report must say it was the naming, not the verdict: {}",
            missing_facts.actual,
        );
    }

    /// **Declining is not passing, and an undeclared decline is a silent gap.**
    #[test]
    fn a_case_declined_but_not_declared_is_not_conformant() {
        struct Picky;
        impl EvaluatorUnderTest for Picky {
            fn name(&self) -> &str {
                "Picky"
            }
            fn build(
                &self,
                intent: &PolicyIntent,
            ) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                if intent
                    .clauses
                    .iter()
                    .any(|c| matches!(c, PolicyClause::UnsupportedClause(_)))
                {
                    return Err(Unexpressible {
                        clause: "UnsupportedClause".into(),
                        because: "this adapter has no notion of an unsupported clause".into(),
                    });
                }
                ReferenceUnderTest.build(intent)
            }
        }

        let report = run(&Picky);
        assert!(report.failed.is_empty(), "it got every case it attempted right");
        assert_eq!(report.declined.len(), 1);
        assert!(
            !report.conformant(),
            "but a decline it did not declare is a gap, not a pass",
        );
    }

    /// **An adapter that refuses an out-of-bounds fleet limit at load passes those cases** (#653's review, finding 1):
    /// refusing a policy whose fleet limit is past the seat cap or the horizon admits nothing, the safest outcome the
    /// case can have, so it is not a decline to declare. A refusal at load on a case that does not accept one is still
    /// a decline — here the routing cases — and is conformant only when declared.
    #[test]
    fn a_refusal_at_load_passes_an_out_of_bounds_case_and_nothing_else() {
        struct Strict;
        impl EvaluatorUnderTest for Strict {
            fn name(&self) -> &str {
                "Strict"
            }
            fn declared_limits(&self) -> &[&'static str] {
                &["route_class_forbidden_at_locality", "route_class_permitted_elsewhere", "route_other_class_unaffected",
                  "route_locality_unknown", "route_class_absent"]
            }
            fn build(&self, intent: &PolicyIntent) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                for c in &intent.clauses {
                    match c {
                        PolicyClause::AllowAtMostAcross { count, window_ms, .. }
                            if crate::agent::action_evaluator::check_fleet_bounds(*count, *window_ms).is_err() =>
                        {
                            return Err(Unexpressible { clause: "AllowAtMostAcross".into(), because: "out of bounds".into() });
                        }
                        PolicyClause::ForbidClassAt { .. } => {
                            return Err(Unexpressible { clause: "ForbidClassAt".into(), because: "no class here".into() });
                        }
                        _ => {}
                    }
                }
                ReferenceUnderTest.build(intent)
            }
        }
        let report = run(&Strict);
        for id in ["fleet_limit_past_the_seat_cap", "fleet_window_past_the_horizon"] {
            assert!(report.passed.contains(&id), "{id}: a refusal at load passes it: {:#?}", report.declined);
            assert!(!report.declined.iter().any(|(d, _)| *d == id), "{id} is not a decline");
        }
        let declined: Vec<&str> = report.declined.iter().map(|(id, _)| *id).collect();
        assert!(declined.iter().all(|id| id.starts_with("route_")) && declined.len() == 5, "{declined:?}");
        assert!(report.conformant(), "{}\n{:#?}", report.summary(), report.failed);
        assert_eq!(report.passed.len() + report.declined.len(), cases().len());

        // An adapter that cannot express `AllowAtMostAcross` at all refuses the two out-of-bounds cases for the wrong
        // reason: it gets no credit for them. Credit needs `fleet_limit_at_the_bounds` passed by building — the clause
        // expressed, and refused only on the bounds. Here every fleet case is declined, and declared it is conformant.
        struct NoFleet;
        const NO_FLEET: &[&str] = &[
            "fleet_consensus_below_limit", "fleet_consensus_at_limit", "fleet_tally_below_limit", "fleet_tally_at_limit",
            "fleet_coverage_not_established", "fleet_rule_not_satisfied_by_the_point", "fleet_limit_past_the_seat_cap",
            "fleet_window_past_the_horizon", "fleet_limit_at_the_bounds",
        ];
        impl EvaluatorUnderTest for NoFleet {
            fn name(&self) -> &str {
                "NoFleet"
            }
            fn declared_limits(&self) -> &[&'static str] {
                NO_FLEET
            }
            fn build(&self, intent: &PolicyIntent) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                if intent.clauses.iter().any(|c| matches!(c, PolicyClause::AllowAtMostAcross { .. })) {
                    return Err(Unexpressible { clause: "AllowAtMostAcross".into(), because: "no fleet scopes".into() });
                }
                ReferenceUnderTest.build(intent)
            }
        }
        let report = run(&NoFleet);
        for id in ["fleet_limit_past_the_seat_cap", "fleet_window_past_the_horizon"] {
            assert!(!report.passed.contains(&id), "{id}: refused for the wrong reason, no credit");
            assert!(report.declined.iter().any(|(d, _)| *d == id), "{id}: declined");
        }
        assert!(report.refused_at_load.is_empty(), "{:?}", report.refused_at_load);
        assert!(report.conformant(), "{}\n{:#?}", report.summary(), report.failed);
        // The verdict does not depend on case order: the witness run last gives the same answer.
        let mut reversed = cases();
        reversed.reverse();
        let r = run_cases(&Strict, &reversed);
        assert!(r.passed.contains(&"fleet_limit_past_the_seat_cap") && r.passed.contains(&"fleet_window_past_the_horizon"));
        let r = run_cases(&NoFleet, &reversed);
        assert!(!r.passed.contains(&"fleet_limit_past_the_seat_cap") && !r.passed.contains(&"fleet_window_past_the_horizon"));
    }

    /// The same evaluator, declaring its limit, is conformant — and a **stale** declaration is not.
    #[test]
    fn a_declared_limit_is_honoured_and_a_stale_one_is_refused() {
        struct Honest;
        impl EvaluatorUnderTest for Honest {
            fn name(&self) -> &str {
                "Honest"
            }
            fn declared_limits(&self) -> &[&'static str] {
                &["unsupported_clause"]
            }
            fn build(
                &self,
                intent: &PolicyIntent,
            ) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                if intent
                    .clauses
                    .iter()
                    .any(|c| matches!(c, PolicyClause::UnsupportedClause(_)))
                {
                    return Err(Unexpressible {
                        clause: "UnsupportedClause".into(),
                        because: "this adapter has no notion of an unsupported clause".into(),
                    });
                }
                ReferenceUnderTest.build(intent)
            }
        }
        assert!(run(&Honest).conformant(), "a declared limit is honest");

        // Now the same declaration against an evaluator that can in fact handle the case: an
        // operator reading the declaration would believe in a weakness that is not there.
        struct Stale;
        impl EvaluatorUnderTest for Stale {
            fn name(&self) -> &str {
                "Stale"
            }
            fn declared_limits(&self) -> &[&'static str] {
                &["unsupported_clause"]
            }
            fn build(
                &self,
                intent: &PolicyIntent,
            ) -> Result<Arc<dyn ActionEvaluator>, Unexpressible> {
                ReferenceUnderTest.build(intent)
            }
        }
        assert!(
            !run(&Stale).conformant(),
            "a declaration that no longer matches the behaviour is itself a defect",
        );
    }

    /// Every case has a distinct id, since ids are what a declared limit names.
    #[test]
    fn case_ids_are_unique() {
        let mut ids: Vec<&str> = cases().iter().map(|c| c.id).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before, "a duplicate id would make a declared limit ambiguous");
    }

    /// The permit case really does permit — otherwise every "refuses correctly" case above could
    /// be satisfied by an evaluator that refuses everything, and the suite would prove nothing.
    #[test]
    fn the_suite_is_not_satisfiable_by_refusing_everything() {
        let permit = cases().into_iter().find(|c| c.id == "permit").expect("the permit case");
        let ev = ReferenceUnderTest.build(&permit.policy).expect("builds");
        let (outcome, decision) = outcome_of(&ev, &permit.envelope, permit.now_ms);
        assert_eq!(outcome, Expected::Admitted);
        assert!(is_permit(decision.as_ref()));
        assert_eq!(decision.expect("a decision").verdict, Verdict::Permit);
    }
}
