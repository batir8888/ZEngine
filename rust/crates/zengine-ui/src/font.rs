//! TrueType fonts rasterised into glyph atlases (C++ Font.h / Font.cpp), used by the UI systems.
//!
//! C++ used stb_truetype; this port uses ab_glyph. Metrics follow stb: the scale maps ascent - descent to the
//! pixel size, advances and kerning are scaled font units, glyph quads are the pixel-aligned bitmap boxes.
//! The rasterised coverage differs slightly from stb.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use ab_glyph::{Font, FontArc, GlyphId, PxScale, point};
use zengine_assets::{AssetDatabase, Texture};
use zengine_core::{FastMap, files, log};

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

/// One font rasterised at one pixel size. The texture is RGBA with white colour and the coverage in alpha.
#[derive(Default)]
pub struct FontAtlas {
    pub pixel_size: i32,
    /// Pixels above the baseline (positive).
    pub ascent: f32,
    /// Pixels below the baseline (positive).
    pub descent: f32,
    /// Baseline-to-baseline distance.
    pub line_height: f32,
    pub texture: Arc<Texture>,
    pub glyphs: FastMap<u32, GlyphInfo>,
    /// The font (for kerning) and its font-unit -> pixel scale.
    font: Option<FontArc>,
    scale: f32,
    /// Fast paths for text layout: the glyphs of code points below 128, and the kerning of printable ASCII
    /// pairs (`ASCII_KERN` x `ASCII_KERN`, pixels).
    ascii: Vec<Option<GlyphInfo>>,
    ascii_kern: Vec<f32>,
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

impl FontAtlas {
    /// The glyph of a code point, or of '?' when the font lacks it.
    pub fn glyph(&self, cp: u32) -> Option<&GlyphInfo> {
        if let Some(g) = self.ascii.get(cp as usize) {
            return g.as_ref().or_else(|| self.ascii[b'?' as usize].as_ref());
        }
        self.glyphs.get(&cp).or_else(|| self.glyphs.get(&('?' as u32)))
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

/// Fonts by reference and their atlases by reference and size. Process-wide like the C++ `FontLibrary::Get()`;
/// the asset database is passed in to resolve font asset GUIDs.
#[derive(Default)]
pub struct FontLibrary {
    default_path: PathBuf,
    fonts: FastMap<String, Option<FontArc>>,
    atlases: FastMap<String, Option<Arc<FontAtlas>>>,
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

/// Candidate code points: Latin, Latin-1, Latin Extended-A, Cyrillic, a few symbols.
const CANDIDATES: &[(u32, u32)] =
    &[(0x20, 0x7E), (0xA0, 0xFF), (0x100, 0x17F), (0x400, 0x4FF), (0x2010, 0x2027), (0x20AC, 0x20AC), (0x2190, 0x2193)];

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
        self.fallbacks = None;
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    /// Bumped whenever atlases handed out may be replaced (`clear`): callers that keep atlases drop them.
    pub fn generation() -> u64 {
        GENERATION.load(Ordering::Relaxed)
    }

    fn load(&mut self, db: Option<&AssetDatabase>, font_ref: &str) -> Option<FontArc> {
        let key = if font_ref.is_empty() { DEFAULT_KEY } else { font_ref };
        if let Some(f) = self.fonts.get(key) {
            return f.clone();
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
        let mut fd = try_file(&file);
        if fd.is_none() && key != DEFAULT_KEY {
            fd = self.load(db, DEFAULT_KEY);
        }
        if fd.is_none() && key == DEFAULT_KEY {
            fd = SYSTEM_FONTS.iter().find_map(|f| try_file(Path::new(f)));
            // Development builds and tests: the UI font shipped in the repository (assets/fonts), for systems
            // without any of the fonts above (a Linux install without DejaVu or Liberation).
            if fd.is_none() {
                fd = try_file(&repository_font());
            }
        }
        self.fonts.insert(key.to_owned(), fd.clone());
        fd
    }

    fn fallback_fonts(&mut self, db: Option<&AssetDatabase>) -> Vec<FontArc> {
        if let Some(list) = &self.fallbacks {
            return list.clone();
        }
        let mut list = Vec::new();
        if let Some(def) = self.load(db, DEFAULT_KEY) {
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

    /// `font_ref` is "", "builtin:Default", `"file:<absolute path>"` or a font asset GUID (resolved through `db`;
    /// without a database GUIDs fall back to the default font). Returns None when no font can be loaded.
    pub fn atlas(&mut self, db: Option<&AssetDatabase>, font_ref: &str, pixel_size: i32) -> Option<Arc<FontAtlas>> {
        let pixel_size = pixel_size.clamp(6, 128);
        let key = format!("{}@{}", if font_ref.is_empty() { DEFAULT_KEY } else { font_ref }, pixel_size);
        if let Some(a) = self.atlases.get(&key) {
            return a.clone();
        }
        let font = self.load(db, font_ref);
        let fallbacks = if font.is_some() { self.fallback_fonts(db) } else { Vec::new() };
        let atlas = font.and_then(|font| {
            let a = build_atlas(font, &fallbacks, pixel_size);
            if a.is_none() {
                log::error(format!("Could not pack font atlas at {pixel_size} px"));
            }
            a.map(Arc::new)
        });
        self.atlases.insert(key, atlas.clone());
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

fn build_atlas(font: FontArc, fallbacks: &[FontArc], pixel_size: i32) -> Option<FontAtlas> {
    let px = pixel_size as f32;
    let height = font.height_unscaled();
    if height <= 0.0 {
        return None;
    }
    let scale = px / height; // stbtt_ScaleForPixelHeight

    // Rasterise every available candidate code point (stb packs with oversampling 1).
    // Missing code points fall back to the fallback font chain (e.g. Cyrillic in a Latin-only font).
    let mut glyphs = Vec::new();
    for &(lo, hi) in CANDIDATES {
        for cp in lo..=hi {
            let Some(c) = char::from_u32(cp) else { continue };
            let primary_id = font.glyph_id(c);
            let (src_font, id, src_scale) = if primary_id.0 != 0 || cp == 0x20 {
                (&font, primary_id, scale)
            } else if let Some((fb, fb_id, fb_h)) = fallbacks.iter().find_map(|fb| {
                let id = fb.glyph_id(c);
                let h = fb.height_unscaled();
                (id.0 != 0 && h > 0.0).then_some((fb, id, h))
            }) {
                (fb, fb_id, px / fb_h)
            } else {
                continue;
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
            glyphs.push(r);
        }
    }

    // Shelf packing with one pixel of padding, trying growing atlas sizes like the C++ code.
    for size in [512usize, 1024, 2048, 4096] {
        let Some(places) = pack(&glyphs, size) else { continue };
        let mut rgba = [255u8, 255, 255, 0].repeat(size * size);
        let inv = 1.0 / size as f32;
        let mut infos = FastMap::with_capacity_and_hasher(glyphs.len(), Default::default());
        for (g, &(x, y)) in glyphs.iter().zip(&places) {
            for row in 0..g.h {
                for col in 0..g.w {
                    rgba[((y + row) * size + x + col) * 4 + 3] = g.coverage[row * g.w + col];
                }
            }
            infos.insert(
                g.cp,
                GlyphInfo {
                    u0: x as f32 * inv,
                    v0: y as f32 * inv,
                    u1: (x + g.w) as f32 * inv,
                    v1: (y + g.h) as f32 * inv,
                    x0: g.x0,
                    y0: g.y0,
                    x1: g.x0 + g.w as f32,
                    y1: g.y0 + g.h as f32,
                    advance: g.advance,
                },
            );
        }
        let texture = Texture {
            name: "FontAtlas".into(),
            width: size as i32,
            height: size as i32,
            source_width: size as i32,
            source_height: size as i32,
            srgb: false,
            mipmaps: false,
            rgba,
            ..Default::default()
        };
        let (asc, desc, gap) = (font.ascent_unscaled(), font.descent_unscaled(), font.line_gap_unscaled());
        let ascii = (0..128u32).map(|cp| infos.get(&cp).copied()).collect();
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
            texture: Arc::new(texture),
            glyphs: infos,
            font: Some(font),
            scale,
            ascii,
            ascii_kern,
        });
    }
    None
}

/// Top-left positions of the glyph boxes in a `size` x `size` atlas, or None when they do not fit.
fn pack(glyphs: &[Raster], size: usize) -> Option<Vec<(usize, usize)>> {
    const PAD: usize = 1;
    let (mut x, mut y, mut shelf) = (PAD, PAD, 0usize);
    let mut out = Vec::with_capacity(glyphs.len());
    for g in glyphs {
        if g.w + 2 * PAD > size || g.h + 2 * PAD > size {
            return None;
        }
        if x + g.w + PAD > size {
            x = PAD;
            y += shelf + PAD;
            shelf = 0;
        }
        if y + g.h + PAD > size {
            return None;
        }
        out.push((x, y));
        x += g.w + PAD;
        shelf = shelf.max(g.h);
    }
    Some(out)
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
        // Cyrillic 'А' (U+0410) must be present directly in glyphs rather than falling back to '?'.
        assert!(atlas.glyphs.contains_key(&0x0410), "expected Cyrillic glyph U+0410 in atlas");
    }
}
