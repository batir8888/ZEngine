//! Mipmap streaming (FR-GFX-14): textures imported with Streaming Mipmaps keep on the GPU only the mip levels the
//! objects drawn with them need, within the project's texture memory budget. Each view records, per texture, the
//! finest level its objects need (from their size on screen); once per view the renderer works out the levels to
//! hold, lowers detail of the least important textures while over the budget (at most `max_level_reduction`
//! levels), and uploads a few textures again with their new levels (finer levels first, a few megabytes per view).
//! The CPU copies stay whole: this saves GPU memory, not RAM.

use std::collections::hash_map::Entry as Slot;
use std::sync::{Arc, Weak};

use zengine_assets::{Material, Texture};
use zengine_core::FastMap;
use zengine_math::Aabb;

use super::ViewParams;
#[cfg(target_os = "emscripten")]
use super::WgpuState;
use crate::resources;
#[cfg(target_os = "emscripten")]
use crate::resources::GpuTexture;

/// Texture streaming of a view (Project Settings, Quality); None in [`super::ViewParams`] uploads whole textures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureStreaming {
    /// Memory budget of all textures, in megabytes.
    pub budget_mb: f32,
    /// The most mip levels the budget may drop from a texture.
    pub max_level_reduction: u32,
}

impl Default for TextureStreaming {
    fn default() -> Self {
        Self { budget_mb: 512.0, max_level_reduction: 2 }
    }
}

/// Texture memory and streaming counters (Unity's `Texture.currentTextureMemory` and the like), in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamingStats {
    /// Textures with Streaming Mipmaps on the GPU.
    pub streaming_textures: u32,
    /// Of them, the ones still waiting to be uploaded at their target level.
    pub pending: u32,
    /// Uploads of streamed textures so far.
    pub uploads: u64,
    /// All textures as they are on the GPU.
    pub current_bytes: u64,
    /// Every streamed texture at the level its objects need, plus the textures that are not streamed.
    pub desired_bytes: u64,
    /// As `desired_bytes`, after the budget lowered detail.
    pub target_bytes: u64,
    pub non_streaming_bytes: u64,
}

/// What a texture is used for while it is looked up: the level it needs is recorded from this.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum StreamHint {
    /// Whole texture (UI, sprites, anything not drawn on a mesh).
    #[default]
    Full,
    /// An object about this many pixels across on screen.
    Pixels(f32),
    /// No request (shadow casters: they take what is loaded).
    Ignore,
}

/// Views a request is remembered for: a texture seen close by one view (the Scene view) and far by another (the
/// Game view, cameras, the six faces of each realtime reflection probe) keeps its finer level instead of being
/// uploaded again every frame.
const WINDOW: usize = 32;
/// Bytes uploaded per view when loading finer levels (at least one texture).
const UPLOAD_BYTES: u64 = 16 << 20;

struct Entry {
    asset: Weak<Texture>,
    /// Generated mipmaps of an RGBA8 texture (levels 1..; compressed textures carry theirs).
    generated: Arc<Vec<Vec<u8>>>,
    /// Bytes of each level.
    level_bytes: Vec<u64>,
    /// The coarsest level the texture may start at (compressed levels must stay whole blocks).
    max_top: u32,
    priority: i32,
    /// Level 0 of the GPU copy.
    loaded: u32,
    target: u32,
    /// The finest level requested by each of the last views (u32::MAX: not seen).
    needs: [u32; WINDOW],
}

impl Entry {
    fn bytes(&self, top: u32) -> u64 {
        self.level_bytes.iter().skip(top as usize).sum()
    }
}

#[derive(Default)]
pub(super) struct Streaming {
    pub settings: Option<TextureStreaming>,
    entries: FastMap<usize, Entry>,
    pub hint: StreamHint,
    /// Views rendered (the slot of `Entry::needs`).
    tick: usize,
    pub stats: StreamingStats,
}

/// The mip level of a `size` texels wide texture drawn on an object `pixels` across.
fn level_for(size: u32, pixels: f32) -> u32 {
    if pixels <= 0.0 {
        return 31;
    }
    (size as f32 / pixels).log2().floor().max(0.0) as u32
}

/// The largest size on screen, in pixels, of the objects of each material in a view: the level of its textures is
/// chosen from it.
#[derive(Default)]
pub(super) struct Cover(FastMap<usize, f32>);

impl Cover {
    /// Takes in an object of `mat` with `bounds`, `dist` from the camera of `vp`, in a target `height` pixels high.
    pub fn note(&mut self, mat: &Arc<Material>, bounds: &Aabb, dist: f32, vp: &ViewParams<'_>, height: u32) {
        if !bounds.is_valid() {
            return;
        }
        let (proj_y, ortho, half_h) = (vp.proj.m[1][1].abs(), vp.proj.m[3][3] != 0.0, height as f32 * 0.5);
        let size = (bounds.max - bounds.min).length();
        let depth = if ortho { 1.0 } else { (dist - size * 0.5).max(0.01) };
        let tiling = mat.tiling.x.abs().max(mat.tiling.y.abs()).max(0.01);
        let px = size * proj_y * half_h / depth * tiling;
        let c = self.0.entry(Arc::as_ptr(mat) as usize).or_insert(0.0);
        *c = c.max(px);
    }

    /// What the textures of `mat` are looked up as.
    pub fn hint(&self, mat: &Arc<Material>) -> StreamHint {
        self.0.get(&(Arc::as_ptr(mat) as usize)).map_or(StreamHint::Full, |&px| StreamHint::Pixels(px))
    }
}

/// Where a renderer holds its textures: what [`Streaming::update`] needs of it.
pub(super) trait Store {
    /// Whether texture `key` is on the GPU.
    fn holds(&self, key: usize) -> bool;
    /// The bytes on the GPU of the textures that are not `streamed`.
    fn other_bytes(&self, streamed: &dyn Fn(usize) -> bool) -> u64;
    /// Replaces the GPU copy of `tex` with its levels `top..` (false: it could not be made).
    fn upload(&mut self, tex: &Arc<Texture>, generated: &[Vec<u8>], top: u32) -> bool;
    /// Drops the GPU copy of texture `key`.
    fn forget(&mut self, key: usize);
}

impl Streaming {
    /// The level to upload streamed texture `tex` from and its generated mipmaps (None: not streamable, upload it
    /// whole), recording the level the current object needs.
    pub fn request(&mut self, tex: &Arc<Texture>) -> Option<(u32, Arc<Vec<Vec<u8>>>)> {
        let key = Arc::as_ptr(tex) as usize;
        let reduction = self.settings?.max_level_reduction;
        let slot = self.tick % WINDOW;
        let need = match self.hint {
            StreamHint::Full => Some(0),
            StreamHint::Pixels(px) => Some(level_for(tex.width.max(tex.height).max(1) as u32, px)),
            StreamHint::Ignore => None,
        };
        let e = match self.entries.entry(key) {
            Slot::Occupied(o) => o.into_mut(),
            Slot::Vacant(v) => {
                let generated = resources::generate_mips(tex);
                let levels = resources::texture_levels(tex, &generated);
                if levels.len() < 2 {
                    return None;
                }
                let compressed = tex.format != zengine_assets::TextureFormat::Rgba8;
                let (w, h) = (tex.width.max(1) as u32, tex.height.max(1) as u32);
                let max_top = (0..levels.len() as u32)
                    .take_while(|&l| !compressed || ((w >> l) % 4 == 0 && (h >> l) % 4 == 0))
                    .last()
                    .unwrap_or(0);
                let level_bytes = levels.iter().map(|l| l.len() as u64).collect();
                let start = reduction.min(max_top);
                v.insert(Entry {
                    asset: Arc::downgrade(tex),
                    generated: Arc::new(generated),
                    level_bytes,
                    max_top,
                    priority: tex.streaming_priority,
                    loaded: start,
                    target: start,
                    needs: [u32::MAX; WINDOW],
                })
            }
        };
        if let Some(n) = need {
            e.needs[slot] = e.needs[slot].min(n.min(e.max_top));
        }
        Some((e.loaded, e.generated.clone()))
    }

    /// Once per view, before it is drawn: the levels streamed textures should hold after the previous views, within
    /// the budget; uploads the textures whose level changes (finer levels a few megabytes at a time).
    pub fn update(&mut self, store: &mut impl Store) {
        let Some(settings) = self.settings else {
            if !self.entries.is_empty() {
                // Streaming was turned off: the textures are uploaded whole again.
                for (key, _) in self.entries.drain() {
                    store.forget(key);
                }
                self.stats = StreamingStats::default();
            }
            return;
        };
        self.entries.retain(|k, e| e.asset.strong_count() > 0 && store.holds(*k));
        let s = self;
        s.tick += 1;
        let slot = s.tick % WINDOW;
        // Wanted levels: the finest one of the recent views; textures no view asked for keep theirs. The slot of
        // the view about to be drawn is cleared first.
        let mut desired: Vec<(usize, u32)> = Vec::with_capacity(s.entries.len());
        for (&k, e) in &mut s.entries {
            e.needs[slot] = u32::MAX;
            let need = e.needs.iter().copied().min().unwrap_or(u32::MAX);
            desired.push((k, if need == u32::MAX { e.loaded } else { need.min(e.max_top) }));
        }
        let non_streaming = store.other_bytes(&|k| s.entries.contains_key(&k));
        let mut total = non_streaming;
        for &(k, d) in &desired {
            let e = s.entries.get_mut(&k).expect("entry");
            e.target = d;
            total += e.bytes(d);
        }
        let desired_bytes = total;
        // Over the budget: one level less of the least important texture (then the largest) at a time.
        let budget = (settings.budget_mb.max(0.0) as f64 * 1048576.0) as u64;
        let mut order: Vec<usize> = desired.iter().map(|d| d.0).collect();
        while total > budget {
            let pick = order
                .iter()
                .copied()
                .filter(|k| {
                    let e = &s.entries[k];
                    let cap = desired.iter().find(|d| d.0 == *k).map_or(0, |d| d.1).max(settings.max_level_reduction);
                    e.target < cap.min(e.max_top)
                })
                .min_by_key(|k| {
                    let e = &s.entries[k];
                    (e.priority, std::cmp::Reverse(e.bytes(e.target)))
                });
            let Some(k) = pick else { break };
            let e = s.entries.get_mut(&k).expect("entry");
            total -= e.bytes(e.target) - e.bytes(e.target + 1);
            e.target += 1;
        }
        // Uploads: coarser levels right away (they free memory), finer ones by priority within the per-view bytes.
        order.sort_by_key(|k| {
            let e = &s.entries[k];
            (e.target <= e.loaded, std::cmp::Reverse(e.priority), e.bytes(e.target))
        });
        let mut budget_left = UPLOAD_BYTES;
        let mut uploaded_finer = false;
        let mut uploads = Vec::new();
        for k in order {
            let e = &s.entries[&k];
            if e.target == e.loaded {
                continue;
            }
            if e.target < e.loaded {
                let bytes = e.bytes(e.target);
                if uploaded_finer && bytes > budget_left {
                    continue;
                }
                budget_left = budget_left.saturating_sub(bytes);
                uploaded_finer = true;
            }
            uploads.push(k);
        }
        for k in uploads {
            let e = &s.entries[&k];
            let (Some(tex), top, generated) = (e.asset.upgrade(), e.target, e.generated.clone()) else { continue };
            if store.upload(&tex, &generated, top) {
                s.entries.get_mut(&k).expect("entry").loaded = top;
                s.stats.uploads += 1;
            }
        }
        let current = non_streaming + s.entries.values().map(|e| e.bytes(e.loaded)).sum::<u64>();
        s.stats = StreamingStats {
            streaming_textures: s.entries.len() as u32,
            pending: s.entries.values().filter(|e| e.loaded != e.target).count() as u32,
            uploads: s.stats.uploads,
            current_bytes: current,
            desired_bytes,
            target_bytes: total,
            non_streaming_bytes: non_streaming,
        };
    }

    /// The mip level streamed texture `tex` has on the GPU (None: not streamed).
    pub fn loaded_level(&self, tex: &Arc<Texture>) -> Option<u32> {
        let e = self.entries.get(&(Arc::as_ptr(tex) as usize))?;
        (e.asset.strong_count() > 0).then_some(e.loaded)
    }
}

#[cfg(target_os = "emscripten")]
impl Store for WgpuState {
    fn holds(&self, key: usize) -> bool {
        self.textures.contains_key(key)
    }

    fn other_bytes(&self, streamed: &dyn Fn(usize) -> bool) -> u64 {
        let others = self.textures.iter().filter(|(k, _)| !streamed(*k));
        others.map(|(_, g)| resources::texture_bytes(&g.texture)).sum()
    }

    fn upload(&mut self, tex: &Arc<Texture>, generated: &[Vec<u8>], top: u32) -> bool {
        let Some(g) = self.upload_streamed(tex, generated, top) else { return false };
        self.textures.insert(tex, Arc::new(g));
        true
    }

    fn forget(&mut self, key: usize) {
        self.textures.remove_key(key);
    }
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// The GPU copy of streamed texture `tex` (None: not streamable, upload it whole), recording the level the
    /// current object needs.
    #[cfg(target_os = "emscripten")]
    pub(super) fn streamed_texture(&mut self, tex: &Arc<Texture>) -> Option<Arc<GpuTexture>> {
        let (top, generated) = self.streaming.request(tex)?;
        if let Some(g) = self.textures.get(tex) {
            return Some(g);
        }
        let g = Arc::new(self.upload_streamed(tex, &generated, top)?);
        self.textures.insert(tex, g.clone());
        Some(g)
    }

    #[cfg(target_os = "emscripten")]
    fn upload_streamed(&self, tex: &Texture, generated: &[Vec<u8>], top: u32) -> Option<GpuTexture> {
        let levels = resources::texture_levels(tex, generated);
        let view_formats = !self.pipelines.downlevel.contains(wgpu::DownlevelFlags::VIEW_FORMATS);
        let from = levels.get(top as usize..)?;
        resources::upload_levels(&self.gpu.device, &self.gpu.queue, tex, from, top, view_formats)
    }

    /// Once per view: [`Streaming::update`].
    pub(super) fn update_streaming(&mut self) {
        let mut streaming = std::mem::take(&mut self.streaming);
        streaming.update(self);
        self.streaming = streaming;
    }

    /// Streams textures with Streaming Mipmaps within `settings` (None: whole textures, as without streaming).
    pub fn set_texture_streaming(&mut self, settings: Option<TextureStreaming>) {
        self.streaming.settings = settings;
    }

    /// Texture memory and streaming counters as of the last view drawn.
    pub fn streaming_stats(&self) -> StreamingStats {
        self.streaming.stats
    }

    /// The mip level streamed texture `tex` has on the GPU (None: not streamed).
    pub fn loaded_mip_level(&self, tex: &Arc<Texture>) -> Option<u32> {
        self.streaming.loaded_level(tex)
    }
}
