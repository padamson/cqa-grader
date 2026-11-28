//! The build's version identity, the one place the site's path prefix is
//! spelled, and the fetch of the files the deploy shares between versions.
//! `build.rs` injects `SITE_VERSION`; the deploy serves every snapshot
//! under `/cqa-grader/<dev|vX.Y.Z>/` (project Pages), and only what reads a
//! shared file (pyle's switcher, through `prefix()`, and the roadmap's
//! data) needs to know that: every other asset path is relative.

use pyle::{Prefix, Snapshot};

/// The snapshot identifier: `"dev"` for the main-HEAD build, or the
/// release version (e.g. `"0.1.0"`).
const SITE_VERSION: &str = env!("SITE_VERSION");

/// The path the site is served under. `"/"` would be a custom domain at
/// the apex; project Pages is `/cqa-grader`.
pub const SITE_PREFIX: &str = "/cqa-grader";

/// What the version bar says on main's build.
pub const DEV_NOTICE: &str = "Unreleased build of main: the CLI and trace format may still change.";

/// The snapshot this build is.
pub fn current() -> Snapshot {
    SITE_VERSION
        .parse()
        .expect("build.rs refuses a SITE_VERSION that is not a snapshot")
}

/// The path the site is served under, as pyle takes it.
pub fn prefix() -> Prefix {
    Prefix::new(SITE_PREFIX)
}

/// Whether this is the unreleased main-HEAD (`dev`) build.
pub fn is_dev() -> bool {
    SITE_VERSION == "dev"
}

/// A JSON file the deploy shares between versions, or `None` when it
/// cannot be fetched or read (no deploy yet, a local preview, a shape this
/// build does not know): every caller has a fallback of its own.
pub async fn fetch_json<T: serde::de::DeserializeOwned>(url: &str) -> Option<T> {
    let response = gloo_net::http::Request::get(url).send().await.ok()?;
    if !response.ok() {
        return None;
    }
    response.json::<T>().await.ok()
}
