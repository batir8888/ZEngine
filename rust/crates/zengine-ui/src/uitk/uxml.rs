//! UXML documents (VisualTreeAsset), style sheet loading and the element factory (UITKUxml.cpp).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use zengine_assets::AssetDatabase;
use zengine_core::{Json, log_warn};

use super::controls::{TemplateContainer, register_builtin_elements};
use super::element::{Element, Owned, VisualElement};
use super::style::StyleSheet;

// ------------------------------------------------------------------ factory

/// Element constructor for a UXML type name.
pub type ElementFactory = Rc<dyn Fn() -> Owned>;

thread_local! {
    static FACTORIES: RefCell<HashMap<String, ElementFactory>> = RefCell::new(HashMap::new());
    static BUILTINS: Cell<bool> = const { Cell::new(false) };
}

/// Registers a UXML element type (custom elements register here).
pub fn register_element(type_name: &str, f: impl Fn() -> Owned + 'static) {
    FACTORIES.with(|m| m.borrow_mut().insert(type_name.to_string(), Rc::new(f)));
}

fn ensure_builtins() {
    if !BUILTINS.with(|b| b.replace(true)) {
        register_builtin_elements();
    }
}

/// Creates an element by UXML type name. Qualified names ("UnityEngine.UIElements.Button") fall back to the
/// last segment.
pub fn create_element(type_name: &str) -> Option<Owned> {
    ensure_builtins();
    let f = FACTORIES.with(|m| m.borrow().get(type_name).cloned());
    match f {
        Some(f) => Some(f()),
        None => type_name.rfind('.').and_then(|dot| create_element(&type_name[dot + 1..])),
    }
}

pub fn registered_element_types() -> Vec<String> {
    ensure_builtins();
    let mut out: Vec<String> = FACTORIES.with(|m| m.borrow().keys().cloned().collect());
    out.sort();
    out
}

// ------------------------------------------------------------------ paths and caches

/// A url relative to a document, as a project path ("Assets/...", "Packages/...", "builtin:...").
pub fn resolve_asset_path(base: &str, url_in: &str) -> String {
    let mut url = url_in;
    if let Some(q) = url.find(['?', '#']) {
        url = &url[..q];
    }
    if let Some(rest) = url.strip_prefix("project://database/") {
        url = rest;
    }
    if url.starts_with("builtin:") || url.starts_with("resource:") || url.starts_with("file:") {
        return url.to_string();
    }
    if let Some(rest) = url.strip_prefix('/') {
        url = rest;
    }
    if url.starts_with("Assets/") || url.starts_with("Packages/") || base.is_empty() {
        return url.to_string();
    }
    let dir = base.rfind('/').map_or("", |s| &base[..s]);
    let mut parts: Vec<&str> = Vec::new();
    for p in dir.split('/').chain(url.split('/')) {
        if p == ".." {
            parts.pop();
        } else if !p.is_empty() && p != "." {
            parts.push(p);
        }
    }
    parts.join("/")
}

fn file_stamp(abs: &Path) -> u64 {
    zengine_core::files::file_stamp(abs)
}

/// Absolute path -> (db stamp epoch, file stamp, sheet); None while loading (guards @import cycles).
type SheetCache = HashMap<String, (u64, u64, Option<Rc<StyleSheet>>)>;
type TreeCache = HashMap<String, (u64, u64, Rc<VisualTreeAsset>)>;

thread_local! {
    static SHEETS: RefCell<SheetCache> = RefCell::new(HashMap::new());
    static TREES: RefCell<TreeCache> = RefCell::new(HashMap::new());
}

/// Loads a style sheet by project path (cached by stamp epoch + file stamp; `@import`s are loaded too).
pub fn load_style_sheet(db: &AssetDatabase, path: &str) -> Option<Rc<StyleSheet>> {
    let abs = db.absolute_path(path);
    let key = abs.to_string_lossy().into_owned();
    let epoch = db.stamp_epoch();
    if let Some((e, _, sheet)) = SHEETS.with(|c| c.borrow().get(&key).cloned())
        && e == epoch
    {
        return sheet;
    }
    let stamp = file_stamp(&abs);
    if let Some((_, s, sheet)) = SHEETS.with(|c| c.borrow().get(&key).cloned())
        && s == stamp
    {
        SHEETS.with(|c| {
            if let Some(ent) = c.borrow_mut().get_mut(&key) {
                ent.0 = epoch;
            }
        });
        return sheet;
    }
    let text = zengine_core::files::read_text_file(&abs).ok()?;
    SHEETS.with(|c| c.borrow_mut().insert(key.clone(), (epoch, stamp, None))); // guards @import cycles
    let sheet = StyleSheet::parse_in(Some(db), &text, path);
    for e in &sheet.errors {
        log_warn!("{path}: {e}");
    }
    SHEETS.with(|c| c.borrow_mut().insert(key, (epoch, stamp, Some(sheet.clone()))));
    Some(sheet)
}

// ------------------------------------------------------------------ XML

/// One element of a UXML document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UxmlNode {
    /// Element type without namespace prefix.
    pub ty: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<UxmlNode>,
    /// Inner text.
    pub text: String,
    pub line: i32,
}

impl UxmlNode {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

struct XmlParser<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
    line: i32,
    errors: &'a mut Vec<String>,
}

fn unescape(v: &str) -> String {
    let mut o = String::new();
    let mut k = 0;
    while k < v.len() {
        let c = v.as_bytes()[k];
        if c != b'&' {
            let Some(ch) = v[k..].chars().next() else { break };
            o.push(ch);
            k += ch.len_utf8();
            continue;
        }
        let Some(semi) = v[k..].find(';').map(|p| p + k) else {
            o.push('&');
            k += 1;
            continue;
        };
        let ent = &v[k + 1..semi];
        match ent {
            "lt" => o.push('<'),
            "gt" => o.push('>'),
            "amp" => o.push('&'),
            "quot" => o.push('"'),
            "apos" => o.push('\''),
            _ if ent.starts_with('#') => {
                let cp = if ent.len() > 1 && (ent.as_bytes()[1] == b'x' || ent.as_bytes()[1] == b'X') {
                    u32::from_str_radix(&ent[2..], 16).unwrap_or(0)
                } else {
                    ent[1..].parse::<u32>().unwrap_or(0)
                };
                // (The C++ encoder writes at most three bytes.)
                o.push(char::from_u32(cp.min(0xFFFF)).unwrap_or('\u{FFFD}'));
            }
            _ => {
                o.push('&');
                o.push_str(ent);
                o.push(';');
            }
        }
        k = semi + 1;
    }
    o
}

fn strip_prefix(n: &str) -> String {
    n.find(':').map_or(n, |c| &n[c + 1..]).to_string()
}

fn trim(t: &str) -> &str {
    t.trim_matches(|c| c == ' ' || c == '\t' || c == '\r' || c == '\n')
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C)
}

impl XmlParser<'_> {
    fn err(&mut self, m: &str) {
        self.errors.push(format!("line {}: {m}", self.line));
    }
    fn adv(&mut self, n: usize) {
        for _ in 0..n {
            if self.i >= self.b.len() {
                break;
            }
            if self.b[self.i] == b'\n' {
                self.line += 1;
            }
            self.i += 1;
        }
    }
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && is_ws(self.b[self.i]) {
            self.adv(1);
        }
    }
    fn starts_with(&self, p: &str) -> bool {
        self.b[self.i..].starts_with(p.as_bytes())
    }
    fn skip_to(&mut self, p: &str) {
        let target = self.s[self.i..].find(p).map_or(self.b.len(), |e| self.i + e + p.len());
        while self.i < target {
            self.adv(1);
        }
    }

    /// Parses one element at '<'.
    fn element(&mut self, out: &mut UxmlNode) -> bool {
        out.line = self.line;
        self.adv(1); // <
        let b0 = self.i;
        while self.i < self.b.len() && !is_ws(self.b[self.i]) && self.b[self.i] != b'>' && self.b[self.i] != b'/' {
            self.adv(1);
        }
        out.ty = strip_prefix(&self.s[b0..self.i]);
        loop {
            self.skip_ws();
            if self.i >= self.b.len() {
                let m = format!("unexpected end in <{}>", out.ty);
                self.err(&m);
                return false;
            }
            if self.b[self.i] == b'/' {
                self.skip_to(">");
                return true;
            }
            if self.b[self.i] == b'>' {
                self.adv(1);
                break;
            }
            let nb = self.i;
            while self.i < self.b.len()
                && self.b[self.i] != b'='
                && !is_ws(self.b[self.i])
                && self.b[self.i] != b'>'
                && self.b[self.i] != b'/'
            {
                self.adv(1);
            }
            let name = self.s[nb..self.i].to_string();
            self.skip_ws();
            let mut value = String::new();
            if self.i < self.b.len() && self.b[self.i] == b'=' {
                self.adv(1);
                self.skip_ws();
                let qt = if self.i < self.b.len() { self.b[self.i] } else { b'"' };
                if qt == b'"' || qt == b'\'' {
                    self.adv(1);
                    let vb = self.i;
                    while self.i < self.b.len() && self.b[self.i] != qt {
                        self.adv(1);
                    }
                    value = unescape(&self.s[vb..self.i]);
                    self.adv(1);
                } else {
                    self.err(&format!("unquoted attribute '{name}'"));
                }
            }
            if name.starts_with("xmlns") || name.starts_with("xsi:") {
                continue;
            }
            out.attributes.push((name, value));
        }
        // Children and text until </type>.
        while self.i < self.b.len() {
            if self.starts_with("<!--") {
                self.skip_to("-->");
                continue;
            }
            if self.starts_with("<![CDATA[") {
                self.adv(9);
                let e = self.s[self.i..].find("]]>").map_or(self.b.len(), |e| self.i + e);
                out.text.push_str(&self.s[self.i..e]);
                self.skip_to("]]>");
                continue;
            }
            if self.starts_with("</") {
                self.skip_to(">");
                return true;
            }
            if self.b[self.i] == b'<' {
                let mut child = UxmlNode::default();
                if !self.element(&mut child) {
                    return false;
                }
                out.children.push(child);
                continue;
            }
            let tb = self.i;
            while self.i < self.b.len() && self.b[self.i] != b'<' {
                self.adv(1);
            }
            out.text.push_str(&unescape(&self.s[tb..self.i]));
        }
        let m = format!("missing </{}>", out.ty);
        self.err(&m);
        false
    }
}

// ------------------------------------------------------------------ VisualTreeAsset

/// A parsed UXML document.
#[derive(Debug, Default)]
pub struct VisualTreeAsset {
    pub root: UxmlNode,
    pub errors: Vec<String>,
    pub path: String,
    /// `<Style src>` of the document root.
    pub style_sheets: Vec<Rc<StyleSheet>>,
    /// `<Template name src>`: name -> project path.
    pub templates: HashMap<String, String>,
}

impl VisualTreeAsset {
    /// Parses UXML text. `<Style src>` sheets are only loaded by [`VisualTreeAsset::parse_in`] /
    /// [`VisualTreeAsset::load`], which have the asset database.
    pub fn parse(text: &str, path: &str) -> Rc<VisualTreeAsset> {
        Self::parse_in(None, text, path)
    }

    /// Parses UXML text, loading `<Style src>` sheets through the asset database (C++ `VisualTreeAsset::Parse`).
    pub fn parse_in(db: Option<&AssetDatabase>, text: &str, path: &str) -> Rc<VisualTreeAsset> {
        let mut a = VisualTreeAsset { path: path.to_string(), ..Default::default() };
        {
            let mut errors = Vec::new();
            let mut p = XmlParser { s: text, b: text.as_bytes(), i: 0, line: 1, errors: &mut errors };
            while p.i < text.len() {
                p.skip_ws();
                if p.starts_with("<?") {
                    p.skip_to("?>");
                    continue;
                }
                if p.starts_with("<!--") {
                    p.skip_to("-->");
                    continue;
                }
                if p.starts_with("<!") {
                    p.skip_to(">");
                    continue;
                }
                if p.i < text.len() && p.b[p.i] == b'<' {
                    p.element(&mut a.root);
                    break;
                }
                if p.i < text.len() {
                    p.err("expected an element");
                    break;
                }
            }
            a.errors = errors;
        }
        if a.root.ty.is_empty() {
            a.root.ty = "UXML".into();
        }
        if a.root.ty != "UXML" {
            // A bare element as the document: wrap it.
            let inner = std::mem::take(&mut a.root);
            a.root = UxmlNode { ty: "UXML".into(), children: vec![inner], ..Default::default() };
        }
        for c in &a.root.children {
            if c.ty == "Style" {
                if let Some(src) = c.attr("src") {
                    let sp = resolve_asset_path(path, src);
                    match db.and_then(|db| load_style_sheet(db, &sp)) {
                        Some(sh) => a.style_sheets.push(sh),
                        None => a.errors.push(format!("style sheet not found: {sp}")),
                    }
                } else if !trim(&c.text).is_empty() {
                    a.style_sheets.push(StyleSheet::parse_in(db, &c.text, path));
                }
            } else if c.ty == "Template"
                && let (Some(n), Some(src)) = (c.attr("name"), c.attr("src"))
            {
                a.templates.insert(n.to_string(), resolve_asset_path(path, src));
            }
        }
        Rc::new(a)
    }

    /// Loads a document by project path (cached by stamp epoch + file stamp).
    pub fn load(db: &AssetDatabase, project_path: &str) -> Option<Rc<VisualTreeAsset>> {
        let abs = db.absolute_path(project_path);
        let key = abs.to_string_lossy().into_owned();
        let epoch = db.stamp_epoch();
        if let Some((e, _, a)) = TREES.with(|c| c.borrow().get(&key).cloned())
            && e == epoch
        {
            return Some(a);
        }
        let stamp = file_stamp(&abs);
        if let Some((_, s, a)) = TREES.with(|c| c.borrow().get(&key).cloned())
            && s == stamp
        {
            TREES.with(|c| {
                if let Some(ent) = c.borrow_mut().get_mut(&key) {
                    ent.0 = epoch;
                }
            });
            return Some(a);
        }
        let text = zengine_core::files::read_text_file(&abs).ok()?;
        let a = Self::parse_in(Some(db), &text, project_path);
        for e in &a.errors {
            log_warn!("{project_path}: {e}");
        }
        TREES.with(|c| c.borrow_mut().insert(key, (epoch, stamp, a.clone())));
        Some(a)
    }

    /// Builds the tree under `target` (style sheets attach to `target`). Returns the first created element.
    /// `db` loads templates (`<Instance>`) and nested `<Style src>` sheets; without it they are skipped.
    pub fn clone_tree(&self, db: Option<&AssetDatabase>, target: Element) -> Option<Element> {
        for s in &self.style_sheets {
            target.add_style_sheet(s.clone());
        }
        let mut first = None;
        for c in &self.root.children {
            if c.ty == "Style" || c.ty == "Template" {
                continue;
            }
            let Some(e) = build(self, db, c, 0) else { continue };
            let raw = target.add(e);
            first.get_or_insert(raw);
        }
        first
    }

    /// A TemplateContainer holding the tree.
    pub fn instantiate(&self, db: Option<&AssetDatabase>) -> Owned<TemplateContainer> {
        let tc = TemplateContainer::new();
        tc.kind().template_id.replace(self.path.clone());
        self.clone_tree(db, tc.el());
        tc
    }

    pub fn serialize(&self) -> String {
        let mut out = String::new();
        serialize_node(&self.root, 0, &mut out);
        out
    }
}

fn apply_attributes(e: Element, n: &UxmlNode) {
    for (k, v) in &n.attributes {
        if k != "template" && !e.set_attribute(k, v) {
            // Unknown attributes are kept for scripts (custom elements read them from userJson).
            e.with_user_json(|j| {
                if !j.is_object() {
                    *j = Json::Object(Default::default());
                }
                if !j["uxml"].is_object() {
                    j["uxml"] = Json::Object(Default::default());
                }
                j["uxml"][k.as_str()] = Json::String(v.clone());
            });
        }
    }
    let text = trim(&n.text);
    if !text.is_empty() && n.attr("text").is_none() && e.is_text_element() {
        e.set_attribute("text", text);
    }
}

fn build_children(asset: &VisualTreeAsset, db: Option<&AssetDatabase>, n: &UxmlNode, parent: Element, depth: i32) {
    for c in &n.children {
        if c.ty == "Style" {
            if let Some(src) = c.attr("src") {
                if let Some(sh) = db.and_then(|db| load_style_sheet(db, &resolve_asset_path(&asset.path, src))) {
                    parent.add_style_sheet(sh);
                }
            } else if !trim(&c.text).is_empty() {
                parent.add_style_sheet(StyleSheet::parse_in(db, &c.text, &asset.path));
            }
            continue;
        }
        if c.ty == "Template" || c.ty == "AttributeOverrides" {
            continue;
        }
        if let Some(e) = build(asset, db, c, depth + 1) {
            parent.add(e);
        }
    }
}

fn build(asset: &VisualTreeAsset, db: Option<&AssetDatabase>, n: &UxmlNode, depth: i32) -> Option<Owned> {
    if depth > 64 {
        return None;
    }
    if n.ty == "Instance" {
        let tc = TemplateContainer::new();
        if let Some(t) = n.attr("template") {
            tc.kind().template_id.replace(t.to_string());
            let sub = asset.templates.get(t).and_then(|p| db.and_then(|db| VisualTreeAsset::load(db, p)));
            match sub {
                Some(sub) if !std::ptr::eq(Rc::as_ptr(&sub), asset) && sub.path != asset.path => {
                    sub.clone_tree(db, tc.el());
                }
                _ => log_warn!("{}: template '{}' not found", asset.path, t),
            }
        }
        apply_attributes(tc.el(), n);
        for o in &n.children {
            if o.ty != "AttributeOverrides" {
                continue;
            }
            let Some(target) = o.attr("element-name") else { continue };
            if let Some(el) = tc.q_name(target) {
                for (k, v) in &o.attributes {
                    if k != "element-name" {
                        el.set_attribute(k, v);
                    }
                }
            }
        }
        build_children(asset, db, n, tc.el(), depth);
        return Some(tc.upcast());
    }
    let e = create_element(&n.ty).unwrap_or_else(|| {
        log_warn!("{}:{}: unknown element type '{}'", asset.path, n.line, n.ty);
        VisualElement::new().upcast()
    });
    apply_attributes(e.el(), n);
    build_children(asset, db, n, e.el(), depth);
    Some(e)
}

fn serialize_node(n: &UxmlNode, indent: usize, out: &mut String) {
    let esc = |v: &str| {
        let mut o = String::new();
        for c in v.chars() {
            match c {
                '&' => o.push_str("&amp;"),
                '<' => o.push_str("&lt;"),
                '>' => o.push_str("&gt;"),
                '"' => o.push_str("&quot;"),
                _ => o.push(c),
            }
        }
        o
    };
    let pad = " ".repeat(indent * 4);
    let tag = format!("ui:{}", n.ty);
    out.push_str(&pad);
    out.push('<');
    out.push_str(&tag);
    if n.ty == "UXML" {
        out.push_str(" xmlns:ui=\"UnityEngine.UIElements\" xmlns:uie=\"UnityEditor.UIElements\"");
    }
    for (k, v) in &n.attributes {
        out.push_str(&format!(" {k}=\"{}\"", esc(v)));
    }
    let text = trim(&n.text);
    if n.children.is_empty() && text.is_empty() {
        out.push_str(" />\n");
        return;
    }
    out.push('>');
    if !text.is_empty() {
        out.push_str(&esc(text));
    }
    if !n.children.is_empty() {
        out.push('\n');
        for c in &n.children {
            serialize_node(c, indent + 1, out);
        }
        out.push_str(&pad);
    }
    out.push_str(&format!("</{tag}>\n"));
}
