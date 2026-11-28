//! The site's look as pyle takes it: the board palette from `brand/`, for
//! the components pyle draws. Tailwind's copy of the same palette is the
//! `@theme` block in `input.css`.

use pyle::{Palette, Theme};

/// The `Theme` the site hands to `PyleStyles`.
pub const THEME: Theme = Theme {
    palette: Palette {
        page: "#1b2a24",
        surface: "color-mix(in srgb, #243832 80%, transparent)",
        surface_strong: "#1b2a24",
        border: "#3a554c",
        text: "#f3f1e8",
        text_muted: "color-mix(in srgb, #f3f1e8 70%, transparent)",
        accent: "#f2d16b",
        accent_hover: "#f3f1e8",
    },
    // The board is the site's only look.
    dark: None,
    radius: "0.25rem",
    font: r#""Cabin", ui-sans-serif, system-ui, sans-serif"#,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const INPUT_CSS: &str = include_str!("../input.css");

    /// Each `--<name>: <value>;` declaration in `input.css`'s `@theme` block.
    fn tailwind_theme() -> BTreeMap<&'static str, &'static str> {
        let start = INPUT_CSS
            .find("@theme {")
            .expect("input.css has an @theme block");
        let block = &INPUT_CSS[start..];
        let block = &block[..block.find('}').expect("the @theme block closes")];
        block
            .lines()
            .filter_map(|line| line.trim().strip_prefix("--"))
            .filter_map(|decl| decl.trim_end_matches(';').split_once(':'))
            .map(|(name, value)| (name.trim(), value.trim()))
            .collect()
    }

    /// Every `#rrggbb` in `css`, a `color-mix` included.
    fn hex_colors(css: &str) -> Vec<&str> {
        css.match_indices('#')
            .filter_map(|(at, _)| css.get(at..at + 7))
            .collect()
    }

    #[test]
    fn a_color_mix_is_read_as_the_colors_it_mixes() {
        assert_eq!(
            hex_colors("color-mix(in srgb, #243832 80%, #f3f1e8)"),
            ["#243832", "#f3f1e8"]
        );
    }

    // Each part of the bar takes the board color Tailwind gives the same
    // part of the page, so a color typed into one copy of the palette and
    // not the other, or given to the wrong part, draws the bar off the board.
    #[test]
    fn each_color_the_theme_draws_with_is_the_board_s_for_its_part() {
        let tailwind = tailwind_theme();
        // Destructured, so a color pyle adds to `Palette` fails to compile
        // here until it is given a row.
        let Palette {
            page,
            surface,
            surface_strong,
            border,
            text,
            text_muted,
            accent,
            accent_hover,
        } = THEME.palette;
        let wrong: Vec<(&str, Vec<&str>, Option<&str>)> = [
            (page, "color-board-900"),
            (surface, "color-board-800"),
            (surface_strong, "color-board-900"),
            (border, "color-board-600"),
            (text, "color-chalk-50"),
            (text_muted, "color-chalk-50"),
            (accent, "color-chalk-yellow"),
            (accent_hover, "color-chalk-50"),
        ]
        .into_iter()
        .map(|(value, name)| (name, hex_colors(value), tailwind.get(name).copied()))
        .filter(|(_, colors, board)| *colors != Vec::from_iter(*board))
        .collect();
        assert_eq!(wrong, Vec::new(), "{tailwind:?}");
    }

    #[test]
    fn the_theme_s_font_is_tailwind_s() {
        assert_eq!(tailwind_theme().get("font-sans"), Some(&THEME.font));
    }

    /// The layers named by the first `@layer` statement in `css`, and where
    /// it starts. A line in a comment starts with `/*` or is indented.
    fn layer_order(css: &str) -> Option<(usize, Vec<&str>)> {
        let line = css
            .lines()
            .find(|line| line.starts_with("@layer ") && line.ends_with(';'))?;
        let at = css.find(line)?;
        let names = line["@layer ".len()..line.len() - 1]
            .split(',')
            .map(str::trim)
            .collect();
        Some((at, names))
    }

    #[test]
    fn a_layer_statement_is_read_as_its_names_in_order() {
        assert_eq!(
            layer_order("/* @layer a; */\n@layer base, pyle,  utilities;\n"),
            Some((16, vec!["base", "pyle", "utilities"]))
        );
    }

    // pyle's rules sit in `@layer pyle`. Unranked, that layer is declared
    // when PyleStyles mounts, after Tailwind's, and outranks the utilities.
    #[test]
    fn pyle_s_layer_ranks_between_tailwind_s_reset_and_utilities_before_tailwind_loads() {
        let (at, names) = layer_order(INPUT_CSS).expect("input.css orders its layers");
        let rank = |name| names.iter().position(|n| *n == name);
        let import = INPUT_CSS.find(r#"@import "tailwindcss";"#);
        assert!(
            Some(at) < import
                && rank("base").is_some()
                && rank("base") < rank("pyle")
                && rank("pyle") < rank("utilities"),
            "{names:?} at {at}, the import at {import:?}"
        );
    }
}
