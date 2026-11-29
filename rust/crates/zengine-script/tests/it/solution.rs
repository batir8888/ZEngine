//! IDE project files (port of the solution checks of tests/smoke_scripting.cpp and tests/smoke_assemblies.cpp), plus
//! byte-for-byte comparisons with files written by the C++ engine (tests/data, from the C++ smoke projects).

use std::path::{Path, PathBuf};

use zengine_script::solution::lexically_normal;
use zengine_script::{CsprojSpec, project_guid, script_project_specs, script_solution_name, write_script_solution};
#[cfg(windows)]
use zengine_script::{build_csproj, build_sln, build_slnx};

fn data(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("data").join(rel)
}

fn read(p: &Path) -> String {
    String::from_utf8(std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

/// A project folder with only the compiler manifest of a fixture.
fn project_with_manifest(tmp: &Path, fixture: &str) -> PathBuf {
    let root = tmp.join(fixture);
    let lib = root.join("Library").join("ScriptAssemblies");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::copy(data(&format!("{fixture}/Library/ScriptAssemblies/Assemblies.json")), lib.join("Assemblies.json"))
        .unwrap();
    root
}

#[test]
fn guid_and_names() {
    let g = project_guid("C:\\Projects\\Game");
    assert_eq!(g, project_guid("C:\\Projects\\Game"));
    assert_ne!(g, project_guid("C:\\Projects\\Game|Game.Core"));
    assert_eq!(g.len(), 38);
    assert!(g.starts_with('{') && g.ends_with('}'));
    assert_eq!(&g[15..16], "4");
    assert_eq!(&g[20..21], "A");

    assert_eq!(script_solution_name(Path::new("projects/My Game")), "My Game");
    assert_eq!(script_solution_name(Path::new("projects/My Game/")), "My Game");
    assert_eq!(script_solution_name(Path::new("a/b\u{1}c")), "b_c");
    assert_eq!(script_solution_name(Path::new("")), "ZEngineProject");

    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(lexically_normal(Path::new("a/./b/../c")), format!("a{sep}c"));
    assert_eq!(lexically_normal(Path::new("../x")), format!("..{sep}x"));
    assert_eq!(lexically_normal(Path::new("a/b/")), format!("a{sep}b{sep}"));
    assert_eq!(lexically_normal(Path::new("./")), ".");
    #[cfg(windows)]
    assert_eq!(lexically_normal(Path::new("C:/Users/x/../y/./p")), "C:\\Users\\y\\p");
}

#[test]
fn default_spec_matches_cpp_defaults() {
    let s = CsprojSpec::default();
    assert_eq!(s.name, "Assembly-CSharp");
    assert_eq!(s.includes, ["Assets/**/*.cs"]);
    assert_eq!(s.defines, ["ZENGINE", "ZENGINE_EDITOR"]);
    assert!(s.allow_unsafe && s.removes.is_empty() && s.references.is_empty());
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(script_project_specs(tmp.path()), vec![CsprojSpec::default()]);
}

/// smoke_scripting.cpp: .sln + .slnx + .csproj, stable between calls, referencing the scripting API.
#[test]
fn solution_files_are_written_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("SmokeProject");
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let managed = tmp.path().join("managed");
    let (f, ok) = write_script_solution(&root, &managed);
    assert!(ok);
    assert!(f.sln.exists() && f.slnx.exists() && f.csproj.exists());
    assert!(f.sln.extension().unwrap() == "sln" && f.slnx.extension().unwrap() == "slnx");
    assert_eq!(f.sln.file_name().unwrap(), "SmokeProject.sln");
    let (csproj, slnx, sln) = (read(&f.csproj), read(&f.slnx), read(&f.sln));
    assert!(csproj.contains("ZEngine.dll"));
    assert!(csproj.contains("Assets\\**\\*.cs"));
    assert!(slnx.contains("<Project Path=\"Assembly-CSharp.csproj\""));
    assert!(sln.contains("Assembly-CSharp.csproj"));
    let stamp = std::fs::metadata(&f.csproj).unwrap().modified().unwrap();
    let sln_stamp = std::fs::metadata(&f.sln).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    let (_, ok) = write_script_solution(&root, &managed);
    assert!(ok);
    // Unchanged content is not rewritten.
    assert_eq!(std::fs::metadata(&f.csproj).unwrap().modified().unwrap(), stamp);
    assert_eq!(std::fs::metadata(&f.sln).unwrap().modified().unwrap(), sln_stamp);

    // A read-only target (a directory in the way) reports failure.
    let blocked = tmp.path().join("Blocked");
    std::fs::create_dir_all(blocked.join("Assembly-CSharp.csproj")).unwrap();
    assert!(!write_script_solution(&blocked, &managed).1);
}

/// smoke_assemblies.cpp: one project per assembly, references between them, folders removed from Assembly-CSharp.
#[test]
fn one_project_per_assembly() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project_with_manifest(tmp.path(), "asm_smoke_project");
    let (f, ok) = write_script_solution(&root, &tmp.path().join("managed"));
    assert!(ok);
    let has = |file: &str, needle: &str| read(&root.join(file)).contains(needle);
    assert!(has("Game.Core.csproj", "<Compile Include=\"Assets\\Core\\**\\*.cs\" />"));
    assert!(!has("Game.Core.csproj", "Assets\\Core\\Extra\\**\\*.cs")); // covered by the parent folder
    assert!(has("Game.Play.csproj", "<ProjectReference Include=\"Game.Core.csproj\" />"));
    assert!(has("Game.Play.csproj", "HAS_ZENGINE"));
    assert!(has("Assembly-CSharp.csproj", "<Compile Remove=\"Assets\\Gameplay\\**\" />"));
    assert!(read(&f.slnx).contains("Game.Play.csproj") && read(&f.sln).contains("\"Game.Core\""));

    let specs = script_project_specs(&root);
    let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["Game.Core", "Game.EditorTools", "Game.Optional", "Game.Play", "Assembly-CSharp", "Assembly-CSharp-Editor"]
    );
}

/// The C++ engine's own output for its smoke projects (generated under build/Release/bin): same bytes.
#[cfg(windows)]
#[test]
fn byte_identical_to_cpp() {
    // Where the fixtures were generated (pre-rename checkout path): it seeds the project GUIDs in the .sln files.
    const BIN: &str = r"C:\Users\arvin\source\PrismEngine\build\Release\bin";
    let managed = Path::new(BIN).join("managed");
    let tmp = tempfile::tempdir().unwrap();
    for fixture in ["asm_smoke_project", "smoke_project"] {
        let root = project_with_manifest(tmp.path(), fixture);
        let seed = lexically_normal(&Path::new(BIN).join(fixture));
        let mut projects = Vec::new();
        let mut files = Vec::new();
        for spec in script_project_specs(&root) {
            let file = format!("{}.csproj", spec.name);
            let expected = read(&data(&format!("{fixture}/{file}")));
            // smoke_project's csproj was written before its last compile changed the manifest's defines.
            let generated = if fixture == "smoke_project" {
                build_csproj(&managed, &CsprojSpec { defines: expected_defines(&expected), ..spec.clone() })
            } else {
                build_csproj(&managed, &spec)
            };
            assert_eq!(generated, expected, "{fixture}/{file}");
            let guid = if spec.name == "Assembly-CSharp" {
                project_guid(&seed)
            } else {
                project_guid(&format!("{seed}|{}", spec.name))
            };
            projects.push((file.clone(), guid));
            files.push(file);
        }
        assert_eq!(build_sln(&projects), read(&data(&format!("{fixture}/{fixture}.sln"))), "{fixture}.sln");
        assert_eq!(build_slnx(&files), read(&data(&format!("{fixture}/{fixture}.slnx"))), "{fixture}.slnx");
    }
}

/// The defines of a generated csproj (`$(DefineConstants);A;B` -> [A, B]).
#[cfg(windows)]
fn expected_defines(csproj: &str) -> Vec<String> {
    let start =
        csproj.find("<DefineConstants>$(DefineConstants)").unwrap() + "<DefineConstants>$(DefineConstants)".len();
    let end = csproj[start..].find("</DefineConstants>").unwrap() + start;
    csproj[start..end].split(';').filter(|s| !s.is_empty()).map(str::to_owned).collect()
}
