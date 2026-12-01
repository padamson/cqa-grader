//! The binary, as CI would call it.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use assert_cmd::Command;
use cqa_grader::{AnswerKind, Attempt, Benchmark, Graph, System, Trace};
use oxigraph::io::RdfFormat;
use oxigraph::model::{Triple, vocab::rdf};
use oxigraph::store::Store;
use predicates::prelude::*;

mod common;

fn fixture(name: &str) -> String {
    common::fixture_path(name).to_string_lossy().into_owned()
}

fn cli() -> Command {
    Command::cargo_bin("cqa-grader").unwrap()
}

fn wine_benchmark() -> &'static Benchmark {
    static WINE: LazyLock<Benchmark> = LazyLock::new(common::wine_benchmark);
    &WINE
}

/// A system named `name`, with no version or notes.
fn system(name: &str) -> System {
    System {
        name: name.into(),
        version: None,
        notes: None,
    }
}

/// Wine's one target dataset.
fn wine_target() -> Graph {
    let targets = &wine_benchmark().target_datasets;
    assert_eq!(targets.len(), 1, "{targets:?}");
    targets.first().unwrap().clone()
}

/// `--dataset` and `--dataset-version` naming wine's graph as its
/// benchmark targets it, and as the graph's own dataset node states it.
fn wine_graph_args() -> [String; 4] {
    let target = wine_target();
    [
        "--dataset".into(),
        target.dataset,
        "--dataset-version".into(),
        target.dataset_version,
    ]
}

#[test]
fn baseline_then_grade_leaves_only_closed_world_negatives_unanswered() {
    let dir = tempdir();
    let trace = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    let report = dir.join("report.json");
    grade_cmd(&trace)
        .args(["--report", report.to_str().unwrap()])
        .assert()
        .code(1);
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(report).unwrap()).unwrap();
    assert_eq!(json["allowed"], serde_json::json!([]), "{json}");
    for r in json["results"].as_array().unwrap() {
        let negative = r["answer_kinds"]
            .as_array()
            .unwrap()
            .contains(&"closed_world_negative".into());
        let expected = if negative { "unanswered" } else { "passed" };
        assert_eq!(r["outcome"], expected, "{r}");
    }
}

#[test]
fn the_baseline_gives_no_wrong_answers() {
    // It leaves wine's negative unanswered, which `--allow unanswered`
    // lets through and the default (the test above) does not.
    let dir = tempdir();
    let trace = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    let (code, json) = grade_json(&trace, &["--allow", "unanswered"]);
    assert_eq!(code, Some(0), "{json}");
    // There was something to let through, so the pass is not vacuous.
    assert_eq!(json["summary"]["unanswered"], 1, "{json}");
    assert_eq!(json["summary"]["wrong"], 0, "{json}");
    assert_eq!(json["allowed"], serde_json::json!(["unanswered"]), "{json}");
}

#[test]
fn grading_the_baseline_in_one_run_matches_baseline_then_grade() {
    // With unanswered allowed and without, so both exit codes are
    // compared: the baseline passes one and not the other.
    let dir = tempdir();
    let trace = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    for allow in [&[][..], &["--allow", "unanswered"]] {
        let mut one_run = over_wine("grade", &[&common::fixture_path("wine.ttl")]);
        one_run.arg("--baseline").args(allow);
        assert_eq!(
            report_json(&mut one_run),
            grade_json(&trace, allow),
            "{allow:?}"
        );
    }
}

#[test]
fn the_superseded_require_flag_warns_and_names_its_replacement() {
    // Retire with the flag, once ontology-authoring-template's CI and book
    // pass `--allow unanswered`.
    let dir = tempdir();
    let trace = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    grade_cmd(&trace)
        .args(["--require", "no-wrong-answers"])
        .assert()
        .code(0)
        .stderr(predicate::str::contains("--allow unanswered"));
}

#[test]
fn the_superseded_require_flag_warns_before_unusable_input_is_refused() {
    let dir = tempdir();
    cli()
        .args([
            "grade",
            "--benchmark",
            dir.join("missing.ttl").to_str().unwrap(),
        ])
        .args(["--trace", dir.join("missing.json").to_str().unwrap()])
        .args(["--require", "answered"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--require answered"));
}

#[test]
fn grading_from_the_yaml_matches_grading_from_the_turtle() {
    // The baseline's trace, so the reports hold both a pass and an
    // unanswered negative.
    let dir = tempdir();
    let trace = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    let mut from_yaml = cli();
    from_yaml
        .arg("grade")
        .args(wine_yaml_args())
        .args(["--trace", trace.to_str().unwrap()]);
    assert_eq!(report_json(&mut from_yaml), grade_json(&trace, &[]));
}

#[test]
fn the_baseline_attempts_a_yaml_benchmark_as_it_does_the_turtle() {
    let dir = tempdir();
    let expected = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    let mut from_yaml = cli();
    from_yaml
        .args(["baseline", "--graph", &fixture("wine.ttl")])
        .args(wine_yaml_args());
    let written = traced(&mut from_yaml, dir.join("from-yaml.json"));
    assert_eq!(
        Trace::from_path(&written).unwrap(),
        Trace::from_path(&expected).unwrap()
    );
}

#[test]
fn a_yaml_benchmark_without_its_schema_is_a_usage_error() {
    // Without the check it is parsed as Turtle, and the error is a Turtle
    // syntax error that never mentions the flag.
    cli()
        .args(["grade", "--benchmark", &fixture("wine-benchmark.yaml")])
        .args(["--baseline", "--graph", &fixture("wine.ttl")])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--cqa-schema"));
}

#[test]
fn a_turtle_benchmark_with_a_schema_is_a_usage_error() {
    // Without the check the YAML loader parses the Turtle, and the error
    // is a YAML syntax error that never mentions the flag.
    cli()
        .args(["grade", "--benchmark", &fixture("wine-benchmark.ttl")])
        .args(["--cqa-schema", &fixture("cqa.yaml")])
        .args(["--baseline", "--graph", &fixture("wine.ttl")])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--cqa-schema"));
}

#[test]
fn a_partial_read_refusal_is_printed_once() {
    let dir = tempdir();
    let yaml = common::fixture_text("wine-benchmark.yaml");
    assert!(yaml.contains("    expected_anchors:"), "{yaml}");
    let misspelled = dir.join("misspelled.yaml");
    std::fs::write(
        &misspelled,
        yaml.replacen("    expected_anchors:", "    expected_anchor:", 1),
    )
    .unwrap();
    let out = cli()
        .args(["grade", "--benchmark", misspelled.to_str().unwrap()])
        .args(["--cqa-schema", &fixture("cqa.yaml")])
        .args(["--baseline", "--graph", &fixture("wine.ttl")])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    // A refusal that was also the error's source printed twice.
    assert_eq!(stderr.matches("`expected_anchor`").count(), 1, "{stderr}");
}

/// Wine's benchmark in cqa 0.2's shape. Wine publishes it for cqa 0.1.
fn wine_benchmark_0_2() -> String {
    let pair = "target_dataset: worked-example\ntarget_dataset_version: 0.2.1\n";
    let entry = "target_datasets:\n  - dataset: worked-example\n    version: 0.2.1\n";
    let kind = "- closed-world-negative";
    let written = common::fixture_text("wine-benchmark.yaml");
    assert!(
        written.contains(pair) && written.contains(kind),
        "wine's benchmark is no longer written for cqa 0.1; the tests of the 0.2 shape go with the 0.1 reading"
    );
    written
        .replace(pair, entry)
        .replace(kind, "- closed_world_negative")
}

#[test]
fn wines_benchmark_moved_to_cqa_0_2_grades_the_same() {
    // Read as a user's would be: from a file, against cqa's 0.2 schema.
    let dir = tempdir();
    let moved = dir.join("wine-benchmark-0.2.yaml");
    std::fs::write(&moved, wine_benchmark_0_2()).unwrap();
    let trace = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    let mut from_moved = cli();
    from_moved
        .arg("grade")
        .args(["--benchmark", moved.to_str().unwrap()])
        .args(["--cqa-schema", &fixture("cqa-0.2/cqa.yaml")])
        .args(["--trace", trace.to_str().unwrap()]);
    assert_eq!(report_json(&mut from_moved), grade_json(&trace, &[]));
}

#[test]
fn an_order_over_values_that_are_not_numbers_is_a_usage_error() {
    // The grader orders by number until it reads values by the slot's
    // range, and `good` sorted as text would grade an order no one wrote.
    let anchors = "    expected_anchors:\n      - napa-zinfandel-2018\n";
    let ordered = "    ordered_by: verdict\n    expected_values:\n      \
                   - {record: va-napa-zin-2018, slot: verdict, value: good}\n      \
                   - {record: va-napa-zin-2017, slot: verdict, value: '1'}\n";
    let moved = wine_benchmark_0_2();
    assert_eq!(
        moved.matches(anchors).count(),
        1,
        "cq-07's anchors are not where this test puts its order"
    );
    let dir = tempdir();
    let key = dir.join("ordered-by-verdict.yaml");
    std::fs::write(&key, moved.replace(anchors, &format!("{ordered}{anchors}"))).unwrap();
    cli()
        .args(["grade", "--benchmark", key.to_str().unwrap()])
        .args(["--cqa-schema", &fixture("cqa-0.2/cqa.yaml")])
        .args(["--baseline", "--graph", &fixture("wine.ttl")])
        .assert()
        .code(2)
        .stderr(
            predicate::str::contains("cq-07")
                .and(predicate::str::contains("`verdict`"))
                .and(predicate::str::contains("`good`")),
        );
}

/// `--benchmark` and `--cqa-schema` naming wine's benchmark by its LinkML
/// source.
fn wine_yaml_args() -> [String; 4] {
    [
        "--benchmark".into(),
        fixture("wine-benchmark.yaml"),
        "--cqa-schema".into(),
        fixture("cqa.yaml"),
    ]
}

#[test]
fn save_trace_writes_the_trace_baseline_would() {
    let dir = tempdir();
    let expected = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    let written = dir.join("saved-trace.json");
    over_wine("grade", &[&common::fixture_path("wine.ttl")])
        .args(["--baseline", "--allow", "unanswered"])
        .args(["--save-trace", written.to_str().unwrap()])
        .assert()
        .success();
    assert_eq!(
        Trace::from_path(&written).unwrap(),
        Trace::from_path(&expected).unwrap()
    );
}

#[test]
fn a_trace_is_graded_alone() {
    // Without the conflict, clap drops the requirements of an argument
    // that conflicts with one given, so `--dataset` beside `--trace` was
    // accepted and ignored.
    let dir = tempdir();
    let trace = baseline_trace(&dir, &[&common::fixture_path("wine.ttl")]);
    let graph = fixture("wine.ttl");
    let saved = dir.join("saved.json").to_string_lossy().into_owned();
    let extras: [&[&str]; 5] = [
        &["--baseline"],
        &["--graph", &graph],
        &["--dataset", "worked-example"],
        &["--hops", "2"],
        &["--save-trace", &saved],
    ];
    for extra in extras {
        cli()
            .args(["grade", "--benchmark", &fixture("wine-benchmark.ttl")])
            .args(["--trace", trace.to_str().unwrap()])
            .args(extra)
            .assert()
            .code(2)
            .stderr(predicate::str::contains("cannot be used with"));
    }
}

#[test]
fn a_baseline_named_off_target_points_at_the_flags_and_keeps_its_trace() {
    // Grading refuses the trace (exit 2); with --baseline the user typed
    // no trace, so the error names the flags that named its graph, and the
    // saved trace is there to look at.
    let dir = tempdir();
    let unstated = wine_stating(&dir, None);
    let saved = dir.join("saved.json");
    let out = over_wine("grade", &[&unstated])
        .arg("--baseline")
        .args(["--dataset", &wine_target().dataset])
        .args(["--dataset-version", "9.9.9"])
        .args(["--save-trace", saved.to_str().unwrap()])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("--dataset-version"), "{stderr}");
    assert!(saved.exists(), "{stderr}");
}

#[test]
fn a_graph_stating_another_version_is_refused_and_keeps_its_trace() {
    // As above, but the graph named itself, so the error points at its
    // dataset node, even where flags that agree with it were typed too.
    let dir = tempdir();
    let target = wine_target();
    let elsewhere = wine_stating(&dir, Some((&target.dataset, "9.9.9")));
    let agreeing = ["--dataset", &target.dataset, "--dataset-version", "9.9.9"];
    for (case, flags) in [("no flags", &[][..]), ("agreeing flags", &agreeing)] {
        let saved = dir.join(format!("{case}.json"));
        let out = over_wine("grade", &[&elsewhere])
            .arg("--baseline")
            .args(flags)
            .args(["--save-trace", saved.to_str().unwrap()])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{case}: {stderr}");
        assert!(stderr.contains("dcat:Dataset"), "{case}: {stderr}");
        assert!(!stderr.contains("--dataset"), "{case}: {stderr}");
        assert!(saved.exists(), "{case}: {stderr}");
    }
}

#[test]
fn a_flag_that_contradicts_the_graph_is_refused() {
    // The flags are a fallback, never an override: one that won would
    // relabel the graph past grading's check that it is the target.
    let dir = tempdir();
    let stated = wine_stating(&dir, Some(("held-here", "1.0.0")));
    for subcommand in ["baseline", "grade"] {
        for (dataset, version) in [("named-elsewhere", "1.0.0"), ("held-here", "2.0.0")] {
            let mut cmd = over_wine(subcommand, &[&stated]);
            if subcommand == "grade" {
                cmd.arg("--baseline");
            }
            let out = cmd
                .args(["--dataset", dataset, "--dataset-version", version])
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            let case = format!("{subcommand} {dataset} {version}");
            assert_eq!(out.status.code(), Some(2), "{case}: {stderr}");
            for named in ["held-here", "1.0.0", dataset, version] {
                assert!(stderr.contains(named), "{named} in {case}: {stderr}");
            }
        }
    }
}

#[test]
fn flags_that_agree_with_the_graph_change_nothing() {
    let dir = tempdir();
    let wine = common::fixture_path("wine.ttl");
    let without = baseline_trace(&dir, &[&wine]);
    let with = traced(
        over_wine("baseline", &[&wine]).args(wine_graph_args()),
        dir.join("with-flags.json"),
    );
    assert_eq!(
        Trace::from_path(&with).unwrap(),
        Trace::from_path(&without).unwrap()
    );
}

#[test]
fn a_flag_pinned_to_the_release_agrees_with_a_pre_release_graph() {
    // Grading takes 0.2.1-dev as 0.2.1, so the flags do too; the trace
    // records what the graph states.
    let dir = tempdir();
    let dev = wine_stating(&dir, Some(("worked-example", "0.2.1-dev")));
    let trace = traced(
        over_wine("baseline", &[&dev]).args([
            "--dataset",
            "worked-example",
            "--dataset-version",
            "0.2.1",
        ]),
        dir.join("trace.json"),
    );
    assert_eq!(
        Trace::from_path(&trace).unwrap().graphs,
        BTreeSet::from([Graph {
            dataset: "worked-example".into(),
            dataset_version: "0.2.1-dev".into(),
        }])
    );
}

#[test]
fn a_graph_that_states_no_dataset_needs_the_flags() {
    let dir = tempdir();
    let unstated = wine_stating(&dir, None);
    let out = over_wine("baseline", &[&unstated]).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("--dataset-version"), "{stderr}");
    // Refused by the baseline, not by clap, which also exits 2.
    assert!(!stderr.contains("Usage:"), "{stderr}");
}

#[test]
fn graphs_naming_one_dataset_at_two_versions_are_refused() {
    let dir = tempdir();
    let older = wine_stating(&dir.join("older"), Some(("held-here", "1.0.0")));
    let newer = wine_stating(&dir.join("newer"), Some(("held-here", "2.0.0")));
    let out = over_wine("baseline", &[&older, &newer]).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    for named in ["held-here", "1.0.0", "2.0.0"] {
        assert!(stderr.contains(named), "{named}: {stderr}");
    }
}

#[test]
fn a_dataset_flag_alone_is_a_usage_error() {
    // Half a name would otherwise be dropped without a word, and the
    // graph's own statement used in its place.
    for (given, missing) in [
        ("--dataset", "--dataset-version <"),
        ("--dataset-version", "--dataset <"),
    ] {
        over_wine("baseline", &[&common::fixture_path("wine.ttl")])
            .args([given, "9.9.9"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains(missing));
    }
}

#[test]
fn a_wrong_answer_fails_with_unanswered_allowed() {
    // Each spoils one question of an otherwise perfect trace in a way that
    // is an answer, not an abstention.
    type Spoil = fn(&mut Attempt);
    let spoils: [(&str, Spoil); 3] = [
        ("a false absence", |a| a.asserts_absence = true),
        ("an anchor not reached", |a| {
            // Dropped from `cited` too, or citations-grounded would also
            // fail and this case would not test the anchors check alone.
            let dropped = a.retrieved.pop_first().unwrap();
            a.cited.remove(&dropped);
        }),
        ("a citation never retrieved", |a| {
            a.cited.insert("https://w3id.org/wine-linkml/merlot".into());
        }),
    ];
    for (case, spoil) in spoils {
        let mut trace = perfect_trace();
        spoil(
            trace
                .attempts
                .iter_mut()
                .find(|a| a.question == "cq-04")
                .unwrap(),
        );
        let dir = tempdir();
        let path = dir.join("trace.json");
        trace.write(&path).unwrap();
        let (code, json) = grade_json(&path, &["--allow", "unanswered"]);
        assert_eq!(code, Some(1), "{case}: {json}");
        assert_eq!(json["summary"]["wrong"], 1, "{case}: {json}");
    }
}

/// Run the baseline over `graphs`, which name themselves, and return the
/// trace's path.
fn baseline_trace(dir: &Path, graphs: &[&Path]) -> PathBuf {
    traced(&mut over_wine("baseline", graphs), dir.join("trace.json"))
}

/// Run `cmd`, a `baseline` command, writing its trace to `trace`, and
/// return the path.
fn traced(cmd: &mut Command, trace: PathBuf) -> PathBuf {
    cmd.args(["--output", trace.to_str().unwrap()])
        .assert()
        .success();
    assert!(trace.exists());
    trace
}

/// `subcommand` (`baseline`, or `grade` with `--baseline`) over `graphs`
/// against wine's benchmark, with no flags naming the graph.
fn over_wine(subcommand: &str, graphs: &[&Path]) -> Command {
    over(
        subcommand,
        &common::fixture_path("wine-benchmark.ttl"),
        graphs,
    )
}

/// `subcommand` over `graphs` against `benchmark`, as [`over_wine`].
fn over(subcommand: &str, benchmark: &Path, graphs: &[&Path]) -> Command {
    let mut cmd = cli();
    cmd.arg(subcommand);
    for graph in graphs {
        cmd.arg("--graph").arg(graph);
    }
    cmd.arg("--benchmark").arg(benchmark);
    cmd
}

/// Grade `trace` against wine's benchmark with `args` added, as
/// [`report_json`] does.
fn grade_json(trace: &Path, args: &[&str]) -> (Option<i32>, serde_json::Value) {
    report_json(grade_cmd(trace).args(args))
}

/// `grade` over wine's benchmark and `trace`, flags to come.
fn grade_cmd(trace: &Path) -> Command {
    let mut cmd = cli();
    cmd.args(["grade", "--benchmark", &fixture("wine-benchmark.ttl")])
        .args(["--trace", trace.to_str().unwrap()]);
    cmd
}

/// Run a grading command with `--format json` and return the exit code and
/// the report. An exit code that is not a grade (2, unusable input) panics
/// with the binary's stderr.
fn report_json(cmd: &mut Command) -> (Option<i32>, serde_json::Value) {
    let out = cmd.args(["--format", "json"]).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "grade could not run: {stderr}"
    );
    let json = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    (out.status.code(), json)
}

/// A trace that retrieves and cites exactly the key for every question in
/// wine's benchmark, and asserts absence on its negative.
fn perfect_trace() -> Trace {
    let b = wine_benchmark();
    let system = system("perfect");
    let mut trace = Trace::new(b.id.clone(), b.target_datasets.clone(), system);
    trace.attempts = b
        .questions
        .iter()
        .map(|q| Attempt {
            question: q.id.clone(),
            retrieved: q.expected_anchors.clone(),
            cited: q.expected_citations.clone(),
            asserts_absence: q.answer_kinds.contains(&AnswerKind::ClosedWorldNegative),
            answer: None,
            sequence: None,
        })
        .collect();
    trace
}

#[test]
fn a_failing_trace_exits_one() {
    let dir = tempdir();
    let trace = empty_trace(&dir, "wine-benchmark", wine_target());
    cli()
        .args(["grade", "--benchmark", &fixture("wine-benchmark.ttl")])
        .args(["--trace", trace.to_str().unwrap(), "--format", "json"])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("\"unattempted\": 6"));
}

#[test]
fn a_trace_for_another_benchmark_is_a_usage_error() {
    let dir = tempdir();
    let trace = empty_trace(&dir, "other", wine_target());
    cli()
        .args(["grade", "--benchmark", &fixture("wine-benchmark.ttl")])
        .args(["--trace", trace.to_str().unwrap()])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "grading against \"wine-benchmark\"",
        ));
}

#[test]
fn a_trace_for_another_dataset_or_version_is_a_usage_error() {
    // Wine's anchors are written against one dataset at one version;
    // retrieval over any other says nothing about them.
    let target = wine_target();
    let elsewhere = Graph {
        dataset: "a-fork".into(),
        ..target.clone()
    };
    let older = Graph {
        dataset_version: "0.0.0-older".into(),
        ..target
    };
    for (graph, moved) in [(elsewhere, "a-fork"), (older, "0.0.0-older")] {
        let dir = tempdir();
        let trace = empty_trace(&dir, "wine-benchmark", graph);
        let out = cli()
            .args(["grade", "--benchmark", &fixture("wine-benchmark.ttl")])
            .args(["--trace", trace.to_str().unwrap()])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{moved}: {stderr}");
        assert!(stderr.contains(&format!("{moved:?}")), "{moved}: {stderr}");
    }
}

/// A benchmark whose one question is anchored in two datasets, `acme` and
/// `catalog`, both at `0.1.0`, as cqa 0.2 writes it in Turtle.
fn two_dataset_benchmark(dir: &Path) -> PathBuf {
    let path = dir.join("two.ttl");
    std::fs::write(
        &path,
        "@prefix cqa: <https://w3id.org/cqa/> . @prefix pav: <http://purl.org/pav/> .
         <https://example.org/two> a cqa:Benchmark ; cqa:id \"two\" ;
           cqa:target_schema \"https://example.org/s/\" ; cqa:target_schema_version \"1\" ;
           cqa:target_datasets [ cqa:dataset \"acme\" ; pav:version \"0.1.0\" ],
                               [ cqa:dataset \"catalog\" ; pav:version \"0.1.0\" ] ;
           cqa:competency_question_answers <https://example.org/two/q1> .
         <https://example.org/two/q1> cqa:id \"q1\" ;
           cqa:question \"Which gateway runs on which provider?\" ;
           cqa:ground_truth \"That one.\" ;
           cqa:answer_kind <https://w3id.org/cqa/AnswerKindEnum#lookup> ;
           cqa:expected_anchors <https://example.org/acme/r1>, <https://example.org/catalog/r2> .",
    )
    .unwrap();
    path
}

/// A trace for [`two_dataset_benchmark`] over `datasets`, each at `0.1.0`,
/// that retrieves and cites both anchors.
fn two_dataset_trace(dir: &Path, datasets: &[&str]) -> PathBuf {
    let graphs = datasets
        .iter()
        .map(|d| Graph {
            dataset: d.to_string(),
            dataset_version: "0.1.0".into(),
        })
        .collect::<Vec<_>>();
    let system = system("s");
    let anchors = BTreeSet::from([
        "https://example.org/acme/r1".to_string(),
        "https://example.org/catalog/r2".to_string(),
    ]);
    let mut trace = Trace::new("two", graphs, system);
    trace.attempts = vec![Attempt {
        retrieved: anchors.clone(),
        cited: anchors,
        ..Attempt::empty("q1")
    }];
    let path = dir.join("two.json");
    trace.write(&path).unwrap();
    path
}

#[test]
fn a_trace_over_every_target_dataset_is_graded() {
    let dir = tempdir();
    let benchmark = two_dataset_benchmark(&dir);
    let trace = two_dataset_trace(&dir, &["acme", "catalog"]);

    let (code, json) = report_json(
        cli()
            .args(["grade", "--benchmark", benchmark.to_str().unwrap()])
            .args(["--trace", trace.to_str().unwrap()]),
    );

    assert_eq!(
        (code, &json["graphs"]),
        (
            Some(0),
            &serde_json::json!([
                {"dataset": "acme", "dataset_version": "0.1.0"},
                {"dataset": "catalog", "dataset_version": "0.1.0"}
            ])
        ),
        "{json}"
    );
}

/// A graph file holding one record, `iri` labelled `label`, in a file
/// that states it holds `dataset` at `0.1.0`, as panschema writes one file
/// per dataset.
fn dataset_file(dir: &Path, dataset: &str, iri: &str, label: &str) -> PathBuf {
    let path = dir.join(format!("{dataset}.ttl"));
    std::fs::write(
        &path,
        format!(
            "@prefix owl: <http://www.w3.org/2002/07/owl#> .
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
             @prefix dcat: <http://www.w3.org/ns/dcat#> .
             @prefix dcterms: <http://purl.org/dc/terms/> .
             <{iri}> a owl:NamedIndividual ; rdfs:label {label:?} .
             [] a dcat:Dataset ; dcterms:identifier {dataset:?} ; dcat:version \"0.1.0\" ."
        ),
    )
    .unwrap();
    path
}

/// One graph file per dataset [`two_dataset_benchmark`] targets, `acme`
/// then `catalog`, each holding the anchor its question names there.
fn two_dataset_files(dir: &Path) -> [PathBuf; 2] {
    [
        dataset_file(dir, "acme", "https://example.org/acme/r1", "Gateway"),
        dataset_file(dir, "catalog", "https://example.org/catalog/r2", "Provider"),
    ]
}

#[test]
fn the_baseline_is_graded_over_every_target_dataset() {
    let dir = tempdir();
    let benchmark = two_dataset_benchmark(&dir);
    let [acme, catalog] = two_dataset_files(&dir);

    // `report_json` refuses exit 2, so this is graded, passed or not;
    // whether the baseline answers is the retrieval tests' claim.
    let (_, json) = report_json(over("grade", &benchmark, &[&acme, &catalog]).arg("--baseline"));

    assert_eq!(
        json["graphs"],
        serde_json::json!([
            {"dataset": "acme", "dataset_version": "0.1.0"},
            {"dataset": "catalog", "dataset_version": "0.1.0"}
        ]),
        "{json}"
    );
}

#[test]
fn the_report_names_every_file_the_baseline_loaded() {
    // A file that states no dataset adds its triples to the graph the
    // baseline answers from, so the report names it beside the files
    // that state theirs.
    let dir = tempdir();
    let benchmark = two_dataset_benchmark(&dir);
    let [acme, catalog] = two_dataset_files(&dir);
    // One line with an escaped newline, so its bytes, and the digest
    // `shasum -a 256` gave for them, are the same on every checkout.
    let edges = dir.join("edges.ttl");
    std::fs::write(
        &edges,
        "<https://example.org/acme/r1> <https://example.org/runs-on> <https://example.org/catalog/r2> .\n",
    )
    .unwrap();

    let (_, json) =
        report_json(over("grade", &benchmark, &[&acme, &edges, &catalog]).arg("--baseline"));

    let files = json["files"].as_array().unwrap_or_else(|| panic!("{json}"));
    let stating: Vec<(&serde_json::Value, &serde_json::Value)> =
        files.iter().map(|f| (&f["name"], &f["graphs"])).collect();
    let at = |dataset: &str| serde_json::json!([{"dataset": dataset, "dataset_version": "0.1.0"}]);
    assert_eq!(
        stating,
        [
            (&"acme.ttl".into(), &at("acme")),
            (&"edges.ttl".into(), &serde_json::Value::Null),
            (&"catalog.ttl".into(), &at("catalog")),
        ],
        "{json}"
    );
    assert_eq!(
        files[1]["sha256"], "3e9a0b6a71d439b79150a2630e446fdc2f41509300f4ef1d1548a3637f0f49c3",
        "{json}"
    );
}

#[test]
fn a_trace_missing_a_target_dataset_is_a_usage_error() {
    let dir = tempdir();
    let benchmark = two_dataset_benchmark(&dir);
    let trace = two_dataset_trace(&dir, &["acme"]);

    let out = cli()
        .args(["grade", "--benchmark", benchmark.to_str().unwrap()])
        .args(["--trace", trace.to_str().unwrap()])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("\"catalog\""), "{stderr}");
}

#[test]
fn the_documented_trace_is_read_as_written() {
    // The README's example, written by hand to the documented format
    // rather than by this crate's serializer. It attempts cq-03 alone and
    // passes it; the rest fail as unattempted.
    let snippet =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/site/snippets/step_trace.json");
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&snippet).unwrap()).unwrap();
    assert_eq!(written["trace_format"], cqa_grader::TRACE_FORMAT);
    let (code, json) = grade_json(&snippet, &[]);
    assert_eq!(code, Some(1), "{json}");
    let passed: Vec<&str> = json["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["outcome"] == "passed")
        .map(|r| r["question"].as_str().unwrap())
        .collect();
    assert_eq!(passed, ["cq-03"]);
}

#[test]
fn the_documented_file_line_is_the_one_the_baseline_prints_for_wine() {
    // The README and the site's example carry wine.ttl's digest, which a
    // fixture regeneration moves.
    let out = over_wine("grade", &[&common::fixture_path("wine.ttl")])
        .args(["--baseline", "--allow", "unanswered"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let file_line = stdout
        .lines()
        .find(|l| l.starts_with("  file "))
        .unwrap_or_else(|| panic!("no file line in {stdout}"));
    let digest = file_line.split_whitespace().nth(3).unwrap();

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
    let example =
        std::fs::read_to_string(root.join("crates/site/snippets/example_output.txt")).unwrap();
    for (name, text) in [("README.md", &readme), ("example_output.txt", &example)] {
        assert!(text.lines().any(|l| l == file_line), "{name}: {file_line}");
    }
    // Once in the example output, once in the trace's `files` example.
    assert_eq!(readme.matches(digest).count(), 2, "{digest}");
}

#[test]
fn the_baseline_records_the_graph_it_ran_over() {
    // Named apart from the benchmark's target, so a baseline that copied
    // the benchmark's pins into its trace would fail: once by the graph's
    // own dataset node, once by the flags over a graph that has none.
    let dir = tempdir();
    let stated = wine_stating(&dir.join("stated"), Some(("a-fork", "9.9.9")));
    let unstated = wine_stating(&dir.join("unstated"), None);
    let flags = ["--dataset", "a-fork", "--dataset-version", "9.9.9"];
    for (case, graph, args) in [("stated", stated, &[][..]), ("given", unstated, &flags)] {
        let trace = traced(
            over_wine("baseline", &[&graph]).args(args),
            dir.join(format!("{case}.json")),
        );
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(trace).unwrap()).unwrap();
        assert_eq!(
            json["graphs"],
            serde_json::json!([{"dataset": "a-fork", "dataset_version": "9.9.9"}]),
            "{case}"
        );
    }
}

/// Write a trace for `benchmark` over `graph` with no attempts, and
/// return its path.
fn empty_trace(dir: &Path, benchmark: &str, graph: Graph) -> PathBuf {
    let system = system("nothing");
    let path = dir.join("trace.json");
    Trace::new(benchmark, [graph], system).write(&path).unwrap();
    path
}

#[test]
fn baseline_reads_every_graph_given() {
    let dir = tempdir();
    let (first, second) = split_wine(&dir);
    let whole = passed_over(&dir, &[&common::fixture_path("wine.ttl")]);
    assert_eq!(passed_over(&dir, &[&first, &second]), whole, "both halves");
    // Each half alone misses anchors, so matching the whole needed both.
    assert!(passed_over(&dir, &[&first]) < whole, "first half");
    assert!(passed_over(&dir, &[&second]) < whole, "second half");
}

#[test]
fn a_graph_that_fails_to_load_is_named() {
    let dir = tempdir();
    let broken = dir.join("broken.ttl");
    std::fs::write(&broken, "this is not turtle").unwrap();
    let out = over_wine("baseline", &[&common::fixture_path("wine.ttl"), &broken])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("broken.ttl"), "{stderr}");
    // The file's error is its source, so a chain printer shows it once.
    assert_eq!(stderr.matches("rdf:").count(), 1, "{stderr}");
}

#[test]
fn a_file_with_a_faulty_dataset_node_is_named() {
    // Among several files, nothing else says which one misstates itself.
    let dir = tempdir();
    let faulty = dir.join("faulty.ttl");
    std::fs::write(
        &faulty,
        "@prefix dcat: <http://www.w3.org/ns/dcat#> . [] a dcat:Dataset ; dcat:version \"1\" .",
    )
    .unwrap();

    let out = over_wine("baseline", &[&common::fixture_path("wine.ttl"), &faulty])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("faulty.ttl") && stderr.contains("dcterms:identifier"),
        "{stderr}"
    );
    assert!(!stderr.contains("wine.ttl"), "{stderr}");
}

/// Run the baseline over `graphs`, grade its trace against wine's
/// benchmark, and return how many questions passed. The flags name the
/// graph, since a half of a split graph may carry no dataset node.
fn passed_over(dir: &Path, graphs: &[&Path]) -> u64 {
    let trace = traced(
        over_wine("baseline", graphs).args(wine_graph_args()),
        dir.join("trace.json"),
    );
    let (_, json) = grade_json(&trace, &[]);
    json["summary"]["passed"].as_u64().unwrap()
}

/// wine's graph as N-Triples (which are Turtle) in `dir`, its dataset node
/// replaced by one stating `stated` (a dataset and a version), or by none.
fn wine_stating(dir: &Path, stated: Option<(&str, &str)>) -> PathBuf {
    const DATASET: &str = "http://www.w3.org/ns/dcat#Dataset";
    let triples = wine_triples();
    let nodes: BTreeSet<String> = typed(&triples, DATASET)
        .filter(|t| t.subject.is_blank_node())
        .map(|t| t.subject.to_string())
        .collect();
    assert!(
        !nodes.is_empty(),
        "wine.ttl carries no dataset node to replace"
    );
    let mut text = ntriples(
        triples
            .iter()
            .filter(|t| !nodes.contains(&t.subject.to_string())),
    );
    if let Some((identifier, version)) = stated {
        writeln!(
            text,
            "_:stated a <{DATASET}> ; <http://purl.org/dc/terms/identifier> {identifier:?} ; \
             <http://www.w3.org/ns/dcat#version> {version:?} ."
        )
        .unwrap();
    }
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("wine.ttl");
    std::fs::write(&path, text).unwrap();
    path
}

/// wine's graph as two N-Triples files: every other named individual's
/// triples in the second, everything else in the first.
fn split_wine(dir: &Path) -> (PathBuf, PathBuf) {
    let triples = wine_triples();
    let individuals: BTreeSet<String> =
        typed(&triples, "http://www.w3.org/2002/07/owl#NamedIndividual")
            .map(|t| t.subject.to_string())
            .collect();
    let moved: BTreeSet<String> = individuals.into_iter().skip(1).step_by(2).collect();
    // Blank-node labels are local to a file, so a triple split from the
    // blank node it points at would point at a different one. Triples
    // split by subject, so a blank subject's triples (the graph's dataset
    // node) always land in one file.
    if let Some(t) = triples.iter().find(|t| t.object.is_blank_node()) {
        panic!("split_wine cannot split a graph that points at a blank node: {t}");
    }
    let (second, first): (Vec<&Triple>, Vec<&Triple>) = triples
        .iter()
        .partition(|t| moved.contains(&t.subject.to_string()));
    let paths = (dir.join("first.ttl"), dir.join("second.ttl"));
    std::fs::write(&paths.0, ntriples(first)).unwrap();
    std::fs::write(&paths.1, ntriples(second)).unwrap();
    paths
}

/// Every triple in wine's graph.
fn wine_triples() -> Vec<Triple> {
    let store = Store::new().unwrap();
    store
        .load_from_slice(RdfFormat::Turtle, &common::fixture_text("wine.ttl"))
        .unwrap();
    store.iter().map(|q| Triple::from(q.unwrap())).collect()
}

/// The triples typing a subject as `class`.
fn typed<'a>(triples: &'a [Triple], class: &str) -> impl Iterator<Item = &'a Triple> {
    let class = format!("<{class}>");
    triples
        .iter()
        .filter(move |t| t.predicate == rdf::TYPE && t.object.to_string() == class)
}

/// `triples` as N-Triples text.
fn ntriples<'a>(triples: impl IntoIterator<Item = &'a Triple>) -> String {
    triples.into_iter().map(|t| format!("{t} .\n")).collect()
}

#[test]
fn an_unreadable_trace_names_its_cause_once() {
    // The cause is the error's source, so a chain printer shows it once;
    // repeating it in the message would show it twice.
    let dir = tempdir();
    let trace = dir.join("trace.json");
    std::fs::write(&trace, "{}").unwrap();
    let out = cli()
        .args(["grade", "--benchmark", &fixture("wine-benchmark.ttl")])
        .args(["--trace", trace.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("trace.json"), "{stderr}");
    assert_eq!(stderr.matches("missing field").count(), 1, "{stderr}");
}

#[test]
fn trace_schema_prints_json_schema() {
    cli()
        .arg("trace-schema")
        .assert()
        .success()
        .stdout(predicate::str::contains("\"trace_format\""));
}

/// A fresh directory for one test, removed when the guard drops, whether
/// the test passed or panicked. The counter keeps two tests in one process
/// apart (as under `cargo test`, which runs a binary's tests in one
/// process); the clock's resolution on macOS is a microsecond, which they
/// can share.
fn tempdir() -> TestDir {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "cqa-grader-test-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    TestDir(dir)
}

/// Bind it to a name: a temporary guard drops, and removes the directory,
/// at the end of the statement that made it.
struct TestDir(PathBuf);

impl std::ops::Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
