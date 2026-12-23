//! Names the commit a binary was built from in `--version`, for every build
//! but the release.

fn main() {
    build_commit::emit(&build_commit::Options {
        // Every input to the build: an edit to one left out neither marks the
        // version `-dirty` nor re-runs this script.
        sources: &["Cargo.toml", "Cargo.lock", "build.rs", "src", ".gitignore"],
        repo_root: ".",
        env_name: "CRATE_VERSION_WITH_BUILD",
    });
}
