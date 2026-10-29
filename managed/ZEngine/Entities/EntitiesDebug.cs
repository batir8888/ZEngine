using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using System.Text.Json;

namespace ZEngine.Entities
{
    // What the editor shows of the ECS in Play mode (the managed JSON commands of Lifecycle): the worlds and their
    // entities in the Hierarchy, an entity's components in the Inspector, and the Systems window's tree of system
    // groups and systems with their queries, timings and UpdateBefore/UpdateAfter relationships.
    internal static unsafe class EntitiesDebug
    {
        // ---- worlds and entities ------------------------------------------------------------------------------------

        // {"worlds": [{"index", "name", "entities", "gameObjects", "systems"}]}
        public static string Worlds()
        {
            return Write(w =>
            {
                w.WriteStartArray("worlds");
                for (int i = 0; i < World.All.Count; i++)
                {
                    World world = World.All[i];
                    if (!world.IsCreated) continue;
                    EntityManager m = world.EntityManager;
                    w.WriteStartObject();
                    w.WriteNumber("index", i);
                    w.WriteString("name", world.Name);
                    w.WriteNumber("entities", m.EntityCount);
                    w.WriteNumber("gameObjects", CountWith(m, TypeManager.GetTypeIndex<CompanionLink>()));
                    w.WriteNumber("systems", world.Systems.Count);
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            });
        }

        static int CountWith(EntityManager m, int type)
        {
            int n = 0;
            foreach (Archetype a in m._archetypes)
                if (Array.BinarySearch(a.Types, type) >= 0) n += a.EntityCount;
            return n;
        }

        static World? WorldAt(JsonElement root)
        {
            int i = root.TryGetProperty("world", out JsonElement v) && v.ValueKind == JsonValueKind.Number ? v.GetInt32() : 0;
            return i >= 0 && i < World.All.Count && World.All[i].IsCreated ? World.All[i] : null;
        }

        static string Str(JsonElement root, string name) =>
            root.TryGetProperty(name, out JsonElement v) && v.ValueKind == JsonValueKind.String ? v.GetString() ?? "" : "";

        static int Int(JsonElement root, string name, int fallback) =>
            root.TryGetProperty(name, out JsonElement v) && v.ValueKind == JsonValueKind.Number ? v.GetInt32() : fallback;

        // The entities of a world that are not GameObjects (those show in the Hierarchy as GameObjects), by index:
        // {"total", "entities": [{"index", "version", "name"}]} for `limit` of them from `offset`. The filter matches
        // names; "t:Name" matches the entities with a component of that type name (case-insensitive, as in Unity's
        // Hierarchy).
        public static string List(JsonElement root)
        {
            World? world = WorldAt(root);
            string filter = Str(root, "filter").Trim();
            int offset = Math.Max(0, Int(root, "offset", 0)), limit = Math.Max(0, Int(root, "limit", 1000));
            var found = new List<Entity>();
            if (world != null)
            {
                EntityManager m = world.EntityManager;
                int link = TypeManager.GetTypeIndex<CompanionLink>();
                string? type = filter.StartsWith("t:", StringComparison.OrdinalIgnoreCase) ? filter[2..].Trim() : null;
                foreach (Archetype a in m._archetypes)
                {
                    if (a.EntityCount == 0 || Array.BinarySearch(a.Types, link) >= 0) continue;
                    if (type != null && !HasTypeNamed(a, type)) continue;
                    for (int c = 0; c < a.ChunkCount; c++)
                    {
                        Chunk* chunk = a.ChunkAt(c);
                        Entity* ids = Chunk.Entities(chunk);
                        for (int i = 0; i < chunk->Count; i++)
                        {
                            Entity e = ids[i];
                            if (type == null && filter.Length > 0 && !Label(m, e).Contains(filter, StringComparison.OrdinalIgnoreCase)) continue;
                            found.Add(e);
                        }
                    }
                }
                found.Sort();
            }
            return Write(w =>
            {
                w.WriteNumber("total", found.Count);
                w.WriteStartArray("entities");
                for (int i = offset; i < found.Count && i < offset + limit; i++)
                {
                    Entity e = found[i];
                    w.WriteStartObject();
                    w.WriteNumber("index", e.Index);
                    w.WriteNumber("version", e.Version);
                    w.WriteString("name", Label(world!.EntityManager, e));
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            });
        }

        static bool HasTypeNamed(Archetype a, string name)
        {
            foreach (int t in a.Types)
                if (TypeManager.GetType(t).Name.Equals(name, StringComparison.OrdinalIgnoreCase)) return true;
            return false;
        }

        // The entity's name, else "Entity(index:version)".
        static string Label(EntityManager m, Entity e)
        {
            string n = m.GetName(e);
            return n.Length > 0 ? n : e.ToString();
        }

        // An entity's components: {"exists", "name", "entity", "chunkCapacity", "components": [{"type", "namespace",
        // "kind", "enabled"?, "length"?, "value"?, "fields": [{"name", "value"}]}]}.
        public static string Inspect(JsonElement root)
        {
            World? world = WorldAt(root);
            var e = new Entity { Index = Int(root, "index", -1), Version = Int(root, "version", 0) };
            EntityManager? m = world?.EntityManager;
            bool exists = m != null && m.Exists(e);
            return Write(w =>
            {
                w.WriteBoolean("exists", exists);
                if (!exists) return;
                w.WriteString("name", Label(m!, e));
                w.WriteString("entity", e.ToString());
                EntityArchetype archetype = m!.GetArchetype(e);
                w.WriteNumber("chunkCapacity", archetype.ChunkCapacity);
                w.WriteStartArray("components");
                foreach (ComponentType ct in archetype.GetComponentTypes())
                {
                    int t = ct.TypeIndex;
                    Type type = TypeManager.GetType(t);
                    ComponentKind kind = TypeManager.GetKind(t);
                    w.WriteStartObject();
                    w.WriteString("type", TypeName(type));
                    w.WriteString("namespace", type.Namespace ?? "");
                    w.WriteString("kind", kind.ToString());
                    try
                    {
                        if (TypeManager.IsEnableable(t)) w.WriteBoolean("enabled", (bool)Call(s_isEnabled, type, m, e)!);
                        switch (kind)
                        {
                            case ComponentKind.Data:
                                Fields(w, Call(s_getData, type, m, e));
                                break;
                            case ComponentKind.Buffer:
                            {
                                object buffer = Call(s_getBuffer, type, m, e, true)!;
                                w.WriteNumber("length", (int)buffer.GetType().GetProperty("Length")!.GetValue(buffer)!);
                                break;
                            }
                            case ComponentKind.Shared:
                                Fields(w, Call(s_getShared, type, m, e));
                                break;
                            case ComponentKind.Managed:
                            {
                                object? o = m.GetObjectOrNull(e, t);
                                w.WriteString("value", o is ZEngine.Object u ? u.name : o?.ToString() ?? "null");
                                break;
                            }
                        }
                    }
                    catch (Exception ex)
                    {
                        w.WriteString("error", (ex is TargetInvocationException { InnerException: { } inner } ? inner : ex).Message);
                    }
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            });
        }

        static readonly MethodInfo s_getData = FindGeneric(nameof(EntityManager.GetComponentData), 1);
        static readonly MethodInfo s_getBuffer = FindGeneric(nameof(EntityManager.GetBuffer), 2);
        static readonly MethodInfo s_getShared = FindGeneric(nameof(EntityManager.GetSharedComponent), 1);
        static readonly MethodInfo s_isEnabled = FindGeneric(nameof(EntityManager.IsComponentEnabled), 1);
        static readonly Dictionary<(MethodInfo, Type), MethodInfo> s_made = new();

        // The generic EntityManager method taking (Entity, ...) with `parameters` parameters.
        static MethodInfo FindGeneric(string name, int parameters)
        {
            foreach (MethodInfo mi in typeof(EntityManager).GetMethods())
                if (mi.Name == name && mi.IsGenericMethodDefinition && mi.GetParameters() is { } p && p.Length == parameters && p[0].ParameterType == typeof(Entity))
                    return mi;
            throw new MissingMethodException(nameof(EntityManager), name);
        }

        static object? Call(MethodInfo generic, Type type, EntityManager m, Entity e, params object[] more)
        {
            if (!s_made.TryGetValue((generic, type), out MethodInfo? made)) s_made[(generic, type)] = made = generic.MakeGenericMethod(type);
            var args = new object[1 + more.Length];
            args[0] = e;
            more.CopyTo(args, 1);
            return made.Invoke(m, args);
        }

        static void Fields(Utf8JsonWriter w, object? value)
        {
            w.WriteStartArray("fields");
            if (value != null)
            {
                int n = 0;
                foreach (FieldInfo f in value.GetType().GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic))
                {
                    if (n++ == 32) break;
                    w.WriteStartObject();
                    w.WriteString("name", f.IsPublic ? f.Name : f.Name.TrimStart('_'));
                    w.WriteString("value", Format(f.GetValue(value)));
                    w.WriteEndObject();
                }
            }
            w.WriteEndArray();
        }

        static string Format(object? v) => v switch
        {
            null => "null",
            float f => f.ToString("0.###", CultureInfo.InvariantCulture),
            double d => d.ToString("0.###", CultureInfo.InvariantCulture),
            IFormattable x => x.ToString(null, CultureInfo.InvariantCulture),
            ZEngine.Object o => o.name,
            _ => v.ToString() ?? "",
        };

        // "Foo", "Foo<Bar>" for generic types (CompanionComponent<Light>).
        static string TypeName(Type t)
        {
            if (!t.IsGenericType) return t.Name;
            string name = t.Name[..t.Name.IndexOf('`')];
            var args = new List<string>();
            foreach (Type a in t.GetGenericArguments()) args.Add(TypeName(a));
            return $"{name}<{string.Join(", ", args)}>";
        }

        // ---- systems ------------------------------------------------------------------------------------------------

        static readonly Type[] s_rootOrder =
        {
            typeof(InitializationSystemGroup), typeof(FixedStepSimulationSystemGroup), typeof(SimulationSystemGroup), typeof(PresentationSystemGroup),
        };

        // The systems of a world as a tree of groups in update order: {"world", "systems": [{"name", "type", "group",
        // "enabled", "running", "ms", "entities", "before", "after", "queries", "children"}]}. Root systems (in no
        // group) come in frame order.
        public static string Systems(JsonElement root)
        {
            World? world = WorldAt(root);
            return Write(w =>
            {
                w.WriteString("world", world?.Name ?? "");
                w.WriteStartArray("systems");
                if (world != null)
                {
                    var inGroup = new HashSet<SystemState>();
                    foreach (SystemState s in world.Systems)
                        if (s._managed is ComponentSystemGroup g) inGroup.UnionWith(g._systems);
                    var roots = new List<SystemState>();
                    foreach (SystemState s in world.Systems)
                        if (!inGroup.Contains(s)) roots.Add(s);
                    roots.Sort((a, b) => RootRank(a).CompareTo(RootRank(b)));
                    foreach (SystemState s in roots) WriteSystem(w, s, 0);
                }
                w.WriteEndArray();
            });
        }

        static int RootRank(SystemState s)
        {
            int i = Array.IndexOf(s_rootOrder, s.SystemType);
            return i >= 0 ? i : s_rootOrder.Length;
        }

        static void WriteSystem(Utf8JsonWriter w, SystemState s, int depth)
        {
            w.WriteStartObject();
            w.WriteString("name", s.SystemType.Name);
            w.WriteString("type", s.SystemType.FullName ?? s.SystemType.Name);
            bool group = s._managed is ComponentSystemGroup;
            w.WriteBoolean("group", group);
            w.WriteBoolean("enabled", s.Enabled);
            w.WriteBoolean("running", s._running);
            w.WriteNumber("ms", Math.Round(s._updateTicks * 1000.0 / Stopwatch.Frequency, 3));
            var queries = new List<EntityQueryData>();
            foreach (EntityQuery q in s._queries)
                if (!queries.Contains(q._data)) queries.Add(q._data);
            if (s._usedQueries != null)
                foreach (EntityQueryData d in s._usedQueries)
                    if (!queries.Contains(d)) queries.Add(d);
            int entities = 0;
            w.WriteStartArray("queries");
            foreach (EntityQueryData d in queries)
            {
                int n = new EntityQuery(s.EntityManager, d, null).CalculateEntityCountWithoutFiltering();
                entities += n;
                w.WriteStartObject();
                w.WriteString("text", Describe(d));
                w.WriteNumber("entities", n);
                w.WriteEndObject();
            }
            w.WriteEndArray();
            w.WriteNumber("entities", entities);
            w.WriteStartArray("before");
            foreach (UpdateBeforeAttribute a in s.SystemType.GetCustomAttributes<UpdateBeforeAttribute>(true)) w.WriteStringValue(a.SystemType.Name);
            w.WriteEndArray();
            w.WriteStartArray("after");
            foreach (UpdateAfterAttribute a in s.SystemType.GetCustomAttributes<UpdateAfterAttribute>(true)) w.WriteStringValue(a.SystemType.Name);
            w.WriteEndArray();
            w.WriteStartArray("children");
            if (s._managed is ComponentSystemGroup g && depth < 16)
                foreach (SystemState child in g._systems) WriteSystem(w, child, depth + 1);
            w.WriteEndArray();
            w.WriteEndObject();
        }

        // "All: RW LocalTransform, RO Velocity; None: Stunned".
        static string Describe(EntityQueryData d)
        {
            var parts = new List<string>();
            void Part(string label, int[] types, bool access)
            {
                if (types.Length == 0) return;
                var names = new List<string>();
                foreach (int t in types)
                    names.Add(access ? (Array.IndexOf(d.Writes, t) >= 0 ? "RW " : "RO ") + TypeName(TypeManager.GetType(t)) : TypeName(TypeManager.GetType(t)));
                parts.Add(label + ": " + string.Join(", ", names));
            }
            Part("All", d.All, true);
            Part("Any", d.Any, true);
            Part("None", d.None, false);
            Part("Present", d.Present, true);
            Part("Disabled", d.DisabledTypes, true);
            Part("Absent", d.Absent, false);
            return parts.Count > 0 ? string.Join("; ", parts) : "(all entities)";
        }

        // Turns a system on or off (SystemState.Enabled): {"ok"}.
        public static string SetEnabled(JsonElement root)
        {
            World? world = WorldAt(root);
            string type = Str(root, "type");
            bool on = root.TryGetProperty("enabled", out JsonElement v) && v.ValueKind == JsonValueKind.True;
            if (world != null)
                foreach (SystemState s in world.Systems)
                    if (s.SystemType.FullName == type)
                    {
                        s.Enabled = on;
                        return "{\"ok\":true}";
                    }
            return "{\"ok\":false}";
        }

        static string Write(Action<Utf8JsonWriter> body)
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                body(w);
                w.WriteEndObject();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }
    }
}
