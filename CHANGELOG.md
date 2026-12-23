# Changelog

All notable changes to this project are documented here.
The format is based on [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

### Added

- The report gives mean recall and mean precision over the benchmark's
  questions, as its last line in text and as `means` in JSON. A question
  the trace did not attempt counts as zero in both. They never decide the
  grade. The library's `Report` requires `means`, so it does not read a
  JSON report 0.1.0 wrote.

### Changed

- A benchmark's LinkML YAML is read with `panschema-model` 0.7, which is
  stricter about lists. A key 0.1.0 read is now refused if it writes one
  bare value where a slot takes a list (`expected_anchors: r1`), or a list
  where a slot takes one value, even a list of one or none. A key that
  writes records inline where its schema has a slot refer to them is
  refused too.
- A `null` at an attempt's `retrieved`, `cited` or `asserts_absence`, or at
  a file's `graphs`, reads as the field left out. 0.1.0 refuses such a
  trace, so one it has to read leaves the field out instead.

## [0.1.0] - 2026-12-23

### Added

First release. The README has the details of each.

- `cqa-grader grade` grades a trace of what a system retrieved and cited
  against a [cqa](https://github.com/padamson/cqa-schema) 0.2 benchmark,
  and exits 0, 1, or 2 so it can gate CI. It uses no language model, and it
  does not judge an answer's prose.
- `cqa-grader baseline` writes the trace of a naive retriever, which shows
  whether a graph's records can be reached by lookup alone.
  `grade --baseline` runs and grades it in one step.
- `cqa-grader trace-schema` prints the JSON Schema of the trace format
  (0.3), the one thing a system has to write to be graded.
- The `cqa_grader` library does the same from Rust.

[Unreleased]: https://github.com/padamson/cqa-grader/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/padamson/cqa-grader/releases/tag/v0.1.0
