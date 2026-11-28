//! The landing page for cqa-grader, and the stories its theoria gallery
//! shows. `main.rs` mounts [`App`]; `theoria.toml` names `all_stories`
//! (the `stories` feature).

mod app;
mod components;
mod links;
mod roadmap;
mod snippets;
mod theme;
mod version;

pub use app::App;

/// pyle's components in every state a visitor can see them in, under the
/// site's theme and served under its prefix, for the gallery
/// (`cargo theoria serve`).
#[cfg(feature = "stories")]
pub fn all_stories() -> theoria::Stories {
    pyle::stories_for(pyle::StorySite {
        prefix: version::SITE_PREFIX,
        dev_notice: version::DEV_NOTICE,
        theme: theme::THEME,
    })
}
