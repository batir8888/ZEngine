//! Source preview in the asset inspector: the start of a script, shader or text file, syntax-colored and
//! monospaced, as Unity shows imported text assets. The highlighter is line based (block comments and open XML
//! tags carry over to the next line) and only colors: it never needs to understand the code.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::SystemTime;

use zengine_assets::{AssetRecord, AssetType};
use zengine_math::Color;

use zengine_editor_core::app::EditorApp;
use zengine_editor_core::imtk::ui::{self, CodeText};

/// Lines past this are left out of the preview (the file opens in the IDE).
const MAX_LINES: usize = 600;
/// Bytes read at most.
const MAX_BYTES: usize = 96 * 1024;
const TAB: &str = "    ";
const FONT_SIZE: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    CSharp,
    Hlsl,
    Json,
    Xml,
    Uss,
    Markdown,
    Plain,
}

impl Lang {
    /// The language of a file by extension (with or without the dot, any case).
    pub fn of(path: &str) -> Lang {
        let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "cs" => Lang::CSharp,
            "hlsl" | "shader" | "compute" | "cginc" | "hlslinc" => Lang::Hlsl,
            "json" | "asmdef" | "asmref" | "inputactions" | "mixer" => Lang::Json,
            "uxml" | "xml" => Lang::Xml,
            "uss" => Lang::Uss,
            "md" => Lang::Markdown,
            _ => Lang::Plain,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Text,
    Keyword,
    Type,
    Str,
    Number,
    Comment,
    Preproc,
    /// JSON keys, XML attributes, USS properties.
    Key,
    /// XML element names.
    Tag,
}

/// What an unfinished line leaves open for the next one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LexState {
    block_comment: bool,
    xml_tag: bool,
    /// USS brace depth (properties inside, selectors outside).
    depth: i32,
    /// Markdown fenced code block.
    fence: bool,
}

const CS_KEYWORDS: &[&str] = &[
    "abstract",
    "as",
    "async",
    "await",
    "base",
    "break",
    "case",
    "catch",
    "checked",
    "class",
    "const",
    "continue",
    "default",
    "delegate",
    "do",
    "else",
    "enum",
    "event",
    "explicit",
    "extern",
    "false",
    "finally",
    "fixed",
    "for",
    "foreach",
    "get",
    "goto",
    "if",
    "implicit",
    "in",
    "init",
    "interface",
    "internal",
    "is",
    "lock",
    "namespace",
    "new",
    "null",
    "operator",
    "out",
    "override",
    "params",
    "partial",
    "private",
    "protected",
    "public",
    "readonly",
    "record",
    "ref",
    "return",
    "sealed",
    "set",
    "sizeof",
    "stackalloc",
    "static",
    "struct",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "unchecked",
    "unsafe",
    "using",
    "value",
    "var",
    "virtual",
    "volatile",
    "when",
    "where",
    "while",
    "yield",
];
const CS_TYPES: &[&str] = &[
    "bool", "byte", "char", "decimal", "double", "dynamic", "float", "int", "long", "object", "sbyte", "short",
    "string", "uint", "ulong", "ushort", "void", "nint", "nuint",
];
const HLSL_KEYWORDS: &[&str] = &[
    "break",
    "case",
    "cbuffer",
    "const",
    "continue",
    "default",
    "discard",
    "do",
    "else",
    "false",
    "for",
    "groupshared",
    "if",
    "in",
    "inline",
    "inout",
    "out",
    "packoffset",
    "register",
    "return",
    "sampler",
    "static",
    "struct",
    "switch",
    "tbuffer",
    "true",
    "typedef",
    "uniform",
    "while",
    "nointerpolation",
    "linear",
    "centroid",
    "precise",
    // ShaderLab
    "Shader",
    "Properties",
    "SubShader",
    "Pass",
    "Tags",
    "Name",
    "Cull",
    "ZWrite",
    "ZTest",
    "Blend",
    "BlendOp",
    "ColorMask",
    "Stencil",
    "LOD",
    "Fallback",
    "CustomEditor",
    "HLSLPROGRAM",
    "ENDHLSL",
    "CGPROGRAM",
    "ENDCG",
    "HLSLINCLUDE",
    "CGINCLUDE",
    "Off",
    "On",
    "Back",
    "Front",
    "LEqual",
    "Always",
];
const HLSL_TYPES: &[&str] = &[
    "bool",
    "int",
    "uint",
    "dword",
    "half",
    "float",
    "double",
    "min16float",
    "void",
    "matrix",
    "vector",
    "Texture1D",
    "Texture2D",
    "Texture3D",
    "TextureCube",
    "Texture2DArray",
    "RWTexture2D",
    "RWTexture3D",
    "Buffer",
    "RWBuffer",
    "StructuredBuffer",
    "RWStructuredBuffer",
    "ByteAddressBuffer",
    "RWByteAddressBuffer",
    "SamplerState",
    "SamplerComparisonState",
    "Color",
    "Range",
    "Vector",
    "Float",
    "Int",
    "2D",
    "3D",
    "Cube",
];

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}
fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// HLSL vector and matrix types (float3, half4x4, int2...).
fn is_hlsl_vector(w: &str) -> bool {
    let base = w.trim_end_matches(|c: char| c.is_ascii_digit() || c == 'x');
    base.len() < w.len() && HLSL_TYPES.contains(&base)
}

/// End (exclusive) of a quoted string starting at `i` (the quote), honoring backslash escapes.
fn string_end(b: &[u8], i: usize) -> usize {
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() {
        if b[j] == b'\\' {
            j += 2;
            continue;
        }
        if b[j] == q {
            return j + 1;
        }
        j += 1;
    }
    b.len()
}

/// Byte length of the UTF-8 character at `i`.
fn char_len(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(1, char::len_utf8)
}

/// Colored spans (start, end, token) covering `line`; `state` carries over to the next line.
pub fn highlight(lang: Lang, line: &str, state: &mut LexState) -> Vec<(usize, usize, Tok)> {
    let mut out: Vec<(usize, usize, Tok)> = Vec::new();
    let mut push = |s: usize, e: usize, t: Tok| {
        if e <= s {
            return;
        }
        match out.last_mut() {
            Some(last) if last.2 == t && last.1 == s => last.1 = e,
            _ => out.push((s, e, t)),
        }
    };
    let b = line.as_bytes();
    let n = b.len();
    let mut i = 0;
    match lang {
        Lang::Plain => push(0, n, Tok::Text),
        Lang::Markdown => {
            let t = line.trim_start();
            if t.starts_with("```") {
                state.fence = !state.fence;
                push(0, n, Tok::Preproc);
            } else if state.fence {
                push(0, n, Tok::Str);
            } else if t.starts_with('#') {
                push(0, n, Tok::Keyword);
            } else {
                while i < n {
                    if b[i] == b'`' {
                        let e = line[i + 1..].find('`').map_or(n, |k| i + 1 + k + 1);
                        push(i, e, Tok::Str);
                        i = e;
                    } else {
                        let l = char_len(line, i);
                        push(i, i + l, Tok::Text);
                        i += l;
                    }
                }
            }
        }
        Lang::CSharp | Lang::Hlsl | Lang::Json | Lang::Uss => {
            while i < n {
                if state.block_comment {
                    let e = line[i..].find("*/").map_or(n, |k| i + k + 2);
                    state.block_comment = e == n && !line[i..].ends_with("*/");
                    push(i, e, Tok::Comment);
                    i = e;
                    continue;
                }
                let c = b[i];
                let next = b.get(i + 1).copied().unwrap_or(0);
                if c == b'/' && next == b'/' && lang != Lang::Uss {
                    push(i, n, Tok::Comment);
                    break;
                }
                if c == b'/' && next == b'*' {
                    let e = line[i + 2..].find("*/").map_or(n, |k| i + 2 + k + 2);
                    state.block_comment = e == n && !line[i + 2..].contains("*/");
                    push(i, e, Tok::Comment);
                    i = e;
                    continue;
                }
                if c == b'#' && matches!(lang, Lang::CSharp | Lang::Hlsl) && line[..i].trim().is_empty() {
                    push(i, n, Tok::Preproc);
                    break;
                }
                if c == b'"' || (c == b'\'' && lang != Lang::Json) {
                    let e = string_end(b, i);
                    // A JSON string followed by ':' is a key.
                    let key = lang == Lang::Json && line[e..].trim_start().starts_with(':');
                    push(i, e, if key { Tok::Key } else { Tok::Str });
                    i = e;
                    continue;
                }
                if lang == Lang::CSharp && (c == b'@' || c == b'$') && next == b'"' {
                    let e = string_end(b, i + 1);
                    push(i, e, Tok::Str);
                    i = e;
                    continue;
                }
                if lang == Lang::Uss {
                    match c {
                        b'{' => state.depth += 1,
                        b'}' => state.depth = (state.depth - 1).max(0),
                        _ => {}
                    }
                    if c == b'#' && state.depth > 0 {
                        let mut e = i + 1;
                        while e < n && b[e].is_ascii_hexdigit() {
                            e += 1;
                        }
                        push(i, e, Tok::Number);
                        i = e;
                        continue;
                    }
                    if (c == b'.' || c == b'#' || c == b':') && state.depth == 0 && is_ident_start(next) {
                        let mut e = i + 1;
                        while e < n && (is_ident(b[e]) || b[e] == b'-') {
                            e += 1;
                        }
                        push(i, e, Tok::Type);
                        i = e;
                        continue;
                    }
                    if c == b'-' && next == b'-' {
                        let mut e = i + 2;
                        while e < n && (is_ident(b[e]) || b[e] == b'-') {
                            e += 1;
                        }
                        push(i, e, Tok::Key);
                        i = e;
                        continue;
                    }
                }
                let negative = c == b'-' && next.is_ascii_digit() && lang == Lang::Json;
                if c.is_ascii_digit() || negative || (c == b'.' && next.is_ascii_digit()) {
                    let mut e = i + 1;
                    while e < n && (is_ident(b[e]) || b[e] == b'.' || b[e] == b'%') {
                        e += 1;
                    }
                    push(i, e, Tok::Number);
                    i = e;
                    continue;
                }
                if is_ident_start(c) || (lang == Lang::Uss && c == b'-' && is_ident_start(next)) {
                    let mut e = i + 1;
                    while e < n && (is_ident(b[e]) || (lang == Lang::Uss && b[e] == b'-')) {
                        e += 1;
                    }
                    let w = &line[i..e];
                    let t = match lang {
                        Lang::CSharp if CS_KEYWORDS.contains(&w) => Tok::Keyword,
                        Lang::CSharp if CS_TYPES.contains(&w) => Tok::Type,
                        Lang::Hlsl if HLSL_KEYWORDS.contains(&w) => Tok::Keyword,
                        Lang::Hlsl if HLSL_TYPES.contains(&w) || is_hlsl_vector(w) => Tok::Type,
                        Lang::Hlsl if w.starts_with("SV_") => Tok::Type,
                        Lang::Json if matches!(w, "true" | "false" | "null") => Tok::Keyword,
                        Lang::Uss if state.depth > 0 && line[e..].trim_start().starts_with(':') => Tok::Key,
                        Lang::Uss if state.depth == 0 => Tok::Keyword,
                        _ => Tok::Text,
                    };
                    push(i, e, t);
                    i = e;
                    continue;
                }
                let l = char_len(line, i);
                push(i, i + l, Tok::Text);
                i += l;
            }
        }
        Lang::Xml => {
            while i < n {
                if state.block_comment {
                    let e = line[i..].find("-->").map_or(n, |k| i + k + 3);
                    state.block_comment = !line[i..e].ends_with("-->");
                    push(i, e, Tok::Comment);
                    i = e;
                    continue;
                }
                if state.xml_tag {
                    let c = b[i];
                    if c == b'>'
                        || (c == b'/' && b.get(i + 1) == Some(&b'>'))
                        || (c == b'?' && b.get(i + 1) == Some(&b'>'))
                    {
                        let e = if c == b'>' { i + 1 } else { i + 2 };
                        push(i, e, Tok::Tag);
                        state.xml_tag = false;
                        i = e;
                    } else if c == b'"' || c == b'\'' {
                        let e = string_end(b, i);
                        push(i, e, Tok::Str);
                        i = e;
                    } else if is_ident_start(c) {
                        let mut e = i + 1;
                        while e < n && (is_ident(b[e]) || matches!(b[e], b':' | b'-' | b'.')) {
                            e += 1;
                        }
                        push(i, e, Tok::Key);
                        i = e;
                    } else {
                        let l = char_len(line, i);
                        push(i, i + l, Tok::Text);
                        i += l;
                    }
                    continue;
                }
                if line[i..].starts_with("<!--") {
                    state.block_comment = true;
                    let e = line[i + 4..].find("-->").map_or(n, |k| i + 4 + k + 3);
                    state.block_comment = !line[i..e].ends_with("-->");
                    push(i, e, Tok::Comment);
                    i = e;
                    continue;
                }
                if b[i] == b'<' {
                    let mut e = i + 1;
                    if e < n && matches!(b[e], b'/' | b'?' | b'!') {
                        e += 1;
                    }
                    while e < n && (is_ident(b[e]) || matches!(b[e], b':' | b'-' | b'.')) {
                        e += 1;
                    }
                    push(i, e, Tok::Tag);
                    state.xml_tag = true;
                    i = e;
                    continue;
                }
                let l = char_len(line, i);
                push(i, i + l, Tok::Text);
                i += l;
            }
        }
    }
    out
}

fn color(t: Tok) -> Color {
    let rgb = |r: u8, g: u8, b: u8| Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0);
    match t {
        Tok::Text => rgb(212, 212, 212),
        Tok::Keyword => rgb(86, 156, 214),
        Tok::Type => rgb(78, 201, 176),
        Tok::Str => rgb(206, 145, 120),
        Tok::Number => rgb(181, 206, 168),
        Tok::Comment => rgb(106, 153, 85),
        Tok::Preproc => rgb(197, 134, 192),
        Tok::Key => rgb(156, 220, 254),
        Tok::Tag => rgb(86, 156, 214),
    }
}

/// A monospaced system font (`"file:<path>"`), or "" (the UI font) when none is installed.
fn mono_font() -> &'static str {
    static FONT: OnceLock<String> = OnceLock::new();
    FONT.get_or_init(|| {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        let fonts = Path::new(&windir).join("Fonts");
        let candidates = [
            fonts.join("consola.ttf"),
            fonts.join("CascadiaMono.ttf"),
            fonts.join("cour.ttf"),
            PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
            PathBuf::from("/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf"),
            PathBuf::from("/usr/share/fonts/TTF/DejaVuSansMono.ttf"),
            PathBuf::from("/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf"),
            PathBuf::from("/usr/share/fonts/liberation-mono/LiberationMono-Regular.ttf"),
            PathBuf::from("/System/Library/Fonts/Menlo.ttc"),
            PathBuf::from("/System/Library/Fonts/Monaco.ttf"),
        ];
        candidates.iter().find(|p| p.is_file()).map(|p| format!("file:{}", p.display())).unwrap_or_default()
    })
}

/// A file's preview: the colored lines and what was left out.
pub struct Preview {
    pub code: Rc<CodeText>,
    /// Names the content for the code view (path, size and modification time).
    pub key: String,
    /// Lines in the file when all of it was read, else None.
    pub total_lines: Option<usize>,
    pub binary: bool,
}

/// Colored lines of `text` (tabs expanded, line ends dropped), at most `max_lines`.
pub fn colorize(lang: Lang, text: &str, max_lines: usize) -> Vec<Vec<(String, Color)>> {
    let mut state = LexState::default();
    text.lines()
        .take(max_lines)
        .map(|raw| {
            let line = raw.replace('\t', TAB);
            highlight(lang, &line, &mut state).into_iter().map(|(s, e, t)| (line[s..e].to_owned(), color(t))).collect()
        })
        .collect()
}

fn load_preview(path: &Path, lang: Lang, key: String) -> Option<Preview> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
    let binary = bytes.iter().take(8192).any(|&c| c == 0);
    let whole = bytes.len() <= MAX_BYTES;
    bytes.truncate(MAX_BYTES);
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if !whole && let Some(cut) = text.rfind('\n') {
        text.truncate(cut); // no half line at the end
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let total = text.lines().count();
    let lines = if binary { Vec::new() } else { colorize(lang, text, MAX_LINES) };
    let code = Rc::new(CodeText { font: mono_font().to_owned(), font_size: FONT_SIZE, lines });
    Some(Preview { code, key, total_lines: whole.then_some(total), binary })
}

thread_local! {
    /// The preview shown last (the inspector draws every frame; the file is read again only when it changes).
    static CACHE: RefCell<Option<Rc<Preview>>> = const { RefCell::new(None) };
}

/// The preview of a file, cached while its size and modification time stay the same.
pub fn preview(path: &Path) -> Option<Rc<Preview>> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
    let key = format!("{}|{}|{}", path.display(), meta.len(), modified.map_or(0, |d| d.as_nanos()));
    if let Some(p) = CACHE.with_borrow(|c| c.clone().filter(|p| p.key == key)) {
        return Some(p);
    }
    let p = Rc::new(load_preview(path, Lang::of(&path.to_string_lossy()), key)?);
    CACHE.with_borrow_mut(|c| *c = Some(p.clone()));
    Some(p)
}

/// Assets whose text is worth reading in the inspector.
pub fn has_preview(rec: &AssetRecord) -> bool {
    let graph = rec.path.ends_with(".shadergraph") || rec.path.ends_with(".shadersubgraph");
    match rec.asset_type {
        AssetType::Script
        | AssetType::ComputeShader
        | AssetType::Text
        | AssetType::StyleSheet
        | AssetType::VisualTreeAsset => true,
        AssetType::Shader => !graph,
        _ => false,
    }
}

pub(crate) trait CodePreviewExt {
    fn draw_code_preview(&mut self, rec: &AssetRecord);
}

impl CodePreviewExt for EditorApp {
    /// The "Preview" section of a text asset's inspector.
    fn draw_code_preview(&mut self, rec: &AssetRecord) {
        let abs = self.db().absolute_path(&rec.path);
        let Some(p) = preview(&abs) else { return };
        ui::separator_text("Preview");
        if p.binary {
            ui::text_disabled("Binary file: no preview.");
            return;
        }
        if p.code.lines.is_empty() {
            ui::text_disabled("Empty file.");
            return;
        }
        ui::code_view(&p.key, p.code.clone());
        let shown = p.code.lines.len();
        match p.total_lines {
            Some(total) if total > shown => ui::text_disabled(&format!("First {shown} of {total} lines.")),
            None => ui::text_disabled(&format!("First {shown} lines (the file is larger than the preview).")),
            _ => {}
        }
    }
}

pub fn draw_code_preview(app: &mut EditorApp, rec: &AssetRecord) {
    <EditorApp as CodePreviewExt>::draw_code_preview(app, rec);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(lang: Lang, lines: &[&str]) -> Vec<Vec<(String, Tok)>> {
        let mut st = LexState::default();
        lines
            .iter()
            .map(|l| highlight(lang, l, &mut st).into_iter().map(|(s, e, t)| (l[s..e].to_owned(), t)).collect())
            .collect()
    }

    fn has(line: &[(String, Tok)], text: &str, t: Tok) -> bool {
        line.iter().any(|(s, k)| s == text && *k == t)
    }

    #[test]
    fn spans_cover_the_line() {
        let samples = [
            (Lang::CSharp, "public class Foo : Bar { int x = 42; } // done"),
            (Lang::Hlsl, "float4 frag(v2f i) : SV_Target { return tex2D(_Main, i.uv) * 0.5; }"),
            (Lang::Json, r#"{ "name": "Player", "speed": -1.5e3, "on": true }"#),
            (Lang::Xml, r#"<ui:Button name="ok" text="Привет" />"#),
            (Lang::Uss, ".panel > Button:hover { color: #FF8800; width: 50%; }"),
            (Lang::Markdown, "Use `cargo test` here — ünïcode"),
        ];
        for (lang, line) in samples {
            let spans = highlight(lang, line, &mut LexState::default());
            let mut at = 0;
            for &(s, e, _) in &spans {
                assert_eq!(s, at, "{lang:?}: gap in {spans:?}");
                assert!(line.is_char_boundary(s) && line.is_char_boundary(e));
                at = e;
            }
            assert_eq!(at, line.len(), "{lang:?}");
        }
    }

    #[test]
    fn csharp() {
        let t = toks(
            Lang::CSharp,
            &[
                "#region Fields",
                "public float speed = 2.5f; // m/s",
                "string s = \"a \\\" b\"; /* start",
                "still comment */ return null;",
                "var p = $\"{x}\" + @\"c:\\dir\";",
            ],
        );
        assert!(has(&t[0], "#region Fields", Tok::Preproc));
        assert!(has(&t[1], "public", Tok::Keyword) && has(&t[1], "float", Tok::Type));
        assert!(has(&t[1], "2.5f", Tok::Number) && has(&t[1], "// m/s", Tok::Comment));
        assert!(t[1].iter().any(|(s, k)| s.contains("speed") && *k == Tok::Text));
        assert!(has(&t[2], "\"a \\\" b\"", Tok::Str) && has(&t[2], "/* start", Tok::Comment));
        assert!(has(&t[3], "still comment */", Tok::Comment) && has(&t[3], "return", Tok::Keyword));
        assert!(has(&t[4], "$\"{x}\"", Tok::Str) && has(&t[4], "@\"c:\\dir\"", Tok::Str));
    }

    #[test]
    fn hlsl_json_xml_uss() {
        let h = toks(Lang::Hlsl, &["float3x3 m; half4 c : SV_Target;", "    Cull Back"]);
        assert!(has(&h[0], "float3x3", Tok::Type) && has(&h[0], "half4", Tok::Type));
        assert!(has(&h[0], "SV_Target", Tok::Type) && has(&h[1], "Cull", Tok::Keyword));

        let j = toks(Lang::Json, &[r#"  "speed" : 3, "tag": "fast", "x": null"#]);
        assert!(has(&j[0], "\"speed\"", Tok::Key) && has(&j[0], "\"fast\"", Tok::Str));
        assert!(has(&j[0], "3", Tok::Number) && has(&j[0], "null", Tok::Keyword));

        let x = toks(Lang::Xml, &["<!-- a", "b --><ui:Label", r#"  text="hi" /> body"#]);
        assert!(has(&x[0], "<!-- a", Tok::Comment) && has(&x[1], "b -->", Tok::Comment));
        assert!(has(&x[1], "<ui:Label", Tok::Tag));
        assert!(has(&x[2], "text", Tok::Key) && has(&x[2], "\"hi\"", Tok::Str) && has(&x[2], "/>", Tok::Tag));
        assert!(has(&x[2], " body", Tok::Text));

        let u = toks(Lang::Uss, &[".root Label:hover {", "  color: #fff;", "  --accent: 4px;", "}"]);
        assert!(has(&u[0], ".root", Tok::Type) && has(&u[0], ":hover", Tok::Type) && has(&u[0], "Label", Tok::Keyword));
        assert!(has(&u[1], "color", Tok::Key) && has(&u[1], "#fff", Tok::Number));
        assert!(has(&u[2], "--accent", Tok::Key) && has(&u[2], "4px", Tok::Number));
    }

    #[test]
    fn preview_limits() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("Big.cs");
        let text: String = (0..1000).map(|i| format!("\tint x{i} = {i};\n")).collect();
        std::fs::write(&f, &text).unwrap();
        let p = preview(&f).expect("preview");
        assert_eq!((p.code.lines.len(), p.total_lines), (MAX_LINES, Some(1000)));
        assert!(!p.binary && p.code.lines[0][0].0.starts_with(TAB));
        // Cached while unchanged, read again when it changes.
        assert!(Rc::ptr_eq(&p, &preview(&f).unwrap()));
        std::fs::write(&f, "int y;\n").unwrap();
        let q = preview(&f).unwrap();
        assert!(q.key != p.key && q.code.lines.len() == 1 && q.total_lines == Some(1));

        let bin = dir.path().join("data.txt");
        std::fs::write(&bin, [1u8, 0, 2, 3]).unwrap();
        assert!(preview(&bin).unwrap().binary);
        let huge = dir.path().join("huge.txt");
        std::fs::write(&huge, "x\n".repeat(MAX_BYTES)).unwrap();
        assert_eq!(preview(&huge).unwrap().total_lines, None);
    }
}
