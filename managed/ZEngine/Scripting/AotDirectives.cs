#if !ZENGINE_AOT
using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Runtime.Loader;
using System.Text;
using System.Text.Json;

namespace ZEngine
{
    // NativeAOT player builds (the "aotDirectives" host command): reflection in a NativeAOT program creates and fills
    // instances of a generic instantiation such as List<Item> only when the instantiation is named ahead of time. This
    // writes rd.xml runtime directives for every constructed generic type the fields of the player's script assemblies
    // use, recursively (serialized fields are created and set through reflection), read from those assemblies in a
    // throwaway load context.
    internal static class AotDirectives
    {
        const BindingFlags All = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

        sealed class ScanContext : AssemblyLoadContext
        {
            readonly string m_Dir;

            public ScanContext(string dir) : base("ZEngineAotScan", isCollectible: true) { m_Dir = dir; }

            protected override Assembly? Load(AssemblyName name)
            {
                if (name.Name == "ZEngine") return typeof(AotDirectives).Assembly;
                string path = Path.Combine(m_Dir, name.Name + ".dll");
                return File.Exists(path) ? LoadImage(path) : null;
            }

            // From memory: the files stay unlocked (the next build deletes them).
            internal Assembly LoadImage(string path)
            {
                using var ms = new MemoryStream(File.ReadAllBytes(path));
                return LoadFromStream(ms);
            }
        }

        // {"dir": the player's script assemblies, "out": the rd.xml to write} -> {"ok": true, "types": n} | {"error": ...}
        internal static string Write(JsonElement root)
        {
            string dir = root.GetProperty("dir").GetString() ?? "";
            string output = root.GetProperty("out").GetString() ?? "";
            var found = new SortedDictionary<string, SortedSet<string>>(StringComparer.Ordinal);   // assembly -> type names
            var seen = new HashSet<Type>();
            var ctx = new ScanContext(dir);
            try
            {
                var loaded = new List<Assembly>();
                foreach (string file in Directory.GetFiles(dir, "*.dll"))   // through Load: siblings resolve to the same
                    loaded.Add(ctx.LoadFromAssemblyName(new AssemblyName(Path.GetFileNameWithoutExtension(file))));
                foreach (Assembly a in loaded)
                {
                    Type[] types;
                    try { types = a.GetTypes(); }
                    catch (ReflectionTypeLoadException e) { types = Array.FindAll(e.Types, t => t != null)!; }
                    foreach (Type t in types)
                        foreach (FieldInfo f in t.GetFields(All)) Collect(f.FieldType, found, seen, 0);
                }
            }
            catch (Exception e)
            {
                return "{\"error\":" + JsonSerializer.Serialize(e.Message) + "}";
            }
            finally { ctx.Unload(); }

            var sb = new StringBuilder();
            sb.Append("<Directives xmlns=\"http://schemas.microsoft.com/netfx/2013/01/metadata\">\n  <Application>\n");
            int count = 0;
            foreach (var (asm, names) in found)
            {
                sb.Append("    <Assembly Name=\"").Append(Xml(asm)).Append("\">\n");
                foreach (string n in names)
                {
                    sb.Append("      <Type Name=\"").Append(Xml(n)).Append("\" Dynamic=\"Required All\" />\n");
                    count++;
                }
                sb.Append("    </Assembly>\n");
            }
            sb.Append("  </Application>\n</Directives>\n");
            File.WriteAllText(output, sb.ToString());
            return "{\"ok\":true,\"types\":" + count + "}";
        }

        // `t` and the constructed generic types it is made of, its element types and, for instantiations, the types of
        // their own fields (a generic serializable struct holding a List<T>).
        static void Collect(Type t, SortedDictionary<string, SortedSet<string>> found, HashSet<Type> seen, int depth)
        {
            if (depth > 8 || !seen.Add(t)) return;
            if (t.HasElementType)
            {
                Collect(t.GetElementType()!, found, seen, depth + 1);
                return;
            }
            if (!t.IsConstructedGenericType || t.ContainsGenericParameters) return;
            string asm = t.GetGenericTypeDefinition().Assembly.GetName().Name ?? "";
            if (!found.TryGetValue(asm, out SortedSet<string>? names)) found[asm] = names = new SortedSet<string>(StringComparer.Ordinal);
            names.Add(Name(t));
            foreach (Type a in t.GetGenericArguments()) Collect(a, found, seen, depth + 1);
            foreach (FieldInfo f in t.GetFields(All)) Collect(f.FieldType, found, seen, depth + 1);
        }

        // The rd.xml form: List`1[[Item,Assembly-CSharp]] (arguments with their assemblies).
        static string Name(Type t)
        {
            if (!t.IsConstructedGenericType) return t.FullName ?? t.Name;
            var args = Array.ConvertAll(t.GetGenericArguments(), a => "[" + Name(a) + "," + a.Assembly.GetName().Name + "]");
            return t.GetGenericTypeDefinition().FullName + "[" + string.Join(",", args) + "]";
        }

        static string Xml(string s) => s.Replace("&", "&amp;").Replace("<", "&lt;").Replace(">", "&gt;").Replace("\"", "&quot;");
    }
}
#endif
