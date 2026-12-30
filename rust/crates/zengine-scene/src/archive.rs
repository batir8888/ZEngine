//! Property archive. Components describe their serialized properties once; the same description drives
//! scene files, the Inspector, cloning and play-mode snapshots.

use serde_json::Map;
use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Quat, Vec2, Vec3};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PropInfo {
    pub name: &'static str,
    pub range: Option<(f32, f32)>,
    pub tooltip: Option<&'static str>,
    /// "Mesh", "Material", "Texture", ... for asset references.
    pub asset_type: Option<&'static str>,
    pub read_only: bool,
    /// Serialized but not drawn in the Inspector.
    pub hidden: bool,
    /// Drag speed hint for numeric fields (0 = default).
    pub speed: f32,
    /// Int holding a 32-bit layer mask (Inspector shows a layer picker).
    pub layer_mask: bool,
    /// Text holding a sorting layer name (Inspector shows the project's sorting layers).
    pub sorting_layer: bool,
}

pub const fn p(name: &'static str) -> PropInfo {
    PropInfo {
        name,
        range: None,
        tooltip: None,
        asset_type: None,
        read_only: false,
        hidden: false,
        speed: 0.0,
        layer_mask: false,
        sorting_layer: false,
    }
}

pub const fn p_range(name: &'static str, lo: f32, hi: f32) -> PropInfo {
    p(name).range(lo, hi)
}

pub const fn p_asset(name: &'static str, asset_type: &'static str) -> PropInfo {
    let mut i = p(name);
    i.asset_type = Some(asset_type);
    i
}

impl PropInfo {
    pub const fn range(mut self, lo: f32, hi: f32) -> Self {
        self.range = Some((lo, hi));
        self
    }
    pub const fn tooltip(mut self, t: &'static str) -> Self {
        self.tooltip = Some(t);
        self
    }
    pub const fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
    pub const fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }
    pub const fn speed(mut self, s: f32) -> Self {
        self.speed = s;
        self
    }
    pub const fn layer_mask(mut self) -> Self {
        self.layer_mask = true;
        self
    }
    pub const fn sorting_layer(mut self) -> Self {
        self.sorting_layer = true;
        self
    }
}

/// Read-only property archive: visits serialized properties of `&dyn Component` (or `&Transform`) without `&mut`.
pub trait ReadArchive {
    fn bool(&mut self, p: &PropInfo, v: bool);
    fn int(&mut self, p: &PropInfo, v: i32);
    fn float(&mut self, p: &PropInfo, v: f32);
    fn text(&mut self, p: &PropInfo, v: &str);
    fn vector(&mut self, p: &PropInfo, v: Vec3);
    fn rotation(&mut self, p: &PropInfo, v: Quat);
    fn colour(&mut self, p: &PropInfo, v: Color);
    fn choice(&mut self, p: &PropInfo, v: i32, names: &[&str]);
    fn asset_ref(&mut self, p: &PropInfo, v: &str);
    /// Free-form JSON (script fields).
    fn raw(&mut self, p: &PropInfo, v: &Json);
    /// Whether this archive inspects raw JSON properties (e.g. serializers). Scalar property bridges override this to
    /// `false` so `describe_read()` skips building temporary `Json` trees.
    fn wants_raw(&self) -> bool {
        true
    }

    /// Reference to another scene object. Archives that do not care treat it as a plain integer id.
    fn object_ref(&mut self, p: &PropInfo, v: ObjectId) {
        self.int(p, v as i32);
    }

    /// A list of references to scene objects. Archives that do not care keep it as raw JSON `[{"$ref": id}, ...]`.
    fn object_refs(&mut self, p: &PropInfo, v: &[ObjectId]) {
        if !self.wants_raw() {
            return;
        }
        let j = Json::Array(v.iter().map(|&id| serde_json::json!({"$ref": id})).collect());
        self.raw(p, &j);
    }

    /// 2D vectors travel through `vector` with z = 0, so every archive supports them without extra code.
    fn vector2(&mut self, p: &PropInfo, v: Vec2) {
        self.vector(p, Vec3::new(v.x, v.y, 0.0));
    }
}

/// Generates both `describe_read(&self, ar: &mut dyn ReadArchive)` and `describe(&mut self, ar: &mut dyn Archive)`
/// from a single property list so component schemas are never duplicated.
#[macro_export]
macro_rules! describe_fields {
    (@read $ar:ident;) => {};
    (@read $ar:ident; bool($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.bool(&$p, $v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; int($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.int(&$p, $v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; float($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.float(&$p, $v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; text($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.text(&$p, &$v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; asset_ref($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.asset_ref(&$p, &$v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; vector($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.vector(&$p, $v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; vector2($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.vector2(&$p, $v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; rotation($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.rotation(&$p, $v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; colour($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.colour(&$p, $v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; choice($p:expr, $v:expr, $names:expr $(,)?); $($rest:tt)*) => {
        $ar.choice(&$p, $v, $names);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; raw($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.raw(&$p, &$v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; object_ref($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.object_ref(&$p, $v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; object_refs($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.object_refs(&$p, &$v);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; nested($sub:expr); $($rest:tt)*) => {
        $sub.describe_read($ar);
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; const $name:ident : $ty:ty = $val:expr; $($rest:tt)*) => {
        const $name: $ty = $val;
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; let $name:ident = $val:expr; $($rest:tt)*) => {
        let $name = $val;
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; for $i:ident in ($iter:expr) { $($inner:tt)* }; $($rest:tt)*) => {
        for $i in $iter {
            $crate::describe_fields!(@read $ar; $($inner)*);
        }
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; custom { read => $r:block, write => $w:block }; $($rest:tt)*) => {
        $r
        $crate::describe_fields!(@read $ar; $($rest)*);
    };
    (@read $ar:ident; on_read $w:block; $($rest:tt)*) => {
        $crate::describe_fields!(@read $ar; $($rest)*);
    };

    (@write $ar:ident;) => {};
    (@write $ar:ident; bool($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.bool(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; int($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.int(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; float($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.float(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; text($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.text(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; asset_ref($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.asset_ref(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; vector($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.vector(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; vector2($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.vector2(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; rotation($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.rotation(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; colour($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.colour(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; choice($p:expr, $v:expr, $names:expr $(,)?); $($rest:tt)*) => {
        $ar.choice(&$p, &mut $v, $names);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; raw($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.raw(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; object_ref($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.object_ref(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; object_refs($p:expr, $v:expr); $($rest:tt)*) => {
        $ar.object_refs(&$p, &mut $v);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; nested($sub:expr); $($rest:tt)*) => {
        $sub.describe($ar);
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; const $name:ident : $ty:ty = $val:expr; $($rest:tt)*) => {
        const $name: $ty = $val;
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; let $name:ident = $val:expr; $($rest:tt)*) => {
        let $name = $val;
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; for $i:ident in ($iter:expr) { $($inner:tt)* }; $($rest:tt)*) => {
        for $i in $iter {
            $crate::describe_fields!(@write $ar; $($inner)*);
        }
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; custom { read => $r:block, write => $w:block }; $($rest:tt)*) => {
        $w
        $crate::describe_fields!(@write $ar; $($rest)*);
    };
    (@write $ar:ident; on_read $w:block; $($rest:tt)*) => {
        if $ar.reading() $w
        $crate::describe_fields!(@write $ar; $($rest)*);
    };

    ($self:ident, $ar:ident => { $($body:tt)* }) => {
        fn describe_read(&$self, $ar: &mut dyn $crate::ReadArchive) {
            $crate::describe_fields!(@read $ar; $($body)*);
        }
        fn describe(&mut $self, $ar: &mut dyn $crate::Archive) {
            $crate::describe_fields!(@write $ar; $($body)*);
        }
    };
    (pub $self:ident, $ar:ident => { $($body:tt)* }) => {
        pub fn describe_read(&$self, $ar: &mut dyn $crate::ReadArchive) {
            $crate::describe_fields!(@read $ar; $($body)*);
        }
        pub fn describe(&mut $self, $ar: &mut dyn $crate::Archive) {
            $crate::describe_fields!(@write $ar; $($body)*);
        }
    };
    (fn $read_fn:ident / $write_fn:ident ($self:ident, $ar:ident) => { $($body:tt)* }) => {
        fn $read_fn(&$self, $ar: &mut dyn $crate::ReadArchive) {
            $crate::describe_fields!(@read $ar; $($body)*);
        }
        fn $write_fn(&mut $self, $ar: &mut dyn $crate::Archive) {
            $crate::describe_fields!(@write $ar; $($body)*);
        }
    };
}

pub trait Archive {
    fn reading(&self) -> bool;

    fn bool(&mut self, p: &PropInfo, v: &mut bool);
    fn int(&mut self, p: &PropInfo, v: &mut i32);
    fn float(&mut self, p: &PropInfo, v: &mut f32);
    fn text(&mut self, p: &PropInfo, v: &mut String);
    fn vector(&mut self, p: &PropInfo, v: &mut Vec3);
    fn rotation(&mut self, p: &PropInfo, v: &mut Quat);
    fn colour(&mut self, p: &PropInfo, v: &mut Color);
    fn choice(&mut self, p: &PropInfo, v: &mut i32, names: &[&str]);
    fn asset_ref(&mut self, p: &PropInfo, v: &mut String);
    /// Free-form JSON (script fields).
    fn raw(&mut self, p: &PropInfo, v: &mut Json);
    /// Whether this archive inspects raw JSON properties (e.g. serializers). Scalar property bridges override this to
    /// `false` so `describe()` skips building temporary `Json` trees.
    fn wants_raw(&self) -> bool {
        true
    }

    /// Reference to another scene object. Archives that do not care treat it as a plain integer id.
    fn object_ref(&mut self, p: &PropInfo, v: &mut ObjectId) {
        let mut t = *v as i32;
        self.int(p, &mut t);
        *v = t as ObjectId;
    }

    /// A list of references to scene objects. Archives that do not care keep it as raw JSON `[{"$ref": id}, ...]`.
    fn object_refs(&mut self, p: &PropInfo, v: &mut Vec<ObjectId>) {
        if !self.wants_raw() {
            return;
        }
        let mut j = Json::Array(v.iter().map(|&id| serde_json::json!({"$ref": id})).collect());
        self.raw(p, &mut j);
        if self.reading()
            && let Some(a) = j.as_array()
        {
            *v = a.iter().map(object_id_of).collect();
        }
    }

    /// 2D vectors travel through `vector` with z = 0, so every archive supports them without extra code.
    fn vector2(&mut self, p: &PropInfo, v: &mut Vec2) {
        let mut t = Vec3::new(v.x, v.y, 0.0);
        self.vector(p, &mut t);
        *v = Vec2::new(t.x, t.y);
    }
}

/// The id of `{"$ref": id}` or of a plain number; 0 (no object) for anything else.
fn object_id_of(j: &Json) -> ObjectId {
    let r = j.as_object().and_then(|o| o.get("$ref")).unwrap_or(j);
    r.as_u64().or_else(|| r.as_i64().map(|i| i as u64)).map_or(0, |id| id as ObjectId)
}

fn f(v: f32) -> Json {
    Json::from(v)
}

/// Writes properties to a JSON object (insertion order is kept).
pub struct JsonWriter<'a> {
    j: &'a mut Map<String, Json>,
}

impl<'a> JsonWriter<'a> {
    pub fn new(target: &'a mut Map<String, Json>) -> Self {
        Self { j: target }
    }
    fn set(&mut self, p: &PropInfo, v: Json) {
        self.j.insert(p.name.to_owned(), v);
    }
}

impl ReadArchive for JsonWriter<'_> {
    fn bool(&mut self, p: &PropInfo, v: bool) {
        self.set(p, Json::Bool(v));
    }
    fn int(&mut self, p: &PropInfo, v: i32) {
        self.set(p, Json::from(v));
    }
    fn float(&mut self, p: &PropInfo, v: f32) {
        self.set(p, f(v));
    }
    fn text(&mut self, p: &PropInfo, v: &str) {
        self.set(p, Json::String(v.to_owned()));
    }
    fn vector(&mut self, p: &PropInfo, v: Vec3) {
        self.set(p, Json::Array(vec![f(v.x), f(v.y), f(v.z)]));
    }
    fn rotation(&mut self, p: &PropInfo, v: Quat) {
        self.set(p, Json::Array(vec![f(v.x), f(v.y), f(v.z), f(v.w)]));
    }
    fn colour(&mut self, p: &PropInfo, v: Color) {
        self.set(p, Json::Array(vec![f(v.r), f(v.g), f(v.b), f(v.a)]));
    }
    fn choice(&mut self, p: &PropInfo, v: i32, names: &[&str]) {
        let s = usize::try_from(v).ok().and_then(|i| names.get(i)).map_or_else(|| v.to_string(), |n| (*n).to_owned());
        self.set(p, Json::String(s));
    }
    fn asset_ref(&mut self, p: &PropInfo, v: &str) {
        self.set(p, Json::String(v.to_owned()));
    }
    fn raw(&mut self, p: &PropInfo, v: &Json) {
        self.set(p, v.clone());
    }
    fn object_ref(&mut self, p: &PropInfo, v: ObjectId) {
        let mut o = Map::new();
        o.insert("$ref".into(), Json::from(v));
        self.set(p, Json::Object(o));
    }
}

/// Reads properties from a JSON object; missing keys (and values of the wrong type) keep the current value.
pub struct JsonReader<'a> {
    j: &'a Json,
}

impl<'a> JsonReader<'a> {
    pub fn new(source: &'a Json) -> Self {
        Self { j: source }
    }
    fn find(&self, p: &PropInfo) -> Option<&'a Json> {
        self.j.as_object()?.get(p.name)
    }
}

fn num(j: &Json) -> f32 {
    j.as_f64().unwrap_or(0.0) as f32
}

/// Like nlohmann's `get<int>()`: floats are truncated.
fn int_of(j: &Json) -> Option<i64> {
    j.as_i64().or_else(|| j.as_u64().map(|u| u as i64)).or_else(|| j.as_f64().map(|v| v as i64))
}

impl Archive for JsonReader<'_> {
    fn reading(&self) -> bool {
        true
    }
    fn bool(&mut self, p: &PropInfo, v: &mut bool) {
        if let Some(b) = self.find(p).and_then(Json::as_bool) {
            *v = b;
        }
    }
    fn int(&mut self, p: &PropInfo, v: &mut i32) {
        if let Some(i) = self.find(p).and_then(int_of) {
            *v = i as i32;
        }
    }
    fn float(&mut self, p: &PropInfo, v: &mut f32) {
        if let Some(x) = self.find(p).and_then(Json::as_f64) {
            *v = x as f32;
        }
    }
    fn text(&mut self, p: &PropInfo, v: &mut String) {
        if let Some(s) = self.find(p).and_then(Json::as_str) {
            *v = s.to_owned();
        }
    }
    fn vector(&mut self, p: &PropInfo, v: &mut Vec3) {
        if let Some(a) = self.find(p).and_then(Json::as_array).filter(|a| a.len() >= 3) {
            *v = Vec3::new(num(&a[0]), num(&a[1]), num(&a[2]));
        }
    }
    fn rotation(&mut self, p: &PropInfo, v: &mut Quat) {
        if let Some(a) = self.find(p).and_then(Json::as_array).filter(|a| a.len() >= 4) {
            *v = Quat::new(num(&a[0]), num(&a[1]), num(&a[2]), num(&a[3]));
        }
    }
    fn colour(&mut self, p: &PropInfo, v: &mut Color) {
        if let Some(a) = self.find(p).and_then(Json::as_array).filter(|a| a.len() >= 3) {
            *v = Color::rgba(num(&a[0]), num(&a[1]), num(&a[2]), a.get(3).map_or(1.0, num));
        }
    }
    fn choice(&mut self, p: &PropInfo, v: &mut i32, names: &[&str]) {
        match self.find(p) {
            Some(Json::String(s)) => {
                if let Some(i) = names.iter().position(|n| n == s) {
                    *v = i as i32;
                }
            }
            Some(j) if j.is_number() => *v = int_of(j).unwrap_or(0) as i32,
            _ => {}
        }
    }
    fn asset_ref(&mut self, p: &PropInfo, v: &mut String) {
        self.text(p, v);
    }
    fn raw(&mut self, p: &PropInfo, v: &mut Json) {
        if let Some(j) = self.find(p) {
            *v = j.clone();
        }
    }
    fn object_ref(&mut self, p: &PropInfo, v: &mut ObjectId) {
        match self.find(p) {
            Some(Json::Object(o)) => {
                if let Some(id) = o.get("$ref").and_then(|r| r.as_u64().or_else(|| r.as_i64().map(|i| i as u64))) {
                    *v = id as ObjectId;
                }
            }
            Some(j) if j.is_i64() || j.is_u64() => *v = int_of(j).unwrap_or(0) as ObjectId,
            _ => {}
        }
    }
}
