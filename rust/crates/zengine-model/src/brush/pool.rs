//! Store a brush's byte grid once per document, shared between the current
//! recipe and replayable paint edits. This table is never a runtime texture.
use super::{BrushRef, Link, tip};
use crate::{
    ModelError, Result,
    detail::Alpha,
    history::History,
    paint::Layer,
    recipe::{Recipe, RecipeStep},
};
use image::ImageFormat;
use std::{collections::HashMap, io::Cursor};
use zengine_core::base64;

fn visit(
    recipe: &mut Option<Recipe>,
    history: &mut History,
    mut handle: impl FnMut(&mut Link, &mut Alpha) -> Result<()>,
) -> Result<()> {
    fn layers(items: &mut [Layer], handle: &mut impl FnMut(&mut Link, &mut Alpha) -> Result<()>) -> Result<()> {
        for layer in items {
            for s in &mut layer.strokes {
                if let Some(BrushRef::Link(link)) = &mut s.brush {
                    handle(link, &mut s.alpha)?;
                }
            }
            layers(&mut layer.layers, handle)?;
        }
        Ok(())
    }
    for step in recipe.iter_mut().flat_map(|r| &mut r.steps).chain(history.paint_steps_mut()) {
        match step {
            RecipeStep::PbrPaint(op) => {
                if let Some(BrushRef::Link(link)) = &mut op.brush {
                    handle(link, &mut op.alpha)?;
                }
            }
            RecipeStep::Paint { paint, .. } => layers(&mut paint.layers, &mut handle)?,
            RecipeStep::ProjectPaint { paint, .. } => layers(&mut paint.layers, &mut handle)?,
            _ => {}
        }
    }
    Ok(())
}

// Bound the total expanded size, even if a small PNG is referenced many times.
fn account(alpha: &Alpha, total: &mut usize) -> Result<()> {
    alpha.validate()?;
    if let Alpha::Texture(rows) = alpha {
        *total += rows.len() * (rows[0].len() + std::mem::size_of::<Vec<u8>>());
        if *total > 256 * 1024 * 1024 {
            return Err(ModelError::invalid("expanded brush masks exceed 256 MiB"));
        }
    }
    Ok(())
}

pub(crate) fn pack(recipe: &mut Option<Recipe>, history: &mut History) -> Result<Vec<String>> {
    let mut ids = HashMap::new();
    let mut masks = Vec::new();
    let mut total = 0;
    visit(recipe, history, |link, alpha| {
        if let Alpha::Texture(_) = alpha {
            account(alpha, &mut total)?;
            let grid = tip::grid(alpha)?;
            let key = (grid.dimensions(), grid.as_raw().clone());
            let id = match ids.get(&key) {
                Some(&id) => id,
                None => {
                    let mut buf = Cursor::new(Vec::new());
                    grid.write_to(&mut buf, ImageFormat::Png).map_err(|e| ModelError::io(e.to_string()))?;
                    let id = masks.len();
                    masks.push(base64::encode(buf.get_ref()));
                    ids.insert(key, id);
                    id
                }
            };
            link.mask_id = Some(id);
            *alpha = Alpha::default();
        }
        Ok(())
    })?;
    Ok(masks)
}

pub(crate) fn unpack(recipe: &mut Option<Recipe>, history: &mut History, masks: &[String]) -> Result<()> {
    let mut decoded = HashMap::new();
    let mut total = 0;
    visit(recipe, history, |link, alpha| {
        if let Some(id) = link.mask_id.take() {
            let item = masks.get(id).ok_or_else(|| ModelError::invalid(format!("missing brush mask {id}")))?;
            let entry = match decoded.entry(id) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let img = tip::png(&base64::decode(item))?;
                    if img.width() > 2048 || img.height() > 2048 || img.color() != image::ColorType::L8 {
                        return Err(ModelError::invalid("invalid embedded brush mask"));
                    }
                    e.insert(tip::mask(&img.into_luma8()))
                }
            };
            account(entry, &mut total)?;
            *alpha = entry.clone();
        }
        Ok(())
    })
}
