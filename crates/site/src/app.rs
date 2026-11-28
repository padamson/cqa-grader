use leptos::prelude::*;
use pyle::{PyleStyles, VersionSwitcher};

use crate::components::{
    DogfoodBanner, Example, Features, Footer, Hero, HowItWorks, Install, Roadmap, ThreeUses,
};
use crate::theme::THEME;
use crate::version::{DEV_NOTICE, current, prefix};

/// Root of the landing page. Each section is a component so the view code
/// carries over unchanged if the build ever moves from CSR/Trunk to SSR.
#[component]
pub fn App() -> impl IntoView {
    view! {
        <PyleStyles theme=THEME/>
        <div class="min-h-screen text-chalk-50 antialiased">
            <VersionSwitcher current=current() prefix=prefix() dev_notice=DEV_NOTICE/>
            <Hero/>
            <ThreeUses/>
            <Install/>
            <HowItWorks/>
            <Example/>
            <Features/>
            <DogfoodBanner/>
            <Roadmap/>
            <Footer/>
        </div>
    }
}
