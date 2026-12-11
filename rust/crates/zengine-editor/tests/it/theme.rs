//! The editor's look (`theme`): the variables of the editor's style sheets, their values on panels, and switching
//! themes.

use std::path::Path;
use std::rc::Rc;

use zengine_editor::theme::{self, Look};
use zengine_editor::{gui, host};
use zengine_ui::uitk::{self, Length, Panel, VisualElement};

/// (name, file) of every `var(--name)` and `color("name")` (code that paints) in the sources under `dir`.
fn names_used(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            names_used(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let text = std::fs::read_to_string(&p).unwrap();
            for pat in ["var(--", "theme::color(\"", "theme_color(\""] {
                for (i, _) in text.match_indices(pat) {
                    let name =
                        text[i + pat.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
                    out.push((name, p.file_name().unwrap().to_string_lossy().into_owned()));
                }
            }
        }
    }
}

/// The variables a look declares (`--name: value;`).
fn declared(look: &Look) -> Vec<String> {
    look.variables()
        .split(';')
        .filter_map(|d| d.trim().strip_prefix("--")?.split(':').next())
        .map(String::from)
        .collect()
}

#[test]
fn every_variable_of_the_editor_styles_is_declared_by_the_look() {
    let mut used = Vec::new();
    let crates_dir = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for name in [
        "zengine-editor",
        "zengine-editor-ui",
        "zengine-editor-core",
        "zengine-editor-graphs",
        "zengine-editor-tools",
        "zengine-editor-scripting",
    ] {
        names_used(&crates_dir.join(name).join("src"), &mut used);
    }
    assert!(used.len() > 300, "the scan found {} uses", used.len());
    let names = declared(&Look::new(0));
    let missing: Vec<_> = used.iter().filter(|(n, _)| !names.contains(n)).collect();
    assert!(missing.is_empty(), "variables the look does not declare: {missing:?}");
}

#[test]
fn themes_have_every_token_and_print_as_uss() {
    let original = Look::new(0);
    assert_eq!(theme::uss_color(original.color("accent")), "#4C8BF5");
    assert_eq!(theme::uss_color(gui::rgba(255, 255, 255, 15)), "rgba(255, 255, 255, 0.059)");
    assert!(original.variables().starts_with("--bg-app: #0F1115; "));
    assert!(original.variables().contains("--window: #1D2026; "), "aliases follow their tokens");
    assert!(original.variables().contains("--radius: 4px; --radius-tab: 5px; "));
    assert!(original.variables().contains("--row-height: 22px; --spacing: 2px; "), "density defaults");
    assert_eq!(theme::row_height(), 22.0);
    // Light surfaces under dark text, and the reverse in the dark themes.
    let luma = |c: gui::Col32| (c & 0xFF) + ((c >> 8) & 0xFF) + ((c >> 16) & 0xFF);
    for t in 0..theme::THEMES.len() {
        let l = Look::new(t);
        assert_eq!(l.colors.len(), theme::TOKENS.len());
        assert_eq!(luma(l.color("bg-panel")) > luma(l.color("text")), t == 2, "{}", theme::THEMES[t]);
    }
    // Colours of the preferences file.
    assert_eq!(theme::parse_color("#3A79BB"), Some(gui::rgb(0x3A, 0x79, 0xBB)));
    assert_eq!(theme::parse_color(&theme::hex_color(gui::rgba(0, 0, 0, 13))), Some(gui::rgba(0, 0, 0, 13)));
    assert_eq!(theme::parse_color("3A79BB"), None);
    assert_eq!(theme::parse_color("#3A79BX"), None);
}

/// (background, colour, top-left and bottom-left corner radii) of an element styled by `style` on a panel.
fn resolve(editor: bool, style: &str) -> (gui::Col32, gui::Col32, f32, f32) {
    let panel = Panel::new(editor);
    panel.set_size(200.0, 100.0);
    panel.add_theme_sheet(uitk::default_theme("dark"));
    if editor {
        panel.add_theme_sheet(host::editor_sheet());
    }
    let e = panel.root().add(VisualElement::new());
    e.set_inline_style(style);
    panel.update(0.0);
    let s = e.style();
    (gui::from_color(s.background), gui::from_color(s.color), s.radius[0].v, s.radius[3].v)
}

#[test]
fn editor_panels_resolve_the_look_and_games_keep_the_stock_theme() {
    let style = "background-color: var(--window); color: var(--accent, #FF0000); \
                 border-radius: var(--radius-tab) var(--radius-tab) 0 0";
    // The dark theme's variables follow the look on editor panels, and the look's own are declared there.
    let original = Look::new(0);
    assert_eq!(resolve(true, style), (original.color("bg-panel"), original.color("accent"), 5.0, 0.0));
    // A game's panel (the same dark theme, no editor sheet) keeps the stock colours.
    assert_eq!(resolve(false, style).0, gui::rgb(0x38, 0x38, 0x38));
    assert_eq!(resolve(false, style).1, gui::rgb(0xFF, 0, 0));
}

#[test]
fn a_new_look_makes_a_new_editor_sheet() {
    let before = host::editor_sheet();
    assert!(Rc::ptr_eq(&before, &host::editor_sheet()), "the sheet is kept while the look is");
    let mut light = Look::new(2);
    light.colors[theme::token_index("accent").unwrap()] = gui::rgb(0x11, 0x22, 0x33);
    light.shape.tab_radius = 0.0;
    light.shape.control_height = 24.0;
    theme::set(light.clone());
    assert_eq!(theme::color("accent"), gui::rgb(0x11, 0x22, 0x33));
    let after = host::editor_sheet();
    assert!(!Rc::ptr_eq(&before, &after));
    let style = "background-color: var(--window); color: var(--accent); border-radius: var(--radius-tab)";
    assert_eq!(resolve(true, style), (light.color("bg-panel"), gui::rgb(0x11, 0x22, 0x33), 0.0, 0.0));
    // Field height: buttons and fields grow with it.
    let panel = Panel::new(true);
    panel.set_size(200.0, 100.0);
    panel.add_theme_sheet(uitk::default_theme("dark"));
    panel.add_theme_sheet(after);
    let b = panel.root().add(uitk::Button::new("B"));
    panel.update(0.0);
    assert_eq!(b.el().style().min_height, Length::px(24.0));
    // The same look again keeps the sheet.
    theme::set(light);
    assert!(Rc::ptr_eq(&host::editor_sheet(), &host::editor_sheet()));
    theme::set(Look::new(0));
}
