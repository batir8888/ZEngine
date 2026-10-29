//! The editor palette (`theme`): the variables of the editor's style sheets and their values on panels.

use std::path::Path;

use zengine_editor::{gui, host, theme};
use zengine_ui::uitk::{self, Panel, VisualElement};

/// (variable, file) of every `var(--name)` in the sources under `dir`.
fn variables_used(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            variables_used(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let text = std::fs::read_to_string(&p).unwrap();
            for (i, _) in text.match_indices("var(--") {
                let name = text[i + 6..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
                out.push((name, p.file_name().unwrap().to_string_lossy().into_owned()));
            }
        }
    }
}

#[test]
fn every_variable_of_the_editor_styles_is_a_palette_token() {
    let mut used = Vec::new();
    variables_used(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut used);
    assert!(used.len() > 300, "the scan found {} uses", used.len());
    let missing: Vec<_> = used.iter().filter(|(n, _)| !theme::TOKENS.iter().any(|(t, _)| t == n)).collect();
    assert!(missing.is_empty(), "variables the palette does not declare: {missing:?}");
}

#[test]
fn palette_colours_print_as_uss() {
    assert_eq!(theme::uss_color(theme::ACCENT), "#4C8BF5");
    assert_eq!(theme::uss_color(gui::rgba(255, 255, 255, 15)), "rgba(255, 255, 255, 0.059)");
    assert!(theme::variables().starts_with("--bg-app: #0F1115; "));
}

#[test]
fn editor_panels_resolve_the_palette_and_games_keep_the_stock_theme() {
    let resolve = |editor: bool| {
        let panel = Panel::new(editor);
        panel.set_size(200.0, 100.0);
        panel.add_theme_sheet(uitk::default_theme("dark"));
        if editor {
            panel.add_theme_sheet(host::editor_sheet());
        }
        let e = panel.root().add(VisualElement::new());
        e.set_inline_style("background-color: var(--window); color: var(--accent, #FF0000)");
        panel.update(0.0);
        (gui::from_color(e.style().background), gui::from_color(e.style().color))
    };
    // The dark theme's variables follow the palette on editor panels, and the palette's own are declared there.
    assert_eq!(resolve(true), (theme::BG_PANEL, theme::ACCENT));
    // A game's panel (the same dark theme, no editor sheet) keeps the stock colours.
    assert_eq!(resolve(false), (gui::rgb(0x38, 0x38, 0x38), gui::rgb(0xFF, 0, 0)));
}
