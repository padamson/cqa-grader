# Changelog

All notable changes to this project are documented here.
The format is based on [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

### Added
- Read a `cqa:Benchmark` from its published Turtle artifact (`Benchmark`).
  An answer kind reads from either IRI form under `cqa:AnswerKindEnum`:
  `AnswerKindEnum#lookup` (LinkML's gen-owl, and panschema after its 0.4.0
  release) or `AnswerKindEnum/lookup` (panschema's 0.4.0 release). An IRI
  outside that enum is an unknown answer kind.
- `Benchmark::from_yaml` reads a benchmark from its LinkML source, the
  YAML read against cqa's schema through `panschema-model`, and gives the
  same `Benchmark` as the Turtle for wine. A load that warns, leaves an
  anchor unexpanded, or skips a field or entry it could not place is
  refused rather than graded in part. `grade` and `baseline` read it with
  `--benchmark B.yaml --cqa-schema S`. Without `--cqa-schema` they read
  Turtle, and they refuse a `.yaml` or `.yml` benchmark given without it.
- Both readers take a benchmark written for cqa 0.2 as well as one written
  for 0.1. The targets (`Benchmark::target_datasets`) are the entries of
  `target_datasets` (each a `TargetDataset` with `dataset` and `version`)
  or the 0.1 pair `target_dataset` and `target_dataset_version`. A
  benchmark that lists one dataset twice is refused, as is one that names
  its targets both ways. The closed-world kind reads as `closed_world_negative`
  or as 0.1's `closed-world-negative`: from the YAML, whichever the schema
  it is read against permits, and from the Turtle, either. Reports spell
  it `closed_world_negative`, in text and in JSON.
- Both readers read an ordered question's order (`Question::order`): cqa
  0.2's `ordered_by`, and the records its expected values at that slot
  name, ranked by their values as decimal numbers compared exactly, with
  equal values tied. A key is refused when a value at the slot is not a
  number, when a record has two values there, when fewer than two records
  have one, or when a ranked record is not among the question's anchors.
  Expected values at other slots, and on a question with no order, are
  not read.
- A refused benchmark is `Error::Benchmark(Refusal)`, with a variant for
  each reason and, for a partial LinkML load, an `Unread` for each part
  the load read past.
- An ordered question's `order-matched` check: the attempt's `sequence` gives
  every record the key ranks, ascending by its value at `ordered_by`, with
  tied records in any order and other records anywhere. An ordered
  question answered with no `sequence` ends `unanswered`, so the baseline
  passes with `--allow unanswered`; one out of order, or missing a
  ranked record (an empty `sequence` misses them all), is `wrong`. Every
  record in a `sequence` must have been retrieved (`sequence-grounded`).
- A benchmark's retrieval budget: both readers read cqa 0.2's optional
  `retrieval_budget` (`Limits::retrieval_budget`), a whole number of at
  least 1, and refuse one below a question's count of anchors, since no
  answer could pass it. Where it is set, `budget-kept` checks each attempt
  retrieved no more records than the budget, and an attempt over it fails
  as `over-limit`: a fifth outcome (`Outcome::OverLimit`), worse than
  unanswered and better than wrong, counted in the summary and let through
  by `--allow over-limit`. A question passes only if every way it failed
  is allowed, not only its worst, and each result records whether the
  grade `rejected` it. The benchmark's limits are `Benchmark::limits`
  (`Limits`).
- A benchmark's citation precision floor: both readers read cqa 0.2's
  optional `citation_precision_floor` (`Limits::citation_precision_floor`),
  a number from 0 to 1. Where it is set, `precision-met` checks that, of
  the records an attempt cites, the share among its question's anchors is
  at least the floor; an attempt that cites nothing is not held to it. A
  share under the floor fails as `over-limit`, as an attempt over budget
  does.
- The trace format (`Trace`, `Attempt`, `System`), with a generated JSON
  Schema in `schemas/trace.schema.json`.
- Trace format 0.2: an attempt's optional `sequence` lists the records
  the answer gives, in order, for a question the key orders. New traces,
  the baseline's included, are written as 0.2 with no sequence. A 0.1
  trace still reads, and one carrying a `sequence` is refused, as is a
  sequence that lists a record twice.
- Trace format 0.3: `graphs` lists every dataset the attempts were made
  over, where 0.1 and 0.2 name one as `graph`. New traces are written as
  0.3, and a 0.1 or 0.2 trace still reads and writes back out in its own
  format. A trace that names a dataset twice, names no graph, or names its
  graphs in another format's field is refused, and a `Trace` that fails
  `Trace::check` does not serialize.
- `grade`: checks named for what they claim (`CheckName`):
  `question-attempted`, `anchors-reached`, `citations-grounded` and
  `absence-warranted` on every attempt, `citations-made` where the key
  expects citations or names `attribution` (which must cite something),
  and `absence-asserted` on a closed-world negative, with recall and
  precision reported per attempt. Text and JSON reports; a failed check
  says how it failed (`Failure`: `silence` or `wrong`), and a question's
  outcome is its worst failure. An attempt that
  says "none on record" for a question whose answer is on record fails.
- The naive baseline retriever (`Baseline`): label linking, one-hop SPARQL
  lookup, cites everything. It never asserts absence, since which records
  a negative is about is in the key, not the question; it passes every
  question in wine's benchmark but the closed-world negative. It links
  through `rdfs:label`, which panschema writes on a record only where the
  schema maps the naming slot to it (`slot_uri: rdfs:label`), so a graph
  file whose records carry no label is refused with exit code 2 rather
  than graded as wrong answers.
- CLI: `cqa-grader grade`, `cqa-grader baseline`, `cqa-grader trace-schema`.
- `grade --baseline` grades the baseline in one run: it runs the baseline
  over `--graph` and grades its trace, so a benchmark's CI carries no
  trace file between two commands. `grade` takes `--trace` or
  `--baseline`, never both; `--save-trace` also writes the baseline's
  trace.
- `baseline --graph` can repeat, for a graph published as several files.
  Every file loads into one store (`Baseline::from_paths`), and a file that
  fails to read or parse is named in the error.
- A trace names the graphs it was run over (`dataset` and
  `dataset_version` for each), and grading refuses one whose graphs are
  not exactly the benchmark's targets, each at its version, with exit
  code 2: a target at another version or missing, or a dataset the
  benchmark does not target. A 0.1 or 0.2 trace, which names one graph, is
  told to use 0.3 where the benchmark targets several datasets. The report
  names them as `graphs`, and the text report's header lists each dataset
  at its version. A pre-release grades as its release: `0.2.1-dev` matches
  a key pinned to `0.2.1`, and the other way round. `baseline` reads them
  from each graph file's `dcat:Dataset` node (`Baseline::stated_graphs`),
  as panschema writes it, never copying the benchmark's, so a benchmark's
  CI passes only `--graph`, one per dataset where it targets several.
  Files that name one dataset at two versions, or a node that names two
  datasets, are refused. For a graph with no node, `--dataset` and
  `--dataset-version` name it; beside nodes they must name one of the
  datasets the nodes state, or the baseline exits 2.
- A format 0.3 trace can name the files its graph was loaded from, in
  `files` (`GraphFile`): each file's name, the SHA-256 of its bytes, and
  the datasets it states it holds. `baseline` always writes it
  (`Baseline::files`), reading each file's `dcat:Dataset` node from that
  file alone, so a file that states no dataset is named beside the ones
  that do, and a file whose node cannot be read is named in the error. The
  report repeats the list as `files`, and the text report gives one `file`
  line each, or says the trace records none. A file that states a dataset
  the trace's `graphs` do not name is refused. Grading does not open the
  files, so the digests are the system's record. Files that state one
  dataset at two versions are named in the refusal. A fault in what a
  graph states is now refused when it loads (`Baseline::from_paths`,
  `Baseline::from_turtle`), so `Baseline::stated_graphs` no longer fails,
  and `Baseline::run` refuses graphs that leave out a dataset one of its
  files states.
- Each question ends `passed`, `unanswered`, `over-limit`, `wrong`, or
  `unattempted` (`Outcome`), and the summary counts them; the outcome
  replaces the report's per-question `passed` flag and its `failed` count.
  Unanswered is a question whose every failed check failed by silence: a
  closed-world negative whose records were reached with no absence
  asserted, or an ordered question with no `sequence`. Over-limit is
  below, with the retrieval budget. Any other failure is a wrong answer.
  A grade requires every question to pass, except for the ways of failing
  it allows (`Allowed`, a set of `Allow`): `--allow unanswered` lets the
  unanswered through and still fails a wrong answer or an unattempted
  question, so the baseline passes over wine with it. The report records
  what was allowed, and the text report names it in its header, the
  outcome in its verdict column, and each failed check the grade allows
  as `(allowed)`.
- Unusable input is refused with exit code 2 rather than graded: a
  benchmark question missing its id, text or ground truth, two questions
  sharing an id, a closed-world negative with no unconnected anchors, a
  trace field the format does not define, or two attempts at one
  question.
- The brand in `brand/`: the mark, the CQAgrader wordmark, the board and
  paper palette, and their fonts, with `scripts/gen-brand.py` to
  regenerate them. The lockup heads the README.
- The roadmap as data in `crates/site/public/roadmap.json`: Now, Next and Later,
  each Now and Next item with acceptance criteria that name the test
  proving them, held to its types and to existing tests by the site
  crate's own tests and CI job.
- The landing page in `crates/site` (Leptos, Trunk, Tailwind v4, in the
  brand's board palette), with [pyle](https://github.com/padamson/pyle)'s
  version switcher, each roadmap item's criteria in a popover, and
  `crates/site/preview.sh` to serve it locally. A theoria gallery shows
  pyle's components under the site's theme and in its font (`cargo theoria
  serve` in `crates/site`), and CI builds it.
- An asbuilt architecture model of the repo in `docs/architecture/`,
  checked in the pre-commit hook and CI, and rendered as the landing
  page's Architecture section.
- Test graphs generated from sibling checkouts through `panschema.toml`
  rather than vendored; CI clones the siblings and installs panschema
  from its main SHA.
- `--version` names the commit a binary was built from, as
  `0.1.0 (27f7f11)`. It prints the bare version when the build's checkout
  has the tag `v0.1.0` at HEAD, or when there is no checkout (a crates.io
  install). `cargo install --git <repo> --tag v0.1.0` still prints the
  commit, because cargo's checkout carries no tags.

[Unreleased]: https://github.com/padamson/cqa-grader/commits/main
