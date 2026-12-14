using System;
using System.Collections.Generic;
using System.Text.Json;
using ZEngine;
using ZEngine.Interop;

namespace ZEngine.Modeling
{
    /// <summary>
    /// High-level procedural and polygonal 3D modeling API backed by ZEngine's Rust <c>zengine-model</c> engine.
    /// Available inside editor scripts, <c>zengine scripts eval</c>, and <c>[CliCommand]</c> tools;
    /// automatically hot-reloads modified <c>.zmodel</c> assets in the live editor viewport.
    /// </summary>
    public static class ModelTools
    {
        private static readonly JsonSerializerOptions JsonOpts = new() { WriteIndented = false };

        /// <summary>Calls any <c>model.*</c> engine RPC method directly and returns its JSON response.</summary>
        public static JsonDocument Call(string method, object? parameters = null)
        {
            string payload = parameters is null ? "{}" : JsonSerializer.Serialize(parameters, JsonOpts);
            string reply = Native.ServiceString("editor.model.call", method, payload);
            if (string.IsNullOrEmpty(reply))
                throw new InvalidOperationException($"editor.model.call '{method}' is only available inside ZEngine Editor.");
            var doc = JsonDocument.Parse(reply);
            if (doc.RootElement.TryGetProperty("ok", out var ok) && !ok.GetBoolean())
            {
                string err = doc.RootElement.TryGetProperty("error", out var e) ? e.GetString() ?? "unknown error" : "unknown error";
                doc.Dispose();
                throw new InvalidOperationException($"model call '{method}' failed: {err}");
            }
            return doc;
        }

        public static JsonDocument Create(string assetPath, object? primitive = null, string? name = null, string? part = null)
            => Call("model.new", new { path = assetPath, name, part, primitive });

        public static JsonDocument ImportAsset(string srcAssetPath, string dstZModelPath, bool quadrangulate = true)
            => Call("model.from_asset", new { src = srcAssetPath, dst = dstZModelPath, quadrangulate });

        public static JsonDocument BuildRecipe(object recipeOrPath, string outZModelPath, string? exportGlb = null, string? sheetPng = null, bool check = true)
            => Call("model.build", new { recipe = recipeOrPath, @out = outZModelPath, exportGlb, sheet = sheetPng, check });

        public static JsonDocument Check(string modelPath, string? part = null, object? opts = null)
            => Call("model.check", new { model = modelPath, part, opts });

        public static JsonDocument Describe(string modelPath, bool evaluated = true)
            => Call("model.describe", new { model = modelPath, evaluated });

        public static JsonDocument RenderSheet(string modelPath, string outPng, object? opts = null)
            => Call("model.sheet", new { model = modelPath, @out = outPng, opts });

        public static JsonDocument ExportGlb(string modelPath, string outGlb)
            => Call("model.export", new { model = modelPath, @out = outGlb });

        public static JsonDocument ExportMap(string modelPath, string outPng, string channel, int material = 0)
            => Call("model.export", new { model = modelPath, @out = outPng, map = channel, material });

        public static JsonDocument UnwrapUv(string modelPath, string method = "lscm", string? part = null, int marginPx = 4, int atlasSize = 1024)
            => Call("model.uv", new { model = modelPath, action = "unwrap", part, method, marginPx, atlasSize });

        public static JsonDocument BakeMaps(string modelPath, string lowPart, string highPart, string[] maps, string? outDir = null, int size = 512, bool embed = false)
            => Call("model.bake", new { model = modelPath, lowPart, highPart, maps, outDir, width = size, height = size, embed });

        public static JsonDocument GenerateLods(string modelPath, float[] ratios, string? part = null)
            => Call("model.lod", new { model = modelPath, part, ratios });

        internal static string Serialize(object value) => JsonSerializer.Serialize(value, JsonOpts);
    }

    /// <summary>
    /// In-memory procedural modeling session holding a live Rust <c>ModelDocument</c> handle.
    /// Chain Edit Mode operations, modifiers, sculpt brushes, UV unwrap, LODs, and rigging in memory,
    /// then <see cref="Save"/> to <c>.zmodel</c> or <see cref="ExportGlb"/> with instant live-viewport reload.
    /// </summary>
    public sealed class ModelSession : IDisposable
    {
        private uint _id;
        private bool _disposed;

        private ModelSession(uint id) => _id = id;

        public uint Handle => _id;

        public static ModelSession Create(string name = "Model", object? initialPrimitive = null)
        {
            string prim = initialPrimitive is null ? "" : ModelTools.Serialize(initialPrimitive);
            string reply = Native.ServiceString("editor.model.session.new", name, prim);
            var doc = ParseOk(reply, "session.new");
            uint id = doc.RootElement.GetProperty("data").GetProperty("id").GetUInt32();
            doc.Dispose();
            return new ModelSession(id);
        }

        public static ModelSession Open(string zmodelPath)
        {
            string reply = Native.ServiceString("editor.model.session.open", zmodelPath, "");
            var doc = ParseOk(reply, "session.open");
            uint id = doc.RootElement.GetProperty("data").GetProperty("id").GetUInt32();
            doc.Dispose();
            return new ModelSession(id);
        }

        public ModelSession Step(object recipeStep)
        {
            EnsureOpen();
            string reply = Native.ServiceString("editor.model.session.step", _id.ToString(), ModelTools.Serialize(recipeStep));
            using var _ = ParseOk(reply, "session.step");
            return this;
        }

        public ModelSession AddPart(string name, object primitive, float3 position = default, float3 rotationDeg = default)
            => Step(new
            {
                op = "new_part",
                name,
                primitive,
                position = new[] { position.x, position.y, position.z },
                rotation_deg = new[] { rotationDeg.x, rotationDeg.y, rotationDeg.z },
            });

        public ModelSession Extrude(object faceQuery, float dist = 0f, float3? offset = null, float? scale = null, bool individual = false, string? part = null, string? tagTop = null, string? tagSides = null)
            => Step(new
            {
                op = "extrude",
                part,
                faces = faceQuery,
                dist,
                offset = offset.HasValue ? new[] { offset.Value.x, offset.Value.y, offset.Value.z } : null,
                scale,
                individual,
                tag_top = tagTop,
                tag_sides = tagSides,
            });

        public ModelSession ExtrudeAlong(object faceQuery, IReadOnlyList<float3> points, float[]? scale = null, bool circle = false, int smoothSubsteps = 0, string? part = null)
        {
            var pts = new float[points.Count][];
            for (int i = 0; i < points.Count; i++)
                pts[i] = new[] { points[i].x, points[i].y, points[i].z };
            return Step(new
            {
                op = "extrude_along",
                part,
                faces = faceQuery,
                points = pts,
                scale = scale ?? Array.Empty<float>(),
                circle,
                smooth_substeps = smoothSubsteps,
            });
        }

        public ModelSession Inset(object faceQuery, float thickness, float depth = 0f, bool individual = false, string? part = null, string? tagInner = null, string? tagRim = null)
            => Step(new
            {
                op = "inset",
                part,
                faces = faceQuery,
                thickness,
                depth,
                individual,
                tag_inner = tagInner,
                tag_rim = tagRim,
            });

        public ModelSession Bevel(object edgeQuery, float width, int segments = 2, float profile = 0.5f, string? part = null)
            => Step(new { op = "bevel", part, edges = edgeQuery, width, segments, profile });

        public ModelSession LoopCut(object edgeQuery, int cuts = 1, float factor = 0.5f, string? part = null)
            => Step(new { op = "loop_cut", part, edge = edgeQuery, cuts, factor });

        public ModelSession BridgeFaces(object facesA, object facesB, int segments = 2, string? part = null)
            => Step(new { op = "bridge_faces", part, faces_a = facesA, faces_b = facesB, segments });

        public ModelSession Halve(string axis = "x", bool keepPositive = true, string? part = null)
            => Step(new { op = "halve", part, axis, keep_positive = keepPositive });

        public ModelSession AddModifier(object modifier, string? part = null)
            => Step(new { op = "add_modifier", part, modifier });

        public ModelSession ApplyModifiers(string? part = null)
            => Step(new { op = "apply_modifiers", part });

        public ModelSession Sculpt(object sculptOp, string? part = null)
            => Step(BuildSculptStep(sculptOp, part));

        /// Paint an embedded albedo atlas in local space, with ordered brush layers.
        public ModelSession Paint(object[] layers, int material = 0, int size = 512, string? part = null, int[]? baseColor = null)
            => Step(new { op = "paint", part, material, size, layers, @base = baseColor });

        public ModelSession PaintMap(string channel, object[] layers, int material = 0, int size = 512,
            string? part = null, float? baseValue = null, int? level = null)
            => Step(new { op = "paint", part, material, size, layers, channel, base_value = baseValue, level });

        public ModelSession Multires(int? levels = null, int? level = null, object? sculpt = null,
            string? part = null, bool clearLevel = false)
            => Step(new { op = "multires", part, levels, level, sculpt, clear_level = clearLevel });

        public ModelSession Displace(float strength, int material = 0, float midlevel = 0.5f,
            string? part = null, int? level = null)
            => Step(new { op = "displace", strength, material, midlevel, part, level });

        public ModelSession VoxelRemesh(float voxelSize = 0.05f, float smoothUnionK = 0f, string[]? mergeParts = null, string? part = null)
            => Step(new
            {
                op = "voxel_remesh",
                part,
                merge_parts = mergeParts ?? Array.Empty<string>(),
                voxel_size = voxelSize,
                smooth_union_k = smoothUnionK,
            });

        public ModelSession Boolean(string cutterPart, string mode, bool removeCutter = true, string? part = null)
            => Step(new { op = "boolean", part, cutter_part = cutterPart, mode, remove_cutter = removeCutter });

        public ModelSession UnwrapUv(string method = "lscm", int marginPx = 4, int atlasSize = 1024, string? part = null)
            => Step(new { op = "uv_unwrap", part, method, margin_px = marginPx, atlas_size = atlasSize });

        public ModelSession GenerateLods(float[] ratios, string? part = null)
            => Step(new { op = "generate_lods", part, ratios });

        public ModelSession RigHumanoid(float height = 1.75f)
            => Step(new { op = "rig_from_template", template = "humanoid", height });

        public ModelSession AutoSkin(string? part = null)
            => Step(new { op = "auto_skin", part });

        public JsonDocument Check(object? opts = null)
        {
            EnsureOpen();
            string payload = opts is null ? "" : ModelTools.Serialize(opts);
            return ParseOk(Native.ServiceString("editor.model.session.check", _id.ToString(), payload), "session.check");
        }

        public JsonDocument Describe()
        {
            EnsureOpen();
            return ParseOk(Native.ServiceString("editor.model.session.describe", _id.ToString(), ""), "session.describe");
        }

        public JsonDocument RenderSheet(string outPng, object? opts = null)
        {
            EnsureOpen();
            string payload = ModelTools.Serialize(new { @out = outPng, opts });
            return ParseOk(Native.ServiceString("editor.model.session.sheet", _id.ToString(), payload), "session.sheet");
        }

        public void Save(string assetPath)
        {
            EnsureOpen();
            using var _ = ParseOk(Native.ServiceString("editor.model.session.save", _id.ToString(), assetPath), "session.save");
        }

        public void ExportGlb(string outGlbPath)
        {
            EnsureOpen();
            using var _ = ParseOk(Native.ServiceString("editor.model.session.export", _id.ToString(), outGlbPath), "session.export");
        }

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            if (_id != 0)
            {
                Native.ServiceString("editor.model.session.close", _id.ToString(), "");
                _id = 0;
            }
        }

        internal static Dictionary<string, object?> BuildSculptStep(object sculptOp, string? part)
        {
            using var doc = JsonDocument.Parse(ModelTools.Serialize(sculptOp));
            var dict = new Dictionary<string, object?> { ["op"] = "sculpt" };
            if (part is not null) dict["part"] = part;
            foreach (var prop in doc.RootElement.EnumerateObject())
                dict[prop.Name] = prop.Value.Clone();
            return dict;
        }

        private void EnsureOpen()
        {
            if (_disposed || _id == 0)
                throw new ObjectDisposedException(nameof(ModelSession));
        }

        private static JsonDocument ParseOk(string reply, string op)
        {
            if (string.IsNullOrEmpty(reply))
                throw new InvalidOperationException($"editor.model.{op} is only available inside ZEngine Editor.");
            var doc = JsonDocument.Parse(reply);
            if (doc.RootElement.TryGetProperty("ok", out var ok) && !ok.GetBoolean())
            {
                string err = doc.RootElement.TryGetProperty("error", out var e) ? e.GetString() ?? "unknown error" : "unknown error";
                doc.Dispose();
                throw new InvalidOperationException($"model {op} failed: {err}");
            }
            return doc;
        }
    }
}
