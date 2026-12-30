//! UI Toolkit sample window (C++ `UIToolkitWindows.cpp`): a gallery of the toolkit's controls built from UXML, with
//! a click counter, a slider driving a progress bar, a scheduled spinner, a custom-drawn chart and a virtualised list.

use std::cell::Cell;
use std::rc::Rc;

use zengine_core::log_warn;
use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{
    Button, EventType, Label, ListView, Painter, ProgressBar, Rect, SelectionType, Slider, VisualTreeAsset,
};

use zengine_editor_core::app::EditorApp;
use zengine_editor_core::host::UiHost;

const SAMPLES_UXML: &str = r#"<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <ui:Style>
        .samples { padding: 6px; }
        .section { margin: 6px 0 2px 2px; -unity-font-style: bold; color: #9CB8E0; }
        .row { flex-direction: row; flex-wrap: wrap; }
        .chip { margin: 2px; padding: 4px 10px; border-radius: 10px; background-color: #4A5568; }
        .chip:hover { background-color: #5B6B85; scale: 1.06; }
        .chip { transition: background-color 0.15s, scale 0.15s; }
        .card { margin: 4px 2px; padding: 8px; border-radius: 6px; background-color: #2F3237; border-width: 1px; border-color: #1E2024; }
        .swatch { width: 28px; height: 28px; margin: 3px; border-radius: 14px; border-width: 2px; border-color: #1E2024; }
        .spin { width: 24px; height: 24px; margin: 6px; border-width: 3px; border-color: #3A79BB; border-top-color: rgba(0, 0, 0, 0); border-radius: 12px; }
    </ui:Style>
    <ui:ScrollView name="scroll" style="flex-grow: 1;">
        <ui:VisualElement class="samples">
            <ui:Label class="section" text="Buttons and labels" />
            <ui:VisualElement class="row">
                <ui:Button name="hello" text="Click me" />
                <ui:Button text="Disabled" enabled="false" />
                <ui:Label name="counter" text="Clicked 0 times" style="-unity-text-align: middle-left;" />
            </ui:VisualElement>
            <ui:Label class="section" text="Fields" />
            <ui:TextField label="Name" value="ZEngine" />
            <ui:TextField label="Password" password="true" value="secret" />
            <ui:TextField label="Notes" multiline="true" value="Multi-line text&#10;wraps and grows." />
            <ui:IntegerField label="Count (drag label)" value="42" />
            <ui:FloatField label="Weight" value="1.5" />
            <ui:Toggle label="Enabled" value="true" />
            <ui:Slider name="slider" label="Volume" low-value="0" high-value="100" value="35" show-input-field="true" />
            <ui:SliderInt label="Quality" low-value="0" high-value="5" value="3" />
            <ui:DropdownField label="Mode" choices="Fast, Balanced, High quality" index="1" />
            <ui:RadioButtonGroup label="Align" choices="Left, Center, Right" value="1" />
            <ui:Vector3Field label="Position" value="[1, 2.5, -3]" />
            <ui:ColorField label="Tint" value="[0.9, 0.55, 0.2, 1]" />
            <ui:ProgressBar name="progress" title="Loading..." value="35" />
            <ui:Label class="section" text="Containers" />
            <ui:Foldout text="Foldout">
                <ui:Label text="Content inside a foldout." />
                <ui:HelpBox text="Info: help boxes show messages." message-type="Info" />
                <ui:HelpBox text="Warning: something needs attention." message-type="Warning" />
            </ui:Foldout>
            <ui:TabView style="height: 90px;">
                <ui:Tab label="First"><ui:Label text="The first tab." /></ui:Tab>
                <ui:Tab label="Second"><ui:Label text="The second tab." /></ui:Tab>
            </ui:TabView>
            <ui:Label class="section" text="Styles: hover transitions, rounded corners, transforms" />
            <ui:VisualElement class="row">
                <ui:Label class="chip" text="flex" />
                <ui:Label class="chip" text="USS" />
                <ui:Label class="chip" text="UXML" />
                <ui:Label class="chip" text="transitions" />
                <ui:VisualElement name="spinner" class="spin" />
            </ui:VisualElement>
            <ui:VisualElement class="row card">
                <ui:VisualElement class="swatch" style="background-color: #E05A47;" />
                <ui:VisualElement class="swatch" style="background-color: #F2B03D;" />
                <ui:VisualElement class="swatch" style="background-color: #5DBB63;" />
                <ui:VisualElement class="swatch" style="background-color: #3A79BB;" />
                <ui:VisualElement name="chart" style="flex-grow: 1; height: 40px; margin-left: 8px;" />
            </ui:VisualElement>
            <ui:Label class="section" text="List view (10 000 virtualised rows)" />
            <ui:ListView name="list" fixed-item-height="20" show-alternating-row-backgrounds="All" style="height: 140px;" />
        </ui:VisualElement>
    </ui:ScrollView>
</ui:UXML>"#;

#[derive(Default)]
pub struct State {
    /// The samples panel (C++ `uitkSamples_`), built on first draw.
    pub host: Option<UiHost>,
}

fn build_samples() -> UiHost {
    let host = UiHost::new("UI Toolkit Samples");
    let doc = VisualTreeAsset::parse(SAMPLES_UXML, "builtin:samples.uxml");
    for e in &doc.errors {
        log_warn!("samples.uxml: {e}");
    }
    let root = host.root();
    doc.clone_tree(None, root);
    if let Some(s) = root.q_name("scroll") {
        s.set_style("flex-grow", "1");
    }
    if let (Some(counter), Some(hello)) = (root.q_as::<Label>("counter", ""), root.q_as::<Button>("hello", "")) {
        let clicks = Rc::new(Cell::new(0));
        hello.set_clicked(move || {
            clicks.set(clicks.get() + 1);
            let n = clicks.get();
            counter.set_text(&format!("Clicked {n}{}", if n == 1 { " time" } else { " times" }));
        });
    }
    if let (Some(slider), Some(progress)) =
        (root.q_as::<Slider>("slider", ""), root.q_as::<ProgressBar>("progress", ""))
    {
        slider.register_callback(EventType::Change, move |e| {
            if e.target != Some(slider.el()) {
                return;
            }
            progress.set_value(slider.value());
            progress.set_title(&format!("{}%", slider.value() as i32));
        });
    }
    // Animated spinner through the scheduler and a custom-drawn chart via generateVisualContent.
    if let Some(spinner) = root.q_name("spinner") {
        let angle = Rc::new(Cell::new(0.0f32));
        spinner.schedule(
            move || {
                angle.set((angle.get() + 12.0) % 360.0);
                spinner.set_style("rotate", &format!("{:.6}deg", angle.get()));
            },
            0,
            33,
        );
    }
    if let Some(chart) = root.q_name("chart") {
        chart.set_generate_visual_content(|p: &mut Painter, r: Rect| {
            p.begin_path();
            for i in 0..=24 {
                let x = r.w * i as f32 / 24.0;
                let y = r.h * (0.5 - 0.4 * (i as f32 * 0.5).sin());
                if i == 0 {
                    p.move_to(Vec2::new(x, y));
                } else {
                    p.line_to(Vec2::new(x, y));
                }
            }
            p.stroke(Color::rgba(0.36, 0.73, 0.39, 1.0), 2.0);
        });
    }
    if let Some(list) = root.q_as::<ListView>("list", "") {
        list.set_bind_item(|e, i| e.set_text(&format!("Row {i}")));
        list.set_selection_type(SelectionType::Multiple);
        list.set_item_count(10000);
    }
    host
}

pub(crate) trait UiToolkitWindowsExt {
    fn draw_ui_toolkit_samples(&mut self);
}

impl UiToolkitWindowsExt for EditorApp {
    fn draw_ui_toolkit_samples(&mut self) {
        self.dock_window(
            "UI Toolkit Samples",
            Vec2::new(460.0, 640.0),
            |a| &mut a.show.uitk_samples,
            |app| {
                let host = app.tools.ui_toolkit_windows.host.get_or_insert_with(build_samples);
                host.draw("samples", Vec2::default());
            },
        );
    }
}

pub fn draw_ui_toolkit_samples(app: &mut EditorApp) {
    <EditorApp as UiToolkitWindowsExt>::draw_ui_toolkit_samples(app);
}
