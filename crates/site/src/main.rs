fn main() {
    // Keep main thin: a future CSR->SSR switch only touches this entry and
    // the build config, never the components.
    leptos::mount::mount_to_body(cqa_grader_site::App);
}
