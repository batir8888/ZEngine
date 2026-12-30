//! ZEngine editor UI layer: windowing (`gui`), docking (`dock`), UI Toolkit host (`host`), forms (`form`),
//! immediate-mode GUI (`imtk`), 2D vector canvas (`canvas_uitk`), menus (`menu`), icons (`icons`), theme (`theme`),
//! platform utilities (`platform`), custom window frame (`frame`) and undo stack (`undo`).

#![allow(clippy::type_complexity)]

pub mod canvas_uitk;
pub mod dock;
pub mod form;
pub mod frame;
pub mod gui;
pub mod host;
pub mod icons;
pub mod imtk;
pub mod menu;
pub mod platform;
mod svg;
pub mod theme;
pub mod undo;

/// JSON as `nlohmann::json::dump(indent)` writes it (`indent` spaces per level, ": " after keys; no trailing
/// newline). Floats use the shortest representation that round-trips, as nlohmann does.
pub fn json_dump(j: &zengine_core::Json, indent: usize) -> String {
    fn write(out: &mut String, j: &zengine_core::Json, indent: usize, depth: usize) {
        use zengine_core::Json;
        let pad = |out: &mut String, d: usize| out.extend(std::iter::repeat_n(' ', indent * d));
        match j {
            Json::Array(a) if !a.is_empty() => {
                out.push_str("[\n");
                for (i, v) in a.iter().enumerate() {
                    pad(out, depth + 1);
                    write(out, v, indent, depth + 1);
                    out.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
                }
                pad(out, depth);
                out.push(']');
            }
            Json::Object(o) if !o.is_empty() => {
                out.push_str("{\n");
                for (i, (k, v)) in o.iter().enumerate() {
                    pad(out, depth + 1);
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push_str(": ");
                    write(out, v, indent, depth + 1);
                    out.push_str(if i + 1 < o.len() { ",\n" } else { "\n" });
                }
                pad(out, depth);
                out.push('}');
            }
            other => out.push_str(&serde_json::to_string(other).unwrap_or_else(|_| "null".into())),
        }
    }
    let mut out = String::new();
    write(&mut out, j, indent, 0);
    out
}
