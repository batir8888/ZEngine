//! Script templates (FR-SCR-08) and `create_script_asset`; the template part of tests/smoke_assemblies.cpp without
//! the compile step (that one is in tests/runtime.rs).

use zengine_assets::AssetDatabase;
use zengine_script::{
    ScriptTemplate, create_from_template, create_script_asset, expand_script_template, script_templates,
};

fn project() -> (tempfile::TempDir, AssetDatabase) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("Assets").join("Scripts")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(tmp.path());
    db.refresh();
    (tmp, db)
}

#[test]
fn builtin_templates() {
    let tmp = tempfile::tempdir().unwrap();
    let t = script_templates(tmp.path());
    let menus: Vec<&str> = t.iter().map(|t| t.menu.as_str()).collect();
    assert_eq!(
        menus,
        [
            "MonoBehaviour Script",
            "Empty C# Script",
            "C# Interface",
            "Edit Mode Test Script",
            "Play Mode Test Script",
            "ScriptableObject Script",
            "Assembly Definition",
            "Assembly Definition Reference",
            "Test Assembly",
        ]
    );
    assert!(t.iter().all(|t| !t.custom));
    let so = t.iter().find(|t| t.menu == "ScriptableObject Script").unwrap();
    assert!(expand_script_template(so, "Balance").contains(
        "[CreateAssetMenu(menuName = \"Balance\", fileName = \"Balance\")]\npublic class Balance : ScriptableObject"
    ));
    assert_eq!(
        expand_script_template(&t[0], "Player"),
        "using ZEngine;\n\npublic class Player : MonoBehaviour\n{\n    void Start()\n    {\n    }\n\n    void Update()\n    {\n    }\n}\n"
    );
    assert_eq!(
        expand_script_template(&t[8], "Game.Tests"),
        "{\n    \"name\": \"Game.Tests\",\n    \"references\": [],\n    \"includePlatforms\": [\"Editor\"],\n    \"defineConstraints\": [\"ZENGINE_INCLUDE_TESTS\"]\n}\n"
    );
}

#[test]
fn project_templates() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Assets").join("ScriptTemplates");
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, body: &str| std::fs::write(dir.join(name), body).unwrap();
    write(
        "80-Health Component-NewHealth.cs.txt",
        "using ZEngine;\n#NOTRIM#\npublic class #SCRIPTNAME# : MonoBehaviour { public int hp = 100; }\n",
    );
    write("5-Data-NewData.json.txt", "{ \"id\": \"#SCRIPTNAME_LOWER#\" }\r\n");
    write("Broken.cs.txt", "no dashes");
    write("1-NoExtension.txt", "skipped");
    write("2-Menu-Name.cs.md", "not a .txt");
    let t = script_templates(tmp.path());
    let custom: Vec<&ScriptTemplate> = t.iter().filter(|t| t.custom).collect();
    assert_eq!(custom.len(), 2);
    // Sorted by their order prefix.
    assert_eq!(
        (custom[0].menu.as_str(), custom[0].default_name.as_str(), custom[0].extension.as_str()),
        ("Data", "NewData", ".json")
    );
    assert_eq!(
        (custom[1].menu.as_str(), custom[1].default_name.as_str(), custom[1].extension.as_str()),
        ("Health Component", "NewHealth", ".cs")
    );
    assert_eq!(
        expand_script_template(custom[1], "Big Boss"),
        "using ZEngine;\n\npublic class Big_Boss : MonoBehaviour { public int hp = 100; }\n"
    );
    // Not C#: the name is used as is; CRLF becomes LF.
    assert_eq!(expand_script_template(custom[0], "My Data"), "{ \"id\": \"my data\" }\n");
}

#[test]
fn identifiers() {
    let t = ScriptTemplate {
        extension: ".cs".into(),
        body: "#SCRIPTNAME#|#SCRIPTNAME_LOWER#".into(),
        ..Default::default()
    };
    assert_eq!(expand_script_template(&t, "3D Mover"), "_3D_Mover|_3d_mover");
    assert_eq!(expand_script_template(&t, ""), "_|_");
    assert_eq!(expand_script_template(&t, "Größe-1"), "Größe_1|größe_1");
}

#[test]
fn create_files_from_templates() {
    let (tmp, mut db) = project();
    let rel = create_script_asset(&mut db, "Assets/Scripts", "Enemy");
    assert_eq!(rel, "Assets/Scripts/Enemy.cs");
    let text = std::fs::read_to_string(tmp.path().join("Assets/Scripts/Enemy.cs")).unwrap();
    assert!(text.contains("public class Enemy : MonoBehaviour"));
    assert!(db.find_by_path(&rel).is_some()); // the database was refreshed

    // A taken name gets a number; the class name follows the file name.
    let rel2 = create_script_asset(&mut db, "Assets/Scripts", "Enemy");
    assert_eq!(rel2, "Assets/Scripts/Enemy 1.cs");
    let text = std::fs::read_to_string(tmp.path().join("Assets/Scripts/Enemy 1.cs")).unwrap();
    assert!(text.contains("public class Enemy_1 : MonoBehaviour"));

    let templates = script_templates(tmp.path());
    let asm = templates.iter().find(|t| t.menu == "Test Assembly").unwrap();
    let rel3 = create_from_template(&mut db, asm, "Assets/Scripts", "Game.Tests");
    assert_eq!(rel3, "Assets/Scripts/Game.Tests.asmdef");
    let text = std::fs::read_to_string(tmp.path().join("Assets/Scripts/Game.Tests.asmdef")).unwrap();
    assert!(text.contains("\"name\": \"Game.Tests\""));
    // Default name when none is given.
    let rel4 = create_from_template(&mut db, &templates[1], "Assets/Scripts", "");
    assert_eq!(rel4, "Assets/Scripts/NewScript.cs");
}
