<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/lockup-dark.svg">
    <img src="brand/lockup-light.svg" width="360" alt="cqa-grader">
  </picture>
</h1>

<p align="center">
  <a href="https://github.com/padamson/cqa-grader/actions?query=branch%3Amain"><img src="https://img.shields.io/github/check-runs/padamson/cqa-grader/main?label=CI&amp;logo=github" alt="CI"></a>
</p>

Grades what a graph retriever found.

An ontology's competency questions say what its knowledge graph must be
able to answer. A [cqa](https://github.com/padamson/cqa-schema)
benchmark gives each question an answer key: the records a correct
answer must reach (`expected_anchors`), the ones it must cite
(`expected_citations`), the kind of answer it is (`answer_kind`), and
the answer in prose (`ground_truth`). The graph's own repository
publishes the benchmark as a Turtle file. cqa-grader reads that file and
a *trace* of what some system retrieved and cited for each question, and
checks one against the other. Only the trace crosses over: nothing about
how the system produced it reaches the grader.

It has three uses. Someone developing an ontology the way Noy and
McGuinness's *Ontology Development 101* describes writes an example
instance graph and a benchmark for its competency questions, and the
baseline shows whether every record an answer needs can be reached in the
example (the
[ontology-authoring-template](https://github.com/padamson/ontology-authoring-template)'s
wine ontology carries both). A graph's repository runs the baseline in
CI to show the same of its published graph. Someone building a retriever has their system write a trace and
grades it against the benchmark.

Two tiers were always the plan. The deterministic tier is here: anchors
reached, citations grounded and cited, and "none on record" said where,
and only where, the key says nothing is. It needs no language model, so the same trace
always gets the same grade and it can gate CI. Judging a prose answer
against `ground_truth` needs a judge and is not built yet; the trace
carries an `answer` field for when it is.

A key can also give expected values: the value a record carries
at a named slot. panschema checks those against the graph, and this tier
does not compare them with the values an answer states. Where a question
is ordered by one of those slots, this tier checks the order in which an
answer gives its records (its `sequence`). It compares the values as
numbers until it reads them by the slot's range, so a key whose values at
that slot are not all numbers is refused with exit code 2.

panschema and cqa-grader divide the work at the trace. `panschema verify
--strict` checks a graph and its key at rest (every anchor resolves, every
absence the key claims holds, every expected value matches) and never
reads a trace. cqa-grader grades what a system answered and never decides
whether the key is true. The baseline is the one place the two overlap:
with no system under test, "a naive retriever reaches every anchor" is a
claim about the graph, so a graph's repository runs the baseline in CI
beside `verify --strict`.

## Installation

```bash
cargo install cqa-grader
```

## Usage

Grade a trace against a benchmark. Exit code 0 means every question
passed, or failed only in ways `--allow` lets through, 1 means one did
not, 2 means the inputs were unusable. By default every question must pass its
checks. `--allow unanswered` lets through a question left unanswered (a
closed-world negative whose records were reached, with no "none on record"
said, or an ordered question answered with no `sequence`) and still fails
a wrong answer or an unattempted question; it is how a benchmark's CI
grades the baseline. `--allow over-limit` lets through a question whose
only fault is a limit the benchmark sets: more records retrieved than its
`retrieval_budget`, or a citation precision under its
`citation_precision_floor`. Repeat `--allow` for both. A question passes only if
every way it failed is allowed, so a negative left unanswered over budget
needs both.

```bash
cqa-grader grade --benchmark wine-benchmark.ttl --trace trace.json
cqa-grader grade --benchmark wine-benchmark.ttl --trace trace.json --allow unanswered
cqa-grader grade --benchmark wine-benchmark.ttl --trace trace.json --format json --report report.json
```

```text
https://w3id.org/wine-linkml/benchmark: grading cqa-grader baseline 0.1.0 over worked-example 0.3.0, requiring every question to pass, allowing unanswered
  file wine.ttl  sha256 446a0b7ff41db589e3ddce3e5c824f78302b30c7fbd6745c80b76733e00ba73f  states worked-example 0.3.0
  cq-02 lookup                  ok          recall 1.00  precision 0.02  retrieved 49
  cq-03 closed_world_negative   unanswered  recall 1.00  precision 0.18  retrieved 11
    absence-asserted (allowed): the key says none on record, and the attempt does not assert absence
  cq-04 attribution             ok          recall 1.00  precision 0.06  retrieved 50
  cq-05 synthesis               ok          recall 1.00  precision 0.12  retrieved 50
  cq-06 comparison              ok          recall 1.00  precision 0.08  retrieved 49
  cq-07 comparison+attribution  ok          recall 1.00  precision 0.16  retrieved 25
  cq-08 comparison+attribution  unanswered  recall 1.00  precision 0.18  retrieved 50
    order-matched (allowed): the question is ordered by `rank`, and the attempt gives no sequence
7 questions: 5 passed, 2 unanswered, 0 wrong
mean recall 1.00  mean precision 0.11
```

`--benchmark` takes the published Turtle, or, with `--cqa-schema`, the
LinkML YAML the Turtle is generated from. The schema is cqa's, as one file
with its imports merged (panschema's `linkml_schema` output). A key the
load reads only in part (a misspelled slot, say, or an anchor that does not
expand) is refused with exit code 2, not graded in part. `baseline` takes
both flags too.

```bash
cqa-grader grade --benchmark wine-benchmark.yaml --cqa-schema cqa.yaml --trace trace.json
```

Run the naive baseline retriever over a graph, so a benchmark's CI has a
student to grade:

```bash
cqa-grader baseline --graph wine.ttl --benchmark wine-benchmark.ttl --output trace.json
```

A graph published as several files (one Turtle file per dataset, say) takes
one `--graph` per file. They load into one store, so there is no need to
concatenate them first. The trace records which datasets those files hold,
and at what version, as the files state it: panschema writes a blank
`dcat:Dataset` node into each graph it publishes, with the dataset's name
(`dcterms:identifier`) and version (`dcat:version`). Grading checks them
against the benchmark's targets, so a benchmark that targets several
datasets takes one `--graph` per dataset:

```bash
cqa-grader grade --baseline --benchmark nimbus-benchmark.ttl \
  --graph nimbus-acme.ttl --graph nimbus-catalog.ttl --allow unanswered
```

Files that name one dataset at two versions, or a node that names two
datasets, are refused (exit code 2).

The trace also names every file the baseline loaded, in `files`: the
file's name, the SHA-256 of its bytes, and the datasets that file states it
holds. The report repeats them, as one `file` line each in the text report,
so a grade can be traced to the files it was made from.

For a graph with no such node (one from panschema's 0.4.0 release, or from
another producer), `--dataset` and `--dataset-version` name what the files
hold, and the trace records them as given. They are a fallback, not an
override: given beside nodes that name some other dataset or version, they
are refused (exit code 2), since otherwise a flag could relabel a graph
past grading's check. They name one dataset, and only where no file states
one. A file with no node, given beside files that have one, is run with
them, so its triples are in the graph the baseline answers from. The
trace's `graphs` name only the datasets the other files state, as for one
dataset published as several files of which one carries the node, and its
`files` name that file with the rest, as stating no dataset.

A benchmark's CI needs the grade, not the trace, so `grade --baseline`
grades the baseline in one run: in place of `--trace` it takes the
baseline's flags, runs it, and grades what it retrieved. `--save-trace`
also writes the trace, which says what the baseline retrieved for a
question that failed.

```bash
cqa-grader grade --benchmark wine-benchmark.ttl --baseline --graph wine.ttl \
  --allow unanswered
```

Print the JSON Schema for the trace format:

```bash
cqa-grader trace-schema
```

### The trace

```json
{
  "trace_format": "0.3",
  "benchmark": "https://w3id.org/wine-linkml/benchmark",
  "graphs": [{ "dataset": "worked-example", "dataset_version": "0.3.0" }],
  "system": { "name": "my-retriever", "version": "0.3.0" },
  "attempts": [
    {
      "question": "cq-03",
      "retrieved": [
        "https://w3id.org/wine-linkml/cabernet-sauvignon",
        "https://w3id.org/wine-linkml/seafood-dish"
      ],
      "cited": [],
      "asserts_absence": true
    }
  ]
}
```

`graphs` names each dataset the system ran over, with its version, the way
the benchmark names its targets: the `dataset` and `version` of each
`target_datasets` entry. Grading refuses a trace whose `graphs` are not
exactly the benchmark's targets (exit code 2): a target at another version,
a target missing, or a dataset the benchmark does not target. Anchors
written against one version of a dataset say nothing about retrieval over
another, and a question anchored in a missing dataset would fail for the
input, not the system. A pre-release counts as its release, so a graph built
on `main` as `0.2.1-dev` grades against a key pinned to `0.2.1`. `question` is the
benchmark's `cqa:id` for the question. `retrieved` and `cited` are IRIs into
the target graph, exactly as the benchmark writes its anchors.
`asserts_absence` is how a system says "none on record", which is what a
closed-world negative is graded on. `answer` (optional) is the prose answer,
unread by this tier. `sequence` (optional) lists the records the answer
gives, in the order it gives them, with no record twice. A question the
key orders is graded on it; on any other question it is only checked for
grounding (below). `sequence` is new in format 0.2, and `graphs` in 0.3,
where formats 0.1 and 0.2 name their one graph as `graph`. The grader still
reads a 0.1 or 0.2 trace, and refuses a 0.1 trace that carries a `sequence`.

`files` (optional, format 0.3) names the files the system loaded its graph
from, in the order it loaded them:

```json
"files": [
  {
    "name": "wine.ttl",
    "sha256": "446a0b7ff41db589e3ddce3e5c824f78302b30c7fbd6745c80b76733e00ba73f",
    "graphs": [{ "dataset": "worked-example", "dataset_version": "0.3.0" }]
  }
]
```

Each entry gives the file's `name` (without its directory), the `sha256` of
its bytes as 64 lowercase hex digits, and in `graphs` the datasets the file
states it holds, left out for a file that states none. The baseline always
writes `files`. A trace from another system may leave it out, and the
report then says its files are not recorded. A file that states a dataset
the trace's `graphs` do not name is refused (exit code 2), since the trace
would then be over more than `graphs` says. Grading copies `files` into the
report and does not open the files, so the digests are the system's record
of what it loaded, not something the grader has checked. Two files with one
name are told apart by their digests.

The schema is in
[schemas/trace.schema.json](schemas/trace.schema.json).

### The checks

Each check is named for what it claims, so one that passes states a fact
about the attempt. A question gets the checks its key calls for, and all
of them must pass.

Two terms carry most of the table. A record is *grounded* when the
attempt retrieved it. A trace is the system's own account of what it did,
so a record it cites or lists in its `sequence` without having retrieved
it was made up, whatever the key says. The `-grounded` checks catch that
without reading the key. A question's *order* is the key's: cqa's
`ordered_by` names a slot, and the key's expected values at that slot rank
the question's records, ascending, with equal values tied. The attempt's
`sequence` is its answer to that order, and `order-matched` compares the
two.

| Check | Runs | Passes when |
|---|---|---|
| `question-attempted` | always | the trace holds an attempt at the question |
| `anchors-reached` | on an attempt | `retrieved` ⊇ `expected_anchors` |
| `citations-grounded` | on an attempt | `cited` ⊆ `retrieved` |
| `sequence-grounded` | on an attempt that gives a `sequence` | `sequence` ⊆ `retrieved` |
| `absence-warranted` | on an attempt | the attempt `asserts_absence` only if the question is a `closed_world_negative` |
| `citations-made` | where the key expects citations or the question names `attribution` | `cited` ⊇ `expected_citations`, and for an `attribution`, `cited` is not empty |
| `absence-asserted` | on a `closed_world_negative` | the attempt `asserts_absence` (its `unconnected_anchors` are among its expected anchors, so `anchors-reached` covers reaching them) |
| `budget-kept` | where the benchmark sets a `retrieval_budget` | the attempt retrieved no more records than the budget |
| `precision-met` | where the benchmark sets a `citation_precision_floor`, on an attempt that cites something | the share of `cited` that is among `expected_anchors` (its citation precision) is at least the floor |
| `order-matched` | on a question the key orders | `sequence` holds every record the key ranks, in ascending order of its value at `ordered_by` (tied records in any order, other records anywhere) |

A `lookup`, `comparison`, or `synthesis` adds no check of its own. A key
can give expected values for one, but this tier does not compare them with
the answer.

Each question ends in one of five outcomes, and the summary counts them.
`passed`: every check did. `unanswered`: every check that failed did so by
silence, which is a closed-world negative whose unconnected anchors were
all reached with no absence asserted, or an ordered question answered with
no `sequence`; the system had the records in hand and said nothing. An
empty `sequence` is not silence: it leaves the ranked records out, so the
order fails. `over-limit`: the worst failure was a limit the benchmark
sets, its budget or its citation precision floor, so the evidence was
there but past what the benchmark allows;
silence beside it is still over the limit, though passing the grade then
takes both allowed. `wrong`: a check failed any
other way, whatever else failed beside it. In this tier the
answer is the evidence, so a false "none on record", an anchor not
reached, a citation retrieval never reached, or an attribution without its
citations is a wrong answer whatever the prose says. `unattempted`: the
trace holds no attempt. The text report shows the outcome in its verdict
column, and the JSON report carries it per question, with whether the
grade `rejected` the question, along with the outcomes the grade
`allowed`. Each failed check in the JSON report
says how it failed, `silence`, `over-limit` or `wrong` from least to
worst, and a question's outcome is its worst failure. The text report
marks a failed check the grade allows as `(allowed)`, so under a verdict
in capitals the lines left unmarked are why the question was rejected.

Recall and precision over `expected_anchors` are reported for every
attempt. Recall of one is what `anchors-reached` requires. Precision
over what was retrieved is never required; it is where a real retriever
separates itself from the baseline. A benchmark can set a floor on
precision over what was cited (`precision-met`).

The report ends with the mean of each over the benchmark's questions, and
the JSON report gives them as `means`, so two runs of one retriever can be
compared by one pair of numbers. Every question counts once, and one the
trace did not attempt counts as zero in both. The means never decide the
grade.

A benchmark here is a test suite, not a leaderboard. Wine's has seven
questions, so a pass says the system reached and cited what the key
asks for on each of them; it is too few to rank two systems that both
pass. A benchmark with no `retrieval_budget` charges nothing for
retrieving far more than an answer needs, which is how the baseline
passes wine's questions with precision as low as 0.02. One that sets a
budget makes that cost count: every attempt is held to it, and an attempt
over it ends `over-limit`. A `citation_precision_floor` does the same for
citing: the baseline cites everything it retrieves, so its citation
precision is its retrieval precision, and a floor above that leaves it
`over-limit` on every question it cites for. The precision column in the
report is over what was retrieved, not what was cited.

### The baseline

The baseline links words in the question to records by `rdfs:label`,
expands each entry point by one hop of SPARQL lookup (both directions,
named individuals only), and cites everything it retrieved. It reaches
every anchor in wine's benchmark with precision between 0.02 and 0.18,
which is the point: every record an answer needs can be found by lookup
alone, and a retriever that cannot beat those numbers has not added
anything.

panschema writes a record's `rdfs:label` only where the schema maps a
slot to it, so a schema whose benchmark is graded with the baseline maps
its naming slot (`name: {slot_uri: rdfs:label}`, with `rdfs` among its
prefixes). A graph file whose records carry no label is refused with exit
code 2, since the baseline could link no question to them.

`--hops` sets how many rounds of one-hop lookup it makes. Raising it
reaches anchors further out, and retrieves more of the graph to do it, so
on a benchmark with a `retrieval_budget` the extra rounds show up as
`over-limit` rather than as a pass. A benchmark's CI that runs the
baseline to show its anchors can be reached keeps the default and allows
what it must: `--allow unanswered` for its negatives and ordered questions,
and `--allow over-limit` if the benchmark sets a limit the baseline goes past: a
budget its reach exceeds, or a citation precision floor above its
precision, since it cites everything it retrieves and its citation
precision is the precision in its report.

It never says "none on record", so it leaves every closed-world negative
unanswered (wine's cq-03, as above), which `--allow unanswered` lets
through. It gives no order either, so an ordered question (wine's cq-08)
is left unanswered the same way. A negative's claim is about particular
records, and which records is written in the key, not the question. "Is Bordeaux a
red or white wine?" links Bordeaux and white, nothing joins them, and the
answer is still on record; "What is the best choice of wine for grilled
meat?" names one record and the class Wine, no wine references the
grilled meat, and that answer is on record too, in a pairing
recommendation. A rule that read the claim from the question's words
would say "none on record" for both. Whether a benchmark's negatives hold
is shown against the graph by panschema's `verify --strict`; the baseline
shows their anchors can be reached.

It never reads the key, or the benchmark's target. A test blanks every
anchor along with the benchmark's target schema, dataset, and their
versions, and checks the trace does not change. The trace names the graph
the baseline was given, never the one the benchmark targets.

## Library

```rust
use cqa_grader::{Allowed, Benchmark, Trace, grade};

let benchmark = Benchmark::from_path("wine-benchmark.ttl")?;
let trace = Trace::from_path("trace.json")?;
let report = grade(&benchmark, &trace, Allowed::default())?;
assert!(report.passed, "{}", report.to_text());
# Ok::<(), cqa_grader::Error>(())
```

`Benchmark::from_yaml("cqa.yaml", "wine-benchmark.yaml")` reads the same
benchmark from its LinkML source instead: the YAML the Turtle is generated
from, read against cqa's schema through panschema's model, with each short
anchor expanded as the Turtle has it.

## Development

See [AGENTS.md](AGENTS.md) for the commands.

### Prerequisites

- Rust toolchain (MSRV 1.88)
- [prek](https://github.com/j178/prek) for the pre-commit hooks: `cargo install prek && prek install`

### Test graphs

The test graphs in `tests/fixtures/` are committed, so `cargo nextest run`
works in a fresh clone. They are generated, not written by hand: to move
them forward you need [panschema](https://github.com/padamson/panschema)
and sibling checkouts of
[ontology-authoring-template](https://github.com/padamson/ontology-authoring-template)
and [cqa-schema](https://github.com/padamson/cqa-schema) next to this
repository.

```bash
./scripts/regen-fixtures.sh     # rewrites tests/fixtures/ and PROVENANCE
cargo nextest run
```

## License

MIT or Apache-2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).
