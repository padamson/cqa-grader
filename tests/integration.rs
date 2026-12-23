//! The baseline against wine, end to end through the public API.

use std::collections::BTreeSet;

use cqa_grader::{
    Allowed, AnswerKind, Baseline, Benchmark, CheckName, Error, Graph, GraphFile, Order, Outcome,
    grade,
};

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
    assert_eq!(*baseline.stated_graphs(), benchmark.target_datasets);
}

#[test]
fn the_baselines_trace_names_the_file_it_loaded_with_its_digest() {
    let benchmark = common::wine_benchmark();
    let path = common::fixture_path("wine.ttl");
    let baseline = Baseline::from_paths([&path]).unwrap();

    let trace = baseline
        .run(&benchmark, benchmark.target_datasets.clone(), 1)
        .unwrap();

    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        trace.files,
        [GraphFile::new(
            "wine.ttl",
            &bytes,
            benchmark.target_datasets.clone()
        )]
    );
}

#[test]
fn a_run_over_graphs_its_files_do_not_state_is_refused() {
    // Its trace would name a file stating a dataset its `graphs` leave out,
    // which is not a trace this crate writes or grades.
    let benchmark = common::wine_benchmark();
    let baseline = Baseline::from_paths([common::fixture_path("wine.ttl")]).unwrap();
    let elsewhere = Graph {
        dataset: "elsewhere".into(),
        dataset_version: "1".into(),
    };

    let run = baseline.run(&benchmark, [elsewhere].into(), 1);

    let refused = run.map(|trace| trace.graphs);
    assert!(
        matches!(&refused, Err(Error::Trace(m)) if m.contains("\"wine.ttl\"")),
        "{refused:?}"
    );
}

#[test]
fn the_baseline_leaves_only_negatives_and_orders_unanswered() {
    // It reaches every anchor, never asserts absence and gives no order, so
    // a negative or an ordered question fails its own check and nothing
    // else does, which is an abstention.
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
        let q = benchmark.question(&r.question).unwrap();
        let mut expected_failed = Vec::new();
        if q.answer_kinds.contains(&AnswerKind::ClosedWorldNegative) {
            expected_failed.push(CheckName::AbsenceAsserted);
        }
        if q.order.is_some() {
            expected_failed.push(CheckName::OrderMatched);
        }
        let expected_outcome = if expected_failed.is_empty() {
            Outcome::Passed
        } else {
            Outcome::Unanswered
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
        // On every question, where wine orders only one.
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

#[test]
fn a_baseline_trace_conforms_to_the_trace_schema() {
    // Over a file, so the trace names one, with every optional field set,
    // including those the baseline does not write itself.
    let benchmark = common::wine_benchmark();
    let mut trace = Baseline::from_paths([common::fixture_path("wine.ttl")])
        .unwrap()
        .run(&benchmark, benchmark.target_datasets.clone(), 1)
        .unwrap();
    trace.attempts[0].sequence = Some(trace.attempts[0].cited.iter().cloned().collect());
    trace.attempts[0].asserts_absence = true;
    trace.attempts[0].answer = Some("One.".into());
    trace.system.notes = Some("a run".into());

    assert_eq!(violations(&trace.to_json().unwrap()), Vec::<String>::new());
}

#[test]
fn the_reader_and_the_trace_schema_agree_on_a_traces_shape() {
    use serde_json::{Value, json};
    let good = json!({
        "trace_format": "0.3",
        "benchmark": "b",
        "graphs": [{"dataset": "d", "dataset_version": "1"}],
        "files": [{"name": "a", "sha256": "0".repeat(64)}],
        "system": {"name": "s"},
        "attempts": [{"question": "q", "retrieved": ["https://example.org/r"]}],
    });
    // Each case sets the value at a path in `good`, or takes it out.
    let cases: [(&str, Option<Value>, bool); 18] = [
        ("/benchmark", Some(json!("c")), true),
        ("/files/0/graphs", Some(Value::Null), true),
        ("/files", None, true),
        ("/system/version", Some(Value::Null), true),
        ("/attempts/0/retrieved", Some(Value::Null), true),
        ("/attempts/0/cited", Some(Value::Null), true),
        ("/attempts/0/asserts_absence", Some(Value::Null), true),
        ("/attempts/0/asserts_absence", Some(json!("yes")), false),
        ("/attempts/0/retrieved", Some(json!([3])), false),
        ("/attempts/0/asserts_absense", Some(json!(true)), false),
        ("/attempts/0/question", None, false),
        ("/attempts", Some(Value::Null), false),
        ("/attempts", None, false),
        ("/attempts", Some(json!({"q": {}})), false),
        ("/graphs", Some(json!([])), false),
        ("/graphs/0/dataset_version", None, false),
        ("/files/0/sha256", Some(json!("ABC")), false),
        ("/trace_format", Some(json!("9")), false),
    ];
    for (path, value, conforms) in cases {
        let mut trace = good.clone();
        let (parent, field) = path.rsplit_once('/').unwrap();
        let parent = trace.pointer_mut(parent).unwrap().as_object_mut().unwrap();
        match &value {
            Some(value) => parent.insert(field.into(), value.clone()),
            None => parent.remove(field),
        };
        let trace = trace.to_string();
        let read = cqa_grader::Trace::from_json(&trace);
        assert_eq!(
            read.is_ok(),
            conforms,
            "reader, {path} = {value:?}: {read:?}"
        );
        let found = violations(&trace);
        assert_eq!(
            found.is_empty(),
            conforms,
            "schema, {path} = {value:?}: {found:?}"
        );
    }
}

#[test]
fn a_trace_with_no_attempts_reads_but_does_not_conform() {
    // The one shape the reader takes and the schema does not: LinkML has no
    // way to require a list that may be empty.
    let trace = r#"{"trace_format": "0.3", "benchmark": "b", "system": {"name": "s"},
                    "graphs": [{"dataset": "d", "dataset_version": "1"}], "attempts": []}"#;
    assert!(cqa_grader::Trace::from_json(trace).is_ok());
    let found = violations(trace);
    assert!(
        matches!(&found[..], [one] if one.contains("attempts")),
        "{found:?}"
    );
}

/// Where a trace, as JSON, departs from `schemas/trace.yaml`.
fn violations(trace: &str) -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/trace.yaml");
    let loaded = panschema_model::import_resolve::load_schema(
        &path,
        &panschema_model::yaml_reader::YamlReader::new(),
    )
    .unwrap();
    assert_eq!(loaded.warnings, [], "the trace schema loads with warnings");
    // JSON is YAML, which is what the model crate reads data as.
    let data = serde_norway::from_str(trace).unwrap();
    panschema_model::validate::validate_instance_data(&loaded.schema, &data)
        .iter()
        .map(|v| format!("{}: {}", v.record, v.kind.detail()))
        .collect()
}
