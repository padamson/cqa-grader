# cqa-grader-site

The landing page for `cqa-grader`, served at
[padamson.github.io/cqa-grader](https://padamson.github.io/cqa-grader/). A
Leptos CSR app (client-side, compiled to WebAssembly) built with
[Trunk](https://trunkrs.dev), styled with Tailwind CSS v4 in the brand's
board palette, and deployed to GitHub Pages as versioned snapshots
(`/cqa-grader/dev/` from main, `/cqa-grader/vX.Y.Z/` per release). The
version switcher is [pyle](https://github.com/padamson/pyle)'s, taken from
git at a pinned commit, and `.github/workflows/pages.yml` puts each
snapshot in place with pyle's deploy action, at that commit.

This crate has its own `[workspace]`, so the root crate's cargo commands
and supply chain are unaffected. Run cargo commands here with
`--manifest-path`; it carries its own `Cargo.lock`.

## Prerequisites

```bash
rustup target add wasm32-unknown-unknown
cargo install trunk
```

Rust 1.95 or later, pyle's MSRV, which is above the published crate's.

Tailwind is handled by Trunk, which downloads the pinned v4 standalone
binary (see `Trunk.toml`), so there is no Node dependency.

## Preview locally

```bash
crates/site/preview.sh
```

`preview.sh` writes the architecture section with `asbuilt docs` (after
`asbuilt check`, so a stale model stops it), builds the site, and `trunk
serve`s it with hot reload at `http://127.0.0.1:8080`. It needs asbuilt
at the release `asbuilt.toml` pins, Node and Graphviz. Plain `trunk serve
--open` from this directory works too, without the architecture pages.

## The gallery

```bash
cd crates/site
cargo theoria serve
```

A [theoria](https://github.com/padamson/theoria) gallery of pyle's
components under the site's theme and prefix, in Cabin from `brand/`, at
`http://localhost:8081`, rebuilt on every source edit: the way to look at
a change to `theme::THEME`, or at a pyle bump, before it reaches the page.
`cargo theoria` builds the CLI from `tools/gallery`, at the theoria commit
`Cargo.lock` holds, so it always matches the stories; `cargo theoria
build` writes the gallery without serving it, as CI does.

## Build

```bash
cd crates/site
SITE_VERSION=dev trunk build --release        # dist/, public_url = "/"
```

## Format, lint and test

```bash
cargo fmt --manifest-path crates/site/Cargo.toml --all -- --check
cargo clippy --manifest-path crates/site/Cargo.toml --target wasm32-unknown-unknown --all-targets --all-features -- -D warnings
cargo nextest run --manifest-path crates/site/Cargo.toml
```

The tests run on the host. They hold `public/roadmap.json` to its types
and every done item's criteria to tests that exist, and hold the `Theme`
pyle draws with to the palette and the layer order in `input.css`. The
switcher's own tests, and the contract between `versions.json` and the
switcher that reads it, are pyle's.

## Layout

```
index.html              Trunk entry: HTML shell, meta/OG tags, copied files
Trunk.toml              build config; pins Tailwind v4; public_url = "/"
theoria.toml            the gallery: the crate and its all_stories
tools/gallery/          the theoria CLI, for `cargo theoria` (.cargo/config.toml)
input.css               Tailwind v4 entry, the board palette as @theme colors
build.rs                highlights snippets/ with syntect at build time; SITE_VERSION
snippets/               code samples, one file per language
public/roadmap.json     the roadmap; main's copy is the one every version fetches
public/receipts/        written by the dogfood test (ignored, .gitkeep tracked)
public/architecture/    written by `asbuilt docs` (ignored, .gitkeep tracked)
architecture.css        the architecture pages' palette, linked from the tree
src/main.rs             mounts the page; everything else is the library (src/lib.rs)
src/lib.rs              App, and all_stories for the gallery (the `stories` feature)
src/version.rs          SITE_VERSION, is_dev(), SITE_PREFIX, the dev notice, and fetch_json
src/theme.rs            the board palette as pyle's Theme, for the version switcher
src/roadmap.rs          the roadmap's types and the tests that hold the file to them
src/app.rs              composes the page sections
src/components/         Hero, Install, HowItWorks, Example, Features, DogfoodBanner,
                        Roadmap (with each item's criteria as a popover),
                        CodeBlock, CodeTabs, FeatureCard, Footer, icons
src/links.rs            every URL the page links to
```

## Notes

- The brand comes from `../../brand/`: `input.css` imports
  `wordmark.css`, `index.html` copies the fonts beside the stylesheet,
  and `icons::MARK` includes `mark.path`.
- The version switcher (pyle's `VersionSwitcher`, under `PyleStyles`
  with `theme::THEME`) and the fetches of `versions.json` and main's
  roadmap use the deployed `/cqa-grader/` paths, so under `preview.sh`
  the switcher's links 404 and a release build falls back to its own
  roadmap. Everything else works at the root.
- `SITE_PREFIX` in `src/version.rs` is the one runtime copy of the
  `/cqa-grader` path, which the switcher takes as a pyle `Prefix`; every other asset path is relative, which is what
  lets the same build serve at the root locally and under a snapshot
  path when deployed.
