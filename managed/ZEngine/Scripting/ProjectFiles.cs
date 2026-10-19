using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;

namespace ZEngine
{
    // Project-relative paths: "Assets/..." lives in the project, "Packages/<name>/..." wherever the package manager
    // resolved the package to (Library/PackageCache/mounts.json; without it, embedded Packages/<name> folders).
    internal static class ProjectFiles
    {
        internal static List<(string name, string dir)> Mounts(string projectRoot)
        {
            var list = new List<(string, string)>();
            string file = Path.Combine(projectRoot, "Library", "PackageCache", "mounts.json");
            if (File.Exists(file))
            {
                try
                {
                    bool unresolved = false;   // e.g. a project copied from another machine (C:\... paths on Linux)
                    using JsonDocument doc = JsonDocument.Parse(File.ReadAllText(file));
                    foreach (JsonProperty p in doc.RootElement.EnumerateObject())
                        if (p.Value.ValueKind == JsonValueKind.String && Directory.Exists(p.Value.GetString()))
                            list.Add((p.Name, p.Value.GetString()!));
                        else unresolved = true;
                    if (!unresolved) return list;
                }
                catch (Exception) { list.Clear(); }
            }
            string packages = Path.Combine(projectRoot, "Packages");
            if (Directory.Exists(packages))
                foreach (string dir in Directory.EnumerateDirectories(packages))
                {
                    string pj = Path.Combine(dir, "package.json");
                    if (!File.Exists(pj)) continue;
                    try
                    {
                        using JsonDocument doc = JsonDocument.Parse(File.ReadAllText(pj));
                        if (doc.RootElement.TryGetProperty("name", out JsonElement n) && n.GetString() is { Length: > 0 } name &&
                            !list.Exists(m => m.Item1 == name))
                            list.Add((name, dir));
                    }
                    catch (Exception) { }
                }
            list.Sort((a, b) => string.CompareOrdinal(a.Item1, b.Item1));
            return list;
        }

        internal static string Absolute(string projectRoot, string rel)
        {
            if (rel.StartsWith("Packages/", StringComparison.Ordinal))
            {
                string rest = rel[9..];
                int slash = rest.IndexOf('/');
                string name = slash < 0 ? rest : rest[..slash];
                foreach (var (n, dir) in Mounts(projectRoot))
                    if (n == name) return slash < 0 ? dir : Path.Combine(dir, rest[(slash + 1)..]);
            }
            return Path.Combine(projectRoot, rel);
        }

        // Folders the asset database ignores: names starting with '.' or ending with '~' (e.g. Samples~).
        internal static bool Hidden(string relativePath)
        {
            foreach (string part in relativePath.Split('/', '\\'))
                if (part.Length > 0 && (part[0] == '.' || part[^1] == '~')) return true;
            return false;
        }
    }
}
