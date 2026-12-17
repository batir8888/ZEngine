//! Explicit brush upgrades. Only change inherited settings, and never replace
//! a document if rebuilding the original recipe would lose direct edits.
use super::{Link, Resolver, parse, path, preview, visit};
use crate::{
    ModelDocument, ModelError, Result,
    recipe::{Recipe, RecipeStep, execute_recipe},
    render_sheet::{SheetMode, SheetOpts, ViewSpec},
    review,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

const FIELDS: [&str; 12] = [
    "alpha",
    "opacity",
    "hardness",
    "color",
    "value",
    "albedo",
    "roughness",
    "height",
    "normal",
    "occlusion",
    "metallic",
    "emissive",
];

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Overrides {
    fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stroke: Option<Value>,
}

impl Overrides {
    pub(super) fn capture(s: &Value) -> Self {
        Self {
            fields: FIELDS.iter().filter(|&&key| s.get(key).is_some()).map(|&x| x.to_owned()).collect(),
            stroke: s.get("stroke").filter(|v| !v.is_null()).cloned(),
        }
    }

    fn restore(&self, s: &mut Value) -> Result<()> {
        let obj = s.as_object_mut().ok_or_else(|| ModelError::invalid("expected a stored stroke"))?;
        for key in FIELDS {
            if !self.fields.iter().any(|k| k == key) {
                obj.remove(key);
            }
        }
        obj.remove("stroke");
        if let Some(settings) = &self.stroke {
            obj.insert("stroke".into(), settings.clone());
        }
        Ok(())
    }
}

fn selected(root: &Path, source: &str, s: &Value) -> Result<Option<Link>> {
    let Some(link) = s.get("brush").filter(|v| v.is_object()) else { return Ok(None) };
    let Some(key) = link["source"].as_str() else { return Ok(None) };
    if source != key && path(root, source) != path(root, key) {
        return Ok(None);
    }
    parse(link.clone(), "stored brush").map(Some)
}

#[derive(Deserialize)]
struct Stored {
    recipe: Option<Steps>,
}
#[derive(Deserialize)]
struct Steps {
    steps: Vec<Value>,
}

pub(super) fn users(root: &Path, source: &str) -> Result<Value> {
    let mut files = Vec::new();
    let dir = root.join("Assets");
    if dir.is_dir() {
        preview::discover(root, &dir, ".zmodel", &mut files)?;
    }
    files.sort();
    let mut resolver = Resolver::new(root);
    let mut models = Vec::new();
    let mut errors = Vec::new();
    for model in files {
        let mut scan = || -> Result<Vec<Value>> {
            // Read only the active recipe and skip meshes, textures, and historical branches.
            let file = std::fs::File::open(root.join(&model)).map_err(|e| ModelError::io(e.to_string()))?;
            let stored: Stored = serde_json::from_reader(std::io::BufReader::new(file))
                .map_err(|e| ModelError::invalid(e.to_string()))?;
            let mut found = Vec::new();
            if let Some(recipe) = stored.recipe {
                for (i, mut step) in recipe.steps.into_iter().enumerate() {
                    visit(&mut step, |s, _| {
                        if let Some(link) = selected(root, source, s)? {
                            let mut result = json!({"step":i,"variant":link.variant,"seed":link.seed});
                            match resolver.load(link.source, link.variant) {
                                Ok(r) => result["stale"] = json!(r.link.dependencies != link.dependencies),
                                Err(e) => {
                                    result["stale"] = json!(true);
                                    result["error"] = json!(e.message);
                                }
                            }
                            found.push(result);
                        }
                        Ok(())
                    })?;
                }
            }
            Ok(found)
        };
        match scan() {
            Ok(uses) if !uses.is_empty() => models.push(json!({"model":model,"uses":uses})),
            Ok(_) => {}
            Err(e) => errors.push(json!({"model":model,"error":e.message})),
        }
    }
    Ok(json!({"source":source,"models":models,"errors":errors}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    model: String,
    #[serde(default)]
    apply: bool,
    #[serde(default)]
    sheet: Option<SheetOpts>,
}

fn replace(root: &Path, source: &str, recipe: &mut Recipe) -> Result<(usize, Vec<Value>)> {
    let mut resolver = Resolver::new(root);
    let mut updates = Vec::new();
    let mut count = 0;
    for (i, step) in recipe.steps.iter_mut().enumerate() {
        if !matches!(step, RecipeStep::Paint { .. } | RecipeStep::ProjectPaint { .. } | RecipeStep::PbrPaint(_)) {
            continue;
        }
        let mut raw = serde_json::to_value(&*step).map_err(|e| ModelError::invalid(e.to_string()))?;
        let n = updates.len();
        visit(&mut raw, |stroke, channel| {
            let Some(link) = selected(root, source, stroke)? else {
                return Ok(());
            };
            count += 1;
            let resolved = resolver.load(link.source, link.variant.clone())?;
            if resolved.link.dependencies != link.dependencies {
                let local =
                    link.overrides.ok_or_else(|| ModelError::invalid("missing per-stroke override metadata"))?;
                local.restore(stroke)?;
                resolved.apply(stroke, channel)?;
                updates.push(json!({"step":i,"variant":link.variant,"previous":link.dependencies,
                    "current":resolved.link.dependencies,"seed":stroke["brush"]["seed"]}));
            }
            Ok(())
        })?;
        if updates.len() != n {
            *step = parse(raw, "updated brush stroke")?;
        }
    }
    Ok((count, updates))
}

pub(super) fn refresh(root: &Path, source: &str, opts: Value, out: Option<&Path>, dry: bool) -> Result<Value> {
    let opts: Update = parse(opts, "brush update")?;
    if !opts.model.to_lowercase().ends_with(".zmodel") {
        return Err(ModelError::invalid("brush update needs a .zmodel path"));
    }
    let file = path(root, &opts.model);
    let mut doc = ModelDocument::load_file(&file)?;
    let history = std::mem::take(&mut doc.history);
    let mut recipe = doc.recipe.take().ok_or_else(|| ModelError::not_found("model has no stored recipe"))?;
    let mut baseline = execute_recipe(&recipe)?.0;
    baseline.recipe = None;
    if baseline.to_json_string()? != doc.to_json_string()? {
        return Err(ModelError::selection(
            "direct edits differ from the stored recipe, cannot update without losing changes",
        ));
    }
    drop(baseline);
    let (count, updates) = replace(root, source, &mut recipe)?;
    if count == 0 {
        return Err(ModelError::not_found("no matching brush in the active recipe"));
    }
    let mut staged = execute_recipe(&recipe)?.0;
    if out.is_some() {
        let dest = preview::output(out, ".png", dry)?;
        let sheet = opts.sheet.unwrap_or_else(|| SheetOpts {
            mode: SheetMode::Color,
            views: vec![ViewSpec::Named("front".into())],
            wireframe: false,
            ..Default::default()
        });
        if !dry {
            review::render_pair(&doc, &staged, &sheet, dest)?;
        }
    }
    let applied = opts.apply && !dry && !updates.is_empty();
    if applied {
        staged.history = history;
        staged.record_edit("brush update", &[])?;
        staged.save_file(&file)?;
    }
    Ok(
        json!({"model":opts.model,"source":source,"uses":count,"updates":updates,"preview":out,"applied":applied,"dryRun":dry}),
    )
}
