#include "prism/ScriptSolution.h"

#include <cstdio>
#include <cstring>
#include <fstream>
#include <sstream>

namespace prism {

namespace {

constexpr const char* kProjectFile = "Assembly-CSharp.csproj";

std::string XmlEscape(const std::string& s) {
    std::string o;
    for (char c : s) {
        switch (c) {
            case '&': o += "&amp;"; break;
            case '<': o += "&lt;"; break;
            case '>': o += "&gt;"; break;
            case '"': o += "&quot;"; break;
            default: o += c;
        }
    }
    return o;
}

// Stable GUID derived from the project path, in the {XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX} form.
std::string ProjectGuid(const std::string& seed) {
    uint64_t h1 = 1469598103934665603ull, h2 = 0x9E3779B97F4A7C15ull;
    for (unsigned char c : seed) {
        h1 = (h1 ^ c) * 1099511628211ull;
        h2 = (h2 ^ (c + 0x7Fu)) * 0xC2B2AE3D27D4EB4Full;
        h2 ^= h2 >> 29;
    }
    char buf[64];
    std::snprintf(buf, sizeof(buf), "{%08X-%04X-4%03X-A%03X-%012llX}", (unsigned)(h1 >> 32), (unsigned)((h1 >> 16) & 0xFFFF),
                  (unsigned)(h1 & 0xFFF), (unsigned)((h2 >> 48) & 0xFFF), (unsigned long long)(h2 & 0xFFFFFFFFFFFFull));
    return buf;
}

std::string ReadAll(const fs::path& p) {
    std::ifstream f(p, std::ios::binary);
    std::ostringstream ss;
    ss << f.rdbuf();
    return ss.str();
}

bool WriteIfChanged(const fs::path& p, const std::string& content) {
    std::error_code ec;
    if (fs::exists(p, ec) && ReadAll(p) == content) return true;
    std::ofstream f(p, std::ios::binary | std::ios::trunc);
    if (!f) return false;
    f.write(content.data(), (std::streamsize)content.size());
    return (bool)f;
}

std::string Backslashes(std::string s) {
    for (char& c : s)
        if (c == '/') c = '\\';
    return s;
}

}  // namespace

std::string ScriptSolutionName(const fs::path& projectRoot) {
    std::string n = Narrow(projectRoot.filename().wstring());
    if (n.empty()) n = Narrow(projectRoot.parent_path().filename().wstring());
    for (char& c : n)
        if (std::strchr("\\/:*?\"<>|", c) || (unsigned char)c < 32) c = '_';
    if (n.empty()) n = "PrismProject";
    return n;
}

std::string BuildCsproj(const fs::path& managedDir) { return BuildCsproj(managedDir, CsprojSpec{}); }

std::vector<CsprojSpec> ScriptProjectSpecs(const fs::path& projectRoot) {
    std::vector<CsprojSpec> specs;
    std::string text;
    Json j;
    if (ReadTextFile(projectRoot / "Library" / "ScriptAssemblies" / "Assemblies.json", text)) j = Json::parse(text, nullptr, false);
    if (!j.is_object() || !j.contains("assemblies") || !j["assemblies"].is_array() || j["assemblies"].empty()) {
        specs.emplace_back();
        return specs;
    }
    auto strings = [](const Json& a) {
        std::vector<std::string> v;
        if (a.is_array())
            for (auto& s : a) if (s.is_string()) v.push_back(s.get<std::string>());
        return v;
    };
    struct Unit { std::string name; std::vector<std::string> roots; };
    std::vector<Unit> units;
    for (auto& a : j["assemblies"]) units.push_back({a.value("name", std::string()), strings(a.value("roots", Json::array()))});
    auto under = [](const std::string& path, const std::string& root) {
        return path.size() > root.size() && path.compare(0, root.size(), root) == 0 && path[root.size()] == '/';
    };
    size_t i = 0;
    for (auto& a : j["assemblies"]) {
        CsprojSpec s;
        s.name = units[i].name;
        s.includes.clear();
        for (auto& r : units[i].roots) {
            bool nested = false;   // an .asmref folder inside the assembly's own folder is already covered
            for (auto& other : units[i].roots) nested |= under(r, other);
            if (!nested) s.includes.push_back(r + "/**/*.cs");
        }
        // Folders inside our roots that belong to another assembly.
        for (size_t k = 0; k < units.size(); ++k) {
            if (k == i) continue;
            for (auto& other : units[k].roots)
                for (auto& mine : units[i].roots)
                    if (under(other, mine)) s.removes.push_back(other);
        }
        s.references = strings(a.value("references", Json::array()));
        s.defines = strings(a.value("defines", Json::array()));
        s.allowUnsafe = a.value("allowUnsafe", false);
        specs.push_back(std::move(s));
        ++i;
    }
    return specs;
}

std::string BuildCsproj(const fs::path& managedDir, const CsprojSpec& spec) {
    std::string dll = Backslashes(Narrow((managedDir / "PrismEngine.dll").lexically_normal().wstring()));
    std::string defines;
    for (auto& d : spec.defines) defines += ";" + d;
    std::string compile;
    for (auto& inc : spec.includes) compile += "    <Compile Include=\"" + XmlEscape(Backslashes(inc)) + "\" />\r\n";
    for (auto& rem : spec.removes) compile += "    <Compile Remove=\"" + XmlEscape(Backslashes(rem)) + "\\**\" />\r\n";
    std::string refs;
    for (auto& r : spec.references) refs += "    <ProjectReference Include=\"" + XmlEscape(r) + ".csproj\" />\r\n";
    std::ostringstream o;
    o << "<!-- Generated by Prism Engine. Regenerated every time the project is opened; do not edit. -->\r\n"
         "<Project>\r\n"
         "  <PropertyGroup>\r\n"
         "    <!-- Build output and restore data stay inside Library/ (set before the SDK is imported). -->\r\n"
         "    <BaseIntermediateOutputPath>Library\\ide\\obj\\" << XmlEscape(spec.name) << "\\</BaseIntermediateOutputPath>\r\n"
         "    <MSBuildProjectExtensionsPath>$(BaseIntermediateOutputPath)</MSBuildProjectExtensionsPath>\r\n"
         "  </PropertyGroup>\r\n"
         "  <Import Project=\"Sdk.props\" Sdk=\"Microsoft.NET.Sdk\" />\r\n"
         "  <PropertyGroup>\r\n"
         "    <TargetFramework>net10.0</TargetFramework>\r\n"
         "    <LangVersion>latest</LangVersion>\r\n"
         "    <AssemblyName>" << XmlEscape(spec.name) << "</AssemblyName>\r\n"
         "    <RootNamespace></RootNamespace>\r\n"
         "    <OutputType>Library</OutputType>\r\n"
         "    <Nullable>disable</Nullable>\r\n"
         "    <ImplicitUsings>disable</ImplicitUsings>\r\n"
         "    <AllowUnsafeBlocks>" << (spec.allowUnsafe ? "true" : "false") << "</AllowUnsafeBlocks>\r\n"
         "    <EnableDefaultItems>false</EnableDefaultItems>\r\n"
         "    <GenerateAssemblyInfo>false</GenerateAssemblyInfo>\r\n"
         "    <AppendTargetFrameworkToOutputPath>false</AppendTargetFrameworkToOutputPath>\r\n"
         "    <OutputPath>Library\\ide\\bin\\" << XmlEscape(spec.name) << "\\</OutputPath>\r\n"
         "    <DefineConstants>$(DefineConstants)" << XmlEscape(defines) << "</DefineConstants>\r\n"
         "    <NoWarn>$(NoWarn);CS1591;CS8981</NoWarn>\r\n"
         "    <SatelliteResourceLanguages>en</SatelliteResourceLanguages>\r\n"
         "  </PropertyGroup>\r\n"
         "  <ItemGroup>\r\n" << compile << "  </ItemGroup>\r\n"
         "  <ItemGroup>\r\n"
         "    <Reference Include=\"PrismEngine\">\r\n"
         "      <HintPath>" << XmlEscape(dll) << "</HintPath>\r\n"
         "      <Private>false</Private>\r\n"
         "    </Reference>\r\n" << refs <<
         "  </ItemGroup>\r\n"
         "  <Import Project=\"Sdk.targets\" Sdk=\"Microsoft.NET.Sdk\" />\r\n"
         "</Project>\r\n";
    return o.str();
}

std::string BuildSln(const std::string& csprojFile, const std::string& guid) { return BuildSln({{csprojFile, guid}}); }

std::string BuildSln(const std::vector<std::pair<std::string, std::string>>& projects) {
    std::ostringstream o;
    o << "\r\nMicrosoft Visual Studio Solution File, Format Version 12.00\r\n"
         "# Visual Studio Version 17\r\n"
         "VisualStudioVersion = 17.0.31903.59\r\n"
         "MinimumVisualStudioVersion = 10.0.40219.1\r\n";
    for (auto& [file, guid] : projects)
        o << "Project(\"{9A19103F-16F7-4668-BE54-9A1E7A4F7556}\") = \"" << fs::path(file).stem().string() << "\", \"" << file << "\", \""
          << guid << "\"\r\nEndProject\r\n";
    o << "Global\r\n"
         "\tGlobalSection(SolutionConfigurationPlatforms) = preSolution\r\n"
         "\t\tDebug|Any CPU = Debug|Any CPU\r\n"
         "\t\tRelease|Any CPU = Release|Any CPU\r\n"
         "\tEndGlobalSection\r\n"
         "\tGlobalSection(ProjectConfigurationPlatforms) = postSolution\r\n";
    for (auto& [file, guid] : projects)
        o << "\t\t" << guid << ".Debug|Any CPU.ActiveCfg = Debug|Any CPU\r\n"
             "\t\t" << guid << ".Debug|Any CPU.Build.0 = Debug|Any CPU\r\n"
             "\t\t" << guid << ".Release|Any CPU.ActiveCfg = Release|Any CPU\r\n"
             "\t\t" << guid << ".Release|Any CPU.Build.0 = Release|Any CPU\r\n";
    o << "\tEndGlobalSection\r\n"
         "\tGlobalSection(SolutionProperties) = preSolution\r\n"
         "\t\tHideSolutionNode = FALSE\r\n"
         "\tEndGlobalSection\r\n"
         "EndGlobal\r\n";
    return o.str();
}

std::string BuildSlnx(const std::string& csprojFile) { return BuildSlnx(std::vector<std::string>{csprojFile}); }

std::string BuildSlnx(const std::vector<std::string>& csprojFiles) {
    std::ostringstream o;
    o << "<Solution>\r\n"
         "  <Configurations>\r\n"
         "    <BuildType Name=\"Debug\" />\r\n"
         "    <BuildType Name=\"Release\" />\r\n"
         "    <Platform Name=\"Any CPU\" />\r\n"
         "  </Configurations>\r\n"
         "  </Configurations>\r\n";
    for (auto& f : csprojFiles) o << "  <Project Path=\"" << XmlEscape(f) << "\" />\r\n";
    o << "</Solution>\r\n";
    return o.str();
}

ScriptSolutionFiles WriteScriptSolution(const fs::path& projectRoot, const fs::path& managedDir, bool* ok) {
    ScriptSolutionFiles f;
    std::string name = ScriptSolutionName(projectRoot);
    f.sln = projectRoot / (name + ".sln");
    f.slnx = projectRoot / (name + ".slnx");
    f.csproj = projectRoot / kProjectFile;
    std::string seed = Narrow(projectRoot.lexically_normal().wstring());
    bool good = true;
    std::vector<std::pair<std::string, std::string>> slnProjects;
    std::vector<std::string> files;
    for (const CsprojSpec& spec : ScriptProjectSpecs(projectRoot)) {
        std::string file = spec.name + ".csproj";
        good &= WriteIfChanged(projectRoot / file, BuildCsproj(managedDir, spec));
        // Assembly-CSharp keeps the GUID it always had; other projects derive theirs from their name.
        slnProjects.emplace_back(file, ProjectGuid(spec.name == "Assembly-CSharp" ? seed : seed + "|" + spec.name));
        files.push_back(file);
    }
    good &= WriteIfChanged(f.sln, BuildSln(slnProjects));
    good &= WriteIfChanged(f.slnx, BuildSlnx(files));
    if (ok) *ok = good;
    return f;
}

}  // namespace prism
