//! UI Toolkit timings on an editor-sized tree (an inspector: a scroll view of foldouts with fields, dark theme).
//! Ignored by default; run with
//! `cargo test --release -p zengine-ui --test it uitk_bench -- --ignored --nocapture`.

use std::path::PathBuf;
use std::time::Instant;

use zengine_math::Vec2;
use zengine_ui::font::FontLibrary;
use zengine_ui::uitk::*;

fn time(panel: &Panel, name: &str, iterations: u32, mut body: impl FnMut(u32)) {
    for i in 0..3 {
        body(i);
    }
    let (s0, l0) = (panel.style_passes(), panel.layout_passes());
    let t0 = Instant::now();
    for i in 0..iterations {
        body(i);
    }
    let us = t0.elapsed().as_secs_f64() * 1e6 / iterations as f64;
    let n = iterations as f32;
    let (sp, lp) = ((panel.style_passes() - s0) as f32 / n, (panel.layout_passes() - l0) as f32 / n);
    println!("  {name:<40} {us:>10.1} us/iter  ({sp:.1} style, {lp:.1} layout passes)");
}

fn build(panel: &Panel, sections: usize) -> (Handle<ScrollView>, Vec<Element>, Vec<Element>) {
    let sv = panel.root().add(ScrollView::new(ScrollMode::Vertical));
    sv.el().set_style("flex-grow", "1");
    let (mut labels, mut fields) = (Vec::new(), Vec::new());
    for i in 0..sections {
        let f = sv.add(Foldout::new(&format!("Component {i}")));
        fields.push(f.add(Toggle::new("Enabled")).el());
        fields.push(f.add(FloatField::new(false, "Mass")).el());
        fields.push(f.add(TextField::new("Name")).el());
        fields.push(f.add(VectorField::new(3)).el());
        fields.push(f.add(Slider::new("Weight", 0.0, 1.0)).el());
        fields.push(f.add(DropdownField::new("Mode", vec!["A".into(), "B".into()], 0)).el());
        fields.push(f.add(ColorField::new("Tint")).el());
        labels.push(f.add(Label::new(&format!("Info line {i}"))).el());
        let row = f.add(VisualElement::new());
        row.el().set_style("flex-direction", "row");
        fields.extend((0..3).map(|b| row.add(Button::new(&format!("Action {b}"))).el()));
    }
    (sv, labels, fields)
}

#[test]
#[ignore]
fn uitk_bench() {
    let font = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts/Roboto-Medium.ttf");
    FontLibrary::get().set_default_font(font);
    let panel = Panel::new(true);
    panel.add_theme_sheet(default_theme("dark"));
    panel.set_size(420.0, 900.0);
    let mut dl = DrawList::default();

    let t0 = Instant::now();
    let (sv, labels, fields) = build(&panel, 60);
    let built = t0.elapsed();
    panel.update(0.0);
    let updated = t0.elapsed();
    panel.paint(&mut dl);
    let painted = t0.elapsed();
    println!(
        "UI Toolkit: {} elements; build {:.2} ms, first update {:.2} ms, first paint {:.2} ms ({} commands)",
        element_count(panel.root()),
        built.as_secs_f64() * 1e3,
        (updated - built).as_secs_f64() * 1e3,
        (painted - updated).as_secs_f64() * 1e3,
        dl.commands.len()
    );

    time(&panel, "update (nothing changed)", 200, |_| panel.update(1.0 / 60.0));
    time(&panel, "full layout (request_layout + update)", 20, |_| {
        panel.request_layout();
        panel.update(1.0 / 60.0);
    });
    time(&panel, "full restyle + layout (mark_all_dirty)", 20, |_| {
        panel.mark_all_dirty();
        panel.update(1.0 / 60.0);
    });
    time(&panel, "paint (nothing changed)", 100, |_| panel.paint(&mut dl));
    time(&panel, "hover + update + paint", 100, |i| {
        let f = fields[(i as usize * 7) % fields.len()];
        let b = f.world_bound();
        panel.pointer_move(Vec2::new(b.x + 5.0, b.y + b.h * 0.5), 0);
        panel.update(1.0 / 60.0);
        panel.paint(&mut dl);
    });
    time(&panel, "set_text + update + paint", 100, |i| {
        labels[i as usize % labels.len()].set_text(&format!("Info {i}"));
        panel.update(1.0 / 60.0);
        panel.paint(&mut dl);
    });
    for l in &labels {
        l.set_style("align-self", "flex-start");
    }
    panel.update(0.0);
    time(&panel, "set_text (new width) + update + paint", 100, |i| {
        labels[i as usize % labels.len()].set_text(&"i".repeat(4 + i as usize % 23));
        panel.update(1.0 / 60.0);
        panel.paint(&mut dl);
    });
    panel.paint(&mut dl);
    time(&panel, "to UI draw data (linear)", 100, |_| {
        std::hint::black_box(dl.to_ui_draw_data(420, 900, true));
    });
    time(&panel, "toggle class on a foldout + update", 100, |i| {
        let f = sv.content_container().child_at(i as usize % 60);
        f.toggle_class("bench-marked");
        panel.update(1.0 / 60.0);
    });
    time(&panel, "scroll + update + paint", 100, |i| {
        let d = if (i / 20) % 2 == 0 { 40.0 } else { -40.0 };
        panel.wheel(Vec2::new(200.0, 400.0), Vec2::new(0.0, d), 0);
        panel.update(1.0 / 60.0);
        panel.paint(&mut dl);
    });
    time(&panel, "resize + update + paint", 50, |i| {
        panel.set_size(400.0 + (i % 2) as f32 * 40.0, 900.0);
        panel.update(1.0 / 60.0);
        panel.paint(&mut dl);
    });
    time(&panel, "rebuild (clear + build + update)", 10, |_| {
        panel.root().clear();
        build(&panel, 60);
        panel.update(1.0 / 60.0);
    });
}
