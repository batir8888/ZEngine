//! Virtual texturing (FR-GFX-14): a texture in a `[VirtualTexture]` property of a custom shader is cut into 128 x
//! 128 tiles per mip level, and only the tiles the screen needs are on the GPU, in one physical cache of 16 x 16
//! tiles (each with a 4 texel border for filtering) shared by all virtual textures. `ZE_SAMPLE_VT(_Prop, uv)`
//! picks the level from the uv derivatives, reads the texture's page table (per level and page: the cache slot of
//! the finest resident tile covering it) and samples the cache; it also marks the page in a feedback buffer. Once
//! per view the renderer reads the feedback of an earlier view back, loads missing tiles (coarse levels first, a
//! few per view; least recently used tiles make room, the one tile of the coarsest level stays) and rewrites the
//! page tables that changed. Devices without writable fragment storage or view formats (OpenGL) compile the shader
//! with `ZE_VT_FALLBACK`: the property is then an ordinary texture.

use std::sync::{Arc, Weak};

use zengine_assets::{Texture, TextureFormat};
use zengine_core::FastMap;

use crate::resources::View;
use crate::shader::{PropertyType, ShaderAsset};

/// Texels of a tile, its border, and a cache slot.
pub(super) const TILE: u32 = 128;
const BORDER: u32 = 4;
const SLOT: u32 = TILE + 2 * BORDER;
/// Cache slots per side.
const SLOTS: u32 = 16;
/// Tiles loaded per view at most.
const TILES_PER_VIEW: usize = 32;

/// Virtual texturing counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtualTextureStats {
    pub virtual_textures: u32,
    /// Tiles in the cache, and its capacity.
    pub resident_tiles: u32,
    pub cache_tiles: u32,
    /// Tiles uploaded so far.
    pub tiles_loaded: u64,
    /// Pages the last feedback read back asked for.
    pub requested_pages: u32,
}

/// Which of the texture properties of `s` are virtual, and where the constants of the first virtual one are.
pub(super) fn virtual_properties(s: &ShaderAsset) -> (Vec<bool>, usize) {
    let textures = s.properties.iter().filter(|p| p.prop_type == PropertyType::Texture);
    (textures.map(|p| p.virtual_texture).collect(), s.properties.len().max(1) * 4)
}

/// What virtual texturing needs of a graphics backend.
pub(super) trait VtGpu {
    /// A page table.
    type Table;
    /// A page table of `dims` pages at level 0 with `levels` levels (`R32Uint`), and its view.
    fn create_table(&mut self, dims: [u32; 2], levels: u32) -> Option<(Self::Table, View)>;
    /// The physical cache, `size` texels per side.
    fn create_cache(&mut self, size: u32) -> Option<()>;
    /// Makes the feedback buffer at least `words` long.
    fn ensure_feedback(&mut self, words: u32);
    /// Writes `texels` (`size` per side) at (`x`, `y`) of the cache.
    fn write_tile(&mut self, x: u32, y: u32, size: u32, texels: &[u8]);
    /// Writes level `level` (`size` pages) of a page table.
    fn write_table(&mut self, table: &Self::Table, level: u32, size: [u32; 2], pages: &[u32]);
    /// The feedback that was being read back, once the GPU is done with it.
    fn read_feedback(&mut self) -> Option<Vec<u32>>;
    /// Empties the feedback for the next view; first, with `read`, starts reading that many words of it back.
    fn restart_feedback(&mut self, read: Option<u32>);
}

struct Vt<T> {
    asset: Weak<Texture>,
    /// Mip levels 1.. of the image (level 0 is the texture's own).
    mips: Vec<Vec<u8>>,
    size: [u32; 2],
    levels: u32,
    /// Page table size at level 0 (powers of two: each level halves it exactly).
    dims: [u32; 2],
    table: T,
    view: View,
    /// Cache slot of each resident page (key: [`page_key`]).
    resident: FastMap<u32, u32>,
    /// Cached page-table contents per mip level so unchanged mip levels are not re-uploaded (backlog G-17.2).
    cached_tables: Vec<Vec<u32>>,
    /// First word of this texture's pages in the feedback buffer, and their count.
    offset: u32,
    pages: u32,
    dirty: bool,
}

impl<T> Vt<T> {
    fn level_dims(&self, level: u32) -> [u32; 2] {
        [(self.dims[0] >> level).max(1), (self.dims[1] >> level).max(1)]
    }
    fn level_size(&self, level: u32) -> [u32; 2] {
        [(self.size[0] >> level).max(1), (self.size[1] >> level).max(1)]
    }
    fn level_data<'a>(&'a self, tex: &'a Texture, level: u32) -> &'a [u8] {
        if level == 0 { &tex.rgba } else { &self.mips[level as usize - 1] }
    }
}

fn page_key(level: u32, x: u32, y: u32) -> u32 {
    level << 26 | y << 13 | x
}

#[derive(Clone, Copy, Default)]
struct SlotUse {
    /// The virtual texture (asset address) and page in the slot.
    owner: Option<(usize, u32)>,
    used: u64,
    pinned: bool,
}

/// What is resident, and which tiles to load: the same on every backend (`T`: its page tables).
pub(super) struct VirtualTexturing<T> {
    /// Empty until the cache is made.
    slots: Vec<SlotUse>,
    vts: FastMap<usize, Vt<T>>,
    /// Small textures standing in for a property's default ("white", "black", ...).
    defaults: FastMap<String, Arc<Texture>>,
    next_offset: u32,
    /// (texture, offset, pages) as when the feedback being read back was copied.
    reading: Option<Vec<(usize, u32, u32)>>,
    /// A virtual texture was bound since the last update (its feedback is worth reading).
    used: bool,
    /// Maximum tiles uploaded per view (defaults to [`TILES_PER_VIEW`]).
    pub(super) max_tiles_per_view: usize,
    /// Reusable scratch buffer for assembling tile + border pixels (avoids 74 KiB alloc per tile, G-17.2).
    tile_px: Vec<u8>,
    tick: u64,
    stats: VirtualTextureStats,
}

impl<T> Default for VirtualTexturing<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            vts: FastMap::default(),
            defaults: FastMap::default(),
            next_offset: 0,
            reading: None,
            used: false,
            max_tiles_per_view: TILES_PER_VIEW,
            tile_px: Vec::new(),
            tick: 0,
            stats: VirtualTextureStats::default(),
        }
    }
}

/// Mip levels 1..`levels` of an RGBA8 image.
fn mip_chain(tex: &Texture, levels: u32) -> Vec<Vec<u8>> {
    let (mut w, mut h) = (tex.width.max(1) as usize, tex.height.max(1) as usize);
    let mut out: Vec<Vec<u8>> = Vec::new();
    for _ in 1..levels {
        let (next, nw, nh) = zengine_assets::import::next_mip(out.last().unwrap_or(&tex.rgba), w, h, tex.srgb);
        out.push(next);
        (w, h) = (nw, nh);
    }
    out
}

impl<T> VirtualTexturing<T> {
    /// The small texture standing in for default texture `name` of a virtual texture property.
    pub fn default_texture(&mut self, name: &str) -> Arc<Texture> {
        let px: [u8; 4] = match name {
            "black" => [0, 0, 0, 255],
            "gray" | "grey" => [128, 128, 128, 255],
            "bump" => [128, 128, 255, 255],
            _ => [255, 255, 255, 255],
        };
        self.defaults
            .entry(name.to_owned())
            .or_insert_with(|| {
                Arc::new(Texture {
                    name: format!("vt:{name}"),
                    width: 4,
                    height: 4,
                    source_width: 4,
                    source_height: 4,
                    srgb: name != "bump",
                    rgba: px.repeat(16),
                    ..Default::default()
                })
            })
            .clone()
    }

    /// The page table of `tex` as a virtual texture and the constants of its property (`_VT`: size, levels and
    /// flags, feedback offset); None for compressed textures.
    pub fn virtual_texture(&mut self, tex: &Arc<Texture>, gpu: &mut impl VtGpu<Table = T>) -> Option<(View, [f32; 4])> {
        let key = Arc::as_ptr(tex) as usize;
        if !self.vts.contains_key(&key) {
            self.create(tex, gpu)?;
        }
        self.used = true;
        let v = &self.vts[&key];
        let flags = v.levels | if tex.srgb { 256 } else { 0 } | if tex.wrap_mode == 1 { 512 } else { 0 };
        Some((v.view.clone(), [v.size[0] as f32, v.size[1] as f32, flags as f32, v.offset as f32]))
    }

    fn create(&mut self, tex: &Arc<Texture>, gpu: &mut impl VtGpu<Table = T>) -> Option<()> {
        let (w, h) = (tex.width.max(0) as u32, tex.height.max(0) as u32);
        if tex.format != TextureFormat::Rgba8 || w == 0 || h == 0 || tex.rgba.len() < (w * h * 4) as usize {
            return None;
        }
        let dims = [w.div_ceil(TILE).next_power_of_two(), h.div_ceil(TILE).next_power_of_two()];
        let levels = dims[0].max(dims[1]).trailing_zeros() + 1;
        let (table, view) = gpu.create_table(dims, levels)?;
        let pages = (0..levels).map(|l| (dims[0] >> l).max(1) * (dims[1] >> l).max(1)).sum::<u32>();
        let key = Arc::as_ptr(tex) as usize;
        let vt = Vt {
            asset: Arc::downgrade(tex),
            mips: mip_chain(tex, levels),
            size: [w, h],
            levels,
            dims,
            table,
            view,
            resident: FastMap::default(),
            cached_tables: vec![Vec::new(); levels as usize],
            offset: self.next_offset,
            pages,
            dirty: true,
        };
        self.next_offset += pages;
        self.vts.insert(key, vt);
        // The physical cache, and a feedback buffer large enough for every virtual texture.
        if self.slots.is_empty() {
            if gpu.create_cache(SLOTS * SLOT).is_none() {
                self.vts.remove(&key);
                return None;
            }
            self.slots = vec![SlotUse::default(); (SLOTS * SLOTS) as usize];
        }
        gpu.ensure_feedback(self.next_offset.max(1));
        // The coarsest level always resident: every page falls back to it. Without a slot for it (every slot
        // pinned) the texture is not virtual.
        let coarsest = page_key(levels - 1, 0, 0);
        let Some(slot) = self.load_tile(key, coarsest, true, gpu) else {
            self.vts.remove(&key);
            return None;
        };
        self.slots[slot as usize].pinned = true;
        self.write_page_table(key, gpu);
        Some(())
    }

    /// Loads page `page` of virtual texture `key` into a free (or the least recently used) cache slot; `any` may
    /// also take a slot used in this update.
    fn load_tile(&mut self, key: usize, page: u32, any: bool, gpu: &mut impl VtGpu<Table = T>) -> Option<u32> {
        let tick = self.tick;
        let tex = self.vts.get(&key)?.asset.upgrade()?;
        let slot = match self.slots.iter().position(|s| s.owner.is_none()) {
            Some(s) => s,
            None => {
                let (s, _) = self
                    .slots
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| !s.pinned && (any || s.used < tick))
                    .min_by_key(|(_, s)| s.used)?;
                let (owner, old) = self.slots[s].owner.expect("a used slot");
                if let Some(o) = self.vts.get_mut(&owner) {
                    o.resident.remove(&old);
                    o.dirty = true;
                }
                self.slots[s] = SlotUse::default();
                s
            }
        };
        let vt = &self.vts[&key];
        let (level, y, x) = (page >> 26, (page >> 13) & 0x1fff, page & 0x1fff);
        let [lw, lh] = vt.level_size(level);
        let data = vt.level_data(&tex, level);
        // The tile and its border, wrapped or clamped at the edges of the level (row memcpy for interior tiles,
        // precomputed X LUT for edge tiles, reusable scratch buffer, backlog G-17.2).
        let clamp = tex.wrap_mode == 1;
        let at = |c: i64, n: u32| if clamp { c.clamp(0, n as i64 - 1) as u32 } else { c.rem_euclid(n as i64) as u32 };
        let row_bytes = (SLOT * 4) as usize;
        let total_bytes = (SLOT * SLOT * 4) as usize;
        if self.tile_px.len() != total_bytes {
            self.tile_px.resize(total_bytes, 0);
        }
        let x_start = (x * TILE) as i64 - BORDER as i64;
        let interior_x = x_start >= 0 && (x_start + SLOT as i64) <= lw as i64;
        let mut sx_lut = [0usize; SLOT as usize];
        if !interior_x {
            for (tx, slot_x) in sx_lut.iter_mut().enumerate() {
                *slot_x = at(x_start + tx as i64, lw) as usize * 4;
            }
        }
        let lw_bytes = (lw * 4) as usize;
        let x_byte_off = x_start.max(0) as usize * 4;
        for ty in 0..SLOT {
            let sy = at((y * TILE + ty) as i64 - BORDER as i64, lh) as usize;
            let src_row = sy * lw_bytes;
            let dst_row = ty as usize * row_bytes;
            if interior_x {
                let s0 = src_row + x_byte_off;
                self.tile_px[dst_row..dst_row + row_bytes].copy_from_slice(&data[s0..s0 + row_bytes]);
            } else {
                for (tx, &sx_off) in sx_lut.iter().enumerate() {
                    let s = src_row + sx_off;
                    let d = dst_row + tx * 4;
                    self.tile_px[d..d + 4].copy_from_slice(&data[s..s + 4]);
                }
            }
        }
        gpu.write_tile((slot as u32 % SLOTS) * SLOT, (slot as u32 / SLOTS) * SLOT, SLOT, &self.tile_px);
        self.slots[slot] = SlotUse { owner: Some((key, page)), used: tick, pinned: false };
        let vt = self.vts.get_mut(&key)?;
        vt.resident.insert(page, slot as u32);
        vt.dirty = true;
        self.stats.tiles_loaded += 1;
        Some(slot as u32)
    }

    /// Writes only the changed mip levels of virtual texture `key`'s page table (backlog G-17.2).
    fn write_page_table(&mut self, key: usize, gpu: &mut impl VtGpu<Table = T>) {
        let Some(vt) = self.vts.get_mut(&key) else { return };
        vt.dirty = false;
        let mut above: Vec<u32> = Vec::new();
        let mut above_w = 1;
        for level in (0..vt.levels).rev() {
            let [dw, dh] = vt.level_dims(level);
            let mut cur = vec![0u32; (dw * dh) as usize];
            for y in 0..dh {
                for x in 0..dw {
                    cur[(y * dw + x) as usize] = match vt.resident.get(&page_key(level, x, y)) {
                        Some(&slot) => (slot % SLOTS) | (slot / SLOTS) << 8 | level << 16,
                        None => above.get(((y >> 1) * above_w + (x >> 1)) as usize).copied().unwrap_or(0),
                    };
                }
            }
            let cached = &mut vt.cached_tables[level as usize];
            if *cached != cur {
                gpu.write_table(&vt.table, level, [dw, dh], &cur);
                *cached = cur.clone();
            }
            above = cur;
            above_w = dw;
        }
    }

    /// Whether a view has anything to do: a virtual texture, or feedback on its way back.
    pub fn active(&self) -> bool {
        !self.vts.is_empty() || self.reading.is_some()
    }

    /// Marks virtual texturing as used by a cached custom material on this view so feedback keeps reading back.
    pub fn mark_used(&mut self) {
        self.used = true;
    }

    /// Once per view: reads back the feedback of an earlier view, loads the tiles it asks for, rewrites changed
    /// page tables, and starts reading this view's feedback.
    pub fn update(&mut self, gpu: &mut impl VtGpu<Table = T>) {
        if !self.active() {
            return;
        }
        self.tick += 1;
        // Textures that are gone free their slots.
        let dead: Vec<usize> = self.vts.iter().filter(|(_, v)| v.asset.strong_count() == 0).map(|(k, _)| *k).collect();
        for k in &dead {
            self.vts.remove(k);
        }
        if !dead.is_empty() {
            for s in &mut self.slots {
                if s.owner.is_some_and(|(k, _)| dead.contains(&k)) {
                    *s = SlotUse::default();
                }
            }
        }
        // The feedback that arrived: pages to keep and to load.
        let mut wanted: Vec<(usize, u32)> = Vec::new();
        if self.reading.is_some()
            && let Some(words) = gpu.read_feedback()
        {
            for (key, offset, pages) in self.reading.take().expect("reading") {
                let Some(vt) = self.vts.get(&key) else { continue };
                let mut i = offset as usize;
                for level in 0..vt.levels {
                    let [dw, dh] = vt.level_dims(level);
                    for y in 0..dh {
                        for x in 0..dw {
                            if words.get(i).is_some_and(|&w| w != 0) {
                                wanted.push((key, page_key(level, x, y)));
                            }
                            i += 1;
                        }
                    }
                }
                debug_assert_eq!(i, (offset + pages) as usize);
            }
        }
        self.stats.requested_pages = wanted.len() as u32;
        // Resident pages stay; missing ones load, coarse levels first.
        let tick = self.tick;
        let mut missing: Vec<(usize, u32)> = Vec::new();
        for (key, page) in wanted {
            match self.vts.get(&key).and_then(|v| v.resident.get(&page)) {
                Some(&slot) => self.slots[slot as usize].used = tick,
                None => missing.push((key, page)),
            }
        }
        missing.sort_by_key(|&(k, p)| (std::cmp::Reverse(p >> 26), k, p));
        let limit = if self.max_tiles_per_view > 0 { self.max_tiles_per_view } else { TILES_PER_VIEW };
        for (key, page) in missing.into_iter().take(limit) {
            if self.load_tile(key, page, false, gpu).is_none() {
                break;
            }
        }
        let dirty: Vec<usize> = self.vts.iter().filter(|(_, v)| v.dirty).map(|(k, _)| *k).collect();
        for k in dirty {
            self.write_page_table(k, gpu);
        }
        // This view's feedback starts empty; the last one's is copied out when no readback is in flight.
        let read = (self.used && self.reading.is_none()).then_some(self.next_offset);
        if read.is_some() {
            self.reading = Some(self.vts.iter().map(|(k, v)| (*k, v.offset, v.pages)).collect());
        }
        gpu.restart_feedback(read);
        self.used = false;
        let resident = self.slots.iter().filter(|s| s.owner.is_some()).count() as u32;
        self.stats.virtual_textures = self.vts.len() as u32;
        self.stats.resident_tiles = resident;
        self.stats.cache_tiles = SLOTS * SLOTS;
    }

    /// Virtual texturing counters as of the last view drawn.
    pub fn stats(&self) -> VirtualTextureStats {
        self.stats
    }

    /// The finest level of virtual texture `tex` with a resident tile, and how many of its tiles are resident (None:
    /// not a virtual texture).
    pub fn residency(&self, tex: &Arc<Texture>) -> Option<(u32, usize)> {
        let v = self.vts.get(&(Arc::as_ptr(tex) as usize))?;
        let finest = v.resident.keys().map(|k| k >> 26).min().unwrap_or(v.levels - 1);
        Some((finest, v.resident.len()))
    }
}
