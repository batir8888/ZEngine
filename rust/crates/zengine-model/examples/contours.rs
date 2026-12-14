//! Small line-oriented adapter for tools/modeling/contours.py. The model stays
//! in-process across pointer events. Only explicit saves write a .zmodel.
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::Path;
use zengine_model::{
    ModelDocument, PartRole,
    contour::{Pointer, Session, Targets},
    render_sheet::SheetOpts,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Request {
    Pick { part: String, view: usize, at: [f32; 2] },
    Fit { targets: Targets },
    Begin { pointer: Pointer },
    Drag { to: [f32; 2] },
    Finish { commit: bool },
    Undo,
    Redo,
    Save { path: String },
    Draw,
}

#[derive(Deserialize)]
struct Message {
    #[serde(flatten)]
    request: Request,
    opacity: f32,
    wire: bool,
}

fn handle(session: &mut Session, dir: &Path, line: &str) -> Result<Value> {
    let msg: Message = serde_json::from_str(line)?;
    let mut reply = json!({});
    match msg.request {
        Request::Pick { part, view, at } => return Ok(json!(session.pick(&part, view, at)?)),
        Request::Fit { targets } => reply["changed"] = json!(session.fit(targets)?),
        Request::Begin { pointer } => reply["anchor"] = json!(session.begin(pointer)?),
        Request::Drag { to } => session.drag(to)?,
        Request::Finish { commit } => session.finish(commit),
        Request::Undo => reply["changed"] = json!(session.undo()),
        Request::Redo => reply["changed"] = json!(session.redo()),
        Request::Save { path } => {
            session.finish(false);
            if !path.to_ascii_lowercase().ends_with(".zmodel") {
                return Err("select a .zmodel destination".into());
            }
            let text = session.document().to_json_string()?;
            let mut file = std::fs::File::create_new(&path)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            reply["saved"] = json!(path);
        }
        Request::Draw => {}
    }
    // Tk reads binary PPM directly. No PNG compression on a high-frequency path.
    for (i, tile) in session.tiles(msg.opacity, msg.wire)?.iter().enumerate() {
        let mut file = std::fs::File::create(dir.join(format!("tile{i}.ppm")))?;
        writeln!(file, "P6\n{} {}\n255", tile.width(), tile.height())?;
        file.write_all(tile.as_raw())?;
    }
    Ok(reply)
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("expected model, temporary directory and options file")?;
    let dir = args.next().ok_or("missing output directory")?;
    let opts: SheetOpts = serde_json::from_slice(&std::fs::read(args.next().ok_or("missing options")?)?)?;
    let doc = ModelDocument::load_file(Path::new(&path))?;
    let parts = doc
        .parts
        .iter()
        .filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly))
        .map(|p| p.name.clone())
        .collect::<Vec<_>>();
    let mut session = Session::new(doc, opts)?;
    println!("{}", json!({"parts":parts}));
    for line in io::stdin().lock().lines() {
        let result = handle(&mut session, Path::new(&dir), &line?).unwrap_or_else(|e| json!({"error":e.to_string()}));
        println!("{result}");
    }
    Ok(())
}
