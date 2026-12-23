//! TrueType fonts rasterised into glyph atlases (C++ Font.h / Font.cpp), used by the UI systems.
//!
//! C++ used stb_truetype; this port uses ab_glyph. Metrics follow stb: the scale maps ascent - descent to the
//! pixel size, advances and kerning are scaled font units, glyph quads are the pixel-aligned bitmap boxes.
//! Atlases use compact single-channel `TextureFormat::R8` storage (4x less RAM/VRAM than RGBA8) and lazily
//! rasterise non-ASCII glyphs on demand instead of upfront.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, RwLock};

use ab_glyph::{Font, FontArc, GlyphId, PxScale, point};
use zengine_assets::{AssetDatabase, Texture, TextureFormat};
use zengine_core::{FastMap, files, log};

/// Maximum number of font atlases kept resident in `FontLibrary` before LRU eviction.
const MAX_ATLASES: usize = 64;
const ATLAS_PAD: usize = 1;
const MAX_ATLAS_SIZE: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlyphInfo {
    /// Atlas rectangle.
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    /// Quad relative to the pen position (y down, baseline at 0).
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub advance: f32,
}

/// Dynamic shelf-packing state behind a `FontAtlas` for lazy on-demand glyph rasterization.
struct DynamicAtlas {
    size: usize,
    shelf_x: usize,
    shelf_y: usize,
    shelf_h: usize,
    /// Single-channel 8-bit coverage pixels (`size * size`).
    pixels: Vec<u8>,
    /// All rasterized glyphs (including pre-rasterized ASCII and lazily added non-ASCII; `None` caches missing cps).
    map: FastMap<u32, Option<GlyphInfo>>,
    /// Kept bitmap boxes for repacking only if the atlas ever overflows and doubles in size.
    packed: Vec<(u32, Raster)>,
    /// True once any lazy glyph was added beyond the initial ASCII set.
    has_extra: bool,
    /// True when `pixels` changed since `latest_texture` was snapshotted.
    tex_dirty: bool,
    /// Up-to-date `Arc<Texture>` snapshot (fresh `Arc::as_ptr` signals the GPU renderer to upload).
    latest_texture: Arc<Texture>,
}

impl Default for DynamicAtlas {
    fn default() -> Self {
        Self {
            size: 0,
            shelf_x: ATLAS_PAD,
            shelf_y: ATLAS_PAD,
            shelf_h: 0,
            pixels: Vec::new(),
            map: FastMap::default(),
            packed: Vec::new(),
            has_extra: false,
            tex_dirty: false,
            latest_texture: Arc::new(Texture::default()),
        }
    }
}

/// Read handle to the glyphs packed in a [`FontAtlas`], preserving `.len()` / `.is_empty()` / `.get()`.
pub struct GlyphTable {
    count: AtomicUsize,
    state: RwLock<DynamicAtlas>,
}

impl Default for GlyphTable {
    fn default() -> Self {
        Self { count: AtomicUsize::new(0), state: RwLock::new(DynamicAtlas::default()) }
    }
}

impl GlyphTable {
    pub fn len(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, cp: &u32) -> Option<GlyphInfo> {
        self.state.read().unwrap_or_else(|e| e.into_inner()).map.get(cp).copied().flatten()
    }

    pub fn contains_key(&self, cp: &u32) -> bool {
        self.get(cp).is_some()
    }
}

/// One font rasterised at one pixel size. The texture is single-channel `TextureFormat::R8` coverage (4x smaller
/// than RGBA8), pre-populated with printable ASCII and extended lazily on demand for other code points.
#[derive(Default)]
pub struct FontAtlas {
    pub pixel_size: i32,
    /// Pixels above the baseline (positive).
    pub ascent: f32,
    /// Pixels below the baseline (positive).
    pub descent: f32,
    /// Baseline-to-baseline distance.
    pub line_height: f32,
    /// Initial R8 atlas texture (ASCII glyphs); call [`Self::current_texture`] when emitting text quads so lazily
    /// rasterised non-ASCII glyphs are reflected on the GPU.
    pub texture: Arc<Texture>,
    pub glyphs: GlyphTable,
    /// The font (for kerning & lazy rasterisation), fallback chain, and font-unit -> pixel scale.
    font: Option<FontArc>,
    fallbacks: Vec<FontArc>,
    scale: f32,
    /// Lock-free fast paths for ASCII layout and kerning (`0x20..0x7F`).
    ascii: Vec<Option<GlyphInfo>>,
    ascii_kern: Vec<f32>,
    /// Bumped whenever the atlas grows (UVs of existing glyphs changed).
    repack_version: AtomicU64,
}

/// Printable ASCII (0x20..0x7F) has a kerning table.
const ASCII_KERN: usize = 96;

impl fmt::Debug for FontAtlas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontAtlas")
            .field("pixel_size", &self.pixel_size)
            .field("ascent", &self.ascent)
            .field("descent", &self.descent)
            .field("line_height", &self.line_height)
            .field("glyphs", &self.glyphs.len())
            .finish()
    }
}

fn make_r8_texture(size: usize, pixels: Vec<u8>) -> Arc<Texture> {
    Arc::new(Texture {
        name: "FontAtlas".into(),
        width: size as i32,
        height: size as i32,
        source_width: size as i32,
        source_height: size as i32,
        format: TextureFormat::R8,
        srgb: false,
        mipmaps: false,
        rgba: Vec::new(),
        mips: vec![pixels],
        ..Default::default()
    })
}

fn rasterize_cp(font: &FontArc, fallbacks: &[FontArc], scale: f32, px: f32, cp: u32) -> Option<Raster> {
    let c = char::from_u32(cp)?;
    let primary_id = font.glyph_id(c);
    let (src_font, id, src_scale) = if primary_id.0 != 0 || cp == 0x20 {
        (font, primary_id, scale)
    } else if let Some((fb, fb_id, fb_h)) = fallbacks.iter().find_map(|fb| {
        let id = fb.glyph_id(c);
        let h = fb.height_unscaled();
        (id.0 != 0 && h > 0.0).then_some((fb, id, h))
    }) {
        (fb, fb_id, px / fb_h)
    } else {
        return None;
    };
    let advance = src_font.h_advance_unscaled(id) * src_scale;
    let mut r = Raster { cp, w: 0, h: 0, x0: 0.0, y0: 0.0, coverage: Vec::new(), advance };
    if let Some(og) = src_font.outline_glyph(id.with_scale_and_position(PxScale::from(px), point(0.0, 0.0))) {
        let b = og.px_bounds();
        r.x0 = b.min.x;
        r.y0 = b.min.y;
        r.w = b.width().max(0.0) as usize;
        r.h = b.height().max(0.0) as usize;
        r.coverage = vec![0; r.w * r.h];
        let (w, cov) = (r.w, &mut r.coverage);
        og.draw(|x, y, c| {
            let i = y as usize * w + x as usize;
            if let Some(p) = cov.get_mut(i) {
                *p = (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        });
    }
    Some(r)
}

impl DynamicAtlas {
    fn try_pack_one(&mut self, r: &Raster) -> Option<GlyphInfo> {
        let size = self.size;
        if r.w + 2 * ATLAS_PAD > size || r.h + 2 * ATLAS_PAD > size {
            return None;
        }
        if self.shelf_x + r.w + ATLAS_PAD > size {
            self.shelf_x = ATLAS_PAD;
            self.shelf_y += self.shelf_h + ATLAS_PAD;
            self.shelf_h = 0;
        }
        if self.shelf_y + r.h + ATLAS_PAD > size {
            return None;
        }
        let (x, y) = (self.shelf_x, self.shelf_y);
        self.shelf_x += r.w + ATLAS_PAD;
        self.shelf_h = self.shelf_h.max(r.h);
        for row in 0..r.h {
            let dst_off = (y + row) * size + x;
            let src_off = row * r.w;
            self.pixels[dst_off..dst_off + r.w].copy_from_slice(&r.coverage[src_off..src_off + r.w]);
        }
        let inv = 1.0 / size as f32;
        Some(GlyphInfo {
            u0: x as f32 * inv,
            v0: y as f32 * inv,
            u1: (x + r.w) as f32 * inv,
            v1: (y + r.h) as f32 * inv,
            x0: r.x0,
            y0: r.y0,
            x1: r.x0 + r.w as f32,
            y1: r.y0 + r.h as f32,
            advance: r.advance,
        })
    }

    fn grow_and_repack(&mut self) -> bool {
        let mut next_size = (self.size * 2).max(256);
        while next_size <= MAX_ATLAS_SIZE {
            let mut pixels = vec![0u8; next_size * next_size];
            let (mut sx, mut sy, mut sh) = (ATLAS_PAD, ATLAS_PAD, 0usize);
            let mut ok = true;
            let inv = 1.0 / next_size as f32;
            let mut rebuilt: Vec<(u32, GlyphInfo)> = Vec::with_capacity(self.packed.len());
            for (cp, r) in &self.packed {
                if r.w + 2 * ATLAS_PAD > next_size || r.h + 2 * ATLAS_PAD > next_size {
                    ok = false;
                    break;
                }
                if sx + r.w + ATLAS_PAD > next_size {
                    sx = ATLAS_PAD;
                    sy += sh + ATLAS_PAD;
                    sh = 0;
                }
                if sy + r.h + ATLAS_PAD > next_size {
                    ok = false;
                    break;
                }
                for row in 0..r.h {
                    let dst_off = (sy + row) * next_size + sx;
                    let src_off = row * r.w;
                    pixels[dst_off..dst_off + r.w].copy_from_slice(&r.coverage[src_off..src_off + r.w]);
                }
                rebuilt.push((
                    *cp,
                    GlyphInfo {
                        u0: sx as f32 * inv,
                        v0: sy as f32 * inv,
                        u1: (sx + r.w) as f32 * inv,
                        v1: (sy + r.h) as f32 * inv,
                        x0: r.x0,
                        y0: r.y0,
                        x1: r.x0 + r.w as f32,
                        y1: r.y0 + r.h as f32,
                        advance: r.advance,
                    },
                ));
                sx += r.w + ATLAS_PAD;
                sh = sh.max(r.h);
            }
            if ok {
                self.size = next_size;
                self.shelf_x = sx;
                self.shelf_y = sy;
                self.shelf_h = sh;
                self.pixels = pixels;
                for (cp, info) in rebuilt {
                    self.map.insert(cp, Some(info));
                }
                self.tex_dirty = true;
                return true;
            }
            next_size *= 2;
        }
        false
    }
}

impl FontAtlas {
    /// Returns the up-to-date `Arc<Texture>` for this atlas (zero cloning when only ASCII glyphs are used;
    /// rebuilds a fresh R8 snapshot once after any new lazy glyph was rasterized).
    pub fn current_texture(&self) -> Arc<Texture> {
        {
            let st = self.glyphs.state.read().unwrap_or_else(|e| e.into_inner());
            if !st.has_extra {
                return self.texture.clone();
            }
            if !st.tex_dirty {
                return st.latest_texture.clone();
            }
        }
        let mut st = self.glyphs.state.write().unwrap_or_else(|e| e.into_inner());
        if st.tex_dirty {
            st.latest_texture = make_r8_texture(st.size, st.pixels.clone());
            st.tex_dirty = false;
        }
        st.latest_texture.clone()
    }

    /// Monotonic version that changes if the atlas grew and repacked existing glyph UVs.
    pub fn repack_version(&self) -> u64 {
        self.repack_version.load(Ordering::Relaxed)
    }

    /// The glyph of a code point (lazily rasterised on first demand for non-ASCII), or of '?' when the font lacks it.
    pub fn glyph(&self, cp: u32) -> Option<GlyphInfo> {
        let repacked = self.repack_version.load(Ordering::Relaxed) != 0;
        if !repacked && let Some(&g) = self.ascii.get(cp as usize) {
            return g.or_else(|| self.ascii.get(b'?' as usize).copied().flatten());
        }
        // Read-lock fast path for already-rasterized non-ASCII (or repacked) glyphs.
        {
            let st = self.glyphs.state.read().unwrap_or_else(|e| e.into_inner());
            if let Some(&cached) = st.map.get(&cp) {
                return cached.or_else(|| st.map.get(&('?' as u32)).copied().flatten());
            }
        }
        // Slow path: lazily rasterise this single code point on demand.
        let Some(font) = &self.font else {
            return self.ascii.get(b'?' as usize).copied().flatten();
        };
        let raster = rasterize_cp(font, &self.fallbacks, self.scale, self.pixel_size as f32, cp);
        let mut st = self.glyphs.state.write().unwrap_or_else(|e| e.into_inner());
        if let Some(&cached) = st.map.get(&cp) {
            return cached.or_else(|| st.map.get(&('?' as u32)).copied().flatten());
        }
        let Some(raster) = raster else {
            st.map.insert(cp, None);
            return st.map.get(&('?' as u32)).copied().flatten();
        };
        let mut info = st.try_pack_one(&raster);
        if info.is_none() && st.grow_and_repack() {
            self.repack_version.fetch_add(1, Ordering::Relaxed);
            info = st.try_pack_one(&raster);
        }
        if let Some(gi) = info {
            st.packed.push((cp, raster));
            st.map.insert(cp, Some(gi));
            st.has_extra = true;
            st.tex_dirty = true;
            self.glyphs.count.fetch_add(1, Ordering::Relaxed);
            Some(gi)
        } else {
            st.map.insert(cp, None);
            st.map.get(&('?' as u32)).copied().flatten()
        }
    }

    /// Kerning adjustment between two code points, in pixels.
    pub fn kerning(&self, a: u32, b: u32) -> f32 {
        let (ia, ib) = (a.wrapping_sub(0x20) as usize, b.wrapping_sub(0x20) as usize);
        if ia < ASCII_KERN && ib < ASCII_KERN && !self.ascii_kern.is_empty() {
            return self.ascii_kern[ia * ASCII_KERN + ib];
        }
        self.kerning_slow(a, b)
    }

    fn kerning_slow(&self, a: u32, b: u32) -> f32 {
        let Some(font) = &self.font else { return 0.0 };
        let id = |c: u32| char::from_u32(c).map(|c| font.glyph_id(c)).unwrap_or(GlyphId(0));
        font.kern_unscaled(id(a), id(b)) * self.scale
    }
}

type AtlasSizeMap = FastMap<i32, (u64, Option<Arc<FontAtlas>>)>;

/// Fonts by reference and their atlases by canonical key and pixel size (LRU-bounded). Process-wide like the C++
/// `FontLibrary::Get()`; the asset database is passed in to resolve font asset GUIDs.
#[derive(Default)]
pub struct FontLibrary {
    default_path: PathBuf,
    /// `font_ref -> (canonical_key, Option<FontArc>)` so fallback refs share the canonical font's atlases.
    fonts: FastMap<String, (String, Option<FontArc>)>,
    /// `canonical_key -> (pixel_size -> (lru_tick, Option<Arc<FontAtlas>>))` (no `format!` under global mutex).
    atlases: FastMap<String, AtlasSizeMap>,
    lru_clock: u64,
    atlas_count: usize,
    fallbacks: Option<Vec<FontArc>>,
}

static LIBRARY: LazyLock<Mutex<FontLibrary>> = LazyLock::new(|| Mutex::new(FontLibrary::default()));
static GENERATION: AtomicU64 = AtomicU64::new(0);

const DEFAULT_KEY: &str = "builtin:Default";

/// Last resort when the bundled font is missing, so text still shows up.
const SYSTEM_FONTS: &[&str] = &[
    "C:\\Windows\\Fonts\\segoeui.ttf",
    "C:\\Windows\\Fonts\\arial.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
];

/// Weights a bold face may replace, and the bold faces looked for next to such a file, best first.
const REGULAR_SUFFIXES: &[&str] = &["-Regular", "-Medium", "-Book", ""];
const BOLD_SUFFIXES: &[&str] = &["-SemiBold", "-Bold"];

static BOLD_FACES: LazyLock<Mutex<FastMap<String, Option<String>>>> = LazyLock::new(Default::default);

/// The bold face of a font file: `"file:<dir>/Inter-Regular.ttf"` gives `"file:<dir>/Inter-SemiBold.ttf"` when that
/// file exists. None for other references and fonts without one (text is then drawn with faux bold).
pub fn bold_face(font_ref: &str) -> Option<String> {
    let path = font_ref.strip_prefix("file:")?;
    let mut faces = BOLD_FACES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = faces.get(font_ref) {
        return f.clone(); // every bold label asks while painting
    }
    faces
        .entry(font_ref.to_owned())
        .or_insert_with(|| {
            let p = Path::new(path);
            let (stem, ext) = (p.file_stem()?.to_str()?, p.extension()?.to_str()?);
            REGULAR_SUFFIXES.iter().filter_map(|s| stem.strip_suffix(s)).find_map(|family| {
                BOLD_SUFFIXES
                    .iter()
                    .map(|b| p.with_file_name(format!("{family}{b}.{ext}")))
                    .find(|f| files::is_file(f))
                    .map(|f| format!("file:{}", f.to_string_lossy().replace('\\', "/")))
            })
        })
        .clone()
}

/// Quantizes dynamic pixel sizes (e.g. WorldSpace UI text) to discrete buckets to prevent atlas thrashing.
pub fn quantize_world_pixel_size(px: i32) -> i32 {
    let px = px.clamp(6, 128);
    let step = if px <= 24 {
        2
    } else if px <= 48 {
        4
    } else if px <= 96 {
        8
    } else {
        16
    };
    (((px + step / 2) / step) * step).clamp(6, 128)
}

/// The UI font in the source tree (`assets/fonts`), for development builds and tests.
fn repository_font() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts/Roboto-Medium.ttf")
}

fn try_file(p: &Path) -> Option<FontArc> {
    if p.as_os_str().is_empty() {
        return None;
    }
    let bytes = files::read_binary_file(p).ok().filter(|b| !b.is_empty())?;
    FontArc::try_from_vec(bytes).ok()
}

impl FontLibrary {
    /// The process-wide library (C++ `FontLibrary::Get()`).
    pub fn get() -> MutexGuard<'static, FontLibrary> {
        LIBRARY.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// File used for "builtin:Default" (and as a fallback for missing fonts).
    pub fn set_default_font(&mut self, ttf: impl AsRef<Path>) {
        self.default_path = ttf.as_ref().to_path_buf();
        self.clear();
    }
    pub fn has_default_font(&self) -> bool {
        !self.default_path.as_os_str().is_empty()
    }

    pub fn clear(&mut self) {
        self.fonts.clear();
        self.atlases.clear();
        self.atlas_count = 0;
        self.fallbacks = None;
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    /// Bumped whenever atlases or font resolver mappings change: callers with thread-local caches refresh.
    pub fn bump_generation() {
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    /// Bumped whenever atlases handed out may be replaced (`clear`): callers that keep atlases drop them.
    pub fn generation() -> u64 {
        GENERATION.load(Ordering::Relaxed)
    }

    fn load(&mut self, db: Option<&AssetDatabase>, font_ref: &str) -> (String, Option<FontArc>) {
        let key = if font_ref.is_empty() { DEFAULT_KEY } else { font_ref };
        if let Some((canon, f)) = self.fonts.get(key) {
            return (canon.clone(), f.clone());
        }
        let file = if key == DEFAULT_KEY {
            self.default_path.clone()
        } else if let Some(abs) = key.strip_prefix("file:") {
            // Absolute font file (editor UI fonts).
            PathBuf::from(abs)
        } else if !key.starts_with("builtin:")
            && let Some(db) = db
        {
            let rel = db.path_from_ref(key);
            if rel.is_empty() { PathBuf::new() } else { db.absolute_path(&rel) }
        } else {
            PathBuf::new()
        };
        let mut canon = key.to_owned();
        let mut fd = try_file(&file);
        if fd.is_none() && key != DEFAULT_KEY {
            let (def_canon, def_fd) = self.load(db, DEFAULT_KEY);
            canon = def_canon;
            fd = def_fd;
        }
        if fd.is_none() && key == DEFAULT_KEY {
            fd = SYSTEM_FONTS.iter().find_map(|f| try_file(Path::new(f)));
            // Development builds and tests: the UI font shipped in the repository (assets/fonts), for systems
            // without any of the fonts above (a Linux install without DejaVu or Liberation).
            if fd.is_none() {
                fd = try_file(&repository_font());
            }
        }
        self.fonts.insert(key.to_owned(), (canon.clone(), fd.clone()));
        (canon, fd)
    }

    fn fallback_fonts(&mut self, db: Option<&AssetDatabase>) -> Vec<FontArc> {
        if let Some(list) = &self.fallbacks {
            return list.clone();
        }
        let mut list = Vec::new();
        if let (_, Some(def)) = self.load(db, DEFAULT_KEY) {
            list.push(def);
        }
        if let Some(sys) = SYSTEM_FONTS.iter().find_map(|f| try_file(Path::new(f))) {
            list.push(sys);
        }
        if let Some(repo) = try_file(&repository_font()) {
            list.push(repo);
        }
        self.fallbacks = Some(list.clone());
        list
    }

    fn evict_lru_atlas(&mut self) {
        while self.atlas_count >= MAX_ATLASES {
            let mut victim: Option<(String, i32, bool, u64)> = None;
            for (k, sizes) in &self.atlases {
                for (&sz, (tick, atlas)) in sizes {
                    let unref = atlas.as_ref().is_none_or(|a| Arc::strong_count(a) == 1);
                    let better = match &victim {
                        None => true,
                        Some((_, _, v_unref, v_tick)) => (unref && !*v_unref) || (unref == *v_unref && *tick < *v_tick),
                    };
                    if better {
                        victim = Some((k.clone(), sz, unref, *tick));
                    }
                }
            }
            let Some((vk, vsz, _, _)) = victim else { break };
            if let Some(sizes) = self.atlases.get_mut(&vk) {
                if sizes.remove(&vsz).is_some() {
                    self.atlas_count = self.atlas_count.saturating_sub(1);
                }
                if sizes.is_empty() {
                    self.atlases.remove(&vk);
                }
            }
        }
    }

    /// `font_ref` is "", "builtin:Default", `"file:<absolute path>"` or a font asset GUID (resolved through `db`;
    /// without a database GUIDs fall back to the default font). Returns None when no font can be loaded.
    pub fn atlas(&mut self, db: Option<&AssetDatabase>, font_ref: &str, pixel_size: i32) -> Option<Arc<FontAtlas>> {
        let pixel_size = pixel_size.clamp(6, 128);
        let lookup_key = if font_ref.is_empty() { DEFAULT_KEY } else { font_ref };
        // Zero-allocation fast path when `lookup_key` is already in `atlases`.
        if let Some(sizes) = self.atlases.get_mut(lookup_key)
            && let Some((tick, cached)) = sizes.get_mut(&pixel_size)
        {
            self.lru_clock = self.lru_clock.wrapping_add(1);
            *tick = self.lru_clock;
            return cached.clone();
        }
        let (canon, font) = self.load(db, font_ref);
        if let Some(sizes) = self.atlases.get_mut(&canon)
            && let Some((tick, cached)) = sizes.get_mut(&pixel_size)
        {
            self.lru_clock = self.lru_clock.wrapping_add(1);
            *tick = self.lru_clock;
            return cached.clone();
        }
        let fallbacks = if font.is_some() { self.fallback_fonts(db) } else { Vec::new() };
        let atlas = font.and_then(|font| {
            let a = build_atlas(font, fallbacks, pixel_size);
            if a.is_none() {
                log::error(format!("Could not pack font atlas at {pixel_size} px"));
            }
            a.map(Arc::new)
        });
        if self.atlas_count >= MAX_ATLASES {
            self.evict_lru_atlas();
        }
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let tick = self.lru_clock;
        if self.atlases.entry(canon).or_default().insert(pixel_size, (tick, atlas.clone())).is_none() {
            self.atlas_count += 1;
        }
        atlas
    }
}

/// A rasterised glyph waiting to be packed.
struct Raster {
    cp: u32,
    w: usize,
    h: usize,
    /// Bitmap box relative to the pen (y down).
    x0: f32,
    y0: f32,
    coverage: Vec<u8>,
    advance: f32,
}

fn initial_atlas_size(pixel_size: i32) -> usize {
    if pixel_size <= 20 {
        256
    } else if pixel_size <= 48 {
        512
    } else if pixel_size <= 96 {
        1024
    } else {
        2048
    }
}

fn build_atlas(font: FontArc, fallbacks: Vec<FontArc>, pixel_size: i32) -> Option<FontAtlas> {
    let px = pixel_size as f32;
    let height = font.height_unscaled();
    if height <= 0.0 {
        return None;
    }
    let scale = px / height; // stbtt_ScaleForPixelHeight

    // Pre-rasterise only printable ASCII (0x20..=0x7E, 95 glyphs) synchronously; non-ASCII glyphs (Cyrillic,
    // Latin-1, symbols) rasterise lazily on demand into the same R8 shelf packer.
    let mut ascii_rasters = Vec::with_capacity(96);
    for cp in 0x20u32..=0x7Eu32 {
        if let Some(r) = rasterize_cp(&font, &fallbacks, scale, px, cp) {
            ascii_rasters.push(r);
        }
    }

    let mut size = initial_atlas_size(pixel_size);
    while size <= MAX_ATLAS_SIZE {
        let mut dyn_atlas = DynamicAtlas {
            size,
            shelf_x: ATLAS_PAD,
            shelf_y: ATLAS_PAD,
            shelf_h: 0,
            pixels: vec![0u8; size * size],
            map: FastMap::with_capacity_and_hasher(ascii_rasters.len(), Default::default()),
            packed: Vec::with_capacity(ascii_rasters.len()),
            has_extra: false,
            tex_dirty: false,
            latest_texture: Arc::new(Texture::default()),
        };
        let mut ok = true;
        for r in &ascii_rasters {
            if let Some(gi) = dyn_atlas.try_pack_one(r) {
                dyn_atlas.map.insert(r.cp, Some(gi));
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            size *= 2;
            continue;
        }
        let ascii: Vec<Option<GlyphInfo>> = (0..128u32).map(|cp| dyn_atlas.map.get(&cp).copied().flatten()).collect();
        let initial_count = ascii_rasters.len();
        for r in ascii_rasters {
            let cp = r.cp;
            dyn_atlas.packed.push((cp, r));
        }
        let texture = make_r8_texture(size, dyn_atlas.pixels.clone());
        dyn_atlas.latest_texture = texture.clone();

        let (asc, desc, gap) = (font.ascent_unscaled(), font.descent_unscaled(), font.line_gap_unscaled());
        let ids: Vec<GlyphId> = (0..ASCII_KERN as u32).map(|i| font.glyph_id(char::from(0x20 + i as u8))).collect();
        let mut ascii_kern = vec![0.0; ASCII_KERN * ASCII_KERN];
        for (ia, &ga) in ids.iter().enumerate() {
            for (ib, &gb) in ids.iter().enumerate() {
                ascii_kern[ia * ASCII_KERN + ib] = font.kern_unscaled(ga, gb) * scale;
            }
        }
        return Some(FontAtlas {
            pixel_size,
            ascent: asc * scale,
            descent: -desc * scale,
            line_height: (asc - desc + gap) * scale,
            texture,
            glyphs: GlyphTable { count: AtomicUsize::new(initial_count), state: RwLock::new(dyn_atlas) },
            font: Some(font),
            fallbacks,
            scale,
            ascii,
            ascii_kern,
            repack_version: AtomicU64::new(0),
        });
    }
    None
}

/// Decodes one UTF-8 code point starting at byte `i` of `s`, advancing `i` (C++ `NextCodepoint`).
pub fn next_codepoint(s: &str, i: &mut usize) -> u32 {
    let b = s.as_bytes();
    let c = b[*i];
    *i += 1;
    if c < 0x80 {
        return c as u32;
    }
    let extra = if c >= 0xF0 {
        3
    } else if c >= 0xE0 {
        2
    } else if c >= 0xC0 {
        1
    } else {
        0
    };
    let mut cp = match extra {
        3 => (c & 0x07) as u32,
        2 => (c & 0x0F) as u32,
        1 => (c & 0x1F) as u32,
        _ => c as u32,
    };
    for _ in 0..extra {
        if *i >= b.len() {
            break;
        }
        cp = (cp << 6) | (b[*i] & 0x3F) as u32;
        *i += 1;
    }
    cp
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextMetrics {
    pub width: f32,
    pub height: f32,
    pub lines: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_font_is_a_fallback_everywhere() {
        assert!(try_file(&repository_font()).is_some(), "{}", repository_font().display());
    }

    #[test]
    fn fallback_font_populates_cyrillic_glyphs() {
        let mut lib = FontLibrary::default();
        let atlas = lib.atlas(None, "", 24).expect("default atlas");
        // Cyrillic 'А' (U+0410) is rasterised lazily on demand directly from the fallback font rather than '?'.
        let g = atlas.glyph(0x0410);
        assert!(g.is_some(), "expected Cyrillic glyph U+0410 from atlas");
        assert_ne!(g, atlas.glyph('?' as u32), "expected real Cyrillic glyph rather than '?' fallback");
        assert!(atlas.glyphs.contains_key(&0x0410), "expected Cyrillic glyph U+0410 cached in atlas");
    }
}
