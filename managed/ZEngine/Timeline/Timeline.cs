using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Reflection;
using System.Text.Json;
using System.Text.Json.Nodes;
using ZEngine.Animations;
using ZEngine.Audio;
using ZEngine.Interop;
using ZEngine.Playables;

// Timeline (FR-ANM-05): .timeline assets with tracks of clips (animation, audio, activation, control, signals and
// your own track types), played by a PlayableDirector through a playable graph.
namespace ZEngine.Timeline
{
    public enum DirectorWrapMode { Hold = 0, Loop = 1, None = 2 }
    public enum PostPlaybackState { Active, Inactive, Revert, LeaveAsIs }

    // A custom track lists the clip asset types it accepts and what it binds to.
    [AttributeUsage(AttributeTargets.Class, AllowMultiple = true)]
    public sealed class TrackClipTypeAttribute : Attribute { public readonly Type type; public TrackClipTypeAttribute(Type t) { type = t; } }
    [AttributeUsage(AttributeTargets.Class)]
    public sealed class TrackBindingTypeAttribute : Attribute { public readonly Type type; public TrackBindingTypeAttribute(Type t) { type = t; } }
    [AttributeUsage(AttributeTargets.Class)]
    public sealed class TrackColorAttribute : Attribute { public readonly Color color; public TrackColorAttribute(float r, float g, float b) { color = new Color(r, g, b, 1); } }

    // The content of a clip: creates the playable that runs while the clip is active.
    public abstract class PlayableAsset
    {
        public virtual double duration => 1.0;
        public abstract Playable CreatePlayable(PlayableGraph graph, GameObject owner);
    }

    public interface ITimelineClipAsset { }

    public sealed class TimelineClip
    {
        public double start, duration = 1, clipIn, timeScale = 1, easeInDuration, easeOutDuration;
        public string displayName = "";
        public PlayableAsset? asset;            // custom clips
        public string assetReference = "";      // animation / audio clips
        public uint targetObject;               // control clips
        internal double blendIn, blendOut;
        internal JsonObject? data;
        public double end => start + duration;
        public TrackAsset? parentTrack { get; internal set; }

        // Weight of the clip at timeline time `t` (ease and automatic blends).
        public float WeightAt(double t)
        {
            if (t < start || t > end || duration <= 0) return 0f;
            double w = 1, inD = Math.Max(easeInDuration, blendIn), outD = Math.Max(easeOutDuration, blendOut);
            if (inD > 0 && t < start + inD) w = (t - start) / inD;
            if (outD > 0 && t > end - outD) w = Math.Min(w, (end - t) / outD);
            return (float)Math.Clamp(w, 0, 1);
        }
        public double ToLocalTime(double t) => clipIn + (t - start) * timeScale;
    }

    public sealed class Marker
    {
        public double time;
        public string name = "";
        public string method = "";      // message sent to the bound object (defaults to the marker name)
        public string parameter = "";
    }

    public abstract class TrackAsset
    {
        public int id;
        public string name = "";
        public bool muted, locked;
        public readonly List<TimelineClip> clips = new();
        public readonly List<Marker> markers = new();
        public TimelineAsset? timelineAsset { get; internal set; }

        public IEnumerable<TimelineClip> GetClips() => clips;
        public virtual Type? bindingType => GetType().GetCustomAttribute<TrackBindingTypeAttribute>()?.type;

        // The node that mixes the clips of this track (one input per clip).
        public virtual Playable CreateTrackMixer(PlayableGraph graph, GameObject go, int inputCount) => Playable.Create(graph, inputCount);
        public virtual Playable CreateClipPlayable(PlayableGraph graph, TimelineClip clip, GameObject owner)
            => clip.asset != null ? clip.asset.CreatePlayable(graph, owner) : Playable.Create(graph);
        internal virtual PlayableOutput CreateOutput(PlayableGraph graph, object? binding)
        {
            var o = ScriptPlayableOutput.Create(graph, name);
            o.SetUserData(binding);
            return o;
        }
        internal virtual void OnStop(object? binding) { }
    }

    [TrackBindingType(typeof(Animator))]
    public sealed class AnimationTrack : TrackAsset
    {
        public override Playable CreateTrackMixer(PlayableGraph g, GameObject go, int n) => AnimationMixerPlayable.Create(g, n);
        public override Playable CreateClipPlayable(PlayableGraph g, TimelineClip clip, GameObject owner)
            => AnimationClip.Find(clip.assetReference) is { } c ? AnimationClipPlayable.Create(g, c) : Playable.Create(g);
        internal override PlayableOutput CreateOutput(PlayableGraph g, object? binding)
        {
            var o = binding is Animator a ? AnimationPlayableOutput.Create(g, name, a) : (PlayableOutput)ScriptPlayableOutput.Create(g, name);
            return o;
        }
    }

    [TrackBindingType(typeof(AudioSource))]
    public sealed class AudioTrack : TrackAsset
    {
        public override Playable CreateClipPlayable(PlayableGraph g, TimelineClip clip, GameObject owner) => AudioClipPlayable.Create(g, clip.assetReference, false);
        internal override PlayableOutput CreateOutput(PlayableGraph g, object? binding)
            => binding is AudioSource s && !TimelineRuntime.previewing ? AudioPlayableOutput.Create(g, name, s) : ScriptPlayableOutput.Create(g, name);
    }

    [TrackBindingType(typeof(GameObject))]
    public sealed class ActivationTrack : TrackAsset
    {
        public PostPlaybackState postPlaybackState = PostPlaybackState.Revert;
        internal sealed class Mixer : PlayableBehaviour
        {
            public bool? initial;
            public override void ProcessFrame(Playable p, FrameData info, object? data)
            {
                if (data is not GameObject go) return;
                initial ??= go.activeSelf;
                bool on = false;
                for (int i = 0; i < p.GetInputCount(); i++) if (p.GetInputWeight(i) > 0) on = true;
                if (go.activeSelf != on) go.SetActive(on);
            }
        }
        public override Playable CreateTrackMixer(PlayableGraph g, GameObject go, int n) => ScriptPlayable<Mixer>.Create(g, n);
        internal override void OnStop(object? binding)
        {
            if (binding is not GameObject go) return;
            switch (postPlaybackState)
            {
                case PostPlaybackState.Active: go.SetActive(true); break;
                case PostPlaybackState.Inactive: go.SetActive(false); break;
                case PostPlaybackState.Revert:
                    if (TimelineRuntime.InitialActive(this) is bool b) go.SetActive(b);
                    break;
            }
        }
    }

    // Activates an object during each clip; its particle systems play and a nested director follows the clip time.
    public sealed class ControlTrack : TrackAsset
    {
        static IEnumerable<ParticleSystem> Particles(GameObject go)
        {
            if (go.GetComponent<ParticleSystem>() is { } ps) yield return ps;
            Transform t = go.transform;
            for (int i = 0; i < t.childCount; i++)
                foreach (var c in Particles(t.GetChild(i).gameObject)) yield return c;
        }

        internal sealed class ControlBehaviour : PlayableBehaviour
        {
            public uint target;
            public bool wasOn;
            public override void ProcessFrame(Playable p, FrameData info, object? data)
            {
                if (GameObject.FromId(target) is not { } go) return;
                bool on = info.weight > 0;
                if (on != wasOn)
                {
                    go.SetActive(on);
                    foreach (var ps in Particles(go)) { if (on) ps.Play(); else ps.Stop(); }
                    wasOn = on;
                }
                if (on && go.GetComponent<PlayableDirector>() is { } d) { d.time = p.GetTime(); d.Evaluate(); }
            }
        }
        public override Playable CreateClipPlayable(PlayableGraph g, TimelineClip clip, GameObject owner)
        {
            var sp = ScriptPlayable<ControlBehaviour>.Create(g);
            sp.GetBehaviour().target = clip.targetObject;
            return sp;
        }
    }

    // Markers send a message to the bound object when playback passes them.
    [TrackBindingType(typeof(GameObject))]
    public sealed class SignalTrack : TrackAsset { }

    public sealed class TimelineAsset
    {
        public string reference = "";
        public double frameRate = 60;
        public double fixedDuration;                  // 0: from the content
        public readonly List<TrackAsset> tracks = new();

        public double duration
        {
            get
            {
                if (fixedDuration > 0) return fixedDuration;
                double d = 0;
                foreach (var t in tracks)
                {
                    foreach (var c in t.clips) d = Math.Max(d, c.end);
                    foreach (var m in t.markers) d = Math.Max(d, m.time);
                }
                return d;
            }
        }
        public IEnumerable<TrackAsset> GetOutputTracks() => tracks;

        public static TimelineAsset? Load(string pathOrGuid)
        {
            string guid = pathOrGuid.Contains('/') || pathOrGuid.Contains('.') ? Native.ServiceString("asset.refFromPath", pathOrGuid) : pathOrGuid;
            string text = Native.ServiceStringLarge("asset.readText", guid);
            if (text.Length == 0) return null;
            try { return Parse(text, guid); }
            catch (Exception e) { Debug.LogError($"Timeline {pathOrGuid}: {e.Message}"); return null; }
        }

        internal static TimelineAsset Parse(string json, string reference)
        {
            var root = JsonNode.Parse(json)!.AsObject();
            var asset = new TimelineAsset { reference = reference };
            asset.frameRate = (double?)root["frameRate"] ?? 60;
            asset.fixedDuration = (double?)root["duration"] ?? 0;
            if (root["tracks"] is JsonArray tracks)
                foreach (JsonNode? tn in tracks)
                {
                    if (tn is not JsonObject t) continue;
                    string type = (string?)t["type"] ?? "Animation";
                    TrackAsset? track = TimelineRuntime.CreateTrack(type);
                    if (track == null) { Debug.LogWarning($"Timeline: unknown track type '{type}'"); continue; }
                    track.id = (int?)t["id"] ?? 0;
                    track.name = (string?)t["name"] ?? type;
                    track.muted = (bool?)t["muted"] ?? false;
                    track.locked = (bool?)t["locked"] ?? false;
                    track.timelineAsset = asset;
                    if (track is ActivationTrack at && Enum.TryParse((string?)t["postPlayback"] ?? "Revert", out PostPlaybackState pp)) at.postPlaybackState = pp;
                    if (t["clips"] is JsonArray cl)
                        foreach (JsonNode? cn in cl)
                        {
                            if (cn is not JsonObject c) continue;
                            var clip = new TimelineClip
                            {
                                start = (double?)c["start"] ?? 0, duration = (double?)c["duration"] ?? 1, clipIn = (double?)c["clipIn"] ?? 0,
                                timeScale = (double?)c["speed"] ?? 1, easeInDuration = (double?)c["easeIn"] ?? 0, easeOutDuration = (double?)c["easeOut"] ?? 0,
                                displayName = (string?)c["name"] ?? "", assetReference = (string?)c["asset"] ?? "", targetObject = (uint?)c["target"] ?? 0,
                                data = c["data"] as JsonObject, parentTrack = track,
                            };
                            clip.asset = TimelineRuntime.CreateClipAsset(track, clip.data);
                            track.clips.Add(clip);
                        }
                    if (t["markers"] is JsonArray ms)
                        foreach (JsonNode? mn in ms)
                            if (mn is JsonObject m)
                                track.markers.Add(new Marker { time = (double?)m["time"] ?? 0, name = (string?)m["name"] ?? "", method = (string?)m["method"] ?? "",
                                                               parameter = (string?)m["parameter"] ?? "" });
                    track.clips.Sort((a, b) => a.start.CompareTo(b.start));
                    // Overlapping clips cross-fade.
                    for (int i = 0; i + 1 < track.clips.Count; i++)
                    {
                        var a = track.clips[i];
                        var b = track.clips[i + 1];
                        if (b.start < a.end) { a.blendOut = Math.Min(a.end - b.start, a.duration); b.blendIn = Math.Min(a.end - b.start, b.duration); }
                    }
                    asset.tracks.Add(track);
                }
            return asset;
        }
    }

    // ------------------------------------------------------------------ playback
    internal sealed class TrackRuntime
    {
        public TrackAsset track = null!;
        public Playable mixer = Playable.Null;
        public readonly List<Playable> clipPlayables = new();
        public PlayableOutput? output;
        public object? binding;
    }

    internal sealed class DirectorRuntime
    {
        public uint component;
        public GameObject owner = null!;
        public TimelineAsset? asset;
        public PlayableGraph? graph;
        public readonly List<TrackRuntime> tracks = new();
        public double time, lastTime;
        public bool playing, paused, built;
        public DirectorWrapMode wrap;
        public DirectorUpdateMode mode;
        public Dictionary<int, uint> bindings = new();
        public readonly Dictionary<TrackAsset, bool> initialActive = new();

        public void Build()
        {
            Teardown();
            if (asset == null) return;
            graph = PlayableGraph.Create("Timeline " + owner.name);
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            foreach (TrackAsset t in asset.tracks)
            {
                if (t.muted) continue;
                var tr = new TrackRuntime { track = t };
                bindings.TryGetValue(t.id, out uint bound);
                tr.binding = ResolveBinding(t, bound);
                if (t is ActivationTrack && tr.binding is GameObject g && !initialActive.ContainsKey(t)) initialActive[t] = g.activeSelf;
                tr.mixer = t.CreateTrackMixer(graph, owner, t.clips.Count);
                for (int i = 0; i < t.clips.Count; i++)
                {
                    Playable p = t.CreateClipPlayable(graph, t.clips[i], owner);
                    tr.clipPlayables.Add(p);
                    graph.Connect(p, 0, tr.mixer, i);
                    tr.mixer.SetInputWeight(i, 0f);
                }
                tr.output = t.CreateOutput(graph, tr.binding);
                tr.output.SetSourcePlayable(tr.mixer);
                tracks.Add(tr);
            }
            built = true;
        }

        static object? ResolveBinding(TrackAsset t, uint goId)
        {
            if (goId == 0 || GameObject.FromId(goId) is not { } go) return null;
            Type? want = t.bindingType;
            if (want == null || want == typeof(GameObject)) return go;
            if (typeof(Component).IsAssignableFrom(want))
            {
                MethodInfo m = typeof(GameObject).GetMethod(nameof(GameObject.GetComponent), Type.EmptyTypes)!.MakeGenericMethod(want);
                return m.Invoke(go, null);
            }
            return go;
        }

        public void Teardown()
        {
            if (graph != null && graph.IsValid())
                foreach (var tr in tracks) tr.track.OnStop(tr.binding);
            graph?.Destroy();
            graph = null;
            tracks.Clear();
            built = false;
        }

        // Applies the timeline at `time`: clip times and weights, then the outputs; markers passed since the last
        // evaluation fire (forward playback only).
        public void Evaluate(bool fireMarkers)
        {
            if (!built) Build();
            if (graph == null || asset == null) return;
            foreach (var tr in tracks)
            {
                for (int i = 0; i < tr.track.clips.Count; i++)
                {
                    TimelineClip c = tr.track.clips[i];
                    float w = c.WeightAt(time);
                    Playable p = tr.clipPlayables[i];
                    p.SetTime(Math.Max(0, c.ToLocalTime(Math.Clamp(time, c.start, c.end))));
                    if (w > 0) p.Play(); else p.Pause();
                    tr.mixer.SetInputWeight(i, w);
                }
                if (fireMarkers && time > lastTime && tr.binding is GameObject target)
                    foreach (Marker m in tr.track.markers)
                        if (m.time > lastTime && m.time <= time)
                        {
                            string method = m.method.Length > 0 ? m.method : m.name;
                            target.SendMessage(method, m.parameter.Length > 0 ? m.parameter : null);
                        }
            }
            if (!graph.IsPlaying()) graph.Play();
            graph.Evaluate(0);
            lastTime = time;
        }
    }

    internal static class TimelineRuntime
    {
        static readonly Dictionary<uint, DirectorRuntime> s_directors = new();
        static readonly Dictionary<uint, DirectorRuntime> s_previews = new();
        static int s_lastScanFrame = -1;
        static string s_lastDirectorList = "";
        static readonly List<uint> s_lastDirectorIds = new();
        internal static bool previewing;

        internal static TrackAsset? CreateTrack(string type)
        {
            switch (type)
            {
                case "Animation": return new AnimationTrack();
                case "Audio": return new AudioTrack();
                case "Activation": return new ActivationTrack();
                case "Control": return new ControlTrack();
                case "Signal": return new SignalTrack();
            }
            Type? t = CustomTrackType(type);
            return t != null ? (TrackAsset?)Activator.CreateInstance(t) : null;
        }

        internal static Type? CustomTrackType(string name)
        {
            foreach (Type t in ScriptHost.UserTypes())
                if (typeof(TrackAsset).IsAssignableFrom(t) && !t.IsAbstract && (t.Name == name || t.FullName == name)) return t;
            return null;
        }

        // Custom clips: an instance of the track's clip type with public fields from the saved data.
        internal static PlayableAsset? CreateClipAsset(TrackAsset track, JsonObject? data)
        {
            var attr = track.GetType().GetCustomAttribute<TrackClipTypeAttribute>();
            if (attr == null || !typeof(PlayableAsset).IsAssignableFrom(attr.type)) return null;
            var asset = (PlayableAsset)Activator.CreateInstance(attr.type)!;
            if (data != null)
                foreach (FieldInfo f in attr.type.GetFields(BindingFlags.Public | BindingFlags.Instance))
                {
                    if (!data.TryGetPropertyValue(f.Name, out JsonNode? v) || v == null) continue;
                    try { f.SetValue(asset, ConvertValue(v, f.FieldType)); }
                    catch (Exception e) { Debug.LogWarning($"Timeline clip {attr.type.Name}.{f.Name}: {e.Message}"); }
                }
            return asset;
        }

        static object? ConvertValue(JsonNode v, Type t)
        {
            if (t == typeof(float)) return (float)v;
            if (t == typeof(double)) return (double)v;
            if (t == typeof(int)) return (int)v;
            if (t == typeof(bool)) return (bool)v;
            if (t == typeof(string)) return (string?)v;
            if (t == typeof(float3) && v is JsonArray a3) return new float3((float)a3[0]!, (float)a3[1]!, (float)a3[2]!);
            if (t == typeof(Color) && v is JsonArray ac) return new Color((float)ac[0]!, (float)ac[1]!, (float)ac[2]!, ac.Count > 3 ? (float)ac[3]! : 1f);
            if (t.IsEnum) return Enum.ToObject(t, (int)v);
            return JsonSerializer.Deserialize(v.ToJsonString(), t);
        }

        internal static bool? InitialActive(ActivationTrack t)
        {
            foreach (var d in s_directors.Values) if (d.initialActive.TryGetValue(t, out bool b)) return b;
            foreach (var d in s_previews.Values) if (d.initialActive.TryGetValue(t, out bool b)) return b;
            return null;
        }

        static DirectorRuntime? Create(uint comp, bool autoplay)
        {
            string cfg = Native.ServiceStringLarge("timeline.director", comp.ToString(CultureInfo.InvariantCulture));
            if (cfg.Length == 0) return null;
            using JsonDocument doc = JsonDocument.Parse(cfg);
            JsonElement r = doc.RootElement;
            var d = new DirectorRuntime
            {
                component = comp,
                owner = GameObject.FromId(r.GetProperty("gameObject").GetUInt32())!,
                wrap = (DirectorWrapMode)r.GetProperty("wrapMode").GetInt32(),
                mode = (DirectorUpdateMode)r.GetProperty("updateMode").GetInt32(),
                time = r.GetProperty("initialTime").GetDouble(),
            };
            foreach (JsonProperty b in r.GetProperty("bindings").EnumerateObject())
                if (int.TryParse(b.Name, out int track)) d.bindings[track] = b.Value.GetUInt32();
            string tl = r.GetProperty("timeline").GetString() ?? "";
            d.asset = tl.Length > 0 ? TimelineAsset.Load(tl) : null;
            d.lastTime = d.time;
            if (autoplay && r.GetProperty("playOnAwake").GetBoolean() && d.asset != null) d.playing = true;
            return d;
        }

        internal static DirectorRuntime? Get(uint comp)
        {
            if (s_directors.TryGetValue(comp, out var d)) return d;
            d = Create(comp, false);
            if (d != null) s_directors[comp] = d;
            return d;
        }

        static readonly HashSet<uint> s_alive = new();
        static readonly List<uint> s_gone = new();
        static readonly List<DirectorRuntime> s_iter = new();

        static unsafe void SyncDirectorsBinary()
        {
            uint* stackIds = stackalloc uint[64];
            int count = Native.Api.BinaryOp(4, null, null, null, 0, (byte*)stackIds, 64 * sizeof(uint));
            if (count == 0)
            {
                if (s_lastDirectorIds.Count == 0 && s_directors.Count == 0) return;
                s_lastDirectorIds.Clear();
                foreach (var d in s_directors.Values) d.Teardown();
                s_directors.Clear();
                return;
            }
            if (count <= 64)
            {
                ApplyDirectorIds(new ReadOnlySpan<uint>(stackIds, count));
                return;
            }
            uint[] rented = System.Buffers.ArrayPool<uint>.Shared.Rent(count);
            try
            {
                fixed (uint* ptr = rented)
                {
                    int actual = Native.Api.BinaryOp(4, null, null, null, 0, (byte*)ptr, rented.Length * sizeof(uint));
                    ApplyDirectorIds(new ReadOnlySpan<uint>(ptr, Math.Min(actual, rented.Length)));
                }
            }
            finally { System.Buffers.ArrayPool<uint>.Shared.Return(rented); }
        }

        static void ApplyDirectorIds(ReadOnlySpan<uint> ids)
        {
            if (ids.Length == s_lastDirectorIds.Count)
            {
                bool same = true;
                for (int i = 0; i < ids.Length; i++)
                    if (ids[i] != s_lastDirectorIds[i]) { same = false; break; }
                if (same) return;
            }
            s_lastDirectorIds.Clear();
            s_alive.Clear();
            for (int i = 0; i < ids.Length; i++)
            {
                uint id = ids[i];
                s_lastDirectorIds.Add(id);
                s_alive.Add(id);
                if (!s_directors.ContainsKey(id) && Create(id, true) is { } d)
                {
                    s_directors[id] = d;
                    if (d.playing) d.Evaluate(false);
                }
            }
            s_gone.Clear();
            foreach (uint k in s_directors.Keys)
                if (!s_alive.Contains(k)) s_gone.Add(k);
            for (int i = 0; i < s_gone.Count; i++)
            {
                uint gone = s_gone[i];
                s_directors[gone].Teardown();
                s_directors.Remove(gone);
            }
        }

        internal static unsafe void Update(float dt)
        {
            int frame = Time.frameCount;
            if (frame != s_lastScanFrame)
            {
                s_lastScanFrame = frame;
                if (Native.Api.BinaryOp != null)
                {
                    SyncDirectorsBinary();
                }
                else
                {
                    string list = Native.ServiceStringLarge("timeline.directors");
                    if (list != s_lastDirectorList)
                    {
                        s_lastDirectorList = list;
                        s_alive.Clear();
                        ReadOnlySpan<char> span = list.AsSpan();
                        int pos = 0;
                        while (pos < span.Length)
                        {
                            while (pos < span.Length && span[pos] == ' ') pos++;
                            int start = pos;
                            while (pos < span.Length && span[pos] != ' ') pos++;
                            if (pos > start && uint.TryParse(span.Slice(start, pos - start), NumberStyles.Integer, CultureInfo.InvariantCulture, out uint id))
                            {
                                s_alive.Add(id);
                                if (!s_directors.ContainsKey(id) && Create(id, true) is { } d)
                                {
                                    s_directors[id] = d;
                                    if (d.playing) d.Evaluate(false);
                                }
                            }
                        }
                        s_gone.Clear();
                        foreach (uint k in s_directors.Keys)
                            if (!s_alive.Contains(k)) s_gone.Add(k);
                        for (int i = 0; i < s_gone.Count; i++)
                        {
                            uint gone = s_gone[i];
                            s_directors[gone].Teardown();
                            s_directors.Remove(gone);
                        }
                    }
                }
            }
            if (s_directors.Count == 0) return;
            s_iter.Clear();
            foreach (DirectorRuntime d in s_directors.Values) s_iter.Add(d);
            for (int i = 0; i < s_iter.Count; i++)
            {
                DirectorRuntime d = s_iter[i];
                if (!d.playing || d.paused || d.mode == DirectorUpdateMode.Manual || d.asset == null) continue;
                double step = d.mode == DirectorUpdateMode.UnscaledGameTime ? Time.unscaledDeltaTime : dt;
                d.time += step;
                double len = d.asset.duration;
                if (d.time >= len)
                {
                    if (d.wrap == DirectorWrapMode.Loop && len > 0) { d.time %= len; d.lastTime = -1e-9; }
                    else if (d.wrap == DirectorWrapMode.Hold) d.time = len;
                    else { d.time = len; d.Evaluate(true); PlayableDirector.Raise(d, "stopped"); Stop(d); continue; }
                }
                d.Evaluate(true);
            }
        }

        internal static void Stop(DirectorRuntime d)
        {
            d.playing = false;
            d.paused = false;
            d.Teardown();
            d.time = 0;
            d.lastTime = 0;
        }

        internal static void Reset()
        {
            foreach (var d in s_directors.Values) d.Teardown();
            s_directors.Clear();
            s_lastScanFrame = -1;
            s_lastDirectorList = "";
            s_lastDirectorIds.Clear();
        }

        // Edit mode: shows the timeline at a time (no audio, no messages). The editor restores the scene afterwards.
        internal static void Preview(uint comp, double time)
        {
            previewing = true;
            try
            {
                if (!s_previews.TryGetValue(comp, out var d))
                {
                    d = Create(comp, false);
                    if (d == null) return;
                    s_previews[comp] = d;
                }
                d.time = time;
                d.Evaluate(false);
            }
            finally { previewing = false; }
        }

        internal static void StopPreview(uint comp)
        {
            if (comp == 0)
            {
                foreach (var d in s_previews.Values) d.Teardown();
                s_previews.Clear();
                return;
            }
            if (s_previews.Remove(comp, out var p)) p.Teardown();
        }

        // Custom track and clip types for the editor (fields of the clip types).
        internal static string TypesJson()
        {
            var list = new List<object>();
            foreach (Type t in ScriptHost.UserTypes())
            {
                if (!typeof(TrackAsset).IsAssignableFrom(t) || t.IsAbstract) continue;
                Type? clipType = t.GetCustomAttribute<TrackClipTypeAttribute>()?.type;
                Type? binding = t.GetCustomAttribute<TrackBindingTypeAttribute>()?.type;
                var fields = new List<object>();
                if (clipType != null)
                    foreach (FieldInfo f in clipType.GetFields(BindingFlags.Public | BindingFlags.Instance))
                        fields.Add(new { name = f.Name, type = f.FieldType.Name });
                Color c = t.GetCustomAttribute<TrackColorAttribute>()?.color ?? new Color(0.5f, 0.5f, 0.6f, 1);
                list.Add(new { name = t.Name, clip = clipType?.Name ?? "", binding = binding?.Name ?? "", fields, color = new[] { c.r, c.g, c.b } });
            }
            return JsonSerializer.Serialize(list);
        }
    }

    // ------------------------------------------------------------------ component
    public sealed class PlayableDirector : Behaviour
    {
        public event Action<PlayableDirector>? played, paused, stopped;
        static readonly Dictionary<uint, PlayableDirector> s_wrappers = new();

        DirectorRuntime? Rt => TimelineRuntime.Get(id);

        public string playableAsset
        {
            get => Native.GetString(id, "timeline");
            set { Native.SetString(id, "timeline", value); if (Rt is { } r) { r.Teardown(); r.asset = TimelineAsset.Load(value); } }
        }
        public TimelineAsset? timeline => Rt?.asset;
        public double duration => Rt?.asset?.duration ?? 0;
        public double time
        {
            get => Rt?.time ?? 0;
            set { if (Rt is { } r) { r.time = value; r.lastTime = value; } }
        }
        public PlayState state => Rt is { playing: true, paused: false } ? PlayState.Playing : PlayState.Paused;
        public DirectorWrapMode extrapolationMode
        {
            get => (DirectorWrapMode)Native.GetInt(id, "wrapMode");
            set { Native.SetInt(id, "wrapMode", (int)value); if (Rt is { } r) r.wrap = value; }
        }
        public DirectorUpdateMode timeUpdateMode
        {
            get => (DirectorUpdateMode)Native.GetInt(id, "updateMode");
            set { Native.SetInt(id, "updateMode", (int)value); if (Rt is { } r) r.mode = value; }
        }
        public bool playOnAwake { get => Native.GetBool(id, "playOnAwake", true); set => Native.SetBool(id, "playOnAwake", value); }
        public PlayableGraph? playableGraph => Rt?.graph;

        public void Play()
        {
            if (Rt is not { } r || r.asset == null) return;
            s_wrappers[id] = this;
            r.playing = true;
            r.paused = false;
            r.Evaluate(false);
            played?.Invoke(this);
        }
        public void Pause()
        {
            if (Rt is not { playing: true } r) return;
            r.paused = true;
            paused?.Invoke(this);
        }
        public void Resume() { if (Rt is { } r) r.paused = false; }
        public void Stop()
        {
            if (Rt is not { } r) return;
            TimelineRuntime.Stop(r);
            stopped?.Invoke(this);
        }
        // Applies the timeline at the current time without advancing it.
        public void Evaluate() => Rt?.Evaluate(false);
        public void RebuildGraph() { if (Rt is { } r) r.Teardown(); }

        public void SetGenericBinding(TrackAsset track, Object? value)
        {
            uint go = value switch { GameObject g => g.id, Component c => c.gameObject.id, _ => 0u };
            Native.Service("timeline.bind", id.ToString(CultureInfo.InvariantCulture), track.id.ToString(CultureInfo.InvariantCulture) + " " + go);
            if (Rt is { } r) { r.bindings[track.id] = go; r.Teardown(); }
        }
        public Object? GetGenericBinding(TrackAsset track)
            => Rt is { } r && r.bindings.TryGetValue(track.id, out uint go) ? GameObject.FromId(go) : null;

        internal static void Raise(DirectorRuntime d, string what)
        {
            if (!s_wrappers.TryGetValue(d.component, out var w)) return;
            if (what == "stopped") w.stopped?.Invoke(w);
        }
    }
}
