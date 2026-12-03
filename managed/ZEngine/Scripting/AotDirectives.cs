#if !ZENGINE_AOT
using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization.Metadata;

namespace ZEngine
{
    // NativeAOT player builds (the "aotDirectives" host command): reflection in a NativeAOT program creates and fills
    // instances of a generic instantiation such as List<Item> only when the instantiation is named ahead of time. This
    // writes rd.xml runtime directives for every constructed generic type the fields of the player's script assemblies
    // use, recursively (serialized fields are created and set through reflection), plus the System.Text.Json value-type
    // converter instantiations that reflection-based JsonSerializer needs at runtime, read from those assemblies in a
    // throwaway load context.
    internal static class AotDirectives
    {
        const BindingFlags All = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

        sealed class ScanContext : AssemblyLoadContext
        {
            readonly string _dir;
            internal readonly Dictionary<Assembly, byte[]> Images = new();

            public ScanContext(string dir) : base("ZEngineAotScan", isCollectible: true) { _dir = dir; }

            protected override Assembly? Load(AssemblyName name)
            {
                if (name.Name == "ZEngine") return typeof(AotDirectives).Assembly;
                string path = Path.Combine(_dir, name.Name + ".dll");
                return File.Exists(path) ? LoadImage(path) : null;
            }

            // From memory: the files stay unlocked (the next build deletes them).
            internal Assembly LoadImage(string path)
            {
                byte[] bytes = File.ReadAllBytes(path);
                using var ms = new MemoryStream(bytes, writable: false);
                Assembly a = LoadFromStream(ms);
                Images[a] = bytes;
                return a;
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
                var loadedTypes = new List<(Assembly Asm, Type[] Types)>(loaded.Count);
                foreach (Assembly a in loaded)
                {
                    Type[] types;
                    try { types = a.GetTypes(); }
                    catch (ReflectionTypeLoadException e) { types = Array.FindAll(e.Types, t => t != null)!; }
                    loadedTypes.Add((a, types));
                    foreach (Type t in types)
                        foreach (FieldInfo f in t.GetFields(All)) Collect(f.FieldType, found, seen, 0);
                }
                CollectJsonConverters(loadedTypes, ctx.Images, found);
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

        // System.Text.Json's reflection resolver (JsonSerializerIsReflectionEnabledByDefault) constructs generic
        // converters like ArrayConverter<float[], float>, ListOfTConverter<List<int>, int>, EnumConverter<E>,
        // NullableConverter<T>, and ObjectDefaultConverter<Struct> via MakeGenericType. Reference-type-only
        // instantiations share NativeAOT's canonical __Canon code, but instantiations with any value-type argument need
        // explicit rd.xml roots.
        static void CollectJsonConverters(List<(Assembly Asm, Type[] Types)> loaded, Dictionary<Assembly, byte[]> images,
            SortedDictionary<string, SortedSet<string>> found)
        {
            var directRoots = new List<Type>();
            var broadRoots = new List<Type>();
            bool hasIndirectJson = false;

            foreach (var (asm, _) in loaded)
            {
                if (!images.TryGetValue(asm, out byte[]? bytes)) continue;
                using var pe = new PEReader(new MemoryStream(bytes, writable: false));
                if (!pe.HasMetadata) continue;
                MetadataReader mr = pe.GetMetadataReader();
                Module mod = asm.ManifestModule;

                if (HasNonGenericJsonSerializerCall(mr)) hasIndirectJson = true;

                int methodSpecs = mr.GetTableRowCount(TableIndex.MethodSpec);
                for (int row = 1; row <= methodSpecs; row++)
                {
                    MethodSpecification ms = mr.GetMethodSpecification(MetadataTokens.MethodSpecificationHandle(row));
                    bool isStj = IsSystemTextJsonMethod(mr, ms.Method);
                    MethodBase? mb;
                    try { mb = mod.ResolveMethod(0x2B000000 | row); }
                    catch
                    {
                        // An open-generic MethodSpec on System.Text.Json (e.g. a helper `T Load<T>()` calling
                        // `JsonSerializer.Deserialize<T>`) cannot be resolved without the caller's type arguments.
                        if (isStj) hasIndirectJson = true;
                        continue;
                    }
                    if (mb == null || !mb.IsGenericMethod) continue;
                    if (isStj)
                    {
                        foreach (Type arg in mb.GetGenericArguments())
                        {
                            if (arg == typeof(object)) hasIndirectJson = true;
                            directRoots.Add(arg);
                        }
                    }
                }
            }

            foreach (var (asm, types) in loaded)
            {
                // Timeline clip assets deserialize custom fields via JsonSerializer.Deserialize(json, fieldType).
                foreach (Type t in types)
                {
                    if (typeof(Timeline.PlayableAsset).IsAssignableFrom(t))
                        foreach (FieldInfo f in t.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic))
                            broadRoots.Add(f.FieldType);
                    if (hasIndirectJson && !IsNonJsonType(t, allowAnonymous: false))
                    {
                        broadRoots.Add(t);
                        foreach (FieldInfo f in t.GetFields(All)) broadRoots.Add(f.FieldType);
                        foreach (PropertyInfo p in t.GetProperties(All)) broadRoots.Add(p.PropertyType);
                    }
                }

                if (!hasIndirectJson || !images.TryGetValue(asm, out byte[]? bytes)) continue;
                using var pe = new PEReader(new MemoryStream(bytes, writable: false));
                if (!pe.HasMetadata) continue;
                MetadataReader mr = pe.GetMetadataReader();
                Module mod = asm.ManifestModule;

                int methodSpecs = mr.GetTableRowCount(TableIndex.MethodSpec);
                for (int row = 1; row <= methodSpecs; row++)
                {
                    MethodBase? mb;
                    try { mb = mod.ResolveMethod(0x2B000000 | row); }
                    catch { continue; }
                    if (mb != null && mb.IsGenericMethod)
                        broadRoots.AddRange(mb.GetGenericArguments());
                }

                int typeSpecs = mr.GetTableRowCount(TableIndex.TypeSpec);
                for (int row = 1; row <= typeSpecs; row++)
                {
                    try { broadRoots.Add(mod.ResolveType(0x1B000000 | row)); }
                    catch { }
                }
            }

            if (directRoots.Count == 0 && broadRoots.Count == 0) return;

            var resolver = new DefaultJsonTypeInfoResolver();
            var options = new JsonSerializerOptions { IncludeFields = true, TypeInfoResolver = resolver };
            var seen = new HashSet<Type>();
            foreach (Type t in directRoots) CollectJson(t, resolver, options, found, seen, 0, allowAnonymous: true);
            foreach (Type t in broadRoots) CollectJson(t, resolver, options, found, seen, 0, allowAnonymous: false);
        }

        static bool IsSystemTextJsonMethod(MetadataReader mr, EntityHandle methodHandle)
        {
            if (methodHandle.Kind != HandleKind.MemberReference) return false;
            MemberReference member = mr.GetMemberReference((MemberReferenceHandle)methodHandle);
            if (member.Parent.Kind != HandleKind.TypeReference) return false;
            TypeReference tr = mr.GetTypeReference((TypeReferenceHandle)member.Parent);
            string ns = mr.GetString(tr.Namespace);
            return ns == "System.Text.Json" || ns.StartsWith("System.Text.Json.", StringComparison.Ordinal);
        }

        static bool HasNonGenericJsonSerializerCall(MetadataReader mr)
        {
            foreach (TypeReferenceHandle h in mr.TypeReferences)
            {
                TypeReference tr = mr.GetTypeReference(h);
                if (mr.StringComparer.Equals(tr.Namespace, "System.Text.Json.Serialization.Metadata") &&
                    mr.StringComparer.Equals(tr.Name, "DefaultJsonTypeInfoResolver"))
                    return true;
            }
            foreach (MemberReferenceHandle h in mr.MemberReferences)
            {
                MemberReference member = mr.GetMemberReference(h);
                if (member.Parent.Kind != HandleKind.TypeReference) continue;
                TypeReference tr = mr.GetTypeReference((TypeReferenceHandle)member.Parent);
                if (!mr.StringComparer.Equals(tr.Namespace, "System.Text.Json") ||
                    !mr.StringComparer.Equals(tr.Name, "JsonSerializer"))
                    continue;
                BlobReader br = mr.GetBlobReader(member.Signature);
                if (!br.ReadSignatureHeader().IsGeneric) return true;
            }
            return false;
        }

        static void CollectJson(Type t, DefaultJsonTypeInfoResolver resolver, JsonSerializerOptions options,
            SortedDictionary<string, SortedSet<string>> found, HashSet<Type> seen, int depth, bool allowAnonymous)
        {
            if (depth > 8 || IsNonJsonType(t, allowAnonymous) || !seen.Add(t)) return;
            JsonTypeInfo? ti;
            try { ti = resolver.GetTypeInfo(t, options); }
            catch { return; }
            if (ti == null) return;

            Type converter = ti.Converter.GetType();
            if (converter.IsConstructedGenericType && !converter.ContainsGenericParameters && HasValueTypeArg(converter))
            {
                string defName = converter.GetGenericTypeDefinition().FullName ?? "";
                if (!defName.StartsWith("System.Text.Json.Serialization.Converters.UnsupportedTypeConverter", StringComparison.Ordinal))
                    Add(converter, found);
            }

            if (Nullable.GetUnderlyingType(t) is Type under)
                CollectJson(under, resolver, options, found, seen, depth + 1, allowAnonymous);
            if (ti.ElementType != null)
                CollectJson(ti.ElementType, resolver, options, found, seen, depth + 1, allowAnonymous);
            if (ti.KeyType != null)
                CollectJson(ti.KeyType, resolver, options, found, seen, depth + 1, allowAnonymous);
            foreach (JsonPropertyInfo p in ti.Properties)
                CollectJson(p.PropertyType, resolver, options, found, seen, depth + 1, allowAnonymous);
        }

        static bool HasValueTypeArg(Type t)
        {
            foreach (Type a in t.GetGenericArguments())
                if (a.IsValueType) return true;
            return false;
        }

        static bool IsNonJsonType(Type? t, bool allowAnonymous)
        {
            if (t == null || t.IsPointer || t.IsByRef || t.IsByRefLike || t.ContainsGenericParameters) return true;
            if (t == typeof(void) || t == typeof(IntPtr) || t == typeof(UIntPtr)) return true;
            if (IsCompilerGenerated(t, allowAnonymous)) return true;
            if (typeof(Delegate).IsAssignableFrom(t) || typeof(MemberInfo).IsAssignableFrom(t) ||
                typeof(Exception).IsAssignableFrom(t) || typeof(Attribute).IsAssignableFrom(t) ||
                typeof(Stream).IsAssignableFrom(t) || typeof(Object).IsAssignableFrom(t) ||
                typeof(UIElements.VisualElement).IsAssignableFrom(t) ||
                typeof(System.Collections.IEnumerator).IsAssignableFrom(t) ||
                typeof(System.Threading.Tasks.Task).IsAssignableFrom(t))
                return true;
            string? ns = t.Namespace;
            if (ns != null && (ns.StartsWith("ZEngine.UIElements", StringComparison.Ordinal) ||
                ns.StartsWith("System.Text.Json", StringComparison.Ordinal) ||
                ns.StartsWith("System.Runtime.CompilerServices", StringComparison.Ordinal)))
                return true;
            if (!t.IsPublic && !t.IsNestedPublic && IsFrameworkAssembly(t.Assembly)) return true;
            if (t.HasElementType) return IsNonJsonType(t.GetElementType(), allowAnonymous);
            if (t.IsConstructedGenericType)
            {
                foreach (Type a in t.GetGenericArguments())
                    if (IsNonJsonType(a, allowAnonymous)) return true;
            }
            return false;
        }

        static bool IsCompilerGenerated(Type t, bool allowAnonymous)
        {
            for (Type? c = t; c != null; c = c.DeclaringType)
            {
                if (allowAnonymous && c.Name.StartsWith("<>f__AnonymousType", StringComparison.Ordinal))
                    continue;
                if (c.Name.StartsWith('<') || c.IsDefined(typeof(CompilerGeneratedAttribute), false))
                    return true;
            }
            return false;
        }

        static bool IsFrameworkAssembly(Assembly a)
        {
            string n = a.GetName().Name ?? "";
            return n == "ZEngine" || n == "System" || n == "mscorlib" || n == "netstandard" ||
                n.StartsWith("System.", StringComparison.Ordinal) ||
                n.StartsWith("Microsoft.", StringComparison.Ordinal);
        }

        static void Add(Type t, SortedDictionary<string, SortedSet<string>> found)
        {
            string asm = t.GetGenericTypeDefinition().Assembly.GetName().Name ?? "";
            if (!found.TryGetValue(asm, out SortedSet<string>? names))
                found[asm] = names = new SortedSet<string>(StringComparer.Ordinal);
            names.Add(Name(t));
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
            Add(t, found);
            foreach (Type a in t.GetGenericArguments()) Collect(a, found, seen, depth + 1);
            foreach (FieldInfo f in t.GetFields(All)) Collect(f.FieldType, found, seen, depth + 1);
        }

        // The rd.xml form: List`1[[Item,Assembly-CSharp]] (arguments with their assemblies).
        static string Name(Type t)
        {
            if (t.IsArray)
            {
                int rank = t.GetArrayRank();
                return Name(t.GetElementType()!) + (rank == 1 ? "[]" : "[" + new string(',', rank - 1) + "]");
            }
            if (!t.IsConstructedGenericType) return t.FullName ?? t.Name;
            var args = Array.ConvertAll(t.GetGenericArguments(), a => "[" + Name(a) + "," + a.Assembly.GetName().Name + "]");
            return t.GetGenericTypeDefinition().FullName + "[" + string.Join(",", args) + "]";
        }

        static string Xml(string s) => s.Replace("&", "&amp;").Replace("<", "&lt;").Replace(">", "&gt;").Replace("\"", "&quot;");
    }
}
#endif
