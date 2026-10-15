//! C# project files for external IDEs: `<Project>.sln`, `<Project>.slnx` and one SDK-style `.csproj` per script
//! assembly. Port of `ScriptSolution.h/.cpp`; the generated text is byte-identical to the C++ output.

use std::path::{Component, Path, PathBuf};

use prism_core::Json;

const PROJECT_FILE: &str = "Assembly-CSharp.csproj";

/// The files [`write_script_solution`] produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptSolutionFiles {
    /// Classic Visual Studio solution (every IDE understands it).
    pub sln: PathBuf,
    /// XML solution (Visual Studio 17.10+/2026, Rider 2024.3+).
    pub slnx: PathBuf,
    /// SDK-style project that compiles Assets/**/*.cs against PrismEngine.dll.
    pub csproj: PathBuf,
}

/// One SDK-style project per script assembly (see Library/ScriptAssemblies/Assemblies.json).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsprojSpec {
    pub name: String,
    /// Project-relative globs.
    pub includes: Vec<String>,
    /// Folders owned by other assemblies.
    pub removes: Vec<String>,
    /// Other assembly names (ProjectReference).
    pub references: Vec<String>,
    pub defines: Vec<String>,
    pub allow_unsafe: bool,
}

impl Default for CsprojSpec {
    fn default() -> Self {
        Self {
            name: "Assembly-CSharp".into(),
            includes: vec!["Assets/**/*.cs".into()],
            removes: Vec::new(),
            references: Vec::new(),
            defines: vec!["PRISM".into(), "PRISM_EDITOR".into()],
            allow_unsafe: true,
        }
    }
}

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

/// Stable GUID derived from a seed (the project path), in the {XXXXXXXX-XXXX-4XXX-AXXX-XXXXXXXXXXXX} form.
pub fn project_guid(seed: &str) -> String {
    let mut h1: u64 = 1469598103934665603;
    let mut h2: u64 = 0x9E3779B97F4A7C15;
    for &c in seed.as_bytes() {
        h1 = (h1 ^ c as u64).wrapping_mul(1099511628211);
        h2 = (h2 ^ (c as u64 + 0x7F)).wrapping_mul(0xC2B2AE3D27D4EB4F);
        h2 ^= h2 >> 29;
    }
    format!(
        "{{{:08X}-{:04X}-4{:03X}-A{:03X}-{:012X}}}",
        (h1 >> 32) as u32,
        (h1 >> 16) & 0xFFFF,
        h1 & 0xFFF,
        (h2 >> 48) & 0xFFF,
        h2 & 0xFFFF_FFFF_FFFF
    )
}

fn write_if_changed(p: &Path, content: &str) -> bool {
    if std::fs::read(p).is_ok_and(|old| old == content.as_bytes()) {
        return true;
    }
    std::fs::write(p, content).is_ok()
}

fn backslashes(s: &str) -> String {
    s.replace('/', "\\")
}

/// `std::filesystem::path::lexically_normal` as a string: "." elements dropped, "name/.." pairs removed,
/// separators made native, a trailing separator kept.
pub fn lexically_normal(p: &Path) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    let mut prefix = String::new();
    let mut rooted = false;
    let mut parts: Vec<String> = Vec::new();
    for c in p.components() {
        match c {
            Component::Prefix(pre) => prefix = pre.as_os_str().to_string_lossy().replace('/', &sep.to_string()),
            Component::RootDir => rooted = true,
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.last().is_some_and(|l| l != "..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..".into());
                }
            }
            Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
        }
    }
    let mut s = prefix;
    if rooted {
        s.push(sep);
    }
    s.push_str(&parts.join(&sep.to_string()));
    let raw = p.as_os_str().to_string_lossy();
    let trailing = raw.ends_with('/') || (cfg!(windows) && raw.ends_with('\\'));
    if trailing && parts.last().is_some_and(|l| l != "..") {
        s.push(sep);
    }
    if s.is_empty() {
        s.push('.');
    }
    s
}

/// Name used for the solution files: the project folder name with unsafe characters replaced.
pub fn script_solution_name(project_root: &Path) -> String {
    let mut n = project_root.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    if n.is_empty() {
        n = project_root
            .parent()
            .and_then(|p| p.file_name())
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    let n: String = n.chars().map(|c| if "\\/:*?\"<>|".contains(c) || (c as u32) < 32 { '_' } else { c }).collect();
    if n.is_empty() { "PrismProject".into() } else { n }
}

fn strings(a: Option<&Json>) -> Vec<String> {
    a.and_then(|a| a.as_array())
        .map(|v| v.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// Assembly layout from the compiler manifest (one default spec when scripts were never compiled).
pub fn script_project_specs(project_root: &Path) -> Vec<CsprojSpec> {
    let manifest = project_root.join("Library").join("ScriptAssemblies").join("Assemblies.json");
    let j: Json = prism_core::files::read_text_file(manifest)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Json::Null);
    let Some(assemblies) = j.get("assemblies").and_then(|a| a.as_array()).filter(|a| !a.is_empty()) else {
        return vec![CsprojSpec::default()];
    };
    struct Unit {
        name: String,
        roots: Vec<String>,
    }
    let units: Vec<Unit> = assemblies
        .iter()
        .map(|a| Unit {
            name: a.get("name").and_then(|n| n.as_str()).unwrap_or("").to_owned(),
            roots: strings(a.get("roots")),
        })
        .collect();
    let under = |path: &str, root: &str| {
        path.len() > root.len() && path.starts_with(root) && path.as_bytes()[root.len()] == b'/'
    };
    let mut specs = Vec::with_capacity(units.len());
    for (i, a) in assemblies.iter().enumerate() {
        let mut s = CsprojSpec { name: units[i].name.clone(), includes: Vec::new(), ..Default::default() };
        for r in &units[i].roots {
            // An .asmref folder inside the assembly's own folder is already covered.
            let nested = units[i].roots.iter().any(|other| under(r, other));
            if !nested {
                s.includes.push(format!("{r}/**/*.cs"));
            }
        }
        // Folders inside our roots that belong to another assembly.
        for (k, unit) in units.iter().enumerate() {
            if k == i {
                continue;
            }
            for other in &unit.roots {
                for mine in &units[i].roots {
                    if under(other, mine) {
                        s.removes.push(other.clone());
                    }
                }
            }
        }
        s.references = strings(a.get("references"));
        s.defines = strings(a.get("defines"));
        s.allow_unsafe = a.get("allowUnsafe").and_then(|v| v.as_bool()).unwrap_or(false);
        specs.push(s);
    }
    specs
}

/// The default Assembly-CSharp project.
pub fn build_csproj_default(managed_dir: &Path) -> String {
    build_csproj(managed_dir, &CsprojSpec::default())
}

pub fn build_csproj(managed_dir: &Path, spec: &CsprojSpec) -> String {
    let dll = backslashes(&lexically_normal(&managed_dir.join("PrismEngine.dll")));
    let defines: String = spec.defines.iter().map(|d| format!(";{d}")).collect();
    let mut compile = String::new();
    for inc in &spec.includes {
        compile += &format!("    <Compile Include=\"{}\" />\r\n", xml_escape(&backslashes(inc)));
    }
    for rem in &spec.removes {
        compile += &format!("    <Compile Remove=\"{}\\**\" />\r\n", xml_escape(&backslashes(rem)));
    }
    let mut refs = String::new();
    for r in &spec.references {
        refs += &format!("    <ProjectReference Include=\"{}.csproj\" />\r\n", xml_escape(r));
    }
    let name = xml_escape(&spec.name);
    let mut o = String::new();
    o += "<!-- Generated by Prism Engine. Regenerated every time the project is opened; do not edit. -->\r\n";
    o += "<Project>\r\n";
    o += "  <PropertyGroup>\r\n";
    o += "    <!-- Build output and restore data stay inside Library/ (set before the SDK is imported). -->\r\n";
    o += &format!("    <BaseIntermediateOutputPath>Library\\ide\\obj\\{name}\\</BaseIntermediateOutputPath>\r\n");
    o += "    <MSBuildProjectExtensionsPath>$(BaseIntermediateOutputPath)</MSBuildProjectExtensionsPath>\r\n";
    o += "  </PropertyGroup>\r\n";
    o += "  <Import Project=\"Sdk.props\" Sdk=\"Microsoft.NET.Sdk\" />\r\n";
    o += "  <PropertyGroup>\r\n";
    o += "    <TargetFramework>net10.0</TargetFramework>\r\n";
    o += "    <LangVersion>latest</LangVersion>\r\n";
    o += &format!("    <AssemblyName>{name}</AssemblyName>\r\n");
    o += "    <RootNamespace></RootNamespace>\r\n";
    o += "    <OutputType>Library</OutputType>\r\n";
    o += "    <Nullable>disable</Nullable>\r\n";
    o += "    <ImplicitUsings>disable</ImplicitUsings>\r\n";
    o +=
        &format!("    <AllowUnsafeBlocks>{}</AllowUnsafeBlocks>\r\n", if spec.allow_unsafe { "true" } else { "false" });
    o += "    <EnableDefaultItems>false</EnableDefaultItems>\r\n";
    o += "    <GenerateAssemblyInfo>false</GenerateAssemblyInfo>\r\n";
    o += "    <AppendTargetFrameworkToOutputPath>false</AppendTargetFrameworkToOutputPath>\r\n";
    o += &format!("    <OutputPath>Library\\ide\\bin\\{name}\\</OutputPath>\r\n");
    o += &format!("    <DefineConstants>$(DefineConstants){}</DefineConstants>\r\n", xml_escape(&defines));
    o += "    <NoWarn>$(NoWarn);CS1591;CS8981</NoWarn>\r\n";
    o += "    <SatelliteResourceLanguages>en</SatelliteResourceLanguages>\r\n";
    o += "  </PropertyGroup>\r\n";
    o += "  <ItemGroup>\r\n";
    o += &compile;
    o += "  </ItemGroup>\r\n";
    o += "  <ItemGroup>\r\n";
    o += "    <Reference Include=\"PrismEngine\">\r\n";
    o += &format!("      <HintPath>{}</HintPath>\r\n", xml_escape(&dll));
    o += "      <Private>false</Private>\r\n";
    o += "    </Reference>\r\n";
    o += &refs;
    o += "  </ItemGroup>\r\n";
    o += "  <Import Project=\"Sdk.targets\" Sdk=\"Microsoft.NET.Sdk\" />\r\n";
    o += "</Project>\r\n";
    o
}

/// Solution with the given (csproj file, project GUID) entries.
pub fn build_sln(projects: &[(String, String)]) -> String {
    let mut o = String::new();
    o += "\r\nMicrosoft Visual Studio Solution File, Format Version 12.00\r\n";
    o += "# Visual Studio Version 17\r\n";
    o += "VisualStudioVersion = 17.0.31903.59\r\n";
    o += "MinimumVisualStudioVersion = 10.0.40219.1\r\n";
    for (file, guid) in projects {
        let stem = Path::new(file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        o += &format!(
            "Project(\"{{9A19103F-16F7-4668-BE54-9A1E7A4F7556}}\") = \"{stem}\", \"{file}\", \"{guid}\"\r\nEndProject\r\n"
        );
    }
    o += "Global\r\n";
    o += "\tGlobalSection(SolutionConfigurationPlatforms) = preSolution\r\n";
    o += "\t\tDebug|Any CPU = Debug|Any CPU\r\n";
    o += "\t\tRelease|Any CPU = Release|Any CPU\r\n";
    o += "\tEndGlobalSection\r\n";
    o += "\tGlobalSection(ProjectConfigurationPlatforms) = postSolution\r\n";
    for (_, guid) in projects {
        o += &format!("\t\t{guid}.Debug|Any CPU.ActiveCfg = Debug|Any CPU\r\n");
        o += &format!("\t\t{guid}.Debug|Any CPU.Build.0 = Debug|Any CPU\r\n");
        o += &format!("\t\t{guid}.Release|Any CPU.ActiveCfg = Release|Any CPU\r\n");
        o += &format!("\t\t{guid}.Release|Any CPU.Build.0 = Release|Any CPU\r\n");
    }
    o += "\tEndGlobalSection\r\n";
    o += "\tGlobalSection(SolutionProperties) = preSolution\r\n";
    o += "\t\tHideSolutionNode = FALSE\r\n";
    o += "\tEndGlobalSection\r\n";
    o += "EndGlobal\r\n";
    o
}

/// Solution with a single project.
pub fn build_sln_single(csproj_file: &str, project_guid: &str) -> String {
    build_sln(&[(csproj_file.to_owned(), project_guid.to_owned())])
}

/// XML solution listing the given csproj files.
///
/// The doubled `</Configurations>` line is what the C++ engine writes (a bug in `ScriptSolution.cpp`, kept so
/// both engines produce the same file; fix it in both places together).
pub fn build_slnx(csproj_files: &[String]) -> String {
    let mut o = String::new();
    o += "<Solution>\r\n";
    o += "  <Configurations>\r\n";
    o += "    <BuildType Name=\"Debug\" />\r\n";
    o += "    <BuildType Name=\"Release\" />\r\n";
    o += "    <Platform Name=\"Any CPU\" />\r\n";
    o += "  </Configurations>\r\n";
    o += "  </Configurations>\r\n";
    for f in csproj_files {
        o += &format!("  <Project Path=\"{}\" />\r\n", xml_escape(f));
    }
    o += "</Solution>\r\n";
    o
}

/// Writes the .sln, .slnx and one .csproj per script assembly into `project_root`. Files are only rewritten when
/// their content changes, so an IDE that has them open does not reload needlessly. `managed_dir` is the folder with
/// PrismEngine.dll (the scripting API). The flag is false when the project root is not writable.
pub fn write_script_solution(project_root: &Path, managed_dir: &Path) -> (ScriptSolutionFiles, bool) {
    let name = script_solution_name(project_root);
    let f = ScriptSolutionFiles {
        sln: project_root.join(format!("{name}.sln")),
        slnx: project_root.join(format!("{name}.slnx")),
        csproj: project_root.join(PROJECT_FILE),
    };
    let seed = lexically_normal(project_root);
    let mut good = true;
    let mut sln_projects = Vec::new();
    let mut files = Vec::new();
    for spec in script_project_specs(project_root) {
        let file = format!("{}.csproj", spec.name);
        good &= write_if_changed(&project_root.join(&file), &build_csproj(managed_dir, &spec));
        // Assembly-CSharp keeps the GUID it always had; other projects derive theirs from their name.
        let guid = if spec.name == "Assembly-CSharp" {
            project_guid(&seed)
        } else {
            project_guid(&format!("{seed}|{}", spec.name))
        };
        sln_projects.push((file.clone(), guid));
        files.push(file);
    }
    good &= write_if_changed(&f.sln, &build_sln(&sln_projects));
    good &= write_if_changed(&f.slnx, &build_slnx(&files));
    (f, good)
}
