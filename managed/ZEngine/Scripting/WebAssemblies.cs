#if !ZENGINE_AOT
using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using System.Text.Json;

namespace ZEngine
{
    // Web builds with scripts (the "webAssemblies" host command): the .NET player's _framework/ holds every assembly of
    // the base library (none is trimmed: scripts compile after the player), and the browser downloads all the boot
    // config lists. This finds the ones a game can reach: the closure of the assembly references of its script
    // assemblies, string-literal assembly references used by reflection (Type.GetType / Assembly.Load /
    // Activator.CreateInstance), explicit roots (including Assets/link.xml), and the player's roots.
    internal static class WebAssemblies
    {
        // {"framework": _framework/ (webcil .wasm) or shared/Microsoft.NETCore.App/<ver> (PE .dll),
        //  "managed": optional managed/ folder (ZEngine.dll etc., excluding Roslyn),
        //  "scripts": the player's script assemblies (.dll),
        //  "roots": assembly names,
        //  "format": optional "wasm" | "dll" (default: "wasm")} ->
        // {"drop": [file names in framework], "assemblies": n, "reflectionPreserved": [...], "warnings": [...]} | {"error": ...}
        internal static string Find(JsonElement root)
        {
            string framework = root.GetProperty("framework").GetString() ?? "";
            string scripts = root.TryGetProperty("scripts", out var sp) ? (sp.GetString() ?? "") : "";
            string managed = root.TryGetProperty("managed", out var mp) ? (mp.GetString() ?? "") : "";
            string format = root.TryGetProperty("format", out var fp) ? (fp.GetString() ?? "wasm") : "wasm";
            try
            {
                var files = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);   // assembly -> file name
                var refs = new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
                if (string.Equals(format, "dll", StringComparison.OrdinalIgnoreCase))
                {
                    foreach (string f in Directory.GetFiles(framework, "*.dll"))
                    {
                        try
                        {
                            using var pe = new PEReader(File.OpenRead(f));
                            if (!pe.HasMetadata) continue;   // native DLL (coreclr.dll, clrjit.dll, ...)
                            MetadataReader md = pe.GetMetadataReader();
                            if (!md.IsAssembly) continue;
                            var list = new List<string>();
                            foreach (AssemblyReferenceHandle h in md.AssemblyReferences)
                                list.Add(md.GetString(md.GetAssemblyReference(h).Name));
                            string name = md.GetString(md.GetAssemblyDefinition().Name);
                            files[name] = Path.GetFileName(f);
                            refs[name] = list;
                        }
                        catch (BadImageFormatException) { }
                    }
                }
                else
                {
                    foreach (string f in Directory.GetFiles(framework, "*.wasm"))
                    {
                        byte[]? metadata = WebcilMetadata(File.ReadAllBytes(f));
                        if (metadata == null) continue;   // dotnet.native.wasm and other modules
                        var (name, list) = References(metadata);
                        files[name] = Path.GetFileName(f);
                        refs[name] = list;
                    }
                }
                var queue = new Queue<string>();
                foreach (JsonElement r in root.GetProperty("roots").EnumerateArray()) queue.Enqueue(r.GetString() ?? "");
                var reflectionPreserved = new SortedSet<string>(StringComparer.OrdinalIgnoreCase);
                var warnings = new List<string>();
                if (!string.IsNullOrEmpty(managed) && Directory.Exists(managed))
                    foreach (string f in Directory.GetFiles(managed, "*.dll"))
                    {
                        string fileName = Path.GetFileName(f);
                        if (fileName.StartsWith("Microsoft.CodeAnalysis", StringComparison.OrdinalIgnoreCase)) continue;
                        try
                        {
                            using var pe = new PEReader(File.OpenRead(f));
                            if (!pe.HasMetadata) continue;
                            MetadataReader md = pe.GetMetadataReader();
                            ScanScriptAssembly(md, files, queue, reflectionPreserved, warnings, fileName);
                        }
                        catch (BadImageFormatException) { }
                    }
                if (!string.IsNullOrEmpty(scripts) && Directory.Exists(scripts))
                    foreach (string f in Directory.GetFiles(scripts, "*.dll"))
                    {
                        using var pe = new PEReader(File.OpenRead(f));
                        MetadataReader md = pe.GetMetadataReader();
                        ScanScriptAssembly(md, files, queue, reflectionPreserved, warnings, Path.GetFileName(f));
                    }
                var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                while (queue.Count > 0)
                {
                    string n = queue.Dequeue();
                    if (!seen.Add(n) || !refs.TryGetValue(n, out List<string>? next)) continue;
                    foreach (string x in next) queue.Enqueue(x);
                }
                var drop = new List<string>();
                foreach (var (name, file) in files)
                    if (!seen.Contains(name)) drop.Add(file);
                drop.Sort(StringComparer.Ordinal);
                return JsonSerializer.Serialize(new Dictionary<string, object>
                {
                    ["drop"] = drop,
                    ["assemblies"] = files.Count,
                    ["reflectionPreserved"] = new List<string>(reflectionPreserved),
                    ["warnings"] = warnings,
                });
            }
            catch (Exception e)
            {
                return "{\"error\":" + JsonSerializer.Serialize(e.Message) + "}";
            }
        }

        // Walks one script DLL's metadata: enqueues direct AssemblyRefs, scans #US string literals for
        // assembly-qualified type names and (when dynamic reflection APIs are called) direct framework assembly names,
        // and records a build warning when dynamic reflection APIs are invoked.
        internal static void ScanScriptAssembly(
            MetadataReader md,
            IReadOnlyDictionary<string, string> frameworkFiles,
            Queue<string> queue,
            ISet<string> reflectionPreserved,
            List<string> warnings,
            string fileName)
        {
            foreach (AssemblyReferenceHandle h in md.AssemblyReferences)
                queue.Enqueue(md.GetString(md.GetAssemblyReference(h).Name));

            var dynamicCalls = new SortedSet<string>(StringComparer.Ordinal);
            foreach (MemberReferenceHandle h in md.MemberReferences)
            {
                MemberReference mr = md.GetMemberReference(h);
                if (mr.Parent.Kind != HandleKind.TypeReference) continue;
                TypeReference tr = md.GetTypeReference((TypeReferenceHandle)mr.Parent);
                string ns = md.GetString(tr.Namespace);
                string typeName = md.GetString(tr.Name);
                string method = md.GetString(mr.Name);
                if (IsDynamicReflectionCall(ns, typeName, method))
                    dynamicCalls.Add($"{ns}.{typeName}.{method}");
            }

            var foundInThis = new SortedSet<string>(StringComparer.OrdinalIgnoreCase);
            bool hasDynamic = dynamicCalls.Count > 0;
            UserStringHandle us = MetadataTokens.UserStringHandle(1);
            int heapSize = md.GetHeapSize(HeapIndex.UserString);
            while (!us.IsNil && MetadataTokens.GetHeapOffset(us) < heapSize)
            {
                string literal = md.GetUserString(us);
                if (!string.IsNullOrWhiteSpace(literal))
                {
                    if (hasDynamic && frameworkFiles.ContainsKey(literal.Trim()))
                    {
                        string trimmed = literal.Trim();
                        queue.Enqueue(trimmed);
                        reflectionPreserved.Add(trimmed);
                        foundInThis.Add(trimmed);
                    }
                    foreach (string candidate in ExtractAssemblyCandidates(literal))
                    {
                        if (frameworkFiles.ContainsKey(candidate))
                        {
                            queue.Enqueue(candidate);
                            reflectionPreserved.Add(candidate);
                            foundInThis.Add(candidate);
                        }
                    }
                }
                us = md.GetNextHandle(us);
            }

            if (hasDynamic)
            {
                string calls = string.Join(", ", dynamicCalls);
                string kept = foundInThis.Count > 0 ? $" (preserved literals: {string.Join(", ", foundInThis)})" : "";
                warnings.Add(
                    $"{fileName}: calls dynamic reflection ({calls}){kept}; if any target assembly is built dynamically at runtime, list it in Assets/link.xml");
            }
        }

        static bool IsDynamicReflectionCall(string ns, string typeName, string method)
        {
            if (ns == "System" && typeName == "Type" && method == "GetType") return true;
            if (ns == "System" && typeName == "Activator" && method == "CreateInstance") return true;
            if (ns == "System.Reflection" && typeName == "Assembly" &&
                (method == "Load" || method == "LoadFrom" || method == "LoadWithPartialName")) return true;
            if (ns == "System.Reflection" && typeName == "AssemblyName" && method == ".ctor") return true;
            return false;
        }

        // Extracts potential assembly names from assembly-qualified type names, e.g.
        // "System.Xml.XmlDocument, System.Xml, Version=..." or generic
        // "System.Collections.Generic.List`1[[My.T, System.Net.Http]], System.Private.CoreLib".
        internal static IEnumerable<string> ExtractAssemblyCandidates(string literal)
        {
            if (literal.IndexOf(',') < 0) yield break;
            int idx = 0;
            while ((idx = literal.IndexOf(',', idx)) >= 0)
            {
                idx++;
                while (idx < literal.Length && literal[idx] == ' ') idx++;
                int start = idx;
                while (idx < literal.Length)
                {
                    char c = literal[idx];
                    if (c == ',' || c == ']' || c == '[' || c == '=' || char.IsWhiteSpace(c)) break;
                    idx++;
                }
                if (idx > start)
                {
                    string token = literal.Substring(start, idx - start);
                    // Skip assembly attributes like Version=..., Culture=..., PublicKeyToken=...
                    if (idx < literal.Length && literal[idx] == '=') continue;
                    if (token.Length >= 2 && IsAssemblyNameToken(token))
                        yield return token;
                }
            }
        }

        static bool IsAssemblyNameToken(string token)
        {
            foreach (char c in token)
            {
                if (!(char.IsLetterOrDigit(c) || c == '.' || c == '_' || c == '-')) return false;
            }
            return char.IsLetter(token[0]) || token[0] == '_';
        }

        static unsafe (string, List<string>) References(byte[] metadata)
        {
            fixed (byte* p = metadata)
            {
                var md = new MetadataReader(p, metadata.Length);
                var list = new List<string>();
                foreach (AssemblyReferenceHandle h in md.AssemblyReferences) list.Add(md.GetString(md.GetAssemblyReference(h).Name));
                return (md.GetString(md.GetAssemblyDefinition().Name), list);
            }
        }

        // The metadata of a webcil assembly in its WebAssembly wrapper (dotnet/runtime, docs/design/mono/webcil.md):
        // the module's second data segment is the webcil image, a "WbIL" header, section headers (virtual size,
        // virtual address, raw size, raw offset) and the sections, among them the CLI header pointing at the
        // metadata. Null for a file that is no webcil assembly.
        static byte[]? WebcilMetadata(byte[] wasm)
        {
            if (wasm.Length < 8 || wasm[0] != 0 || wasm[1] != (byte)'a' || wasm[2] != (byte)'s' || wasm[3] != (byte)'m')
                return null;
            int at = 8;
            while (at < wasm.Length)
            {
                byte id = wasm[at++];
                int size = (int)Leb(wasm, ref at);
                int end = at + size;
                if (id == 11)   // data
                {
                    uint count = Leb(wasm, ref at);
                    for (uint i = 0; i < count && at < end; i++)
                    {
                        uint flags = Leb(wasm, ref at);
                        if (flags == 2) Leb(wasm, ref at);   // memory index
                        if (flags != 1)   // active: an offset expression up to its end opcode
                            while (wasm[at++] != 0x0B) { }
                        int len = (int)Leb(wasm, ref at);
                        if (i == 1) return Metadata(new ReadOnlySpan<byte>(wasm, at, len));
                        at += len;
                    }
                    return null;
                }
                at = end;
            }
            return null;
        }

        static byte[]? Metadata(ReadOnlySpan<byte> image)
        {
            if (image.Length < 28 || image[0] != (byte)'W' || image[1] != (byte)'b' || image[2] != (byte)'I' || image[3] != (byte)'L')
                return null;
            int cli = Offset(image, BitConverter.ToUInt32(image.Slice(12, 4)));
            if (cli < 0) return null;
            int md = Offset(image, BitConverter.ToUInt32(image.Slice(cli + 8, 4)));
            int mdSize = (int)BitConverter.ToUInt32(image.Slice(cli + 12, 4));
            return md < 0 ? null : image.Slice(md, mdSize).ToArray();
        }

        // The offset in a webcil image of a relative virtual address, -1 when no section holds it.
        static int Offset(ReadOnlySpan<byte> image, uint rva)
        {
            int sections = BitConverter.ToUInt16(image.Slice(8, 2));
            for (int s = 0; s < sections; s++)
            {
                ReadOnlySpan<byte> h = image.Slice(28 + 16 * s, 16);
                uint va = BitConverter.ToUInt32(h.Slice(4, 4)), raw = BitConverter.ToUInt32(h.Slice(8, 4));
                if (rva >= va && rva < va + raw) return (int)(BitConverter.ToUInt32(h.Slice(12, 4)) + (rva - va));
            }
            return -1;
        }

        static uint Leb(byte[] b, ref int at)
        {
            uint v = 0;
            for (int shift = 0; ; shift += 7)
            {
                byte x = b[at++];
                v |= (uint)(x & 0x7F) << shift;
                if ((x & 0x80) == 0) return v;
            }
        }
    }
}
#endif
