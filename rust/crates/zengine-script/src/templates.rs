//! Templates for new script files (FR-SCR-08). Port of `ScriptTemplates.h/.cpp` and
//! `AssetDatabase::CreateScriptAsset`.

use std::path::Path;

use zengine_assets::AssetDatabase;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptTemplate {
    /// Menu label, e.g. "MonoBehaviour Script".
    pub menu: String,
    /// File name without extension.
    pub default_name: String,
    /// ".cs", ".asmdef", ...
    pub extension: String,
    /// Text with #SCRIPTNAME#, #SCRIPTNAME_LOWER#, #ROOTNAMESPACE#, #NOTRIM# placeholders.
    pub body: String,
    /// From Assets/ScriptTemplates.
    pub custom: bool,
}

fn identifier(name: &str) -> String {
    let mut id: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii() { c } else { '_' }).collect();
    if id.is_empty() || id.as_bytes()[0].is_ascii_digit() {
        id.insert(0, '_');
    }
    id
}

fn builtins() -> Vec<ScriptTemplate> {
    let t = |menu: &str, name: &str, ext: &str, body: &str| ScriptTemplate {
        menu: menu.into(),
        default_name: name.into(),
        extension: ext.into(),
        body: body.into(),
        custom: false,
    };
    vec![
        t(
            "MonoBehaviour Script",
            "NewBehaviour",
            ".cs",
            "using ZEngine;\n\npublic class #SCRIPTNAME# : MonoBehaviour\n{\n    void Start()\n    {\n    }\n\n    void Update()\n    {\n    }\n}\n",
        ),
        t("Empty C# Script", "NewScript", ".cs", "public class #SCRIPTNAME#\n{\n}\n"),
        t("C# Interface", "INewInterface", ".cs", "public interface #SCRIPTNAME#\n{\n}\n"),
        t(
            "Edit Mode Test Script",
            "NewEditModeTests",
            ".cs",
            "using ZEngine;\nusing ZEngine.Testing;\n\npublic class #SCRIPTNAME#\n{\n    [Test]\n    public void Passes()\n    {\n        Assert.AreEqual(2, 1 + 1);\n    }\n}\n",
        ),
        t(
            "Play Mode Test Script",
            "NewPlayModeTests",
            ".cs",
            "using System.Collections;\nusing ZEngine;\nusing ZEngine.Testing;\n\npublic class #SCRIPTNAME#\n{\n    [ZEngineTest]\n    public IEnumerator RunsOverFrames()\n    {\n        var go = new GameObject(\"Probe\");\n        yield return null;\n        Assert.IsNotNull(go);\n    }\n}\n",
        ),
        t(
            "ScriptableObject Script",
            "NewConfig",
            ".cs",
            "using ZEngine;\n\n[CreateAssetMenu(menuName = \"#SCRIPTNAME#\", fileName = \"#SCRIPTNAME#\")]\npublic class #SCRIPTNAME# : ScriptableObject\n{\n    public float value = 1f;\n}\n",
        ),
        t(
            "Assembly Definition",
            "NewAssembly",
            ".asmdef",
            "{\n    \"name\": \"#SCRIPTNAME#\",\n    \"references\": []\n}\n",
        ),
        t("Assembly Definition Reference", "NewAssemblyReference", ".asmref", "{\n    \"reference\": \"\"\n}\n"),
        t(
            "Test Assembly",
            "Tests",
            ".asmdef",
            "{\n    \"name\": \"#SCRIPTNAME#\",\n    \"references\": [],\n    \"includePlatforms\": [\"Editor\"],\n    \"defineConstraints\": [\"ZENGINE_INCLUDE_TESTS\"]\n}\n",
        ),
    ]
}

/// `atoi`: optional whitespace and sign, then digits.
fn atoi(s: &str) -> i32 {
    let s = s.trim_start();
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut v: i64 = 0;
    for b in rest.bytes().take_while(u8::is_ascii_digit) {
        v = (v * 10 + (b - b'0') as i64).min(i32::MAX as i64 + 1);
    }
    let v = if neg { -v } else { v };
    v.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// Built-in templates followed by the project's own: `Assets/ScriptTemplates/<order>-<Menu>-<DefaultName>.<ext>.txt`
/// (for example "80-Component-NewComponent.cs.txt"), sorted by order.
pub fn script_templates(project_root: &Path) -> Vec<ScriptTemplate> {
    let mut out = builtins();
    let dir = project_root.join("Assets").join("ScriptTemplates");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "txt"))
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    let mut custom: Vec<(i32, ScriptTemplate)> = Vec::new();
    for p in paths {
        // "<order>-<Menu>-<DefaultName>.<ext>"
        let Some(stem) = p.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
        let (Some(a), Some(b), Some(dot)) = (stem.find('-'), stem.rfind('-'), stem.rfind('.')) else { continue };
        if b == a || dot < b {
            continue;
        }
        let Ok(body) = zengine_core::files::read_text_file(&p) else { continue };
        let t = ScriptTemplate {
            menu: stem[a + 1..b].to_owned(),
            default_name: stem[b + 1..dot].to_owned(),
            extension: stem[dot..].to_owned(),
            body,
            custom: true,
        };
        if t.menu.is_empty() || t.default_name.is_empty() {
            continue;
        }
        custom.push((atoi(&stem), t));
    }
    custom.sort_by_key(|(order, _)| *order); // stable
    out.extend(custom.into_iter().map(|(_, t)| t));
    out
}

/// Fills a template for `name` (in C# files, spaces and other invalid identifier characters become '_').
pub fn expand_script_template(t: &ScriptTemplate, name: &str) -> String {
    let id = if t.extension == ".cs" { identifier(name) } else { name.to_owned() };
    let lower = id.to_ascii_lowercase();
    t.body
        .replace("#SCRIPTNAME_LOWER#", &lower)
        .replace("#SCRIPTNAME#", &id)
        .replace("#ROOTNAMESPACE#", "")
        .replace("#NOTRIM#", "")
        .replace("\r\n", "\n")
}

/// Writes a new file from the template into `folder` (project-relative) with a unique name, refreshes the asset
/// database and returns the new file's project-relative path. An empty `name` uses the template's default name.
pub fn create_from_template(db: &mut AssetDatabase, t: &ScriptTemplate, folder: &str, name: &str) -> String {
    let rel = db.unique_path(folder, if name.is_empty() { &t.default_name } else { name }, &t.extension);
    let file_name = Path::new(&rel).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let _ = zengine_core::files::write_text_file(db.absolute_path(&rel), &expand_script_template(t, &file_name));
    db.refresh();
    rel
}

/// `AssetDatabase::CreateScriptAsset`: a new MonoBehaviour script named `class_name` in `folder`.
pub fn create_script_asset(db: &mut AssetDatabase, folder: &str, class_name: &str) -> String {
    let t = script_templates(db.project_root()).swap_remove(0); // MonoBehaviour template
    create_from_template(db, &t, folder, class_name)
}
