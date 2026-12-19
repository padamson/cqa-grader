//! A deliberately naive retriever, so a benchmark's CI has a student.
//!
//! The baseline does three plain things and nothing clever:
//!
//! 1. **Link** the question's words to records by label. A record whose
//!    whole `rdfs:label` appears in the question is an entry point. So is
//!    a record that shares a word (four letters or more, not a stopword)
//!    with the question, unless some record's whole label matched that
//!    same word, in which case only the whole-label matches count. A class
//!    whose label appears in the question contributes every instance of
//!    that class.
//! 2. **Expand** each entry point by `hops` rounds of a one-hop SPARQL
//!    lookup, in both directions, over named individuals only. One round
//!    reaches every anchor in wine's benchmark; two reaches most of the
//!    graph.
//! 3. **Cite** everything it retrieved.
//!
//! It never asserts absence. "None on record" is a claim about particular
//! records, and which records is written in the key, not the question, so
//! the baseline leaves every closed-world negative unanswered. Whether a
//! benchmark's negatives hold is shown against the graph by panschema's
//! `verify --strict`; the baseline shows that their anchors can be reached.
//!
//! None of this is a retrieval strategy anyone should ship. It exists so
//! that `expected_anchors` can be shown reachable by lookup alone, and so
//! that a real retriever has a precision floor to clear.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oxigraph::store::Store;

use crate::benchmark::Benchmark;
use crate::rdf::{Row, copy, load_turtle, select};
use crate::trace::{Attempt, Graph, GraphFile, System, Trace, named_twice};
use crate::{Error, Result};

/// Words that never link a question to a record on their own.
const STOPWORDS: &[&str] = &[
    "about", "after", "also", "best", "better", "between", "change", "choice", "could", "does",
    "each", "from", "good", "have", "into", "kind", "kinds", "list", "many", "more", "most",
    "much", "name", "other", "over", "same", "should", "some", "specific", "such", "than", "that",
    "their", "them", "then", "there", "these", "they", "this", "those", "under", "well", "were",
    "what", "when", "where", "which", "while", "with", "would", "your",
];

/// The naive retriever, over one loaded graph (which may have come from
/// several files).
pub struct Baseline {
    store: Store,
    /// Named individuals, with their label's normalized tokens.
    individuals: Vec<Labelled>,
    /// Classes, with their label's normalized tokens and their instances.
    classes: Vec<Class>,
    /// Every dataset the graph states it holds, each at its version.
    stated: BTreeSet<Graph>,
    /// The files the graph was loaded from, in the order given.
    files: Vec<GraphFile>,
}

struct Labelled {
    iri: String,
    tokens: Vec<String>,
}

struct Class {
    tokens: Vec<String>,
    instances: BTreeSet<String>,
}

impl Baseline {
    /// Load a graph from one or more Turtle files, into one store. A graph
    /// published one file per dataset is read as the union of its files.
    /// The T-box triples each file repeats are a set and load once, except
    /// blank-node structure (restrictions, lists), which loads once per
    /// file; no blank node is ever a record, so retrieval is unchanged.
    ///
    /// Fails as [`from_turtle`](Self::from_turtle) does, naming the file
    /// where the fault is one file's.
    pub fn from_paths<P: AsRef<Path>>(paths: impl IntoIterator<Item = P>) -> Result<Self> {
        let mut loading = Loading::default();
        for path in paths {
            let path = path.as_ref();
            let mut load = || loading.add_file(path, &std::fs::read_to_string(path)?);
            load().map_err(|e| Error::File {
                path: path.to_owned(),
                source: Box::new(e),
            })?;
        }
        loading.finish()
    }

    /// Load a graph from Turtle text. Records are whatever is declared an
    /// `owl:NamedIndividual` with an `rdfs:label`. panschema writes the
    /// label only where the schema maps a slot to it
    /// (`slot_uri: rdfs:label`).
    ///
    /// Fails with [`Error::Graph`] when what the text states about the
    /// datasets it holds cannot be read (see
    /// [`stated_graphs`](Self::stated_graphs)), or when it holds records
    /// and none has a label.
    pub fn from_turtle(turtle: &str) -> Result<Self> {
        let mut loading = Loading::default();
        loading.add(turtle)?;
        loading.finish()
    }
}

/// A graph being loaded, one Turtle text at a time.
#[derive(Default)]
struct Loading {
    /// The graph so far: the first text's own store, with each later
    /// text's triples copied in. `None` until a text is added.
    store: Option<Store>,
    stated: BTreeSet<Graph>,
    /// Each file loaded, with where it was read from, for errors.
    files: Vec<(PathBuf, GraphFile)>,
}

impl Loading {
    /// Add Turtle text to the graph, and return the datasets it states it
    /// holds.
    fn add(&mut self, turtle: &str) -> Result<BTreeSet<Graph>> {
        // Parsed alone first, so what it states is read from it, apart
        // from the text loaded before it.
        let own = load_turtle(turtle)?;
        let stated = stated_in(&own)?;
        refuse_unlabelled(&own)?;
        match &self.store {
            Some(graph) => copy(&own, graph)?,
            None => self.store = Some(own),
        }
        self.stated.extend(stated.iter().cloned());
        Ok(stated)
    }

    /// Add the text of the file at `path` to the graph, and record the
    /// file under its name.
    fn add_file(&mut self, path: &Path, turtle: &str) -> Result<()> {
        let graphs = self.add(turtle)?;
        let name = path.file_name().unwrap_or(path.as_os_str());
        let file = GraphFile::new(name.to_string_lossy(), turtle.as_bytes(), graphs);
        self.files.push((path.to_owned(), file));
        Ok(())
    }

    /// The baseline over everything added.
    fn finish(self) -> Result<Baseline> {
        let Loading {
            store,
            stated,
            files,
        } = self;
        let store = match store {
            Some(store) => store,
            None => Store::new().map_err(Error::rdf)?,
        };
        if let Some((dataset, graphs)) = named_twice(&stated) {
            // By file, where files were loaded, so the two can be found: by
            // path, since two files may share a name.
            let by_file: Vec<String> = files
                .iter()
                .flat_map(|(path, file)| {
                    let stating = file.graphs.iter().filter(|g| g.dataset == dataset);
                    stating.map(move |g| format!("{} states {g}", path.display()))
                })
                .collect();
            let versions = if by_file.is_empty() {
                graphs
            } else {
                by_file.join(", ")
            };
            return Err(Error::Graph(format!(
                "the graph names dataset {dataset:?} at more than one version: {versions}"
            )));
        }

        let mut individuals = Vec::new();
        for row in select(
            &store,
            "PREFIX owl: <http://www.w3.org/2002/07/owl#>
             PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
             SELECT ?s ?label WHERE {
               ?s a owl:NamedIndividual ; rdfs:label ?label .
               FILTER(isIRI(?s))
             }",
        )? {
            individuals.push(Labelled {
                iri: row.require("s")?,
                tokens: tokens(&row.require("label")?),
            });
        }

        let mut classes: BTreeMap<String, Class> = BTreeMap::new();
        for row in select(
            &store,
            "PREFIX owl: <http://www.w3.org/2002/07/owl#>
             PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
             SELECT ?c ?label ?i WHERE {
               ?c a owl:Class ; rdfs:label ?label .
               ?i a ?c ; a owl:NamedIndividual .
               FILTER(isIRI(?c) && isIRI(?i))
             }",
        )? {
            let iri = row.require("c")?;
            let instance = row.require("i")?;
            classes
                .entry(iri)
                .or_insert_with(|| Class {
                    tokens: tokens(&split_camel(&row.get("label").unwrap_or_default())),
                    instances: BTreeSet::new(),
                })
                .instances
                .insert(instance);
        }

        Ok(Baseline {
            store,
            individuals,
            classes: classes.into_values().collect(),
            stated,
            files: files.into_iter().map(|(_, file)| file).collect(),
        })
    }
}

/// Refuse a store whose records carry no `rdfs:label`, since the
/// baseline could link no question to one of them.
fn refuse_unlabelled(store: &Store) -> Result<()> {
    // An enum's values are individuals that panschema labels whether or
    // not the schema maps a slot to rdfs:label, so they are not counted.
    let rows = select(
        store,
        "PREFIX owl: <http://www.w3.org/2002/07/owl#>
         PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
         PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
         SELECT (COUNT(DISTINCT ?s) AS ?records) (COUNT(?label) AS ?labels)
         WHERE {
           ?s a owl:NamedIndividual .
           FILTER(isIRI(?s))
           FILTER NOT EXISTS { ?enum owl:oneOf/rdf:rest*/rdf:first ?s }
           OPTIONAL { ?s rdfs:label ?label }
         }",
    )?;
    // An aggregate with no GROUP BY gives exactly one row.
    let Some(row) = rows.first() else {
        return Ok(());
    };
    let records = row.require("records")?;
    if records != "0" && row.require("labels")? == "0" {
        return Err(Error::Graph(format!(
            "none of the {records} records it holds carries an rdfs:label, so no \
             question links to one; map the schema's naming slot to it \
             (slot_uri: rdfs:label)"
        )));
    }
    Ok(())
}

/// The datasets a store holding one Turtle text states it holds: one per
/// `dcat:Dataset` node that is the text's statement about itself.
fn stated_in(store: &Store) -> Result<BTreeSet<Graph>> {
    // Rows drop blank nodes, so each node is a group, and each of its two
    // properties must hold one value. The count decides that; the joined
    // values are for the message alone.
    let rows = select(
        store,
        "PREFIX dcat: <http://www.w3.org/ns/dcat#>
         PREFIX dcterms: <http://purl.org/dc/terms/>
         SELECT (COUNT(DISTINCT ?n) AS ?name_count) (SAMPLE(?n) AS ?name)
                (GROUP_CONCAT(DISTINCT COALESCE(STR(?n), 'a blank node'); SEPARATOR = ', ')
                   AS ?name_all)
                (COUNT(DISTINCT ?v) AS ?version_count) (SAMPLE(?v) AS ?version)
                (GROUP_CONCAT(DISTINCT COALESCE(STR(?v), 'a blank node'); SEPARATOR = ', ')
                   AS ?version_all)
         WHERE {
           ?d a dcat:Dataset .
           OPTIONAL { ?d dcterms:identifier ?n }
           OPTIONAL { ?d dcat:version ?v }
           FILTER(isBlank(?d) && NOT EXISTS { ?s ?p ?d })
         }
         GROUP BY ?d",
    )?;
    rows.iter()
        .map(|row| {
            Ok(Graph {
                dataset: one_value(row, "name", "dcterms:identifier")?,
                dataset_version: one_value(row, "version", "dcat:version")?,
            })
        })
        .collect()
}

impl Baseline {
    /// Every dataset the graph states it holds, each at its version, read
    /// from the `dcat:Dataset` node panschema writes into each graph it
    /// publishes: a blank node with `dcterms:identifier` and `dcat:version`.
    /// Empty when nothing loaded carries one. A `dcat:Dataset` with an IRI,
    /// or a blank one another node points at, is a record in the graph, not
    /// the graph's statement about itself.
    ///
    /// A node without one name and one version, and one dataset stated at
    /// two versions, are refused when the graph loads.
    pub fn stated_graphs(&self) -> &BTreeSet<Graph> {
        &self.stated
    }

    /// The files the graph was loaded from, in the order given, each with
    /// the SHA-256 of its bytes and the datasets it states it holds. Empty
    /// for a graph loaded from text.
    pub fn files(&self) -> &[GraphFile] {
        &self.files
    }

    /// Run every question in a benchmark and collect the attempts into a trace.
    ///
    /// `graphs` names the datasets this baseline was loaded from; the trace
    /// records them as given, and the files it was loaded from beside them.
    /// Fails with [`Error::Trace`] when a file states a dataset `graphs`
    /// leaves out. Only each question's `id` and `question` text are read
    /// from the benchmark. The key (anchors, citations, kinds) and the
    /// benchmark's own target are never consulted.
    pub fn run(
        &self,
        benchmark: &Benchmark,
        graphs: BTreeSet<Graph>,
        hops: usize,
    ) -> Result<Trace> {
        let mut trace = Trace::new(
            benchmark.id.clone(),
            graphs,
            System {
                name: "cqa-grader baseline".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
                notes: Some(format!(
                    "lexical entity linking, {hops}-hop lookup, cites everything retrieved"
                )),
            },
        );
        trace.files = self.files.clone();
        for q in &benchmark.questions {
            trace
                .attempts
                .push(self.retrieve(&q.id, &q.question, hops)?);
        }
        trace.check()?;
        Ok(trace)
    }

    /// Attempt one question.
    pub fn retrieve(&self, question_id: &str, question: &str, hops: usize) -> Result<Attempt> {
        let mut retrieved = self.link(question);
        let mut frontier = retrieved.clone();
        for _ in 0..hops {
            if frontier.is_empty() {
                break;
            }
            let next = self.one_hop(&frontier)?;
            frontier = next.difference(&retrieved).cloned().collect();
            retrieved.extend(frontier.iter().cloned());
        }

        Ok(Attempt {
            question: question_id.to_string(),
            cited: retrieved.clone(),
            asserts_absence: false,
            retrieved,
            answer: None,
            sequence: None,
        })
    }

    /// Entry points: records the question names, and instances of classes
    /// it names.
    fn link(&self, question: &str) -> BTreeSet<String> {
        let q_tokens = tokens(question);
        let mut entries = BTreeSet::new();
        for token in q_tokens
            .iter()
            .filter(|t| t.len() >= 4 && !STOPWORDS.contains(&t.as_str()))
        {
            let candidates: Vec<&Labelled> = self
                .individuals
                .iter()
                .filter(|l| l.tokens.contains(token))
                .collect();
            let whole: Vec<&Labelled> = candidates
                .iter()
                .copied()
                .filter(|l| contains_phrase(&q_tokens, &l.tokens))
                .collect();
            let chosen = if whole.is_empty() { candidates } else { whole };
            entries.extend(chosen.into_iter().map(|l| l.iri.clone()));
        }
        entries.extend(
            self.classes
                .iter()
                .filter(|c| contains_phrase(&q_tokens, &c.tokens))
                .flat_map(|c| c.instances.iter().cloned()),
        );
        entries
    }

    /// Named individuals one edge away from any of `nodes`, either direction.
    fn one_hop(&self, nodes: &BTreeSet<String>) -> Result<BTreeSet<String>> {
        let values: Vec<String> = nodes.iter().map(|n| format!("<{n}>")).collect();
        let rows = select(
            &self.store,
            &format!(
                "PREFIX owl: <http://www.w3.org/2002/07/owl#>
                 SELECT DISTINCT ?n WHERE {{
                   VALUES ?s {{ {} }}
                   {{ ?s ?p ?n }} UNION {{ ?n ?p ?s }}
                   ?n a owl:NamedIndividual .
                   FILTER(isIRI(?n))
                 }}",
                values.join(" ")
            ),
        )?;
        rows.into_iter().map(|r| r.require("n")).collect()
    }
}

/// The one value a `dcat:Dataset` node gives for `property`, from the
/// group's `<var>_count`, `<var>` and `<var>_all`.
fn one_value(row: &Row, var: &str, property: &str) -> Result<String> {
    let fault = match (row.require(&format!("{var}_count"))?.as_str(), row.get(var)) {
        ("1", Some(value)) => return Ok(value),
        ("0", _) => format!("has no {property}"),
        ("1", None) => format!("gives a blank node for its {property}"),
        _ => format!(
            "gives more than one {property}: {}",
            row.get(&format!("{var}_all")).unwrap_or_default()
        ),
    };
    Err(Error::Graph(format!("a dcat:Dataset node {fault}")))
}

/// Lowercase alphanumeric words, plural `-s` stripped from longer words.
fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| singular(&w.to_lowercase()))
        .collect()
}

fn singular(word: &str) -> String {
    if word.len() > 4 && word.ends_with('s') && !word.ends_with("ss") {
        word[..word.len() - 1].to_string()
    } else {
        word.to_string()
    }
}

/// `PairingRecommendation` → `Pairing Recommendation`.
fn split_camel(label: &str) -> String {
    let mut out = String::with_capacity(label.len() + 4);
    let mut prev_lower = false;
    for c in label.chars() {
        if c.is_uppercase() && prev_lower {
            out.push(' ');
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        out.push(c);
    }
    out
}

fn contains_phrase(haystack: &[String], needle: &[String]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_lowercase_split_and_singularize() {
        assert_eq!(
            tokens("What were good vintages for Napa Zinfandel?"),
            [
                "what",
                "were",
                "good",
                "vintage",
                "for",
                "napa",
                "zinfandel"
            ]
        );
        assert_eq!(tokens("Seafood dish"), ["seafood", "dish"]);
        assert_eq!(tokens("glass"), ["glass"]);
        // Four letters is not longer: `ribs` keeps its s.
        assert_eq!(tokens("ribs"), ["ribs"]);
    }

    const PREFIXES: &str = "@prefix owl: <http://www.w3.org/2002/07/owl#> .
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
         @prefix ex: <http://example.org/> .
         @prefix dcat: <http://www.w3.org/ns/dcat#> .
         @prefix dcterms: <http://purl.org/dc/terms/> .";

    const RECORDS: &str = "ex:alpha a owl:NamedIndividual ; rdfs:label \"Alpha\" .
         ex:bravo a owl:NamedIndividual ; rdfs:label \"Bravo\" .
         ex:xray a owl:NamedIndividual ; rdfs:label \"Xray\" .
         ex:red a owl:NamedIndividual ; rdfs:label \"Red\" .";

    /// The records and `triples`, loaded from text.
    fn loaded(triples: &str) -> Result<Baseline> {
        Baseline::from_turtle(&format!("{PREFIXES} {RECORDS} {triples}"))
    }

    fn graph(triples: &str) -> Baseline {
        loaded(triples).unwrap()
    }

    /// What a graph holding `triples` states it holds.
    fn stated(triples: &str) -> Result<BTreeSet<Graph>> {
        loaded(triples).map(|b| b.stated_graphs().clone())
    }

    /// The records and `first` in `one/records.ttl`, `second` in
    /// `two/more.ttl`, loaded as one graph. The names sort against the
    /// order they load in.
    fn two_files(first: &str, second: &str) -> Result<Baseline> {
        let mut loading = Loading::default();
        loading.add_file(
            Path::new("one/records.ttl"),
            &format!("{PREFIXES} {RECORDS} {first}"),
        )?;
        loading.add_file(Path::new("two/more.ttl"), &format!("{PREFIXES} {second}"))?;
        loading.finish()
    }

    /// The message `stated` was refused with, as a fault in the graph.
    fn refused(stated: Result<BTreeSet<Graph>>) -> String {
        match stated {
            Err(Error::Graph(m)) => m,
            other => panic!("expected Graph, got {other:?}"),
        }
    }

    /// What [`two_files`] states it holds.
    fn two_files_stated(first: &str, second: &str) -> Result<BTreeSet<Graph>> {
        two_files(first, second).map(|b| b.stated_graphs().clone())
    }

    #[test]
    fn two_named_records_with_nothing_between_them_assert_nothing() {
        // The shape of wine's cq-03, a real negative, and of cq-02, "Is
        // Bordeaux a red or white wine?", which links Bordeaux and white,
        // finds nothing joining them, and is answered on record. One named
        // record and a class is no better: cq-04, "What is the best choice
        // of wine for grilled meat?", names the grilled meat and the class
        // Wine, no wine references the meat, and a pairing recommendation
        // answers it. Only the key says which records a negative is about.
        let a = graph("")
            .retrieve("q", "Does Alpha pair with Bravo?", 1)
            .unwrap();
        assert!(!a.asserts_absence, "{a:?}");
    }

    #[test]
    fn a_split_graph_retrieves_like_the_whole() {
        // The records in one file, the class and every edge in the other,
        // so linking by class and expansion both have to read across the
        // split.
        let edges = "ex:Colour a owl:Class ; rdfs:label \"Colour\" .
             ex:red a ex:Colour .
             ex:alpha ex:near ex:xray .
             ex:xray ex:near ex:red .";
        let whole = graph(edges);
        let split = two_files("", edges).unwrap();
        for (question, hops) in [("Tell me about Alpha.", 2), ("Which colour is it?", 1)] {
            let expected = whole.retrieve("q", question, hops).unwrap();
            assert_eq!(
                split.retrieve("q", question, hops).unwrap(),
                expected,
                "{question:?} at {hops} hops"
            );
        }
        // Not vacuous: the edges in the second file carry Alpha two hops.
        let a = split.retrieve("q", "Tell me about Alpha.", 2).unwrap();
        assert!(a.retrieved.contains("http://example.org/red"), "{a:?}");
    }

    #[test]
    fn a_missing_graph_file_is_named() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let missing = root.join("no-such-graph.ttl");
        let err = Baseline::from_paths([root.join("wine.ttl"), missing.clone()])
            .err()
            .expect("a missing file must not load");
        match err {
            Error::File { path, source } => {
                assert_eq!(path, missing);
                assert!(matches!(*source, Error::Io(_)), "{source:?}");
            }
            other => panic!("expected File, got {other:?}"),
        }
    }

    /// A `dcat:Dataset` node as panschema writes it, in Turtle with full IRIs.
    fn dataset_node(subject: &str, identifier: Option<&str>, version: Option<&str>) -> String {
        let mut node = format!("{subject} a dcat:Dataset");
        if let Some(identifier) = identifier {
            node += &format!(" ; dcterms:identifier {identifier:?}");
        }
        if let Some(version) = version {
            node += &format!(" ; dcat:version {version:?}");
        }
        node + " ."
    }

    fn stating(dataset: &str, version: &str) -> Graph {
        Graph {
            dataset: dataset.into(),
            dataset_version: version.into(),
        }
    }

    #[test]
    fn a_graph_states_the_dataset_it_holds() {
        let node = dataset_node("[]", Some("worked-example"), Some("0.2.1"));
        assert_eq!(
            stated(&node).unwrap(),
            BTreeSet::from([stating("worked-example", "0.2.1")])
        );
    }

    #[test]
    fn a_graph_without_a_dataset_node_states_nothing() {
        assert_eq!(stated("").unwrap(), BTreeSet::new());
    }

    #[test]
    fn a_dataset_with_an_iri_is_a_record_not_the_graphs_statement() {
        // A graph about datasets holds dcat:Dataset records; only the blank
        // node panschema writes speaks for the graph.
        let record = dataset_node("ex:survey", Some("survey"), Some("1.0"));
        assert_eq!(stated(&record).unwrap(), BTreeSet::new());
    }

    #[test]
    fn files_repeating_one_dataset_node_state_it_once() {
        // Blank nodes are local to a file, so this is two nodes that agree.
        let node = dataset_node("[]", Some("worked-example"), Some("0.2.1"));
        assert_eq!(
            two_files_stated(&node, &node).unwrap(),
            BTreeSet::from([stating("worked-example", "0.2.1")])
        );
    }

    #[test]
    fn a_graph_stating_several_datasets_states_each() {
        // As a graph published one file per dataset does.
        let stated = two_files_stated(
            &dataset_node("[]", Some("acme"), Some("0.1.0")),
            &dataset_node("[]", Some("catalog"), Some("0.2.0")),
        );

        assert_eq!(
            stated.unwrap(),
            BTreeSet::from([stating("acme", "0.1.0"), stating("catalog", "0.2.0")])
        );
    }

    #[test]
    fn files_naming_one_dataset_at_two_versions_are_refused() {
        // Naming that dataset's versions, not the others the files state.
        let m = refused(two_files_stated(
            &format!(
                "{} {}",
                dataset_node("[]", Some("worked-example"), Some("0.2.1")),
                dataset_node("[]", Some("bystander"), Some("1.0"))
            ),
            &dataset_node("[]", Some("worked-example"), Some("9.9.9")),
        ));

        // Each file by its path, since two may share a name.
        for named in [
            "worked-example",
            "one/records.ttl",
            "0.2.1",
            "two/more.ttl",
            "9.9.9",
        ] {
            assert!(m.contains(named), "{named} in {m}");
        }
        assert!(!m.contains("bystander"), "{m}");
    }

    #[test]
    fn text_naming_one_dataset_at_two_versions_is_refused_naming_them() {
        // Loaded from text there is no file to name, only the versions.
        let m = refused(stated(&format!(
            "{} {}",
            dataset_node("[]", Some("worked-example"), Some("0.2.1")),
            dataset_node("[]", Some("worked-example"), Some("9.9.9"))
        )));

        assert!(m.contains("0.2.1") && m.contains("9.9.9"), "{m}");
    }

    #[test]
    fn each_file_is_named_with_the_datasets_it_alone_states() {
        // By name, apart from its directory. The second states nothing,
        // and is not given what the first states.
        let g = two_files(&dataset_node("[]", Some("acme"), Some("0.1.0")), "").unwrap();

        let files: Vec<(&str, Vec<&Graph>)> = g
            .files()
            .iter()
            .map(|f| (f.name.as_str(), f.graphs.iter().collect()))
            .collect();

        assert_eq!(
            files,
            [
                ("records.ttl", vec![&stating("acme", "0.1.0")]),
                ("more.ttl", vec![])
            ]
        );
    }

    #[test]
    fn no_files_load_as_a_graph_that_holds_and_states_nothing() {
        let g = Baseline::from_paths(Vec::<&Path>::new()).unwrap();

        assert_eq!((g.files(), g.stated_graphs()), (&[][..], &BTreeSet::new()));
        assert!(
            g.retrieve("q", "Tell me about Alpha.", 1)
                .unwrap()
                .retrieved
                .is_empty()
        );
    }

    #[test]
    fn a_graph_loaded_from_text_names_no_file() {
        assert_eq!(graph("").files(), []);
    }

    #[test]
    fn a_dataset_record_with_two_identifiers_states_nothing() {
        // A DCAT record often carries two (a DOI and a slug, say). Only the
        // graph's own node is held to one name.
        for record in [
            "ex:survey a dcat:Dataset ; dcterms:identifier \"doi\", \"slug\" .",
            "ex:alpha ex:holds [ a dcat:Dataset ; dcterms:identifier \"doi\", \"slug\" ] .",
        ] {
            assert_eq!(stated(record).unwrap(), BTreeSet::new(), "{record}");
        }
    }

    #[test]
    fn a_dataset_node_with_two_names_is_refused() {
        // Read as two datasets, it would state one it never held.
        let m = refused(stated(
            "[] a dcat:Dataset ; dcterms:identifier \"acme\", \"catalog\" ;
                dcat:version \"0.1.0\" .",
        ));

        assert!(m.contains("acme") && m.contains("catalog"), "{m}");
    }

    #[test]
    fn a_blank_dataset_another_node_points_at_is_a_record() {
        // An inline catalog entry, with no name or version of its own,
        // beside the graph's own statement: only the statement counts.
        let record = "ex:alpha ex:holds [ a dcat:Dataset ] .";
        let own = dataset_node("[]", Some("worked-example"), Some("0.2.1"));
        assert_eq!(stated(record).unwrap(), BTreeSet::new());
        assert_eq!(
            stated(&format!("{record} {own}")).unwrap(),
            BTreeSet::from([stating("worked-example", "0.2.1")])
        );
    }

    #[test]
    fn a_dataset_node_with_two_versions_is_refused() {
        let m = refused(stated(
            "[] a dcat:Dataset ; dcterms:identifier \"worked-example\" ;
                dcat:version \"0.2.1\", \"1.0\" .",
        ));

        assert!(m.contains("0.2.1") && m.contains("1.0"), "{m}");
    }

    #[test]
    fn an_empty_value_beside_another_is_a_second_value() {
        // Dropped, it would let a node with two names or versions through.
        for (identifier, version) in [
            (r#""", "acme""#, r#""0.1.0""#),
            (r#""acme""#, r#""0.1.0", """#),
        ] {
            let m = refused(stated(&format!(
                "[] a dcat:Dataset ; dcterms:identifier {identifier} ; dcat:version {version} ."
            )));

            assert!(m.contains("more than one"), "{identifier} {version}: {m}");
        }
    }

    #[test]
    fn a_blank_node_for_a_name_is_refused_as_one() {
        // Alone, it is neither a missing name nor two; beside a name, it
        // is a second.
        for (identifier, said, unsaid) in [
            ("[ rdfs:label \"x\" ]", "a blank node", "more than one"),
            (
                "\"acme\", [ rdfs:label \"x\" ]",
                "more than one",
                "no dcterms:identifier",
            ),
        ] {
            let m = refused(stated(&format!(
                "[] a dcat:Dataset ; dcterms:identifier {identifier} ; dcat:version \"0.1.0\" ."
            )));

            assert!(
                m.contains(said) && !m.contains(unsaid) && !m.contains("no dcterms:identifier"),
                "{identifier}: {m}"
            );
        }
    }

    #[test]
    fn a_dataset_node_missing_a_property_is_refused() {
        // Read as no statement, it would let a flag name the graph.
        for (identifier, version, lacking) in [
            (None, Some("0.2.1"), "dcterms:identifier"),
            (Some("worked-example"), None, "dcat:version"),
        ] {
            let m = refused(stated(&dataset_node("[]", identifier, version)));

            // Not read as a node with two values for it.
            assert!(m.contains(&format!("no {lacking}")), "{m}");
        }
    }

    #[test]
    fn words_under_four_letters_never_link() {
        let a = graph("").retrieve("q", "Is red good?", 0).unwrap();
        assert_eq!(a.retrieved, BTreeSet::new());
    }

    /// An enumeration with two labelled values, as panschema writes one.
    const LABELLED_ENUM: &str = "ex:Body a owl:Class ; owl:oneOf ( ex:full ex:light ) .
         ex:full a owl:NamedIndividual, ex:Body ; rdfs:label \"full\" .
         ex:light a owl:NamedIndividual, ex:Body ; rdfs:label \"light\" .";

    /// A graph of the records in `triples` alone, without [`RECORDS`].
    fn only(triples: &str) -> Result<Baseline> {
        Baseline::from_turtle(&format!("{PREFIXES} {triples}"))
    }

    /// What [`only`] states it holds.
    fn only_stated(triples: &str) -> Result<BTreeSet<Graph>> {
        only(triples).map(|b| b.stated_graphs().clone())
    }

    #[test]
    fn records_with_no_label_are_refused_naming_the_mapping() {
        // panschema stopped writing rdfs:label on records (its 4bc0b77), so
        // such a graph linked nothing and graded as wrong answers.
        let m = refused(only_stated(
            "ex:alpha a owl:NamedIndividual ; ex:name \"Alpha\" .",
        ));

        assert!(m.contains("slot_uri: rdfs:label"), "{m}");
    }

    #[test]
    fn an_enums_labels_do_not_cover_unlabelled_records() {
        // panschema labels an enum's values whatever the schema maps.
        let m = refused(only_stated(&format!(
            "{LABELLED_ENUM} ex:alpha a owl:NamedIndividual ; ex:name \"Alpha\" ."
        )));

        assert!(m.contains("slot_uri: rdfs:label"), "{m}");
    }

    #[test]
    fn a_labelled_blank_node_does_not_cover_unlabelled_records() {
        let m = refused(only_stated(
            "[ a owl:NamedIndividual ; rdfs:label \"Xray\" ] .
             ex:alpha a owl:NamedIndividual ; ex:name \"Alpha\" .",
        ));

        assert!(m.contains("slot_uri: rdfs:label"), "{m}");
    }

    #[test]
    fn a_file_of_unlabelled_records_is_refused_beside_a_labelled_one() {
        let m = refused(two_files_stated(
            "",
            "ex:zulu a owl:NamedIndividual ; ex:name \"Zulu\" .",
        ));

        assert!(m.contains("slot_uri: rdfs:label"), "{m}");
    }

    #[test]
    fn one_labelled_record_is_enough_to_link_by() {
        let a = only(
            "ex:alpha a owl:NamedIndividual ; rdfs:label \"Alpha\" .
             ex:bravo a owl:NamedIndividual ; ex:name \"Bravo\" .",
        )
        .unwrap()
        .retrieve("q", "Tell me about Alpha.", 0)
        .unwrap();

        assert_eq!(
            a.retrieved,
            BTreeSet::from(["http://example.org/alpha".to_string()])
        );
    }

    #[test]
    fn a_graph_with_no_records_is_not_refused() {
        // Nothing to label, so nothing is missing a label.
        let loaded = only_stated("ex:Wine a owl:Class ; rdfs:label \"Wine\" .");

        assert!(loaded.is_ok(), "{loaded:?}");
    }

    #[test]
    fn a_blank_node_is_never_a_record() {
        let a = graph("ex:alpha ex:p [ a owl:NamedIndividual ; rdfs:label \"Alpha\" ] .")
            .retrieve("q", "Tell me about Alpha.", 1)
            .unwrap();
        assert_eq!(
            a.retrieved,
            BTreeSet::from(["http://example.org/alpha".to_string()])
        );
    }

    #[test]
    fn camel_case_splits_into_words() {
        assert_eq!(
            split_camel("PairingRecommendation"),
            "Pairing Recommendation"
        );
        assert_eq!(split_camel("Wine"), "Wine");
        assert_eq!(split_camel("VintageYear"), "Vintage Year");
    }

    #[test]
    fn phrase_containment_is_contiguous() {
        let hay = tokens("Does Cabernet Sauvignon go well with seafood?");
        assert!(contains_phrase(&hay, &tokens("Cabernet Sauvignon")));
        assert!(!contains_phrase(&hay, &tokens("Cabernet seafood")));
        assert!(!contains_phrase(&hay, &[]));
    }
}
