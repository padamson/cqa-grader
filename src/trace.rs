//! The trace format: what a system did with each question.
//!
//! A trace is the only thing a graded system hands this crate. It names
//! the benchmark, the graph the system ran over, and the system, and for
//! each question lists the records retrieval reached and the records the
//! answer rests on, as IRIs into that graph. Nothing about how the system
//! found them is recorded, which is the point: a private retriever can be
//! graded by a public grader without any of its code or method crossing
//! over.
//!
//! The JSON Schema for the format is in `schemas/trace.schema.json` and
//! printed by `cqa-grader trace-schema`.

use std::collections::BTreeSet;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// The trace format version this crate writes.
pub const TRACE_FORMAT: &str = "0.3";

/// Every trace format version this crate reads. 0.2 adds `sequence`; 0.3
/// names the graphs a trace was made over in `graphs`, where 0.1 and 0.2
/// name one in `graph`.
const READS: [&str; 3] = ["0.1", "0.2", TRACE_FORMAT];

/// The system that produced a trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct System {
    /// A name for the system under test.
    pub name: String,
    /// Its version, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Anything else worth recording about this run (a configuration, a
    /// commit, a date). Free text; never read by the grader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// A dataset a system ran over, named the way a benchmark names its targets.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    /// The dataset, as the benchmark's target names it: the `cqa:dataset`
    /// of a `cqa:target_datasets` entry (for wine, `worked-example`).
    pub dataset: String,
    /// The dataset's version, as the entry's `pav:version` gives it. A
    /// pre-release (`0.2.1-dev`) is graded as its release (`0.2.1`).
    pub dataset_version: String,
}

impl Graph {
    /// Whether `other` names the same graph: the same dataset, at the same
    /// release: a pre-release counts as its release, so `0.2.1-dev`
    /// matches `0.2.1`.
    pub fn matches(&self, other: &Graph) -> bool {
        self.dataset == other.dataset
            && release(&self.dataset_version) == release(&other.dataset_version)
    }
}

/// The release a version belongs to: `x.y.z-<anything>` is `x.y.z`, so a
/// graph built on the way to a release (`0.1.0-dev`) grades against a key
/// pinned to it. Any other string is its own release, so `0.1.0dev` and
/// `v0.1.0` stay distinct from `0.1.0`.
fn release(version: &str) -> &str {
    match version.split_once('-') {
        Some((core, pre))
            if !pre.is_empty()
                && core.split('.').count() == 3
                && core
                    .split('.')
                    .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) =>
        {
            core
        }
        _ => version,
    }
}

/// `"worked-example" version "0.2.1"`, as errors name a graph.
impl std::fmt::Display for Graph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} version {:?}", self.dataset, self.dataset_version)
    }
}

/// The first dataset named twice among `sorted`, graphs in their order.
pub(crate) fn repeated_dataset<'a>(
    sorted: impl IntoIterator<Item = &'a Graph>,
) -> Option<&'a Graph> {
    let sorted: Vec<&Graph> = sorted.into_iter().collect();
    sorted
        .windows(2)
        .find(|w| w[0].dataset == w[1].dataset)
        .map(|w| w[0])
}

/// The first dataset named twice among `sorted`, graphs in their order,
/// with every graph naming it as errors name them.
pub(crate) fn named_twice<'a>(
    sorted: impl IntoIterator<Item = &'a Graph>,
) -> Option<(&'a str, String)> {
    let sorted: Vec<&Graph> = sorted.into_iter().collect();
    let twice = repeated_dataset(sorted.iter().copied())?;
    let graphs = named(sorted.into_iter().filter(|g| g.dataset == twice.dataset));
    Some((&twice.dataset, graphs))
}

/// A trace's fault when it names `dataset` twice, as `graphs`.
fn trace_names_twice((dataset, graphs): (&str, String)) -> String {
    format!("the trace names dataset {dataset:?} twice: {graphs}")
}

/// A trace's fault when it names files in `format`, which has no field
/// for them.
fn files_in_older(format: &str) -> String {
    format!("`files` is a field of trace_format {TRACE_FORMAT:?}, and this trace is {format:?}")
}

/// Whether `digest` is a SHA-256 as a trace writes one: 64 lowercase hex
/// digits.
fn is_sha256(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Graphs as errors name them, joined by commas.
pub(crate) fn named<'a>(graphs: impl IntoIterator<Item = &'a Graph>) -> String {
    graphs
        .into_iter()
        .map(Graph::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A file a system loaded its graph from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GraphFile {
    /// The file's name, without the directory it was read from. Two files
    /// with one name are told apart by their digests.
    pub name: String,
    /// The SHA-256 of the file's bytes, as 64 lowercase hex digits.
    #[schemars(extend("pattern" = "^[0-9a-f]{64}$"))]
    pub sha256: String,
    /// The datasets the file states it holds, each at its version, every
    /// one among the trace's `graphs`. A file that states none still adds
    /// its triples to the graph a system answers from.
    #[serde(
        default,
        deserialize_with = "null_as_left_out",
        skip_serializing_if = "BTreeSet::is_empty"
    )]
    #[schemars(with = "Option<BTreeSet<Graph>>")]
    pub graphs: BTreeSet<Graph>,
}

impl GraphFile {
    /// The entry for a file named `name` that holds `bytes` and states it
    /// holds `graphs`.
    pub fn new(
        name: impl Into<String>,
        bytes: &[u8],
        graphs: impl IntoIterator<Item = Graph>,
    ) -> Self {
        let sha256 = Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        GraphFile {
            name: name.into(),
            sha256,
            graphs: graphs.into_iter().collect(),
        }
    }
}

/// Reads a `null` as the value the field has when left out, as LinkML reads
/// one at an optional slot.
fn null_as_left_out<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// What a system did with one question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    /// The question's `cqa:id` in the benchmark (for wine, `cq-03`).
    pub question: String,
    /// Every record retrieval reached, as IRIs into the target graph.
    #[serde(default, deserialize_with = "null_as_left_out")]
    #[schemars(with = "Option<BTreeSet<String>>")]
    pub retrieved: BTreeSet<String>,
    /// The records the answer rests on. Must be among `retrieved`.
    #[serde(default, deserialize_with = "null_as_left_out")]
    #[schemars(with = "Option<BTreeSet<String>>")]
    pub cited: BTreeSet<String>,
    /// Whether the system reports that the graph holds no record joining
    /// the entities the question names. A closed-world negative is graded
    /// on this: reaching the anchors and then saying "none on record" is a
    /// different outcome from reaching them and saying nothing.
    #[serde(default, deserialize_with = "null_as_left_out")]
    #[schemars(with = "Option<bool>")]
    pub asserts_absence: bool,
    /// The prose answer, if the system wrote one. The deterministic tier
    /// never reads it; a judge scoring it against `ground_truth` would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// The records the answer gives, in the order it gives them, as IRIs
    /// into the target graph, for a question the key orders. No record
    /// appears twice. Format 0.2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("uniqueItems" = true))]
    pub sequence: Option<Vec<String>>,
}

impl Attempt {
    /// An attempt that reached nothing and said nothing.
    pub fn empty(question: impl Into<String>) -> Self {
        Attempt {
            question: question.into(),
            retrieved: BTreeSet::new(),
            cited: BTreeSet::new(),
            asserts_absence: false,
            answer: None,
            sequence: None,
        }
    }
}

/// A system's attempts at every question in one benchmark.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(try_from = "TraceJson")]
pub struct Trace {
    /// The trace format version: `0.3`, or `0.2` or `0.1`, which name one
    /// graph, and of which `0.1` has no `sequence`.
    pub trace_format: String,
    /// The `cqa:id` of the benchmark these attempts answer (for wine,
    /// `https://w3id.org/wine-linkml/benchmark`).
    pub benchmark: String,
    /// The graphs the attempts were made over, one per dataset. Grading
    /// refuses a trace whose graphs are not the benchmark's targets, since
    /// anchors written against one version of a dataset say nothing about
    /// retrieval over another.
    pub graphs: BTreeSet<Graph>,
    /// The files the system loaded its graph from, in the order it loaded
    /// them. Empty for a trace that does not record them, as one in format
    /// `0.1` or `0.2` cannot. Format 0.3.
    pub files: Vec<GraphFile>,
    /// The system under test.
    pub system: System,
    /// One attempt per question. A question with no attempt fails.
    pub attempts: Vec<Attempt>,
}

/// A trace as its JSON holds it, in any format this crate reads.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(
    rename = "Trace",
    description = "A system's attempts at every question in one benchmark.",
    extend(
        "if" = {"properties": {"trace_format": {"const": "0.3"}}},
        "then" = {
            "required": ["graphs"],
            "properties": {
                "graph": {"type": "null"},
                "graphs": {"type": "array", "minItems": 1, "uniqueItems": true}
            }
        },
        "else" = {
            "required": ["graph"],
            "properties": {
                "graph": {"type": "object"},
                "graphs": {"type": "null"},
                "files": {"type": "null"}
            }
        }
    )
)]
struct TraceJson {
    /// The trace format version: `0.3`, or `0.2` or `0.1`, which name their
    /// graph in `graph`, and of which `0.1` has no `sequence`.
    trace_format: String,
    /// The `cqa:id` of the benchmark these attempts answer (for wine,
    /// `https://w3id.org/wine-linkml/benchmark`).
    benchmark: String,
    /// The graph the attempts were made over, in formats `0.1` and `0.2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    graph: Option<Graph>,
    /// The graphs the attempts were made over, one per dataset, in format
    /// `0.3`. Grading refuses a trace whose graphs are not the benchmark's
    /// targets, since anchors written against one version of a dataset say
    /// nothing about retrieval over another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    graphs: Option<Vec<Graph>>,
    /// The files the system loaded its graph from, in the order it loaded
    /// them, in format `0.3`. A trace may leave them out, and a report on
    /// it then names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files: Option<Vec<GraphFile>>,
    /// The system under test.
    system: System,
    /// One attempt per question. A question with no attempt fails.
    attempts: Vec<Attempt>,
}

impl TryFrom<TraceJson> for Trace {
    type Error = String;

    fn try_from(json: TraceJson) -> std::result::Result<Self, String> {
        let format = json.trace_format;
        check_format(&format).map_err(|e| e.to_string())?;
        let graphs = match (format == TRACE_FORMAT, json.graph, json.graphs) {
            (true, None, Some(mut graphs)) => {
                // Read as a list, since a set would drop a graph named twice.
                graphs.sort();
                if let Some(twice) = named_twice(&graphs) {
                    return Err(trace_names_twice(twice));
                }
                graphs.into_iter().collect()
            }
            (false, Some(graph), None) => BTreeSet::from([graph]),
            (true, Some(_), _) => {
                return Err(format!(
                    "`graph` is a field of trace_format \"0.1\" and \"0.2\"; \
                     {format:?} names its graphs in `graphs`"
                ));
            }
            (false, _, Some(_)) => {
                return Err(format!(
                    "`graphs` is a field of trace_format {TRACE_FORMAT:?}, and this trace is \
                     {format:?}, which names its one graph in `graph`"
                ));
            }
            (true, None, None) => return Err("missing field `graphs`".into()),
            (false, None, None) => return Err("missing field `graph`".into()),
        };
        if format != TRACE_FORMAT && json.files.is_some() {
            return Err(files_in_older(&format));
        }
        Ok(Trace {
            trace_format: format,
            benchmark: json.benchmark,
            graphs,
            files: json.files.unwrap_or_default(),
            system: json.system,
            attempts: json.attempts,
        })
    }
}

/// A trace serializes only if it passes [`Trace::check`], so what is written
/// is a trace this crate reads back.
impl Serialize for Trace {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.check().map_err(serde::ser::Error::custom)?;
        TraceJson::from(self.clone()).serialize(serializer)
    }
}

impl From<Trace> for TraceJson {
    fn from(trace: Trace) -> Self {
        // A trace in an older format names its one graph as that format
        // does, so a trace read in and written out keeps its format.
        let (graph, graphs) = match trace.graphs.first() {
            Some(one) if trace.graphs.len() == 1 && trace.names_one_graph() => {
                (Some(one.clone()), None)
            }
            _ => (None, Some(trace.graphs.into_iter().collect())),
        };
        TraceJson {
            trace_format: trace.trace_format,
            benchmark: trace.benchmark,
            graph,
            graphs,
            files: Some(trace.files).filter(|files| !files.is_empty()),
            system: trace.system,
            attempts: trace.attempts,
        }
    }
}

impl Trace {
    /// A trace over `graphs`, with no attempts yet.
    pub fn new(
        benchmark: impl Into<String>,
        graphs: impl IntoIterator<Item = Graph>,
        system: System,
    ) -> Self {
        Trace {
            trace_format: TRACE_FORMAT.to_string(),
            benchmark: benchmark.into(),
            graphs: graphs.into_iter().collect(),
            files: Vec::new(),
            system,
            attempts: Vec::new(),
        }
    }

    /// Whether the trace is in a format that names one graph: `0.1` or
    /// `0.2`, where `0.3` names every graph it was run over.
    pub(crate) fn names_one_graph(&self) -> bool {
        self.trace_format != TRACE_FORMAT
    }

    /// Read a trace from a JSON file.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::from_json(&text)
    }

    /// Read a trace from JSON text, and [`check`](Self::check) it.
    ///
    /// The format version is read before the rest, so a trace in a newer
    /// format is reported as that rather than as a field this one lacks.
    pub fn from_json(json: &str) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_str(json)?;
        if let Some(format) = value.get("trace_format").and_then(|v| v.as_str()) {
            check_format(format)?;
        }
        let trace: Trace = serde_json::from_value(value)?;
        trace.check()?;
        Ok(trace)
    }

    /// The format version is one this crate reads, every field is one that
    /// version has, the graphs name each dataset once, each file has a
    /// SHA-256 for its digest and states only datasets the graphs name (a
    /// pre-release as its release), and no question is attempted twice.
    pub fn check(&self) -> Result<()> {
        check_format(&self.trace_format)?;
        self.check_graphs()?;
        self.check_files()?;
        for attempt in &self.attempts {
            let Some(sequence) = &attempt.sequence else {
                continue;
            };
            if self.trace_format == "0.1" {
                return Err(Error::Trace(format!(
                    "{}: `sequence` is a field of trace_format \"0.2\" and later, and this trace is \"0.1\"",
                    attempt.question
                )));
            }
            let mut seen = BTreeSet::new();
            if let Some(twice) = sequence.iter().find(|r| !seen.insert(r.as_str())) {
                return Err(Error::Trace(format!(
                    "{}: <{twice}> is in the sequence twice",
                    attempt.question
                )));
            }
        }
        let mut seen = BTreeSet::new();
        match self
            .attempts
            .iter()
            .find(|a| !seen.insert(a.question.as_str()))
        {
            Some(dup) => Err(Error::Trace(format!(
                "{}: more than one attempt at this question",
                dup.question
            ))),
            None => Ok(()),
        }
    }

    fn check_graphs(&self) -> Result<()> {
        if self.graphs.is_empty() {
            return Err(Error::Trace("the trace names no graph".into()));
        }
        if self.names_one_graph() && self.graphs.len() > 1 {
            return Err(Error::Trace(format!(
                "trace_format {:?} names one graph, and this trace names {}: {}",
                self.trace_format,
                self.graphs.len(),
                named(&self.graphs)
            )));
        }
        match named_twice(&self.graphs) {
            Some(twice) => Err(Error::Trace(trace_names_twice(twice))),
            None => Ok(()),
        }
    }

    fn check_files(&self) -> Result<()> {
        if self.names_one_graph() && !self.files.is_empty() {
            return Err(Error::Trace(files_in_older(&self.trace_format)));
        }
        for file in &self.files {
            if !is_sha256(&file.sha256) {
                return Err(Error::Trace(format!(
                    "file {:?}: sha256 {:?} is not 64 lowercase hex digits",
                    file.name, file.sha256
                )));
            }
            let in_graphs = |stated: &&Graph| self.graphs.iter().any(|g| g.matches(stated));
            if let Some(stray) = file.graphs.iter().find(|stated| !in_graphs(stated)) {
                return Err(Error::Trace(format!(
                    "file {:?} states it holds {stray}, and the trace's graphs name {}",
                    file.name,
                    named(&self.graphs)
                )));
            }
        }
        Ok(())
    }

    /// [`Check`](Self::check) the trace and serialize it to pretty-printed
    /// JSON.
    pub fn to_json(&self) -> Result<String> {
        self.check()?;
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// [`Check`](Self::check) the trace and write it to a JSON file.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<()> {
        self.check()?;
        write_json(path, self)
    }

    /// The attempt at a question, if the trace holds one.
    pub fn attempt(&self, question_id: &str) -> Option<&Attempt> {
        self.attempts.iter().find(|a| a.question == question_id)
    }

    /// The JSON Schema for this format, as pretty-printed JSON.
    pub fn json_schema() -> Result<String> {
        let schema = schemars::schema_for!(Trace);
        Ok(serde_json::to_string_pretty(&schema)?)
    }
}

fn check_format(format: &str) -> Result<()> {
    if READS.contains(&format) {
        Ok(())
    } else {
        Err(Error::Trace(format!(
            "trace_format {format:?} is not one this grader reads ({})",
            READS.map(|r| format!("{r:?}")).join(", ")
        )))
    }
}

/// Pretty-printed JSON with a trailing newline.
pub(crate) fn write_json(path: impl AsRef<Path>, value: &impl Serialize) -> Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(value)? + "\n")?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn only_a_dashed_suffix_on_three_numbers_is_a_pre_release() {
        for (version, expected) in [
            ("0.2.1-dev", "0.2.1"),
            ("0.2.1-alpha.1", "0.2.1"),
            ("10.20.30-rc-2", "10.20.30"),
            ("0.2.1", "0.2.1"),
            ("0.2.1dev", "0.2.1dev"),
            ("0.2.1-", "0.2.1-"),
            ("v0.2.1-dev", "v0.2.1-dev"),
            ("0.2-dev", "0.2-dev"),
            ("0.2.1.4-dev", "0.2.1.4-dev"),
            ("0..1-dev", "0..1-dev"),
            ("worked-example", "worked-example"),
        ] {
            assert_eq!(release(version), expected, "{version}");
        }
    }

    /// Dataset `d` at version `1`, the graph the test benchmarks target.
    pub(crate) fn graph() -> Graph {
        at("d", "1")
    }

    /// Dataset `dataset` at version `version`.
    pub(crate) fn at(dataset: &str, version: &str) -> Graph {
        Graph {
            dataset: dataset.into(),
            dataset_version: version.into(),
        }
    }

    #[test]
    fn attempt_finds_by_question_id() {
        let mut trace = Trace::new(
            "b",
            [graph()],
            System {
                name: "s".into(),
                version: None,
                notes: None,
            },
        );
        trace.attempts = vec![Attempt::empty("q1"), Attempt::empty("q2")];
        assert_eq!(trace.attempt("q2").map(|a| a.question.as_str()), Some("q2"));
    }

    #[test]
    fn a_newer_format_is_reported_as_one() {
        // Its new field would otherwise fail first, as an unknown field.
        let json = r#"{
            "trace_format": "9.0",
            "benchmark": "b",
            "graph": {"dataset": "d", "dataset_version": "1"},
            "system": {"name": "s"},
            "attempts": [],
            "budget": 10
        }"#;
        let err = Trace::from_json(json).unwrap_err();
        assert!(
            matches!(&err, Error::Trace(m)
                if m.contains("9.0") && m.contains("\"0.1\"") && m.contains("\"0.2\"")),
            "{err}"
        );
    }

    #[test]
    fn a_misspelled_field_is_rejected_not_defaulted() {
        // `asserts_absense` would otherwise parse as `asserts_absence: false`
        // and fail a closed-world negative with no hint why.
        let json = r#"{
            "trace_format": "0.1",
            "benchmark": "b",
            "graph": {"dataset": "d", "dataset_version": "1"},
            "system": {"name": "s"},
            "attempts": [{"question": "q", "asserts_absense": true}]
        }"#;
        let err = Trace::from_json(json).unwrap_err();
        assert!(
            matches!(&err, Error::Json(e) if e.to_string().contains("asserts_absense")),
            "{err}"
        );
    }

    #[test]
    fn round_trips_through_json() {
        let mut trace = Trace::new(
            "wine-benchmark",
            [graph()],
            System {
                name: "test".into(),
                version: Some("0".into()),
                notes: None,
            },
        );
        let mut attempt = Attempt::empty("cq-03");
        attempt
            .retrieved
            .insert("https://w3id.org/wine-linkml/seafood-dish".into());
        attempt.asserts_absence = true;
        attempt.sequence = Some(vec!["z".into(), "a".into(), "m".into()]);
        trace.attempts.push(attempt);
        let json = trace.to_json().unwrap();
        assert_eq!(Trace::from_json(&json).unwrap(), trace);
    }

    #[test]
    fn missing_optional_fields_default() {
        let json = r#"{
            "trace_format": "0.2",
            "benchmark": "b",
            "graph": {"dataset": "d", "dataset_version": "1"},
            "system": {"name": "s"},
            "attempts": [{"question": "q"}]
        }"#;
        let trace = Trace::from_json(json).unwrap();
        let attempt = &trace.attempts[0];
        assert!(attempt.retrieved.is_empty());
        assert!(attempt.cited.is_empty());
        assert!(!attempt.asserts_absence);
        assert!(attempt.answer.is_none());
        assert!(attempt.sequence.is_none());
    }

    #[test]
    fn a_null_optional_field_reads_as_left_out() {
        let nulls = r#"{"question": "q", "retrieved": null, "cited": null,
                        "asserts_absence": null, "answer": null, "sequence": null}"#;
        let trace = Trace::from_json(&one_attempt("0.2", nulls)).unwrap();
        assert_eq!(trace.attempts, [Attempt::empty("q")]);

        let file = format!(r#"{{"name": "a", "sha256": "{:064}", "graphs": null}}"#, 0);
        let file: GraphFile = serde_json::from_str(&file).unwrap();
        assert_eq!(file.graphs, BTreeSet::new());
    }

    /// A trace in format `format` with one attempt, `attempt`, as JSON.
    fn one_attempt(format: &str, attempt: &str) -> String {
        format!(
            r#"{{
                "trace_format": "{format}",
                "benchmark": "b",
                "graph": {{"dataset": "d", "dataset_version": "1"}},
                "system": {{"name": "s"}},
                "attempts": [{attempt}]
            }}"#
        )
    }

    #[test]
    fn a_format_0_1_trace_still_reads() {
        let trace = Trace::from_json(&one_attempt(
            "0.1",
            r#"{"question": "q", "retrieved": ["r"]}"#,
        ))
        .unwrap();
        assert_eq!(trace.trace_format, "0.1");
        assert_eq!(
            trace.attempts[0].retrieved,
            BTreeSet::from(["r".to_string()])
        );
        assert_eq!(trace.attempts[0].sequence, None);
    }

    #[test]
    fn a_format_0_2_sequence_keeps_its_order() {
        // Unlike `retrieved` and `cited`, which are sets.
        let json = one_attempt("0.2", r#"{"question": "q", "sequence": ["z", "a", "m"]}"#);
        let trace = Trace::from_json(&json).unwrap();
        assert_eq!(
            trace.attempts[0].sequence.as_deref(),
            Some(&["z".to_string(), "a".to_string(), "m".to_string()][..])
        );
    }

    #[test]
    fn a_sequence_in_a_format_0_1_trace_is_refused() {
        // A 0.1 grader would refuse it as a field it does not know. A null
        // `sequence` is no sequence, and reads.
        let json = one_attempt("0.1", r#"{"question": "q7", "sequence": ["a"]}"#);
        let err = Trace::from_json(&json).unwrap_err();
        assert!(
            matches!(&err, Error::Trace(m) if m.contains("q7") && m.contains("`sequence`") && m.contains("\"0.2\"")),
            "{err}"
        );
    }

    #[test]
    fn a_record_twice_in_a_sequence_is_refused() {
        let json = one_attempt("0.2", r#"{"question": "q7", "sequence": ["a", "b", "a"]}"#);
        let err = Trace::from_json(&json).unwrap_err();
        assert!(
            matches!(&err, Error::Trace(m) if m.contains("q7") && m.contains("<a>")),
            "{err}"
        );
    }

    #[test]
    fn a_null_sequence_in_a_format_0_1_trace_reads_as_none() {
        let json = one_attempt("0.1", r#"{"question": "q", "sequence": null}"#);
        assert_eq!(Trace::from_json(&json).unwrap().attempts[0].sequence, None);
    }

    #[test]
    fn a_new_trace_is_in_format_0_3() {
        let trace = Trace::new(
            "b",
            [graph()],
            System {
                name: "s".into(),
                version: None,
                notes: None,
            },
        );
        assert_eq!(trace.trace_format, "0.3");
    }

    /// A format 0.3 trace over `graphs`, a JSON array, with no attempts.
    fn over(graphs: &str) -> String {
        naming("0.3", &format!(r#""graphs": {graphs},"#))
    }

    #[test]
    fn a_format_0_3_trace_reads_every_graph() {
        let json = over(
            r#"[{"dataset": "d", "dataset_version": "1"},
                {"dataset": "e", "dataset_version": "2"}]"#,
        );

        let trace = Trace::from_json(&json).unwrap();

        assert_eq!(trace.graphs, BTreeSet::from([graph(), at("e", "2")]));
    }

    #[test]
    fn a_trace_naming_one_dataset_twice_is_refused() {
        // At two versions, as no one run could have been made over, or at
        // one, which a set of graphs would read as a single graph.
        for second in ["2", "1"] {
            let json = over(&format!(
                r#"[{{"dataset": "d", "dataset_version": "1"}},
                    {{"dataset": "e", "dataset_version": "1"}},
                    {{"dataset": "d", "dataset_version": "{second}"}}]"#
            ));

            let err = Trace::from_json(&json).unwrap_err();

            let expected = format!(r#""d" version "1", "d" version "{second}""#);
            assert!(
                matches!(&err, Error::Json(e) if e.to_string().contains(&expected)),
                "{second}: {err}"
            );
        }
    }

    #[test]
    fn a_trace_built_naming_one_dataset_twice_fails_its_check() {
        let mut trace =
            Trace::from_json(&over(r#"[{"dataset": "d", "dataset_version": "1"}]"#)).unwrap();
        trace.graphs.insert(at("d", "2"));

        let err = trace.check().unwrap_err();

        assert!(
            matches!(&err, Error::Trace(m) if m.contains(r#""d" version "1", "d" version "2""#)),
            "{err}"
        );
    }

    #[test]
    fn a_trace_naming_no_graph_is_refused() {
        let err = Trace::from_json(&over("[]")).unwrap_err();

        assert!(
            matches!(&err, Error::Trace(m) if m.contains("no graph")),
            "{err}"
        );
    }

    /// A trace in format `format` with no attempts, naming its graphs by
    /// `graphs`: the JSON members that do, each with its trailing comma.
    fn naming(format: &str, graphs: &str) -> String {
        format!(
            r#"{{"trace_format": "{format}", "benchmark": "b", {graphs}
                "system": {{"name": "s"}}, "attempts": []}}"#
        )
    }

    #[test]
    fn a_trace_naming_its_graphs_in_another_formats_field_is_refused_naming_both() {
        // 0.3 names its graphs in `graphs`, 0.2 its one graph in `graph`.
        for (json, field, format) in [
            (
                naming(
                    "0.3",
                    r#""graph": {"dataset": "d", "dataset_version": "1"},"#,
                ),
                "`graph`",
                "\"0.3\"",
            ),
            (
                naming(
                    "0.2",
                    r#""graphs": [{"dataset": "d", "dataset_version": "1"}],"#,
                ),
                "`graphs`",
                "\"0.2\"",
            ),
        ] {
            let err = Trace::from_json(&json).unwrap_err();
            assert!(
                matches!(&err, Error::Json(e) if e.to_string().contains(field) && e.to_string().contains(format)),
                "{field}: {err}"
            );
        }
    }

    #[test]
    fn a_trace_naming_no_graph_field_is_refused_naming_its_formats_field() {
        for (format, field) in [("0.3", "`graphs`"), ("0.2", "`graph`")] {
            let err = Trace::from_json(&naming(format, "")).unwrap_err();
            assert!(
                matches!(&err, Error::Json(e) if e.to_string().contains(field)),
                "{format}: {err}"
            );
        }
    }

    #[test]
    fn a_trace_read_without_from_json_still_refuses_a_format_it_does_not_read() {
        // A newer format naming a `graph` is not read as an older one.
        let json = naming(
            "9.9",
            r#""graph": {"dataset": "d", "dataset_version": "1"},"#,
        );

        let err = serde_json::from_str::<Trace>(&json).unwrap_err();

        assert!(err.to_string().contains("9.9"), "{err}");
    }

    #[test]
    fn an_older_trace_written_out_keeps_its_format() {
        // So reading a 0.2 trace and saving it gives a trace a 0.2 grader reads.
        for format in ["0.1", "0.2"] {
            let json = one_attempt(format, r#"{"question": "q"}"#);
            let trace = Trace::from_json(&json).unwrap();

            let written: serde_json::Value =
                serde_json::from_str(&trace.to_json().unwrap()).unwrap();

            assert_eq!(
                (
                    &written["trace_format"],
                    &written["graph"],
                    written.get("graphs")
                ),
                (
                    &serde_json::json!(format),
                    &serde_json::json!({"dataset": "d", "dataset_version": "1"}),
                    None
                )
            );
        }
    }

    #[test]
    fn a_trace_that_fails_its_check_does_not_serialize() {
        // Through serde directly, as a caller that skips `to_json` would.
        let mut trace = Trace::from_json(&one_attempt("0.2", r#"{"question": "q"}"#)).unwrap();
        trace.graphs.insert(at("e", "1"));

        let err = serde_json::to_string(&trace).unwrap_err();

        assert!(err.to_string().contains("\"0.2\""), "{err}");
    }

    #[test]
    fn an_older_format_naming_several_graphs_is_refused_and_not_written() {
        // Written, it would be a file this crate refuses to read back.
        let mut trace = Trace::from_json(&one_attempt("0.2", r#"{"question": "q"}"#)).unwrap();
        trace.graphs.insert(at("e", "1"));

        let errs = [trace.check().unwrap_err(), trace.to_json().unwrap_err()];

        for err in &errs {
            assert!(
                matches!(err, Error::Trace(m) if m.contains("\"0.2\"") && m.contains("\"e\"")),
                "{err}"
            );
        }
    }

    /// A file named `name` that holds its own name as bytes and states it
    /// holds `graphs`.
    fn file(name: &str, graphs: &[Graph]) -> GraphFile {
        GraphFile::new(name, name.as_bytes(), graphs.iter().cloned())
    }

    /// A format 0.3 trace over [`graph`], naming `files`.
    fn loaded_from(files: Vec<GraphFile>) -> Trace {
        let json = over(r#"[{"dataset": "d", "dataset_version": "1"}]"#);
        let mut trace = Trace::from_json(&json).unwrap();
        trace.files = files;
        trace
    }

    /// SHA-256 of `abc`, the one-block example of FIPS 180-2.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn a_file_is_named_with_the_sha256_of_its_bytes() {
        let file = GraphFile::new("abc.ttl", b"abc", []);

        assert_eq!((file.name.as_str(), file.sha256.as_str()), ("abc.ttl", ABC));
    }

    #[test]
    fn a_trace_naming_its_files_reads_back_as_written() {
        // Over two graphs, each stated by one file, beside a file that
        // states none.
        let mut trace = loaded_from(vec![
            file("d.ttl", &[graph()]),
            file("edges.ttl", &[]),
            file("e.ttl", &[at("e", "2")]),
        ]);
        trace.graphs.insert(at("e", "2"));

        let json = trace.to_json().unwrap();

        assert_eq!(Trace::from_json(&json).unwrap(), trace, "{json}");
    }

    #[test]
    fn a_file_stating_no_dataset_writes_no_graphs() {
        let json = serde_json::to_value(file("edges.ttl", &[])).unwrap();

        assert_eq!(json.get("graphs"), None, "{json}");
    }

    #[test]
    fn a_trace_naming_no_file_writes_none_and_reads_as_naming_none() {
        let trace = loaded_from(vec![]);

        let json: serde_json::Value = serde_json::from_str(&trace.to_json().unwrap()).unwrap();

        assert_eq!(json.get("files"), None, "{json}");
        assert_eq!(Trace::from_json(&json.to_string()).unwrap().files, []);
    }

    #[test]
    fn files_in_an_older_format_are_refused_read_or_built() {
        // 0.1 and 0.2 have no field for them, so the trace would not read
        // back. An empty list is still the field.
        let graph = r#""graph": {"dataset": "d", "dataset_version": "1"},"#;
        for format in ["0.1", "0.2"] {
            let quoted = format!("{format:?}");
            let read = Trace::from_json(&naming(format, &format!(r#"{graph} "files": [],"#)));
            let mut built = Trace::from_json(&naming(format, graph)).unwrap();
            built.files = vec![file("d.ttl", &[])];

            assert!(
                matches!(&read, Err(Error::Json(e))
                    if e.to_string().contains("`files`") && e.to_string().contains(&quoted)),
                "{format}: {read:?}"
            );
            let built = built.check();
            assert!(
                matches!(&built, Err(Error::Trace(m))
                    if m.contains("`files`") && m.contains(&quoted)),
                "{format}: {built:?}"
            );
        }
    }

    #[test]
    fn a_digest_that_is_not_sha256_in_lowercase_hex_is_refused() {
        for bad in [
            ABC[1..].to_string(),
            format!("{ABC}0"),
            ABC.to_uppercase(),
            ABC.replacen('b', "g", 1),
        ] {
            let trace = loaded_from(vec![GraphFile {
                sha256: bad.clone(),
                ..file("d.ttl", &[])
            }]);

            let err = trace.check().unwrap_err();

            assert!(
                matches!(&err, Error::Trace(m) if m.contains("\"d.ttl\"") && m.contains(&bad)),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn a_file_stating_a_dataset_the_trace_does_not_name_is_refused() {
        // The trace would be over more than its `graphs` say, which is what
        // grading holds against the benchmark's targets.
        for stray in [at("other", "1"), at("d", "2")] {
            let trace = loaded_from(vec![file("x.ttl", &[graph(), stray.clone()])]);

            let err = trace.check().unwrap_err();

            assert!(
                matches!(&err, Error::Trace(m)
                    if m.contains("\"x.ttl\"") && m.contains(&stray.to_string())),
                "{stray}: {err}"
            );
        }
    }

    #[test]
    fn a_file_stating_a_pre_release_of_a_graph_the_trace_names_agrees_with_it() {
        let mut trace = loaded_from(vec![file("d.ttl", &[at("d", "1.0.0-dev")])]);
        trace.graphs = [at("d", "1.0.0")].into();

        assert!(trace.check().is_ok(), "{:?}", trace.check());
    }

    #[test]
    fn an_attempt_with_no_sequence_writes_none() {
        let json = serde_json::to_value(Attempt::empty("q")).unwrap();
        assert_eq!(json.get("sequence"), None, "{json}");
    }

    #[test]
    fn checked_in_schema_matches_the_type() {
        let on_disk = include_str!("../schemas/trace.schema.json");
        let generated = Trace::json_schema().unwrap();
        assert_eq!(
            on_disk.trim_end(),
            generated.trim_end(),
            "schemas/trace.schema.json is stale; run `cqa-grader trace-schema > schemas/trace.schema.json`"
        );
    }
}
