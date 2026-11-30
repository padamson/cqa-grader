use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use cqa_grader::{Allow, Allowed, Baseline, Benchmark, Graph, Report, Trace, grade};

/// Grade a system's retrieval trace against a cqa benchmark.
#[derive(Parser)]
#[command(name = "cqa-grader", version = env!("CRATE_VERSION_WITH_BUILD"), about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Score a system against a benchmark: the trace it wrote, or the
    /// naive baseline run here. Exits 1 unless every question passes, or
    /// fails only in ways `--allow` lets through.
    #[command(group(ArgGroup::new("system").required(true).args(["trace", "baseline"])))]
    Grade {
        #[command(flatten)]
        benchmark: Key,
        /// The trace to grade (JSON, see `trace-schema`).
        #[arg(long, conflicts_with = "Retrieval")]
        trace: Option<PathBuf>,
        /// Grade the naive baseline instead of a trace, run here over
        /// `--graph`. It reads only the benchmark's question text.
        #[arg(long, requires = "graph")]
        baseline: bool,
        #[command(flatten)]
        judge: Judge,
        #[command(flatten, next_help_heading = "With --baseline")]
        retrieval: Option<Retrieval>,
        /// Also write the baseline's trace to this path.
        #[arg(long, requires = "baseline", conflicts_with = "trace")]
        save_trace: Option<PathBuf>,
    },
    /// Run the naive baseline retriever over a graph and write its trace.
    /// It reads only the benchmark's question text.
    #[command(mut_arg("graph", |a| a.required(true)))]
    Baseline {
        #[command(flatten)]
        retrieval: Retrieval,
        #[command(flatten)]
        benchmark: Key,
        /// Where to write the trace. Stdout if omitted.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Print the JSON Schema for the trace format.
    TraceSchema,
}

/// The benchmark, the answer key a trace is graded against.
#[derive(Args)]
struct Key {
    /// The benchmark: its published Turtle artifact, or with
    /// `--cqa-schema` its LinkML YAML source.
    #[arg(long)]
    benchmark: PathBuf,
    /// cqa's schema as one LinkML file with its imports merged, to read a
    /// YAML `--benchmark` against.
    #[arg(long)]
    cqa_schema: Option<PathBuf>,
}

/// What the baseline runs over. Each subcommand that takes it says
/// whether it is required; given at all, it is given whole.
#[derive(Args)]
struct Retrieval {
    /// The target graph's published Turtle artifact (schema plus
    /// instances). Repeat for a graph published as several files, one per
    /// dataset, say; they load into one store. Every dataset and version
    /// the files state they hold is recorded in the trace, which grading
    /// refuses unless they are exactly the benchmark's targets.
    #[arg(long)]
    graph: Vec<PathBuf>,
    /// The dataset those files hold, as the benchmark's target names it
    /// (`target_datasets`' `dataset`, or cqa 0.1's `target_dataset`), for
    /// a graph that does not state it. One that names none of the
    /// datasets the graph states is refused.
    #[arg(long, requires_all = ["graph", "dataset_version"])]
    dataset: Option<String>,
    /// The version of that dataset, given with `--dataset`.
    #[arg(long, requires_all = ["graph", "dataset"])]
    dataset_version: Option<String>,
    /// Rounds of one-hop expansion from each entry point.
    #[arg(long, default_value_t = 1)]
    hops: usize,
}

/// What a grade lets through, and how the report is given.
#[derive(Args)]
struct Judge {
    /// A way of failing to let through; repeat for more. A question
    /// passes only if every way it failed is allowed. By default every
    /// question must pass.
    #[arg(long, value_enum)]
    allow: Vec<Allow>,
    /// Superseded by `--allow`. Kept, hidden, until
    /// ontology-authoring-template's CI and book stop passing
    /// `--require no-wrong-answers`.
    #[arg(long, value_enum, hide = true, conflicts_with = "allow")]
    require: Option<Require>,
    /// How to print the report.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
    /// Also write the report as JSON to this path.
    #[arg(long)]
    report: Option<PathBuf>,
}

/// The superseded `--require` values, as the `--allow` sets they meant.
#[derive(Clone, Copy, ValueEnum)]
enum Require {
    Answered,
    NoWrongAnswers,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode> {
    let cli = Cli::parse();
    match cli.command {
        Command::Grade {
            benchmark,
            trace,
            judge,
            retrieval,
            save_trace,
            ..
        } => {
            // First, so a superseded flag is warned about even when the
            // inputs turn out unusable.
            let allowed = judge.allowed();
            let b = benchmark.read()?;
            let r = match trace {
                Some(path) => {
                    let t = Trace::from_path(&path)
                        .with_context(|| format!("reading trace {}", path.display()))?;
                    grade(&b, &t, allowed)?
                }
                None => {
                    let (t, named_by) = retrieval.context("--baseline needs --graph")?.trace(&b)?;
                    // Before grading, so the trace survives a grade that
                    // cannot run.
                    if let Some(path) = save_trace {
                        write_trace(&t, &path)?;
                    }
                    grade(&b, &t, allowed).with_context(|| {
                        format!("the baseline's trace names its graphs by {named_by}")
                    })?
                }
            };
            judge.report(&r)
        }
        Command::Baseline {
            retrieval,
            benchmark,
            output,
        } => {
            let b = benchmark.read()?;
            let (trace, _) = retrieval.trace(&b)?;
            match output {
                Some(path) => write_trace(&trace, &path)?,
                None => println!("{}", trace.to_json()?),
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::TraceSchema => {
            println!("{}", Trace::json_schema()?);
            Ok(ExitCode::SUCCESS)
        }
    }
}

impl Retrieval {
    /// Run the baseline over the graph and return its trace for `b`, with
    /// what named the graphs it records (see [`over`]).
    fn trace(self, b: &Benchmark) -> Result<(Trace, &'static str)> {
        let retriever = Baseline::from_paths(&self.graph).context("reading the graph")?;
        let stated = retriever
            .stated_graphs()
            .context("reading which datasets the graph holds")?;
        let given = self
            .dataset
            .zip(self.dataset_version)
            .map(|(dataset, dataset_version)| Graph {
                dataset,
                dataset_version,
            });
        let (graphs, named_by) = over(stated, given)?;
        Ok((retriever.run(b, graphs, self.hops)?, named_by))
    }
}

/// The datasets the baseline runs over, and what named them: every one
/// its files state, or the one the flags give where the files state
/// nothing. The flags never override the files, since that would relabel a
/// graph past grading's check that it is the benchmark's target. Beside
/// what the files state they must name one of those datasets, and they do
/// when grading would take them as the same graph, a pre-release as its
/// release.
fn over(stated: BTreeSet<Graph>, given: Option<Graph>) -> Result<(BTreeSet<Graph>, &'static str)> {
    if stated.is_empty() {
        let given = given.context(
            "the graph does not state which dataset it holds; name it with \
             --dataset and --dataset-version",
        )?;
        return Ok((BTreeSet::from([given]), "--dataset and --dataset-version"));
    }
    if let Some(given) = given.filter(|g| !stated.iter().any(|s| s.matches(g))) {
        let stated: Vec<String> = stated.iter().map(Graph::to_string).collect();
        bail!(
            "the graph states it holds {}, and --dataset and --dataset-version say {given}",
            stated.join(", ")
        );
    }
    Ok((stated, "the files' dcat:Dataset nodes"))
}

impl Judge {
    /// What the grade lets through, from `--allow` or the superseded
    /// `--require`.
    fn allowed(&self) -> Allowed {
        let Some(require) = self.require else {
            return Allowed::new(self.allow.iter().copied());
        };
        let (allowed, advice) = match require {
            Require::NoWrongAnswers => (
                Allowed::new([Allow::Unanswered, Allow::OverLimit]),
                "--require is superseded; use --allow unanswered --allow over-limit",
            ),
            Require::Answered => (
                Allowed::default(),
                "--require answered is the default; drop it",
            ),
        };
        eprintln!("warning: {advice}");
        allowed
    }

    /// Print and write `r`, and exit 1 unless it passed.
    fn report(self, r: &Report) -> Result<ExitCode> {
        match self.format {
            Format::Text => print!("{}", r.to_text()),
            Format::Json => println!("{}", r.to_json()?),
        }
        if let Some(path) = self.report {
            r.write(&path)
                .with_context(|| format!("writing report {}", path.display()))?;
        }
        Ok(if r.passed {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        })
    }
}

impl Key {
    /// The benchmark: its LinkML source read against `--cqa-schema` where
    /// one is given, its Turtle otherwise.
    fn read(&self) -> Result<Benchmark> {
        let path = &self.benchmark;
        let read = match &self.cqa_schema {
            Some(_) if has_extension(path, &["ttl"]) => bail!(
                "{} is Turtle, which is read without --cqa-schema",
                path.display()
            ),
            Some(schema) => Benchmark::from_yaml(schema, path),
            None if has_extension(path, &["yaml", "yml"]) => bail!(
                "{} is YAML, which is read against cqa's schema; give it with --cqa-schema",
                path.display()
            ),
            None => Benchmark::from_path(path),
        };
        read.with_context(|| format!("reading benchmark {}", path.display()))
    }
}

/// Whether `path` ends in one of `extensions`, in any case.
fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn write_trace(trace: &Trace, path: &Path) -> Result<()> {
    trace
        .write(path)
        .with_context(|| format!("writing trace {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `grade` with `flags`, as parsed.
    fn parse(flags: &[&str]) -> Result<Cli, clap::Error> {
        let args = [
            "cqa-grader",
            "grade",
            "--benchmark",
            "b.ttl",
            "--trace",
            "t.json",
        ];
        Cli::try_parse_from(args.iter().chain(flags))
    }

    /// What `grade` with `flags` allows.
    fn allowed(flags: &[&str]) -> Allowed {
        match parse(flags).unwrap().command {
            Command::Grade { judge, .. } => judge.allowed(),
            _ => unreachable!("parsed a grade"),
        }
    }

    #[test]
    fn allow_names_what_is_allowed() {
        assert_eq!(allowed(&[]), Allowed::default());
        assert_eq!(
            allowed(&["--allow", "unanswered"]),
            Allowed::new([Allow::Unanswered])
        );
        assert_eq!(
            allowed(&["--allow", "over-limit", "--allow", "unanswered"]),
            Allowed::new([Allow::Unanswered, Allow::OverLimit])
        );
    }

    #[test]
    fn the_superseded_require_values_allow_what_they_meant() {
        // Retire with the flag (see `Judge::require`).
        assert_eq!(
            allowed(&["--require", "no-wrong-answers"]),
            allowed(&["--allow", "unanswered", "--allow", "over-limit"])
        );
        assert_eq!(allowed(&["--require", "answered"]), Allowed::default());
    }

    #[test]
    fn require_beside_allow_is_refused() {
        // Which would win is not obvious, so neither does.
        let err = parse(&["--allow", "unanswered", "--require", "answered"])
            .err()
            .expect("refused");
        assert_eq!(
            err.kind(),
            clap::error::ErrorKind::ArgumentConflict,
            "{err}"
        );
    }

    fn named(dataset: &str, version: &str) -> Graph {
        Graph {
            dataset: dataset.into(),
            dataset_version: version.into(),
        }
    }

    #[test]
    fn every_dataset_the_graph_states_is_run_over_whatever_agreeing_flags_say() {
        // Agreeing as grading would take it, a pre-release as its release.
        for (stated, agreeing) in [
            (
                vec![named("worked-example", "0.2.1-dev")],
                vec![
                    named("worked-example", "0.2.1-dev"),
                    named("worked-example", "0.2.1"),
                ],
            ),
            (
                vec![named("acme", "0.1.0"), named("catalog", "0.1.0-dev")],
                vec![named("catalog", "0.1.0-dev"), named("catalog", "0.1.0")],
            ),
        ] {
            let stated = BTreeSet::from_iter(stated);
            for given in std::iter::once(None).chain(agreeing.into_iter().map(Some)) {
                let (graphs, by) = over(stated.clone(), given.clone()).unwrap();
                assert_eq!(graphs, stated, "{given:?}");
                assert!(by.contains("dcat:Dataset"), "{given:?}: {by}");
            }
        }
    }

    #[test]
    fn the_flags_name_a_graph_that_states_nothing() {
        let given = named("a-fork", "9.9.9");
        let (graphs, by) = over(BTreeSet::new(), Some(given.clone())).unwrap();
        assert_eq!(graphs, BTreeSet::from([given]));
        assert!(by.contains("--dataset"), "{by}");
    }

    #[test]
    fn flags_that_contradict_the_graph_are_refused() {
        let one = BTreeSet::from([named("worked-example", "0.2.1")]);
        let several = BTreeSet::from([named("acme", "0.1.0"), named("catalog", "0.1.0")]);
        for (stated, given) in [
            (&one, named("a-fork", "0.2.1")),
            (&one, named("worked-example", "0.2.2")),
            (&several, named("stray", "0.1.0")),
            (&several, named("catalog", "0.2.0")),
        ] {
            let err = over(stated.clone(), Some(given.clone()))
                .err()
                .unwrap_or_else(|| panic!("{given:?} beside {stated:?} was taken"))
                .to_string();
            for graph in stated.iter().chain([&given]) {
                assert!(err.contains(&graph.to_string()), "{graph} in {err}");
            }
        }
    }

    #[test]
    fn an_extension_matches_in_any_case() {
        for path in ["b.yaml", "b.yml", "b.YAML", "b.Yml"] {
            assert!(has_extension(Path::new(path), &["yaml", "yml"]), "{path}");
        }
        for path in ["b.ttl", "b", "yaml", "b.yaml.ttl"] {
            assert!(!has_extension(Path::new(path), &["yaml", "yml"]), "{path}");
        }
    }

    #[test]
    fn a_graph_named_by_nothing_is_refused() {
        let err = over(BTreeSet::new(), None).unwrap_err().to_string();
        assert!(err.contains("--dataset-version"), "{err}");
    }
}
