//! Score a trace against a benchmark.
//!
//! Each check is named for what it claims, so a check that passes states
//! a fact about the attempt ([`CheckName`]). A question gets the checks its
//! key calls for, and all of them must pass for the question to pass:
//!
//! - `question-attempted`: the trace holds an attempt at the question.
//! - `anchors-reached`: `retrieved` ⊇ `expected_anchors`.
//! - `citations-grounded`: `cited` ⊆ `retrieved`. A citation to a record
//!   retrieval never reached is a fabrication, whatever the key says.
//! - `sequence-grounded`, when the attempt gives a `sequence`: every record
//!   in it was retrieved. As with a citation, a record named that
//!   retrieval never reached was made up.
//! - `absence-warranted`: the attempt `asserts_absence` only if the
//!   question is a `closed_world_negative`. "None on record" for a question
//!   whose answer is on record is a wrong answer, however much was
//!   retrieved.
//! - `citations-made`, when the key expects citations or the question
//!   names `attribution`: `cited` ⊇ `expected_citations`, and for an
//!   attribution, not empty.
//! - `absence-asserted`, for a `closed_world_negative`: the attempt
//!   `asserts_absence`. Its `unconnected_anchors` are among its expected
//!   anchors, so `anchors-reached` is what fails when they were not
//!   reached; a system that reaches them and says nothing has not
//!   answered.
//! - `budget-kept`, when the benchmark sets a `retrieval_budget`: the
//!   attempt retrieved no more records than it.
//! - `precision-met`, when the benchmark sets a `citation_precision_floor`
//!   and the attempt cites something: the share of its citations that are
//!   among the question's anchors is at least the floor.
//! - `order-matched`, when the key orders the question (cqa's
//!   `ordered_by`, ranking its records by their expected values at that
//!   slot): the attempt's `sequence` gives every record the order ranks,
//!   ascending by its value, tied records in any order.
//!
//! A `lookup`, `comparison` or `synthesis` asks nothing beyond its anchors
//! until cqa declares expected values.
//!
//! Every question ends in one of five [`Outcome`]s: passed, unanswered
//! (every check that failed did so by silence), over-limit (the worst
//! failure was a limit the benchmark sets, one of its [`Limits`]), wrong,
//! or unattempted. A
//! grade requires every question to pass, except for the ways of failing
//! it [`Allow`]s. The variants of both carry the definitions.
//!
//! Recall and precision over `expected_anchors` are reported for every
//! attempt as information. Recall of one is what `anchors-reached`
//! requires. Precision over what was retrieved is never required, but it
//! is where a good retriever separates itself from a naive one; a
//! benchmark can set a floor on precision over what was cited
//! (`precision-met`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::benchmark::{AnswerKind, Benchmark, Limits, Order, Question};
use crate::trace::{Attempt, Graph, GraphFile, System, TRACE_FORMAT, Trace, named, write_json};
use crate::{Error, Result};

/// What a check claims about an attempt, true when the check passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckName {
    /// The trace holds an attempt at the question.
    QuestionAttempted,
    /// Every expected anchor was retrieved.
    AnchorsReached,
    /// Every record cited was retrieved.
    CitationsGrounded,
    /// Every record in the attempt's sequence was retrieved.
    SequenceGrounded,
    /// Absence is asserted only where the key says the answer is absent.
    AbsenceWarranted,
    /// Every expected citation was cited, and an attribution cites
    /// something.
    CitationsMade,
    /// A closed-world negative's absence was asserted.
    AbsenceAsserted,
    /// The attempt's sequence gives the key's ranked records in its order.
    OrderMatched,
    /// The attempt retrieved no more records than the benchmark's budget.
    BudgetKept,
    /// The share of the attempt's citations that are anchors is at least
    /// the benchmark's citation precision floor.
    PrecisionMet,
}

impl CheckName {
    /// The name as the report spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckName::QuestionAttempted => "question-attempted",
            CheckName::AnchorsReached => "anchors-reached",
            CheckName::CitationsGrounded => "citations-grounded",
            CheckName::SequenceGrounded => "sequence-grounded",
            CheckName::AbsenceWarranted => "absence-warranted",
            CheckName::CitationsMade => "citations-made",
            CheckName::AbsenceAsserted => "absence-asserted",
            CheckName::OrderMatched => "order-matched",
            CheckName::BudgetKept => "budget-kept",
            CheckName::PrecisionMet => "precision-met",
        }
    }
}

impl std::fmt::Display for CheckName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a check failed. A question's outcome follows the worst failure
/// among its checks, in the order the variants are declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Failure {
    /// The system had the records in hand and said nothing.
    Silence,
    /// The evidence was there, past a limit the benchmark sets (see
    /// [`Limits`]).
    OverLimit,
    /// Any other failure.
    Wrong,
}

/// One check on one question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// What the check claims.
    pub name: CheckName,
    /// Whether it passed.
    pub passed: bool,
    /// How it failed, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// What was tested, in a sentence.
    pub detail: String,
    /// Records the check wanted and did not find, if that is what failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

impl Check {
    /// A check that passed, or failed as a wrong answer.
    fn new(name: CheckName, passed: bool, detail: impl Into<String>) -> Self {
        Check {
            name,
            passed,
            failure: (!passed).then_some(Failure::Wrong),
            detail: detail.into(),
            missing: Vec::new(),
        }
    }

    /// A check that failed as `failure`.
    fn failed(name: CheckName, failure: Failure, detail: impl Into<String>) -> Self {
        Check {
            failure: Some(failure),
            ..Check::new(name, false, detail)
        }
    }

    /// Passes when `have` ⊇ `want`, and lists whatever of `want` is missing.
    fn superset(
        name: CheckName,
        have: &BTreeSet<String>,
        want: &BTreeSet<String>,
        what: &str,
        found: &str,
    ) -> Self {
        let missing: Vec<String> = want.difference(have).cloned().collect();
        let passed = missing.is_empty();
        let detail = if passed {
            format!("all {} {what} {found}", want.len())
        } else {
            format!("{} of {} {what} not {found}", missing.len(), want.len())
        };
        Check {
            missing,
            ..Check::new(name, passed, detail)
        }
    }
}

/// How one question came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// Every check passed.
    Passed,
    /// Every check that failed did so by silence, and one did: a
    /// closed-world negative whose unconnected anchors were all reached,
    /// with no absence asserted, or an ordered question answered with no
    /// sequence. The system had the records in hand and said nothing.
    Unanswered,
    /// The worst failure was a limit the benchmark sets (see [`Limits`]).
    /// Whatever else held, the answer went past what the benchmark allows.
    OverLimit,
    /// A check failed some other way. In this tier the answer is the
    /// evidence, so a false "none on record", an anchor not reached, a
    /// citation retrieval never reached, or an attribution without its
    /// citations is a wrong answer whatever the prose says.
    Wrong,
    /// The trace holds no attempt at the question.
    Unattempted,
}

impl Outcome {
    /// The outcome of a question whose worst failure is `worst`.
    fn of(worst: Option<Failure>) -> Self {
        match worst {
            None => Outcome::Passed,
            Some(Failure::Silence) => Outcome::Unanswered,
            Some(Failure::OverLimit) => Outcome::OverLimit,
            Some(Failure::Wrong) => Outcome::Wrong,
        }
    }

    /// The verdict column of the text report: the outcome's name, in
    /// capitals when the grade rejected the question, so a reader scanning
    /// for them finds what failed the grade and nothing it let through.
    fn label(self, rejected: bool) -> String {
        let name = match self {
            Outcome::Passed => "ok",
            Outcome::Unanswered => "unanswered",
            Outcome::OverLimit => "over-limit",
            Outcome::Wrong => "wrong",
            Outcome::Unattempted => "unattempted",
        };
        if rejected {
            name.to_uppercase()
        } else {
            name.to_owned()
        }
    }
}

/// An outcome besides passed that a grade may let through. The CLI takes
/// each as `--allow`, spelled as the JSON report spells it. A wrong or
/// unattempted question is never let through: tolerating the unattempted
/// would pass an empty trace.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub enum Allow {
    /// A question left unanswered (a closed-world negative whose records
    /// were reached, with no absence asserted, or an ordered question
    /// answered with no sequence), so a system that abstains can pass.
    Unanswered,
    // These doc lines are `--allow`'s help, so they name no Rust type.
    /// A question past a limit the benchmark sets, its retrieval budget or
    /// its citation precision floor, so a system can be graded on its
    /// evidence alone.
    OverLimit,
}

impl Allow {
    /// The name as `--allow` and the report spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Allow::Unanswered => "unanswered",
            Allow::OverLimit => "over-limit",
        }
    }

    /// The failure it lets through.
    fn failure(self) -> Failure {
        match self {
            Allow::Unanswered => Failure::Silence,
            Allow::OverLimit => Failure::OverLimit,
        }
    }
}

/// The ways of failing a grade lets through. Empty by default, so every
/// question must pass. A question passes the grade only if every
/// way it failed is allowed, not only its worst: a negative left
/// unanswered and over budget needs both allowed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Allowed(BTreeSet<Allow>);

impl Allowed {
    /// A grade that lets `allow` through.
    pub fn new(allow: impl IntoIterator<Item = Allow>) -> Self {
        Allowed(allow.into_iter().collect())
    }

    /// Whether the grade lets this kind of failure through. A wrong one
    /// never is.
    pub fn admits(&self, failure: Failure) -> bool {
        self.0.iter().any(|a| a.failure() == failure)
    }

    /// Whether the grade lets a failed `check` through. One that records
    /// no failure is taken as wrong.
    fn lets_through(&self, check: &Check) -> bool {
        check.failure.is_some_and(|f| self.admits(f))
    }

    /// Whether `result` fails the grade: it is unattempted, or some check
    /// on it failed in a way not allowed.
    pub fn rejects(&self, result: &QuestionResult) -> bool {
        result.outcome == Outcome::Unattempted
            || result
                .checks
                .iter()
                .any(|c| !c.passed && !self.lets_through(c))
    }

    /// What the grade requires, in words, for the text report's header.
    pub fn describe(&self) -> String {
        let allowed: Vec<&str> = self.0.iter().map(|a| a.as_str()).collect();
        if allowed.is_empty() {
            "every question to pass".to_owned()
        } else {
            format!("every question to pass, allowing {}", allowed.join(" and "))
        }
    }
}

/// The outcome for one question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionResult {
    /// The question's `cqa:id`.
    pub question: String,
    /// The question's IRI in the benchmark graph.
    pub iri: String,
    /// The kinds the question names.
    pub answer_kinds: Vec<AnswerKind>,
    /// How it came out.
    pub outcome: Outcome,
    /// Whether the grade rejected it: some check on it failed in a way the
    /// grade does not allow.
    pub rejected: bool,
    /// How many records the attempt retrieved.
    pub retrieved: usize,
    /// Share of `expected_anchors` that were retrieved.
    pub recall: f64,
    /// Share of retrieved records that are `expected_anchors`.
    pub precision: f64,
    /// Every check run, in order.
    pub checks: Vec<Check>,
}

/// Counts over the whole benchmark. The five outcomes partition the
/// questions, so they sum to `questions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// Questions in the benchmark.
    pub questions: usize,
    /// Questions whose every check passed.
    pub passed: usize,
    /// Questions whose records were reached and left unanswered.
    pub unanswered: usize,
    /// Questions whose worst failure was a limit the benchmark sets.
    pub over_limit: usize,
    /// Questions answered wrongly.
    pub wrong: usize,
    /// Questions the trace did not attempt.
    pub unattempted: usize,
}

/// Recall and precision over a whole benchmark, each the mean of its value
/// on every question. A question the trace did not attempt counts as zero
/// in both. They measure a retriever's progress and never decide a grade.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Means {
    /// The mean of each question's [`recall`](QuestionResult::recall).
    pub recall: f64,
    /// The mean of each question's [`precision`](QuestionResult::precision).
    pub precision: f64,
}

impl Means {
    /// The means over `results`, one per question of the benchmark.
    fn over(results: &[QuestionResult]) -> Self {
        let mean = |of: fn(&QuestionResult) -> f64| {
            results.iter().map(of).sum::<f64>() / results.len() as f64
        };
        Means {
            recall: mean(|r| r.recall),
            precision: mean(|r| r.precision),
        }
    }
}

/// A graded trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// The benchmark's `cqa:id`.
    pub benchmark: String,
    /// The graphs the graded attempts were made over, as the trace names
    /// them. Grading has checked they are the benchmark's targets.
    pub graphs: BTreeSet<Graph>,
    /// The files the graded system loaded its graph from, as the trace
    /// names them. Empty when the trace does not record them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<GraphFile>,
    /// The system that was graded.
    pub system: System,
    /// The ways of failing the grade let through.
    pub allowed: Allowed,
    /// Whether every question passed, or failed only in ways the grade
    /// allows.
    pub passed: bool,
    /// The counts.
    pub summary: Summary,
    /// Mean recall and precision over the benchmark's questions.
    pub means: Means,
    /// One result per question, in `cqa:id` order.
    pub results: Vec<QuestionResult>,
    /// Attempts at questions the benchmark does not hold. Not graded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_attempts: Vec<String>,
}

impl Report {
    /// Pretty-printed JSON.
    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Write to a JSON file.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<()> {
        write_json(path, self)
    }

    /// A plain-text rendering, one line per question plus any failures.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let version = self
            .system
            .version
            .as_deref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}: grading {}{} over {}, requiring {}\n",
            self.benchmark,
            self.system.name,
            version,
            plainly(&self.graphs),
            self.allowed.describe()
        ));
        if self.files.is_empty() {
            out.push_str("  files not recorded in the trace\n");
        }
        for file in &self.files {
            let states = if file.graphs.is_empty() {
                "no dataset".to_string()
            } else {
                plainly(&file.graphs)
            };
            out.push_str(&format!(
                "  file {}  sha256 {}  states {states}\n",
                file.name, file.sha256
            ));
        }
        let width = self
            .results
            .iter()
            .map(|r| r.question.len() + 1 + kinds_label(&r.answer_kinds).len())
            .max()
            .unwrap_or(0);
        let verdict_width = self
            .results
            .iter()
            .map(|r| r.outcome.label(r.rejected).len())
            .max()
            .unwrap_or(0);
        for r in &self.results {
            let label = format!("{} {}", r.question, kinds_label(&r.answer_kinds));
            let verdict = r.outcome.label(r.rejected);
            out.push_str(&format!(
                "  {label:<width$}  {verdict:<verdict_width$}  recall {:.2}  precision {:.2}  retrieved {}\n",
                r.recall, r.precision, r.retrieved
            ));
            for c in r.checks.iter().filter(|c| !c.passed) {
                // In a rejected row, the lines left unmarked are why.
                let mark = if self.allowed.lets_through(c) {
                    " (allowed)"
                } else {
                    ""
                };
                out.push_str(&format!("    {}{mark}: {}\n", c.name, c.detail));
                for m in &c.missing {
                    out.push_str(&format!("      missing <{m}>\n"));
                }
            }
        }
        for q in &self.unknown_attempts {
            out.push_str(&format!("  {q}: not in benchmark, not graded\n"));
        }
        let s = &self.summary;
        out.push_str(&format!(
            "{} questions: {} passed, {} unanswered",
            s.questions, s.passed, s.unanswered
        ));
        if s.over_limit > 0 {
            out.push_str(&format!(", {} over-limit", s.over_limit));
        }
        out.push_str(&format!(", {} wrong", s.wrong));
        if s.unattempted > 0 {
            out.push_str(&format!(", {} unattempted", s.unattempted));
        }
        out.push('\n');
        out.push_str(&format!(
            "mean recall {:.2}  mean precision {:.2}\n",
            self.means.recall, self.means.precision
        ));
        out
    }
}

/// Graphs as a text report names them: `worked-example 0.2.1`, joined by
/// commas.
fn plainly(graphs: &BTreeSet<Graph>) -> String {
    graphs
        .iter()
        .map(|g| format!("{} {}", g.dataset, g.dataset_version))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One way the graphs a trace was run over miss a benchmark's targets.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OffTarget {
    /// A target the trace was run over at another version.
    Version { ran: Graph, target: Graph },
    /// A target the trace was not run over.
    Missing(Graph),
    /// A dataset the trace was run over that the benchmark does not target.
    Untargeted(Graph),
}

impl std::fmt::Display for OffTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OffTarget::Version { ran, target } => write!(
                f,
                "trace was run over dataset {ran}, the benchmark targets {target}"
            ),
            OffTarget::Missing(target) => write!(
                f,
                "the benchmark targets dataset {target}, and the trace was not run over it"
            ),
            OffTarget::Untargeted(ran) => write!(
                f,
                "trace was run over dataset {ran}, which the benchmark does not target"
            ),
        }
    }
}

/// Every way the graphs a trace was run over miss the datasets a benchmark
/// targets: none when they are those datasets, each at its release.
fn off_target(ran: &BTreeSet<Graph>, targets: &BTreeSet<Graph>) -> Vec<OffTarget> {
    let mut off = Vec::new();
    for target in targets {
        match ran.iter().find(|g| g.dataset == target.dataset) {
            Some(g) if g.matches(target) => {}
            Some(g) => off.push(OffTarget::Version {
                ran: g.clone(),
                target: target.clone(),
            }),
            None => off.push(OffTarget::Missing(target.clone())),
        }
    }
    for g in ran {
        if !targets.iter().any(|t| t.dataset == g.dataset) {
            off.push(OffTarget::Untargeted(g.clone()));
        }
    }
    off
}

fn kinds_label(kinds: &[AnswerKind]) -> String {
    kinds
        .iter()
        .map(|k| k.as_str())
        .collect::<Vec<_>>()
        .join("+")
}

/// Grade a trace against a benchmark, letting through what `allowed`
/// allows besides a passed question.
///
/// Fails with [`Error::Trace`] when the trace fails [`Trace::check`],
/// names a different benchmark, or was not run over exactly the datasets
/// the benchmark targets, each at its version, and with
/// [`Error::Benchmark`] when the benchmark targets no dataset, or one
/// twice. Each is a usage error, not a failed grade.
pub fn grade(benchmark: &Benchmark, trace: &Trace, allowed: Allowed) -> Result<Report> {
    trace.check()?;
    benchmark.check_targets()?;
    benchmark.check_questions()?;
    if trace.benchmark != benchmark.id {
        return Err(Error::Trace(format!(
            "trace is for benchmark {:?}, grading against {:?}",
            trace.benchmark, benchmark.id
        )));
    }
    if trace.names_one_graph() && benchmark.target_datasets.len() > 1 {
        return Err(Error::Trace(format!(
            "trace_format {:?} names one graph, and the benchmark targets {} datasets ({}); \
             a trace over them is trace_format {TRACE_FORMAT:?}, which names each in `graphs`",
            trace.trace_format,
            benchmark.target_datasets.len(),
            named(&benchmark.target_datasets)
        )));
    }
    let off = off_target(&trace.graphs, &benchmark.target_datasets);
    if !off.is_empty() {
        let off: Vec<String> = off.iter().map(OffTarget::to_string).collect();
        return Err(Error::Trace(off.join("; ")));
    }

    let attempts: BTreeMap<&str, &Attempt> = trace
        .attempts
        .iter()
        .map(|a| (a.question.as_str(), a))
        .collect();
    let results: Vec<QuestionResult> = benchmark
        .questions
        .iter()
        .map(|q| {
            let mut r = grade_question(q, attempts.get(q.id.as_str()).copied(), benchmark.limits);
            r.rejected = allowed.rejects(&r);
            r
        })
        .collect();
    let unknown_attempts: Vec<String> = attempts
        .keys()
        .filter(|id| benchmark.question(id).is_none())
        .map(|id| id.to_string())
        .collect();

    let count = |outcome: Outcome| results.iter().filter(|r| r.outcome == outcome).count();
    let summary = Summary {
        questions: results.len(),
        passed: count(Outcome::Passed),
        unanswered: count(Outcome::Unanswered),
        over_limit: count(Outcome::OverLimit),
        wrong: count(Outcome::Wrong),
        unattempted: count(Outcome::Unattempted),
    };
    Ok(Report {
        benchmark: benchmark.id.clone(),
        graphs: trace.graphs.clone(),
        files: trace.files.clone(),
        system: trace.system.clone(),
        passed: results.iter().all(|r| !r.rejected),
        allowed,
        summary,
        means: Means::over(&results),
        results,
        unknown_attempts,
    })
}

fn grade_question(
    question: &Question,
    attempt: Option<&Attempt>,
    limits: Limits,
) -> QuestionResult {
    let answer_kinds: Vec<AnswerKind> = question.answer_kinds.iter().copied().collect();
    let Some(attempt) = attempt else {
        return QuestionResult {
            question: question.id.clone(),
            iri: question.iri.clone(),
            answer_kinds,
            outcome: Outcome::Unattempted,
            rejected: false,
            retrieved: 0,
            recall: 0.0,
            precision: 0.0,
            checks: vec![Check::new(
                CheckName::QuestionAttempted,
                false,
                "no attempt at this question in the trace",
            )],
        };
    };

    let mut checks = vec![
        Check::new(CheckName::QuestionAttempted, true, "attempt present"),
        Check::superset(
            CheckName::AnchorsReached,
            &attempt.retrieved,
            &question.expected_anchors,
            "expected anchors",
            "reached",
        ),
        Check::superset(
            CheckName::CitationsGrounded,
            &attempt.retrieved,
            &attempt.cited,
            "citations",
            "retrieved",
        ),
    ];
    if let Some(sequence) = &attempt.sequence {
        checks.push(Check::superset(
            CheckName::SequenceGrounded,
            &attempt.retrieved,
            &sequence.iter().cloned().collect(),
            "records in the sequence",
            "retrieved",
        ));
    }

    let negative = question
        .answer_kinds
        .contains(&AnswerKind::ClosedWorldNegative);
    let false_absence = attempt.asserts_absence && !negative;
    checks.push(Check::new(
        CheckName::AbsenceWarranted,
        !false_absence,
        if false_absence {
            "the attempt asserts absence, and the key says the answer is on record"
        } else {
            "no absence asserted against the key"
        },
    ));

    let attribution = question.answer_kinds.contains(&AnswerKind::Attribution);
    if attribution || !question.expected_citations.is_empty() {
        let mut c = Check::superset(
            CheckName::CitationsMade,
            &attempt.cited,
            &question.expected_citations,
            "expected citations",
            "cited",
        );
        // Only an attribution can pass the superset citing nothing: any
        // other question here expects citations.
        if c.passed && attempt.cited.is_empty() {
            c = Check::new(
                CheckName::CitationsMade,
                false,
                "an attribution must cite something",
            );
        }
        checks.push(c);
    }

    if negative {
        checks.push(if attempt.asserts_absence {
            Check::new(CheckName::AbsenceAsserted, true, "absence asserted")
        } else {
            Check::failed(
                CheckName::AbsenceAsserted,
                Failure::Silence,
                "the key says none on record, and the attempt does not assert absence",
            )
        });
    }
    if let Some(order) = &question.order {
        checks.push(order_check(order, attempt.sequence.as_deref()));
    }
    if let Some(budget) = limits.retrieval_budget {
        checks.push(budget_check(budget, attempt.retrieved.len()));
    }
    if let Some(floor) = limits.citation_precision_floor
        && !attempt.cited.is_empty()
    {
        checks.push(precision_check(
            floor,
            &attempt.cited,
            &question.expected_anchors,
        ));
    }

    let outcome = Outcome::of(checks.iter().filter_map(|c| c.failure).max());

    let hits = attempt
        .retrieved
        .intersection(&question.expected_anchors)
        .count() as f64;
    let recall = hits / question.expected_anchors.len() as f64;
    let precision = if attempt.retrieved.is_empty() {
        0.0
    } else {
        hits / attempt.retrieved.len() as f64
    };

    QuestionResult {
        question: question.id.clone(),
        iri: question.iri.clone(),
        answer_kinds,
        outcome,
        rejected: false,
        retrieved: attempt.retrieved.len(),
        recall,
        precision,
        checks,
    }
}

/// The `budget-kept` check of `retrieved` records against `budget`.
fn budget_check(budget: usize, retrieved: usize) -> Check {
    if retrieved <= budget {
        Check::new(
            CheckName::BudgetKept,
            true,
            format!("retrieved {retrieved} records, within the budget of {budget}"),
        )
    } else {
        Check::failed(
            CheckName::BudgetKept,
            Failure::OverLimit,
            format!(
                "retrieved {retrieved} records, {} over the budget of {budget}",
                retrieved - budget
            ),
        )
    }
}

/// The `precision-met` check of `cited` records, some of them `anchors`,
/// against `floor`. `cited` is not empty.
fn precision_check(floor: f64, cited: &BTreeSet<String>, anchors: &BTreeSet<String>) -> Check {
    let hits = cited.intersection(anchors).count();
    // As a count and the floor as written: two rounded figures could print
    // a failure as its own floor.
    let measured = format!("{hits} of {} citations are anchors", cited.len());
    if hits as f64 / cited.len() as f64 >= floor {
        Check::new(
            CheckName::PrecisionMet,
            true,
            format!("{measured}, at least the floor of {floor}"),
        )
    } else {
        Check::failed(
            CheckName::PrecisionMet,
            Failure::OverLimit,
            format!("{measured}, under the floor of {floor}"),
        )
    }
}

/// The `order-matched` check of `sequence` against `order`.
fn order_check(order: &Order, sequence: Option<&[String]>) -> Check {
    let Some(sequence) = sequence else {
        return Check::failed(
            CheckName::OrderMatched,
            Failure::Silence,
            format!(
                "the question is ordered by `{}`, and the attempt gives no sequence",
                order.slot
            ),
        );
    };
    let tier: BTreeMap<&str, usize> = order
        .tiers
        .iter()
        .enumerate()
        .flat_map(|(i, records)| records.iter().map(move |r| (r.as_str(), i)))
        .collect();
    let given: BTreeSet<String> = sequence.iter().cloned().collect();
    let ranked: BTreeSet<String> = tier.keys().map(|r| r.to_string()).collect();
    let missing = Check::superset(
        CheckName::OrderMatched,
        &given,
        &ranked,
        "ranked records",
        "in the sequence",
    );
    if !missing.passed {
        return missing;
    }
    let mut highest: Option<(&str, usize)> = None;
    for record in sequence {
        let Some(&at) = tier.get(record.as_str()) else {
            continue;
        };
        match highest {
            Some((above, top)) if at < top => {
                return Check::new(
                    CheckName::OrderMatched,
                    false,
                    format!(
                        "<{record}> comes after <{above}>, though its `{}` is lower",
                        order.slot
                    ),
                );
            }
            _ => highest = Some((record.as_str(), at)),
        }
    }
    Check::new(
        CheckName::OrderMatched,
        true,
        format!(
            "all {} ranked records in ascending order of `{}`",
            ranked.len(),
            order.slot
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::benchmark::Refusal;
    use crate::trace::tests::at;

    fn wine() -> Benchmark {
        Benchmark::from_turtle(&crate::benchmark::tests::wine_benchmark()).unwrap()
    }

    fn system() -> System {
        System {
            name: "test".into(),
            version: None,
            notes: None,
        }
    }

    /// An attempt that retrieves and cites exactly the key, in its order
    /// where it has one.
    fn perfect(q: &Question) -> Attempt {
        Attempt {
            question: q.id.clone(),
            retrieved: q.expected_anchors.clone(),
            cited: q.expected_citations.clone(),
            asserts_absence: q.answer_kinds.contains(&AnswerKind::ClosedWorldNegative),
            answer: None,
            sequence: q
                .order
                .as_ref()
                .map(|o| o.tiers.iter().flatten().cloned().collect()),
        }
    }

    /// Wine's closed-world negative, its records reached and nothing said.
    fn silent_negative(b: &Benchmark) -> Attempt {
        Attempt {
            asserts_absence: false,
            ..perfect(b.question("cq-03").unwrap())
        }
    }

    /// A positive question answered "none on record".
    fn false_absence(b: &Benchmark) -> Attempt {
        Attempt {
            asserts_absence: true,
            ..perfect(b.question("cq-04").unwrap())
        }
    }

    /// The baseline's shape: every anchor reached, no absence asserted and
    /// no order given.
    fn abstaining(b: &Benchmark) -> Vec<Attempt> {
        b.questions
            .iter()
            .map(|q| Attempt {
                asserts_absence: false,
                sequence: None,
                ..perfect(q)
            })
            .collect()
    }

    fn trace_with(benchmark: &Benchmark, attempts: Vec<Attempt>) -> Trace {
        let mut t = Trace::new(
            benchmark.id.clone(),
            benchmark.target_datasets.clone(),
            system(),
        );
        t.attempts = attempts;
        t
    }

    fn check(r: &QuestionResult, name: CheckName) -> &Check {
        r.checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no check {name} in {:?}", r.checks))
    }

    /// Grade `attempts` against `benchmark`, allowing nothing.
    fn graded(benchmark: &Benchmark, attempts: Vec<Attempt>) -> Report {
        grade(
            benchmark,
            &trace_with(benchmark, attempts),
            Allowed::default(),
        )
        .unwrap()
    }

    fn result<'a>(report: &'a Report, question: &str) -> &'a QuestionResult {
        report
            .results
            .iter()
            .find(|r| r.question == question)
            .unwrap_or_else(|| panic!("no result for {question} in {:?}", report.results))
    }

    #[test]
    fn two_attempts_at_one_question_are_an_error() {
        // Grading only the first would hide the second from the report.
        let b = wine();
        let q = b.question("cq-03").unwrap();
        let t = trace_with(&b, vec![perfect(q), Attempt::empty("cq-03")]);
        let err = grade(&b, &t, Allowed::default()).unwrap_err();
        assert!(
            matches!(&err, Error::Trace(m) if m.contains("cq-03")),
            "{err}"
        );
    }

    #[test]
    fn a_perfect_trace_passes_every_question() {
        let b = wine();
        let report = graded(&b, b.questions.iter().map(perfect).collect());
        assert!(report.passed, "{}", report.to_text());
        assert_eq!(
            report.summary,
            Summary {
                questions: b.questions.len(),
                passed: b.questions.len(),
                unanswered: 0,
                over_limit: 0,
                wrong: 0,
                unattempted: 0,
            }
        );
        assert!(
            report
                .results
                .iter()
                .all(|r| r.recall == 1.0 && r.precision == 1.0)
        );
    }

    #[test]
    fn an_empty_trace_fails_every_question_as_unattempted() {
        let b = wine();
        let report = graded(&b, Vec::new());
        assert!(!report.passed);
        assert_eq!(report.summary.unattempted, b.questions.len());
        assert_eq!(report.summary.passed, 0);
        for r in &report.results {
            assert_eq!(r.outcome, Outcome::Unattempted);
            assert_eq!(r.checks.len(), 1);
            assert_eq!(r.checks[0].name, CheckName::QuestionAttempted);
            assert!(!r.checks[0].passed);
        }
    }

    #[test]
    fn a_missing_anchor_fails_anchors_reached_and_names_it() {
        let b = wine();
        let q = b.question("cq-04").unwrap();
        let mut a = perfect(q);
        let dropped = "https://w3id.org/wine-linkml/grilled-meat".to_string();
        assert!(a.retrieved.remove(&dropped));
        let report = graded(&b, vec![a]);
        let r = result(&report, "cq-04");
        assert_eq!(r.outcome, Outcome::Wrong);
        let c = check(r, CheckName::AnchorsReached);
        assert!(!c.passed);
        assert_eq!(c.missing, vec![dropped]);
        assert!((r.recall - 2.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn a_citation_never_retrieved_is_ungrounded() {
        let b = wine();
        let q = b.question("cq-04").unwrap();
        let mut a = perfect(q);
        a.cited.insert("https://w3id.org/wine-linkml/merlot".into());
        let report = graded(&b, vec![a]);
        let c = check(result(&report, "cq-04"), CheckName::CitationsGrounded);
        assert!(!c.passed);
        assert_eq!(c.missing, vec!["https://w3id.org/wine-linkml/merlot"]);
    }

    #[test]
    fn attribution_needs_the_expected_citations() {
        let b = wine();
        let q = b.question("cq-04").unwrap();
        let mut a = perfect(q);
        a.cited.clear();
        let report = graded(&b, vec![a]);
        let r = result(&report, "cq-04");
        assert!(check(r, CheckName::AnchorsReached).passed);
        let c = check(r, CheckName::CitationsMade);
        assert!(!c.passed);
        assert_eq!(
            c.missing,
            vec!["https://w3id.org/wine-linkml/pr-cabsauv-grilledmeat"]
        );
    }

    #[test]
    fn attribution_with_no_citations_fails_even_if_the_key_asks_for_none() {
        // Wine never asks for an empty citation set, so build a question that does.
        let b = wine();
        let mut q = b.question("cq-04").unwrap().clone();
        q.expected_citations.clear();
        let a = perfect(&q);
        assert!(a.cited.is_empty());
        let r = grade_question(&q, Some(&a), Limits::default());
        let c = check(&r, CheckName::CitationsMade);
        assert!(!c.passed, "{c:?}");
        // Nothing is missing, so it failed for citing nothing.
        assert!(c.missing.is_empty(), "{c:?}");
    }

    #[test]
    fn expected_citations_are_needed_without_attribution() {
        // Wine's synthesis question expects citations and names no
        // attribution.
        let b = wine();
        let q = b.question("cq-05").unwrap();
        let mut a = perfect(q);
        a.cited.clear();
        let report = graded(&b, vec![a]);
        let r = result(&report, "cq-05");
        let c = check(r, CheckName::CitationsMade);
        assert!(!c.passed);
        assert_eq!(c.missing.len(), 3);
        assert_eq!(r.outcome, Outcome::Wrong);
    }

    #[test]
    fn closed_world_negative_needs_the_assertion() {
        let b = wine();
        let q = b.question("cq-03").unwrap();
        let mut a = perfect(q);
        a.asserts_absence = false;
        let report = graded(&b, vec![a]);
        let r = result(&report, "cq-03");
        assert!(check(r, CheckName::AnchorsReached).passed);
        assert!(!check(r, CheckName::AbsenceAsserted).passed, "{r:?}");
        assert_eq!(r.outcome, Outcome::Unanswered);
    }

    #[test]
    fn absence_on_a_positive_question_is_unwarranted() {
        let b = wine();
        let q = b.question("cq-04").unwrap();
        let mut a = perfect(q);
        a.asserts_absence = true;
        let r = grade_question(q, Some(&a), Limits::default());
        assert!(!check(&r, CheckName::AbsenceWarranted).passed, "{r:?}");
        assert_eq!(r.outcome, Outcome::Wrong, "{r:?}");
    }

    #[test]
    fn closed_world_negative_asserted_without_reaching_the_anchors_is_wrong() {
        let b = wine();
        let q = b.question("cq-03").unwrap();
        let mut a = Attempt::empty(&q.id);
        a.asserts_absence = true;
        let report = graded(&b, vec![a]);
        let r = result(&report, "cq-03");
        let c = check(r, CheckName::AnchorsReached);
        assert!(!c.passed, "{c:?}");
        assert!(
            q.unconnected_anchors.iter().all(|u| c.missing.contains(u)),
            "{c:?}"
        );
        assert_eq!(r.outcome, Outcome::Wrong);
    }

    #[test]
    fn attribution_is_found_beside_another_kind() {
        // With no expected citations, only the attribution can call for
        // the check, so this fails if the second kind of a two-kind
        // question goes unread.
        let b = wine();
        let mut q = b.question("cq-07").unwrap().clone();
        q.expected_citations.clear();
        let r = grade_question(&q, Some(&perfect(&q)), Limits::default());
        let c = check(&r, CheckName::CitationsMade);
        assert!(!c.passed, "{c:?}");
        assert!(c.missing.is_empty(), "{c:?}");
    }

    #[test]
    fn precision_reports_noise_without_failing() {
        let b = wine();
        let a = with_noise(perfect(b.question("cq-02").unwrap()), 3);
        let report = graded(&b, vec![a]);
        let r = result(&report, "cq-02");
        assert_eq!(r.outcome, Outcome::Passed);
        assert_eq!(r.recall, 1.0);
        assert!((r.precision - 0.25).abs() < 1e-9);
        assert_eq!(r.retrieved, 4);
    }

    #[test]
    fn an_unattempted_question_counts_as_zero_in_the_means() {
        let b = wine();
        let report = graded(&b, vec![perfect(b.question("cq-02").unwrap())]);

        // One perfect attempt, and every other question left out.
        let share = 1.0 / b.questions.len() as f64;
        assert!((report.means.recall - share).abs() < 1e-9, "{report:?}");
        assert!((report.means.precision - share).abs() < 1e-9, "{report:?}");
    }

    #[test]
    fn a_benchmark_built_with_no_mean_to_give_is_refused_as_its_own_fault() {
        // The readers refuse both; a benchmark built in code skips them.
        let b = wine();
        let t = trace_with(&b, Vec::new());
        let mut unasked = b.clone();
        unasked.questions.clear();
        let mut unanchored = b.clone();
        unanchored.questions[1].expected_anchors.clear();
        let question = unanchored.questions[1].id.clone();

        for (built, refusal) in [
            (unasked, Refusal::NoQuestions(b.iri.clone())),
            (
                unanchored,
                Refusal::Missing {
                    record: question,
                    slot: "expected_anchors",
                },
            ),
        ] {
            match grade(&built, &t, Allowed::default()) {
                Err(Error::Benchmark(r)) => assert_eq!(r, refusal),
                other => panic!("expected {refusal:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn low_means_do_not_fail_a_grade() {
        let b = wine();
        let noisy = b.questions.iter().map(|q| with_noise(perfect(q), 500));

        let report = graded(&b, noisy.collect());

        let precision = report.means.precision;
        assert!(precision > 0.0 && precision < 0.02, "{precision}");
        assert!(report.passed, "{}", report.to_text());
    }

    #[test]
    fn unknown_attempts_are_listed_not_graded() {
        let b = wine();
        let mut attempts: Vec<Attempt> = b.questions.iter().map(perfect).collect();
        attempts.push(Attempt::empty("cq-99"));
        let report = graded(&b, attempts);
        assert!(report.passed);
        assert_eq!(report.unknown_attempts, vec!["cq-99"]);
    }

    #[test]
    fn wrong_benchmark_or_format_is_an_error() {
        let b = wine();
        let mut t = trace_with(&b, Vec::new());
        t.benchmark = "other".into();
        assert!(matches!(
            grade(&b, &t, Allowed::default()),
            Err(Error::Trace(_))
        ));
        let mut t = trace_with(&b, Vec::new());
        t.trace_format = "9.9".into();
        assert!(matches!(
            grade(&b, &t, Allowed::default()),
            Err(Error::Trace(_))
        ));
    }

    #[test]
    fn a_trace_over_another_dataset_or_version_is_an_error() {
        // Either one moved is enough: the same dataset at another version
        // is a different set of records. The message names both graphs, so
        // the reader sees what the trace said as well as what was wanted.
        let b = wine();
        let target = wine_target(&b);
        let moved_dataset = Graph {
            dataset: "other".into(),
            ..target.clone()
        };
        let moved_version = Graph {
            dataset_version: "0.0.1".into(),
            ..target.clone()
        };
        for (moved, value) in [(moved_dataset, "other"), (moved_version, "0.0.1")] {
            let mut t = trace_with(&b, Vec::new());
            t.graphs = [moved].into();
            match grade(&b, &t, Allowed::default()) {
                Err(Error::Trace(m)) => assert!(
                    [value, &target.dataset, &target.dataset_version]
                        .iter()
                        .all(|v| m.contains(&format!("{v:?}"))),
                    "{value}: {m}"
                ),
                other => panic!("{value}: expected Error::Trace, got {other:?}"),
            }
        }
    }

    #[test]
    fn citations_made_runs_only_where_wine_expects_citations() {
        let b = wine();
        let attempts = b.questions.iter().map(perfect).collect();
        let report = graded(&b, attempts);
        let ran: Vec<&str> = report
            .results
            .iter()
            .filter(|r| r.checks.iter().any(|c| c.name == CheckName::CitationsMade))
            .map(|r| r.question.as_str())
            .collect();
        assert_eq!(ran, ["cq-04", "cq-05", "cq-07", "cq-08"]);
    }

    #[test]
    fn a_plain_question_gets_only_the_checks_every_attempt_gets() {
        let b = wine();
        for id in ["cq-02", "cq-06"] {
            let q = b.question(id).unwrap();
            let names: Vec<CheckName> = grade_question(q, Some(&perfect(q)), Limits::default())
                .checks
                .iter()
                .map(|c| c.name)
                .collect();
            assert_eq!(
                names,
                [
                    CheckName::QuestionAttempted,
                    CheckName::AnchorsReached,
                    CheckName::CitationsGrounded,
                    CheckName::AbsenceWarranted,
                ],
                "{id}"
            );
        }
    }

    #[test]
    fn the_text_and_json_reports_spell_check_names_alike() {
        use CheckName::*;
        for name in [
            QuestionAttempted,
            AnchorsReached,
            CitationsGrounded,
            SequenceGrounded,
            AbsenceWarranted,
            CitationsMade,
            AbsenceAsserted,
            OrderMatched,
            BudgetKept,
            PrecisionMet,
        ] {
            assert_eq!(
                serde_json::to_value(name).unwrap(),
                serde_json::json!(name.as_str()),
                "{name:?}"
            );
        }
    }

    #[test]
    fn the_label_column_is_as_wide_as_the_longest_label() {
        let b = wine();
        let attempts = b.questions.iter().map(perfect).collect();
        let report = graded(&b, attempts);
        let widest = report
            .results
            .iter()
            .map(|r| format!("{} {}", r.question, kinds_label(&r.answer_kinds)).len())
            .max()
            .unwrap();
        let text = report.to_text();
        let verdicts: Vec<usize> = text
            .lines()
            .filter(|l| l.starts_with("  cq-"))
            .map(|l| l.find("  ok  ").unwrap() + 2)
            .collect();
        assert_eq!(verdicts, vec![2 + widest + 2; b.questions.len()], "{text}");
    }

    #[test]
    fn only_failed_checks_are_listed() {
        let b = wine();
        let text = graded(&b, abstaining(&b)).to_text();
        assert!(text.contains("absence-asserted: "), "{text}");
        assert!(!text.contains("question-attempted: "), "{text}");
    }

    #[test]
    fn a_full_trace_says_nothing_about_unattempted() {
        let b = wine();
        let attempts = b.questions.iter().map(perfect).collect();
        let text = graded(&b, attempts).to_text();
        let n = b.questions.len();
        assert!(
            text.contains(&format!(
                "\n{n} questions: {n} passed, 0 unanswered, 0 wrong\n"
            )),
            "{text}"
        );
    }

    #[test]
    fn a_pre_release_grades_as_its_release() {
        // A graph on `main` says `0.2.1-dev` while the key pins `0.2.1`,
        // and the other way round; either is the same release.
        let b = wine();
        let target = wine_target(&b);
        let pinned = target.dataset_version.clone();
        let dev_graph = Graph {
            dataset_version: format!("{pinned}-dev"),
            ..target
        };
        let mut t = trace_with(&b, Vec::new());
        t.graphs = [dev_graph.clone()].into();
        assert!(
            grade(&b, &t, Allowed::default()).is_ok(),
            "trace {pinned}-dev, key {pinned}"
        );
        let mut dev = b.clone();
        dev.target_datasets = [dev_graph].into();
        let t = trace_with(&b, Vec::new());
        assert!(
            grade(&dev, &t, Allowed::default()).is_ok(),
            "trace {pinned}, key {pinned}-dev"
        );
    }

    /// Wine's one target dataset.
    fn wine_target(b: &Benchmark) -> Graph {
        let [target] = b.target_datasets.iter().collect::<Vec<_>>()[..] else {
            panic!("wine targets one dataset: {:?}", b.target_datasets);
        };
        target.clone()
    }

    /// Dataset `name` at wine's target version.
    fn beside_wine(b: &Benchmark, name: &str) -> Graph {
        Graph {
            dataset: name.into(),
            ..wine_target(b)
        }
    }

    /// Wine's benchmark, made to target a second dataset, `catalog`.
    fn wine_and_catalog() -> Benchmark {
        let mut b = wine();
        b.target_datasets.insert(beside_wine(&b, "catalog"));
        b
    }

    #[test]
    fn a_trace_over_every_target_is_graded() {
        let b = wine_and_catalog();
        let t = trace_with(&b, Vec::new());

        assert!(grade(&b, &t, Allowed::default()).is_ok(), "{:?}", t.graphs);
    }

    #[test]
    fn a_trace_short_of_a_target_is_an_error_naming_it() {
        let b = wine_and_catalog();
        let mut t = trace_with(&b, Vec::new());
        t.graphs.retain(|g| g.dataset != "catalog");

        match grade(&b, &t, Allowed::default()) {
            Err(Error::Trace(m)) => assert!(m.contains("\"catalog\""), "{m}"),
            other => panic!("expected Error::Trace, got {other:?}"),
        }
    }

    #[test]
    fn a_trace_over_a_dataset_the_benchmark_does_not_target_is_an_error_naming_it() {
        let b = wine();
        let mut t = trace_with(&b, Vec::new());
        t.graphs.insert(beside_wine(&b, "stray"));

        match grade(&b, &t, Allowed::default()) {
            Err(Error::Trace(m)) => assert!(m.contains("\"stray\""), "{m}"),
            other => panic!("expected Error::Trace, got {other:?}"),
        }
    }

    #[test]
    fn an_older_trace_against_several_targets_is_told_to_name_them_in_graphs() {
        // Its format names one graph, so no edit to its `graph` could pass.
        let b = wine_and_catalog();
        let mut t = trace_with(&b, Vec::new());
        t.trace_format = "0.2".into();
        t.graphs.retain(|g| g.dataset != "catalog");

        match grade(&b, &t, Allowed::default()) {
            Err(Error::Trace(m)) => assert!(
                m.contains("\"0.2\"") && m.contains("\"0.3\"") && m.contains("`graphs`"),
                "{m}"
            ),
            other => panic!("expected Error::Trace, got {other:?}"),
        }
    }

    #[test]
    fn an_older_trace_over_a_benchmarks_one_target_is_graded() {
        let b = wine();
        for format in ["0.1", "0.2"] {
            let mut t = trace_with(&b, Vec::new());
            t.trace_format = format.into();

            let graded = grade(&b, &t, Allowed::default());

            assert!(graded.is_ok(), "{format}: {:?}", graded.err());
        }
    }

    #[test]
    fn a_benchmark_built_targeting_one_dataset_twice_is_refused_as_its_own_fault() {
        // The readers refuse one; a benchmark built in code skips them.
        let mut b = wine();
        let t = trace_with(&b, Vec::new());
        let target = wine_target(&b);
        b.target_datasets.insert(Graph {
            dataset_version: "9.9.9".into(),
            ..target.clone()
        });

        match grade(&b, &t, Allowed::default()) {
            Err(Error::Benchmark(r)) => assert_eq!(
                r,
                Refusal::RepeatedTargetDataset {
                    benchmark: b.id.clone(),
                    dataset: target.dataset
                }
            ),
            other => panic!("expected Error::Benchmark, got {other:?}"),
        }
    }

    #[test]
    fn a_benchmark_built_with_no_target_is_refused_as_its_own_fault() {
        let mut b = wine();
        let t = trace_with(&b, Vec::new());
        b.target_datasets.clear();

        match grade(&b, &t, Allowed::default()) {
            Err(Error::Benchmark(r)) => assert_eq!(
                r,
                Refusal::Missing {
                    record: b.id.clone(),
                    slot: "target_datasets",
                }
            ),
            other => panic!("expected Error::Benchmark, got {other:?}"),
        }
    }

    #[test]
    fn text_rendering_names_every_graph_at_its_version() {
        let b = wine_and_catalog();
        let report = graded(&b, Vec::new());

        let text = report.to_text();

        let header = text.lines().next().unwrap();
        let version = wine_target(&wine()).dataset_version;
        let named = [
            format!("catalog {version}"),
            format!("worked-example {version}"),
        ];
        assert!(
            named.iter().all(|g| header.contains(g.as_str())),
            "{header}"
        );
    }

    /// The graphs `pairs` names, each a `(dataset, version)`.
    fn graphs(pairs: &[(&str, &str)]) -> BTreeSet<Graph> {
        pairs.iter().map(|(d, v)| at(d, v)).collect()
    }

    #[test]
    fn exactly_the_targets_are_on_target_a_pre_release_as_its_release() {
        let targets = graphs(&[("d", "1.0.0"), ("e", "2.0.0")]);

        let off = off_target(&graphs(&[("d", "1.0.0-dev"), ("e", "2.0.0")]), &targets);

        assert_eq!(off, []);
    }

    #[test]
    fn each_way_a_trace_misses_its_targets_is_named() {
        let targets = graphs(&[("d", "1"), ("e", "1")]);
        let ran = graphs(&[("d", "2"), ("f", "1")]);

        let off = off_target(&ran, &targets);

        assert_eq!(
            off,
            [
                OffTarget::Version {
                    ran: at("d", "2"),
                    target: at("d", "1"),
                },
                OffTarget::Missing(at("e", "1")),
                OffTarget::Untargeted(at("f", "1")),
            ]
        );
    }

    #[test]
    fn text_rendering_names_failures() {
        let b = wine();
        let q = b.question("cq-03").unwrap();
        let mut a = perfect(q);
        a.asserts_absence = false;
        let report = graded(&b, vec![a]);
        let text = report.to_text();
        assert!(text.contains("cq-03 closed_world_negative"), "{text}");
        assert!(text.contains("UNATTEMPTED"), "{text}");
        let n = b.questions.len();
        assert!(
            text.contains(&format!(
                "{n} questions: 0 passed, 1 unanswered, 0 wrong, {} unattempted",
                n - 1
            )),
            "{text}"
        );
    }

    #[test]
    fn an_unanswered_negative_is_not_a_wrong_answer() {
        // Both fail a grade that allows nothing; the outcome tells them
        // apart.
        let b = wine();
        let report = graded(&b, vec![silent_negative(&b), false_absence(&b)]);
        assert_eq!(result(&report, "cq-03").outcome, Outcome::Unanswered);
        assert_eq!(result(&report, "cq-04").outcome, Outcome::Wrong);
    }

    #[test]
    fn a_failed_check_says_how_it_failed() {
        let b = wine();
        let mut missed = perfect(b.question("cq-04").unwrap());
        missed
            .retrieved
            .remove("https://w3id.org/wine-linkml/grilled-meat");
        let report = graded(&b, vec![silent_negative(&b), missed]);
        let silence = check(result(&report, "cq-03"), CheckName::AbsenceAsserted);
        let wrong = check(result(&report, "cq-04"), CheckName::AnchorsReached);
        assert_eq!(silence.failure, Some(Failure::Silence), "{silence:?}");
        assert_eq!(wrong.failure, Some(Failure::Wrong), "{wrong:?}");
    }

    #[test]
    fn a_passed_check_records_no_failure() {
        let b = wine();
        let report = graded(&b, b.questions.iter().map(perfect).collect());
        let failures: Vec<&Check> = report
            .results
            .iter()
            .flat_map(|r| &r.checks)
            .filter(|c| c.failure.is_some())
            .collect();
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// Wine's benchmark with the least budget its reader would accept: its
    /// most anchors on one question.
    fn budgeted() -> Benchmark {
        let b = wine();
        let least = b.questions.iter().map(|q| q.expected_anchors.len()).max();
        Benchmark {
            limits: Limits {
                retrieval_budget: least,
                ..Limits::default()
            },
            ..b
        }
    }

    /// `a` with enough noise to retrieve `extra` records past `b`'s budget
    /// (0 for exactly the budget).
    fn past_budget(b: &Benchmark, a: Attempt, extra: usize) -> Attempt {
        let noise = b.limits.retrieval_budget.unwrap() + extra - a.retrieved.len();
        with_noise(a, noise)
    }

    /// `a` with `noise` more records retrieved.
    fn with_noise(mut a: Attempt, noise: usize) -> Attempt {
        a.retrieved
            .extend((0..noise).map(|i| format!("https://w3id.org/wine-linkml/noise-{i}")));
        a
    }

    /// A perfect attempt at cq-02, `extra` records past the budget.
    fn cq_02_past_budget(b: &Benchmark, extra: usize) -> Attempt {
        past_budget(b, perfect(b.question("cq-02").unwrap()), extra)
    }

    #[test]
    fn an_attempt_over_budget_is_over_limit() {
        let b = budgeted();
        let report = graded(&b, vec![cq_02_past_budget(&b, 1)]);
        let r = result(&report, "cq-02");
        let c = check(r, CheckName::BudgetKept);
        assert_eq!(c.failure, Some(Failure::OverLimit), "{c:?}");
        assert_eq!(r.outcome, Outcome::OverLimit);
    }

    #[test]
    fn an_attempt_retrieving_exactly_the_budget_keeps_it() {
        let b = budgeted();
        let report = graded(&b, vec![cq_02_past_budget(&b, 0)]);
        let r = result(&report, "cq-02");
        assert!(check(r, CheckName::BudgetKept).passed, "{r:?}");
        assert_eq!(r.outcome, Outcome::Passed);
    }

    #[test]
    fn a_wrong_answer_over_budget_is_wrong() {
        let b = budgeted();
        let mut a = cq_02_past_budget(&b, 1);
        a.asserts_absence = true;
        let report = graded(&b, vec![a]);
        assert_eq!(result(&report, "cq-02").outcome, Outcome::Wrong);
    }

    #[test]
    fn silence_over_budget_is_over_limit() {
        // The limit is not silence, so it outranks it.
        let b = budgeted();
        let report = graded(&b, vec![past_budget(&b, silent_negative(&b), 1)]);
        assert_eq!(result(&report, "cq-03").outcome, Outcome::OverLimit);
    }

    /// Wine's benchmark with a citation precision floor of `floor`.
    fn floored(floor: f64) -> Benchmark {
        Benchmark {
            limits: Limits {
                citation_precision_floor: Some(floor),
                ..Limits::default()
            },
            ..wine()
        }
    }

    /// A perfect attempt at cq-04 that cites everything it retrieves: its
    /// anchors and `noise` more records.
    fn cq_04_citing_noise(b: &Benchmark, noise: usize) -> Attempt {
        let mut a = with_noise(perfect(b.question("cq-04").unwrap()), noise);
        a.cited = a.retrieved.clone();
        a
    }

    /// The precision-met check on cq-04 cited with `noise` per its
    /// anchors: `noise(n)` extra citations for `n` anchors.
    fn cq_04_precision(b: &Benchmark, noise: fn(usize) -> usize) -> QuestionResult {
        let anchors = b.question("cq-04").unwrap().expected_anchors.len();
        let a = cq_04_citing_noise(b, noise(anchors));
        result(&graded(b, vec![a]), "cq-04").clone()
    }

    #[test]
    fn citing_everything_falls_under_the_precision_floor() {
        // One citation past half the anchors' share.
        let r = cq_04_precision(&floored(0.5), |n| n + 1);
        let c = check(&r, CheckName::PrecisionMet);
        assert_eq!(c.failure, Some(Failure::OverLimit), "{c:?}");
        assert_eq!(r.outcome, Outcome::OverLimit);
    }

    #[test]
    fn a_citation_precision_at_the_floor_meets_it() {
        // As many citations past the anchors as anchors: exactly half.
        let r = cq_04_precision(&floored(0.5), |n| n);
        assert!(check(&r, CheckName::PrecisionMet).passed, "{r:?}");
        assert_eq!(r.outcome, Outcome::Passed);
    }

    #[test]
    fn an_attempt_citing_nothing_is_not_held_to_the_floor() {
        // cq-02 expects no citations, so a perfect attempt cites nothing.
        let b = floored(1.0);
        let report = graded(&b, vec![perfect(b.question("cq-02").unwrap())]);
        let r = result(&report, "cq-02");
        assert!(
            r.checks.iter().all(|c| c.name != CheckName::PrecisionMet),
            "{r:?}"
        );
        assert_eq!(r.outcome, Outcome::Passed);
    }

    #[test]
    fn a_share_above_the_floor_passes_however_much_was_retrieved() {
        // Every citation is an anchor, though most of what was retrieved
        // is not: measured over the retrieved records it would fail.
        let b = floored(0.5);
        let a = with_noise(perfect(b.question("cq-04").unwrap()), 4);
        let report = graded(&b, vec![a]);
        let r = result(&report, "cq-04");
        assert!(check(r, CheckName::PrecisionMet).passed, "{r:?}");
    }

    #[test]
    fn over_limit_passes_only_when_allowed() {
        // Every question perfect but cq-02, which is only over budget.
        let b = budgeted();
        let attempts: Vec<Attempt> = b
            .questions
            .iter()
            .map(|q| match q.id.as_str() {
                "cq-02" => cq_02_past_budget(&b, 1),
                _ => perfect(q),
            })
            .collect();
        let t = trace_with(&b, attempts);
        let graded = |allowed: Allowed| grade(&b, &t, allowed).unwrap();
        let allowed = graded(Allowed::new([Allow::OverLimit]));
        assert!(allowed.passed, "{}", allowed.to_text());
        assert!(!result(&allowed, "cq-02").rejected);
        let other = graded(unanswered());
        assert!(!other.passed, "{}", other.to_text());
        assert!(result(&other, "cq-02").rejected);
    }

    #[test]
    fn a_failed_check_the_grade_allows_is_marked_in_the_text() {
        let b = wine();
        let t = trace_with(&b, vec![silent_negative(&b)]);
        let text = |allowed: Allowed| grade(&b, &t, allowed).unwrap().to_text();
        let allowed = text(unanswered());
        assert!(
            allowed.contains("absence-asserted (allowed): "),
            "{allowed}"
        );
        let rejected = text(Allowed::default());
        assert!(rejected.contains("absence-asserted: "), "{rejected}");
    }

    #[test]
    fn a_failed_check_recording_no_failure_is_rejected() {
        // `grade` never builds one; a report read back or built by hand can.
        let b = wine();
        let report = graded(&b, vec![false_absence(&b)]);
        let mut r = result(&report, "cq-04").clone();
        for c in &mut r.checks {
            c.failure = None;
        }
        assert!(everything().rejects(&r), "{r:?}");
    }

    #[test]
    fn an_unattempted_result_with_no_checks_is_rejected() {
        let b = wine();
        let report = graded(&b, Vec::new());
        let mut r = report.results[0].clone();
        r.checks.clear();
        assert!(everything().rejects(&r), "{r:?}");
    }

    #[test]
    fn silence_over_budget_needs_both_allowed() {
        // Allowing its worst failure alone would let more retrieval pass
        // an answer the same silence within budget fails.
        let b = budgeted();
        let t = trace_with(&b, vec![past_budget(&b, silent_negative(&b), 1)]);
        let rejected = |allowed: Allowed| {
            let report = grade(&b, &t, allowed).unwrap();
            result(&report, "cq-03").rejected
        };
        assert!(rejected(Allowed::new([Allow::OverLimit])));
        assert!(rejected(unanswered()));
        assert!(!rejected(Allowed::new([
            Allow::Unanswered,
            Allow::OverLimit
        ])));
    }

    #[test]
    fn the_summary_line_counts_over_limit_only_when_there_is_some() {
        let b = budgeted();
        let all = |extra| -> Vec<Attempt> {
            b.questions
                .iter()
                .map(|q| match q.id.as_str() {
                    "cq-02" => cq_02_past_budget(&b, extra),
                    _ => perfect(q),
                })
                .collect()
        };
        let over = graded(&b, all(1));
        assert_eq!(over.summary.over_limit, 1);
        let text = over.to_text();
        assert!(text.contains(", 1 over-limit, "), "{text}");
        let within = graded(&b, all(0)).to_text();
        assert!(!within.contains("over-limit"), "{within}");
    }

    #[test]
    fn an_abstention_with_another_failure_is_wrong() {
        // Silence excuses only itself, so a second failure of another kind
        // makes the attempt wrong.
        let b = wine();
        let mut a = silent_negative(&b);
        a.cited.insert("https://w3id.org/wine-linkml/merlot".into());
        let report = graded(&b, vec![a]);
        assert_eq!(result(&report, "cq-03").outcome, Outcome::Wrong);
    }

    #[test]
    fn a_silent_negative_whose_records_were_not_reached_is_wrong() {
        // Silence without the records is a retrieval failure, like a missed
        // anchor on a positive; only silence with them in hand abstains.
        let b = wine();
        let report = graded(&b, vec![Attempt::empty("cq-03")]);
        assert_eq!(result(&report, "cq-03").outcome, Outcome::Wrong);
    }

    #[test]
    fn the_summary_partitions_the_questions() {
        let b = wine();
        let fine = perfect(b.question("cq-02").unwrap());
        let report = graded(&b, vec![fine, silent_negative(&b), false_absence(&b)]);
        assert_eq!(
            report.summary,
            Summary {
                questions: b.questions.len(),
                passed: 1,
                unanswered: 1,
                over_limit: 0,
                wrong: 1,
                unattempted: b.questions.len() - 3,
            }
        );
    }

    /// A grade that lets an unanswered question through.
    fn unanswered() -> Allowed {
        Allowed::new([Allow::Unanswered])
    }

    /// A grade that allows everything `--allow` can name.
    fn everything() -> Allowed {
        Allowed::new(<Allow as clap::ValueEnum>::value_variants().iter().copied())
    }

    #[test]
    fn allow_is_spelled_alike_by_the_cli_and_the_report() {
        for &allow in <Allow as clap::ValueEnum>::value_variants() {
            let cli = clap::ValueEnum::to_possible_value(&allow).unwrap();
            assert_eq!(cli.get_name(), allow.as_str(), "{allow:?}");
            assert_eq!(
                serde_json::to_value(allow).unwrap(),
                serde_json::json!(allow.as_str()),
                "{allow:?}"
            );
        }
    }

    #[test]
    fn an_allowed_outcome_is_labelled_as_allow_spells_it() {
        for &allow in <Allow as clap::ValueEnum>::value_variants() {
            let label = Outcome::of(Some(allow.failure())).label(false);
            assert_eq!(label, allow.as_str(), "{allow:?}");
        }
    }

    #[test]
    fn unanswered_passes_only_when_allowed() {
        assert!(unanswered().admits(Failure::Silence));
        assert!(!Allowed::default().admits(Failure::Silence));
    }

    #[test]
    fn a_wrong_answer_is_never_allowed() {
        assert!(!everything().admits(Failure::Wrong));
    }

    #[test]
    fn an_unattempted_question_is_never_allowed() {
        // Allowing it would pass an empty trace.
        let b = wine();
        let report = grade(&b, &trace_with(&b, Vec::new()), everything()).unwrap();
        assert!(!report.passed, "{}", report.to_text());
    }

    #[test]
    fn a_passed_question_is_never_rejected() {
        let b = wine();
        let report = graded(&b, b.questions.iter().map(perfect).collect());
        assert!(
            report
                .results
                .iter()
                .all(|r| !Allowed::default().rejects(r)),
            "{}",
            report.to_text()
        );
    }

    #[test]
    fn passed_follows_what_is_allowed() {
        let b = wine();
        let t = trace_with(&b, abstaining(&b));
        let tolerant = grade(&b, &t, unanswered()).unwrap();
        assert_eq!(tolerant.allowed, unanswered());
        assert!(tolerant.passed, "{}", tolerant.to_text());
        let strict = grade(&b, &t, Allowed::default()).unwrap();
        assert!(!strict.passed, "{}", strict.to_text());
    }

    /// Wine graded from a trace with no attempts that names `files`.
    fn graded_from(files: Vec<GraphFile>) -> Report {
        let b = wine();
        let mut t = trace_with(&b, Vec::new());
        t.files = files;
        grade(&b, &t, Allowed::default()).unwrap()
    }

    /// One file that states wine's target, and one that states no dataset.
    fn stating_and_silent() -> [GraphFile; 2] {
        [
            GraphFile::new("wine.ttl", b"wine", wine().target_datasets),
            GraphFile::new("edges.ttl", b"edges", []),
        ]
    }

    #[test]
    fn a_report_names_the_files_its_trace_names() {
        let files = stating_and_silent().to_vec();

        assert_eq!(graded_from(files.clone()).files, files);
    }

    #[test]
    fn a_report_on_a_trace_naming_no_file_writes_none() {
        let json = serde_json::to_value(graded_from(Vec::new())).unwrap();

        assert_eq!(json.get("files"), None, "{json}");
    }

    #[test]
    fn the_text_report_names_each_file_with_its_digest_and_what_it_states() {
        let [stating, silent] = stating_and_silent();

        let text = graded_from(vec![stating.clone(), silent.clone()]).to_text();

        let line = |file: &GraphFile| {
            text.lines()
                .find(|l| l.contains(&file.name))
                .unwrap_or_else(|| panic!("no line for {}: {text}", file.name))
        };
        let target = stating.graphs.first().unwrap();
        for said in [&stating.sha256, &target.dataset, &target.dataset_version] {
            assert!(line(&stating).contains(said.as_str()), "{said}: {text}");
        }
        assert!(
            line(&silent).contains(&silent.sha256) && line(&silent).contains("no dataset"),
            "{text}"
        );
    }

    #[test]
    fn the_text_report_says_when_the_trace_records_no_files() {
        // One line in place of the two that name files, whatever it says.
        let named = graded_from(stating_and_silent().to_vec()).to_text();
        let unnamed = graded_from(Vec::new()).to_text();

        let only_in = |a: &str, b: &str| a.lines().filter(|l| !b.lines().any(|m| m == *l)).count();
        assert_eq!(
            (only_in(&named, &unnamed), only_in(&unnamed, &named)),
            (2, 1),
            "{named}\n{unnamed}"
        );
    }

    #[test]
    fn text_rendering_names_what_is_allowed() {
        let b = wine();
        let header = |allowed: &Allowed| {
            let report = grade(&b, &trace_with(&b, Vec::new()), allowed.clone()).unwrap();
            report.to_text().lines().next().unwrap().to_owned()
        };
        let none = header(&Allowed::default());
        assert!(!none.contains("allowing"), "{none}");
        for &allow in <Allow as clap::ValueEnum>::value_variants() {
            let one = header(&Allowed::new([allow]));
            assert!(
                one.ends_with(&format!("allowing {}", allow.as_str())),
                "{one}"
            );
        }
    }

    #[test]
    fn the_verdict_column_shows_the_outcome() {
        let b = wine();
        let text = graded(&b, vec![silent_negative(&b), false_absence(&b)]).to_text();
        assert!(line(&text, "cq-03").contains("  UNANSWERED  "), "{text}");
        assert!(line(&text, "cq-04").contains("  WRONG  "), "{text}");
        assert!(line(&text, "cq-02").contains("  UNATTEMPTED  "), "{text}");
    }

    #[test]
    fn an_allowed_outcome_is_in_lowercase() {
        // Capitals mark what failed the grade, and with unanswered allowed
        // an unanswered negative did not.
        let b = wine();
        let t = trace_with(&b, vec![silent_negative(&b)]);
        let text = grade(&b, &t, unanswered()).unwrap().to_text();
        assert!(line(&text, "cq-03").contains("  unanswered  "), "{text}");
        assert!(line(&text, "cq-02").contains("  UNATTEMPTED  "), "{text}");
    }

    /// A one-question benchmark ordered by `rank` over `values`, each a
    /// record and its value, as the reader reads it from Turtle.
    fn ordered_by_rank(values: &[(&str, &str)]) -> Benchmark {
        let values: Vec<(&str, &str, &str)> =
            values.iter().map(|(r, v)| (*r, "rank", *v)).collect();
        Benchmark::from_turtle(&crate::benchmark::tests::turtle_ordered(&values)).unwrap()
    }

    /// `record` as an IRI into the ordered benchmarks' target.
    fn iri(record: &str) -> String {
        format!("{}{record}", crate::benchmark::tests::S)
    }

    /// The outcome of an attempt at `b`'s one question that retrieves its
    /// anchors and gives `sequence`.
    fn given(b: &Benchmark, sequence: Option<&[&str]>) -> QuestionResult {
        let q = &b.questions[0];
        let attempt = Attempt {
            sequence: sequence.map(|s| s.iter().map(|r| iri(r)).collect()),
            ..perfect(q)
        };
        grade_question(q, Some(&attempt), Limits::default())
    }

    #[test]
    fn an_answer_out_of_order_is_wrong() {
        let b = ordered_by_rank(&[("a", "1"), ("b", "2"), ("c", "3")]);
        let r = given(&b, Some(&["c", "b", "a"]));
        assert!(check(&r, CheckName::AnchorsReached).passed, "{r:?}");
        assert!(!check(&r, CheckName::OrderMatched).passed, "{r:?}");
        assert_eq!(r.outcome, Outcome::Wrong);
    }

    #[test]
    fn an_answer_in_order_passes() {
        let b = ordered_by_rank(&[("a", "1"), ("b", "2"), ("c", "3")]);
        let r = given(&b, Some(&["a", "b", "c"]));
        assert_eq!(r.outcome, Outcome::Passed, "{r:?}");
    }

    #[test]
    fn tied_records_pass_in_either_order() {
        let b = ordered_by_rank(&[("a", "1"), ("b", "1"), ("c", "2")]);
        for sequence in [["a", "b", "c"], ["b", "a", "c"]] {
            assert_eq!(
                given(&b, Some(&sequence)).outcome,
                Outcome::Passed,
                "{sequence:?}"
            );
        }
        assert_eq!(given(&b, Some(&["a", "c", "b"])).outcome, Outcome::Wrong);
    }

    #[test]
    fn positions_sort_as_numbers() {
        let b = ordered_by_rank(&[("p10", "10"), ("p9", "9")]);
        assert_eq!(given(&b, Some(&["p9", "p10"])).outcome, Outcome::Passed);
        assert_eq!(given(&b, Some(&["p10", "p9"])).outcome, Outcome::Wrong);
    }

    #[test]
    fn an_ordered_question_with_no_sequence_is_unanswered() {
        let b = ordered_by_rank(&[("a", "1"), ("b", "2")]);
        let r = given(&b, None);
        assert!(!check(&r, CheckName::OrderMatched).passed, "{r:?}");
        assert_eq!(r.outcome, Outcome::Unanswered);
    }

    #[test]
    fn silence_on_an_order_with_another_failure_is_wrong() {
        let b = ordered_by_rank(&[("a", "1"), ("b", "2")]);
        let q = &b.questions[0];
        let mut attempt = perfect(q);
        attempt.sequence = None;
        attempt.retrieved.remove(&iri("a"));
        assert_eq!(
            grade_question(q, Some(&attempt), Limits::default()).outcome,
            Outcome::Wrong
        );
    }

    #[test]
    fn a_ranked_record_missing_from_the_sequence_is_wrong_and_named() {
        // An empty sequence leaves every ranked record out; giving none is
        // the abstention.
        let b = ordered_by_rank(&[("a", "1"), ("b", "2"), ("c", "3")]);
        for (sequence, missing) in [
            (&["a", "c"][..], vec![iri("b")]),
            (&[][..], vec![iri("a"), iri("b"), iri("c")]),
        ] {
            let r = given(&b, Some(sequence));
            let c = check(&r, CheckName::OrderMatched);
            assert!(!c.passed, "{sequence:?}: {c:?}");
            assert_eq!(c.missing, missing, "{sequence:?}");
            assert_eq!(r.outcome, Outcome::Wrong, "{sequence:?}");
        }
    }

    #[test]
    fn other_records_in_a_sequence_leave_its_order_alone() {
        let b = ordered_by_rank(&[("a", "1"), ("b", "2")]);
        let q = &b.questions[0];
        let mut attempt = perfect(q);
        attempt.retrieved.extend([iri("x"), iri("y")]);
        // Before, between, and after: an unranked record read as the
        // lowest tier or the highest would fail one of them.
        attempt.sequence = Some(["x", "a", "y", "b", "x2"].map(iri).to_vec());
        attempt.retrieved.insert(iri("x2"));
        assert_eq!(
            grade_question(q, Some(&attempt), Limits::default()).outcome,
            Outcome::Passed
        );
    }

    #[test]
    fn a_record_in_the_sequence_never_retrieved_is_ungrounded() {
        let b = ordered_by_rank(&[("a", "1"), ("b", "2")]);
        let r = given(&b, Some(&["a", "z", "b"]));
        let c = check(&r, CheckName::SequenceGrounded);
        assert!(!c.passed, "{c:?}");
        assert_eq!(c.missing, vec![iri("z")]);
        assert_eq!(r.outcome, Outcome::Wrong);
    }

    /// `ordered_by_rank`'s benchmark with no `ordered_by`, so its
    /// question is unordered though its values are at `rank`.
    fn unordered() -> Benchmark {
        let values = [("a", "rank", "1"), ("b", "rank", "2")];
        Benchmark::from_turtle(&crate::benchmark::tests::turtle_key(&values, &[])).unwrap()
    }

    #[test]
    fn an_unordered_question_runs_no_order_check() {
        let b = unordered();
        let r = given(&b, Some(&["b", "a"]));
        assert!(
            r.checks.iter().all(|c| c.name != CheckName::OrderMatched),
            "{r:?}"
        );
        assert_eq!(r.outcome, Outcome::Passed);
    }

    #[test]
    fn a_sequence_is_grounded_only_when_one_is_given() {
        // On an unordered question too: a record named is a record claimed.
        let b = unordered();
        let grounded = |sequence: Option<&[&str]>| {
            given(&b, sequence)
                .checks
                .iter()
                .find(|c| c.name == CheckName::SequenceGrounded)
                .map(|c| c.passed)
        };
        assert_eq!(grounded(None), None);
        assert_eq!(grounded(Some(&["a"])), Some(true));
        assert_eq!(grounded(Some(&["a", "z"])), Some(false));
    }

    #[test]
    fn two_silences_leave_a_question_unanswered() {
        // A negative the key also orders, its records reached, with no
        // absence asserted and no sequence.
        let b = ordered_by_rank(&[("a", "1"), ("b", "2")]);
        let mut q = b.questions[0].clone();
        q.answer_kinds.insert(AnswerKind::ClosedWorldNegative);
        q.unconnected_anchors = q.expected_anchors.clone();
        let attempt = Attempt {
            asserts_absence: false,
            sequence: None,
            ..perfect(&q)
        };
        let r = grade_question(&q, Some(&attempt), Limits::default());
        let failed: Vec<CheckName> = r
            .checks
            .iter()
            .filter(|c| !c.passed)
            .map(|c| c.name)
            .collect();
        assert_eq!(
            failed,
            [CheckName::AbsenceAsserted, CheckName::OrderMatched],
            "{r:?}"
        );
        assert_eq!(r.outcome, Outcome::Unanswered);
    }

    #[test]
    fn an_unanswered_order_passes_when_unanswered_is_allowed() {
        // The baseline gives no sequence, and a benchmark's CI grades it
        // with unanswered allowed.
        let b = ordered_by_rank(&[("a", "1"), ("b", "2")]);
        let report = grade(&b, &trace_with(&b, abstaining(&b)), unanswered()).unwrap();
        assert!(report.passed, "{}", report.to_text());
        assert_eq!(report.summary.unanswered, 1);
    }

    /// The report line for one question.
    fn line<'a>(text: &'a str, id: &str) -> &'a str {
        text.lines()
            .find(|l| l.trim_start().starts_with(id))
            .unwrap_or_else(|| panic!("no line for {id} in {text}"))
    }
}
