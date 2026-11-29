#if !ZENGINE_AOT
using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Text.Json;

namespace ZEngine
{
    // Web builds with scripts (the "webAssemblies" host command): the .NET player's _framework/ holds every assembly of
    // the base library (none is trimmed: scripts compile after the player), and the browser downloads all the boot
    // config lists. This finds the ones a game can reach: the closure of the assembly references of its script
    // assemblies and of the player's roots (its main assembly, the core assemblies). The build leaves the others out.
    // Reflection by name (Type.GetType("..., System.Xml")) into an assembly nothing references is not seen.
    internal static class WebAssemblies
    {
        // {"framework": the player's _framework/ (webcil .wasm), "scripts": the player's script assemblies (.dll),
        //  "roots": assembly names} -> {"drop": [file names in framework], "assemblies": n} | {"error": ...}
        internal static string Find(JsonElement root)
        {
            string framework = root.GetProperty("framework").GetString() ?? "";
            string scripts = root.GetProperty("scripts").GetString() ?? "";
            try
            {
                var files = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);   // assembly -> file name
                var refs = new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
                foreach (string f in Directory.GetFiles(framework, "*.wasm"))
                {
                    byte[]? metadata = WebcilMetadata(File.ReadAllBytes(f));
                    if (metadata == null) continue;   // dotnet.native.wasm and other modules
                    var (name, list) = References(metadata);
                    files[name] = Path.GetFileName(f);
                    refs[name] = list;
                }
                var queue = new Queue<string>();
                foreach (JsonElement r in root.GetProperty("roots").EnumerateArray()) queue.Enqueue(r.GetString() ?? "");
                if (Directory.Exists(scripts))
                    foreach (string f in Directory.GetFiles(scripts, "*.dll"))
                    {
                        using var pe = new PEReader(File.OpenRead(f));
                        MetadataReader md = pe.GetMetadataReader();
                        foreach (AssemblyReferenceHandle h in md.AssemblyReferences)
                            queue.Enqueue(md.GetString(md.GetAssemblyReference(h).Name));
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
                return JsonSerializer.Serialize(new Dictionary<string, object> { ["drop"] = drop, ["assemblies"] = files.Count });
            }
            catch (Exception e)
            {
                return "{\"error\":" + JsonSerializer.Serialize(e.Message) + "}";
            }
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
