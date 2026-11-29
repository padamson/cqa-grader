//! The baseline against wine, end to end through the public API.

use std::collections::BTreeSet;

use cqa_grader::{Allowed, AnswerKind, Baseline, Benchmark, CheckName, Order, Outcome, grade};

mod common;

use common::fixture_text as fixture;

fn wine() -> (Benchmark, Baseline) {
    (
        common::wine_benchmark(),
        Baseline::from_turtle(&fixture("wine.ttl")).unwrap(),
    )
}

#[test]
fn wines_graph_states_its_benchmarks_target() {
    // The CLI tests that run the baseline over wine.ttl with no flags rely
    // on this, so a fixture regen that moves one off the other fails here.
    let (benchmark, baseline) = wine();
    assert_eq!(
        baseline
            .stated_graph()
            .unwrap()
            .into_iter()
            .collect::<BTreeSet<_>>(),
        benchmark.target_datasets
    );
}

#[test]
fn the_baseline_leaves_only_closed_world_negatives_unanswered() {
    // It reaches every anchor and never asserts absence, so a negative
    // fails its own check and nothing else does, which is an abstention.
    let (benchmark, baseline) = wine();
    let trace = baseline
        .run(&benchmark, benchmark.target_datasets.clone(), 1)
        .unwrap();
    let report = grade(&benchmark, &trace, Allowed::default()).unwrap();
    for r in &report.results {
        let failed: Vec<CheckName> = r
            .checks
            .iter()
            .filter(|c| !c.passed)
            .map(|c| c.name)
            .collect();
        let negative = r.answer_kinds.contains(&AnswerKind::ClosedWorldNegative);
        let (expected_failed, expected_outcome): (&[CheckName], Outcome) = if negative {
            (&[CheckName::AbsenceAsserted], Outcome::Unanswered)
        } else {
            (&[], Outcome::Passed)
        };
        assert_eq!(failed, expected_failed, "{}", r.question);
        assert_eq!(r.outcome, expected_outcome, "{}", r.question);
    }
}

#[test]
fn the_baseline_never_reads_the_key() {
    // Same questions, everything but the id and the text blanked: the
    // trace must not change. Answer kinds are blanked too, or a baseline
    // that asserted absence because the key says closed_world_negative
    // would pass; so are the target pins, or one that copied the
    // benchmark's dataset into its trace would. Limits are set, as wine
    // sets none, so a baseline that stopped at its budget or trimmed its
    // citations to the floor would differ.
    let (benchmark, baseline) = wine();
    let honest = baseline
        .run(&benchmark, benchmark.target_datasets.clone(), 1)
        .unwrap();
    let mut blind = benchmark.clone();
    blind.target_schema.clear();
    blind.target_schema_version.clear();
    blind.target_datasets.clear();
    blind.limits.retrieval_budget = Some(1);
    blind.limits.citation_precision_floor = Some(1.0);
    for q in &mut blind.questions {
        q.ground_truth.clear();
        q.answer_kinds.clear();
        q.expected_anchors.clear();
        q.expected_citations.clear();
        q.unconnected_anchors.clear();
        q.connecting_class = None;
        // Wine orders no question, so a blank order would change nothing.
        q.order = Some(Order {
            slot: "rank".into(),
            tiers: vec![BTreeSet::from(["https://example.org/r".to_string()])],
        });
    }
    let blinded = baseline
        .run(&blind, benchmark.target_datasets.clone(), 1)
        .unwrap();
    assert_eq!(honest, blinded);
}

#[test]
fn the_baseline_never_asserts_absence() {
    let (benchmark, baseline) = wine();
    for hops in 0..=2 {
        let trace = baseline
            .run(&benchmark, benchmark.target_datasets.clone(), hops)
            .unwrap();
        let asserted: Vec<&str> = trace
            .attempts
            .iter()
            .filter(|a| a.asserts_absence)
            .map(|a| a.question.as_str())
            .collect();
        assert_eq!(asserted, Vec::<&str>::new(), "at {hops} hops");
    }
}

#[test]
fn entry_points_alone_are_not_enough() {
    // At zero hops the baseline retrieves only what the question names.
    // Wine's attribution question names a food and asks for the wine; the
    // recommendation that joins them is one edge away, so this must fail.
    // Recorded so a change in the fixture or the linker is noticed.
    let (benchmark, baseline) = wine();
    let trace = baseline
        .run(&benchmark, benchmark.target_datasets.clone(), 0)
        .unwrap();
    let report = grade(&benchmark, &trace, Allowed::default()).unwrap();
    let failed: Vec<&str> = report
        .results
        .iter()
        .filter(|r| r.outcome != Outcome::Passed)
        .map(|r| r.question.as_str())
        .collect();
    assert!(failed.contains(&"cq-04"), "{}", report.to_text());
}
