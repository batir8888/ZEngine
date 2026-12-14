//! Offline recipe previewer for tools/modeling/patterns.py. Only write the
//! scratch directory provided by the caller. Never overwrite the source.
use serde_json::{Value, json};
use std::io::{self, BufRead};
use std::path::Path;
use zengine_model::{
    recipe::{Recipe, execute_recipe},
    render_sheet::{SheetMode, SheetOpts, ViewSpec, render_document_sheet},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn preview(folder: &Path, line: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(line)?;
    let recipe: Recipe = serde_json::from_value(request["recipe"].clone())?;
    let (doc, _) = execute_recipe(&recipe)?;
    let views = vec![ViewSpec::Named(request["view"].as_str().unwrap_or("front").into())];
    let opts = SheetOpts {
        views,
        mode: SheetMode::Color,
        tile_size: request["size"].as_u64().unwrap_or(400).clamp(128, 1024) as u32,
        wireframe: request["wire"].as_bool().unwrap_or(false),
        ..Default::default()
    };
    render_document_sheet(&doc, &opts, &folder.join("preview.png"))?;
    if request["save"].as_bool().unwrap_or(false) {
        doc.save_file(&folder.join("pattern.zmodel"))?;
    }
    let faces = doc.parts.iter().filter(|p| p.visible).map(|p| p.mesh.face_count()).sum::<usize>();
    Ok(json!({"faces":faces,"parts":doc.parts.len()}))
}
fn main() -> Result<()> {
    let out = std::env::args_os().nth(1).ok_or("missing scratch directory")?;
    for line in io::stdin().lock().lines() {
        let result = preview(Path::new(&out), &line?).unwrap_or_else(|e| json!({"error":e.to_string()}));
        println!("{result}");
    }
    Ok(())
}
