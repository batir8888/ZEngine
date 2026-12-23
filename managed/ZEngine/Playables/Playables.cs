using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;
using ZEngine.Interop;

// Playables (FR-ANM-04): a graph of time-based nodes evaluated every frame. Animation clips, mixers and layer
// mixers produce a pose that the graph's AnimationPlayableOutput writes to its Animator (whose own controller is
// suspended while the output drives it); ScriptPlayable<T> runs your PlayableBehaviour code; outputs can also be
// script-only or drive an AudioSource. Timeline is built on top of this.
namespace ZEngine
{
    // An animation clip asset (by project path or GUID).
    public sealed class AnimationClip
    {
        public string reference { get; }
        public float length { get; }
        public bool isLooping { get; }
        AnimationClip(string reference, float length, bool loop) { this.reference = reference; this.length = length; isLooping = loop; }

        public static AnimationClip? Find(string pathOrGuid)
        {
            string guid = pathOrGuid.Contains('/') || pathOrGuid.Contains('.') ? Native.ServiceString("asset.refFromPath", pathOrGuid) : pathOrGuid;
            if (string.IsNullOrEmpty(guid)) return null;
            string info = Native.ServiceString("anim.clipInfo", guid);
            string[] f = info.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            if (f.Length < 2) return null;
            return new AnimationClip(guid, float.Parse(f[0], CultureInfo.InvariantCulture), f[1] == "1");
        }
    }
}

namespace ZEngine.Playables
{
    public enum PlayState { Paused, Playing }
    public enum DirectorUpdateMode { GameTime, UnscaledGameTime, Manual }

    public struct FrameData
    {
        public float deltaTime;
        public float weight;
        public float effectiveWeight;
        public double effectiveSpeed;
        public PlayState effectivePlayState;
        public bool seekOccurred;
        public int frameId;
    }

    // Base class of script nodes; override the callbacks you need.
    public class PlayableBehaviour
    {
        public virtual void OnGraphStart(Playable playable) { }
        public virtual void OnGraphStop(Playable playable) { }
        public virtual void OnPlayableCreate(Playable playable) { }
        public virtual void OnPlayableDestroy(Playable playable) { }
        public virtual void OnBehaviourPlay(Playable playable, FrameData info) { }
        public virtual void OnBehaviourPause(Playable playable, FrameData info) { }
        public virtual void PrepareFrame(Playable playable, FrameData info) { }
        // `playerData`: the user data of the output (e.g. a bound object); called for playables under script outputs.
        public virtual void ProcessFrame(Playable playable, FrameData info, object? playerData) { }
    }

    public class Playable
    {
        internal PlayableGraph? graph;
        internal readonly List<(Playable? source, float weight)> inputs = new();
        internal readonly List<Playable> outputs = new();
        internal double time, speed = 1, duration = double.PositiveInfinity;
        internal PlayState state = PlayState.Playing;
        internal bool done, started;

        public static Playable Null => s_null;
        static readonly Playable s_null = new();

        protected Playable() { }
        internal Playable(PlayableGraph g, int inputCount)
        {
            graph = g;
            for (int i = 0; i < inputCount; i++) inputs.Add((null, 0f));
            g.playables.Add(this);
        }

        public static Playable Create(PlayableGraph graph, int inputCount = 0) => new(graph, inputCount);

        public bool IsValid() => graph != null && graph.IsValid() && graph.playables.Contains(this);
        public bool IsNull() => !IsValid();
        public PlayableGraph GetGraph() => graph ?? throw new InvalidOperationException("Playable.Null has no graph");

        public int GetInputCount() => inputs.Count;
        public void SetInputCount(int count)
        {
            while (inputs.Count > count) DisconnectInput(inputs.Count - 1, true);
            while (inputs.Count < count) inputs.Add((null, 0f));
        }
        public Playable GetInput(int index) => index >= 0 && index < inputs.Count ? inputs[index].source ?? Null : Null;
        public float GetInputWeight(int index) => index >= 0 && index < inputs.Count ? inputs[index].weight : 0f;
        public void SetInputWeight(int index, float weight)
        {
            if (index >= 0 && index < inputs.Count) inputs[index] = (inputs[index].source, weight);
        }
        public void SetInputWeight(Playable input, float weight)
        {
            for (int i = 0; i < inputs.Count; i++) if (inputs[i].source == input) SetInputWeight(i, weight);
        }
        public int GetOutputCount() => outputs.Count;

        // Connects `source` into input `inputIndex` of this playable.
        public bool ConnectInput(int inputIndex, Playable source, int sourceOutputPort = 0, float weight = 0f)
        {
            if (source == null || source == Null || source.graph != graph || inputIndex < 0) return false;
            while (inputs.Count <= inputIndex) inputs.Add((null, 0f));
            if (inputs[inputIndex].source != null) DisconnectInput(inputIndex);
            inputs[inputIndex] = (source, weight);
            source.outputs.Add(this);
            return true;
        }
        public int AddInput(Playable source, int sourceOutputPort = 0, float weight = 0f)
        {
            inputs.Add((null, 0f));
            ConnectInput(inputs.Count - 1, source, sourceOutputPort, weight);
            return inputs.Count - 1;
        }
        public void DisconnectInput(int inputIndex) => DisconnectInput(inputIndex, false);
        void DisconnectInput(int inputIndex, bool remove)
        {
            if (inputIndex < 0 || inputIndex >= inputs.Count) return;
            inputs[inputIndex].source?.outputs.Remove(this);
            if (remove) inputs.RemoveAt(inputIndex);
            else inputs[inputIndex] = (null, 0f);
        }

        public double GetTime() => time;
        public void SetTime(double value) { time = value; done = false; }
        public double GetSpeed() => speed;
        public void SetSpeed(double value) => speed = value;
        public double GetDuration() => duration;
        public void SetDuration(double value) => duration = value;
        public PlayState GetPlayState() => state;
        public void Play() => state = PlayState.Playing;
        public void Pause() => state = PlayState.Paused;
        public bool IsDone() => done;
        public void SetDone(bool value) => done = value;

        public void Destroy()
        {
            if (graph == null) return;
            OnDestroy();
            for (int i = 0; i < inputs.Count; i++) inputs[i].source?.outputs.Remove(this);
            foreach (Playable o in outputs.ToArray())
                for (int i = 0; i < o.inputs.Count; i++) if (o.inputs[i].source == this) o.inputs[i] = (null, 0f);
            graph.playables.Remove(this);
            graph = null;
        }

        // ---- evaluation (called by the graph) ----
        internal virtual void OnDestroy() { }
        internal virtual void OnGraphStart() { }
        internal virtual void OnGraphStop() { }
        internal virtual void Prepare(FrameData info) { }
        internal virtual void Process(FrameData info, object? playerData) { }

        // Advances local time (playing nodes only); seeks keep the time set by SetTime.
        internal void Advance(float dt)
        {
            if (state != PlayState.Playing || done) return;
            time += dt * speed;
            if (time >= duration && !double.IsInfinity(duration)) { time = duration; done = true; }
        }

        // Weighted animation layers produced under this node (clip, mixer and layer-mixer playables add to them).
        internal virtual void CollectAnimation(float weight, List<AnimLayer> layers)
        {
            // Generic and script playables mix their inputs by weight.
            float total = 0;
            for (int i = 0; i < inputs.Count; i++) if (inputs[i].source != null) total += inputs[i].weight;
            for (int i = 0; i < inputs.Count; i++)
                if (inputs[i].source is { } src && inputs[i].weight > 0) src.CollectAnimation(weight * inputs[i].weight, layers);
            _ = total;
        }

        public override string ToString() => GetType().Name;
    }

    internal sealed class AnimLayer
    {
        public float weight = 1;
        public bool additive;
        public string[] mask = Array.Empty<string>();
        public readonly List<(string clip, double time, float weight)> samples = new();
    }

    public sealed class ScriptPlayable<T> : Playable where T : PlayableBehaviour, new()
    {
        readonly T _behaviour;
        bool _playing;

        ScriptPlayable(PlayableGraph g, int inputCount, T behaviour) : base(g, inputCount) { _behaviour = behaviour; }

        public static new ScriptPlayable<T> Create(PlayableGraph graph, int inputCount = 0) => Create(graph, new T(), inputCount);
        public static ScriptPlayable<T> Create(PlayableGraph graph, T template, int inputCount = 0)
        {
            var p = new ScriptPlayable<T>(graph, inputCount, template);
            try { template.OnPlayableCreate(p); } catch (Exception e) { Debug.LogException(e); }
            return p;
        }
        public T GetBehaviour() => _behaviour;

        internal override void OnDestroy() { try { _behaviour.OnPlayableDestroy(this); } catch (Exception e) { Debug.LogException(e); } }
        internal override void OnGraphStart() { try { _behaviour.OnGraphStart(this); } catch (Exception e) { Debug.LogException(e); } }
        internal override void OnGraphStop()
        {
            try
            {
                if (_playing) { _playing = false; _behaviour.OnBehaviourPause(this, default); }
                _behaviour.OnGraphStop(this);
            }
            catch (Exception e) { Debug.LogException(e); }
        }
        internal override void Prepare(FrameData info)
        {
            try
            {
                bool playing = info.effectivePlayState == PlayState.Playing && state == PlayState.Playing;
                if (playing && !_playing) { _playing = true; _behaviour.OnBehaviourPlay(this, info); }
                else if (!playing && _playing) { _playing = false; _behaviour.OnBehaviourPause(this, info); }
                _behaviour.PrepareFrame(this, info);
            }
            catch (Exception e) { Debug.LogException(e); }
        }
        internal override void Process(FrameData info, object? playerData)
        {
            try { _behaviour.ProcessFrame(this, info, playerData); } catch (Exception e) { Debug.LogException(e); }
        }
    }

    // ---- outputs ----
    public abstract class PlayableOutput
    {
        internal PlayableGraph? graph;
        internal Playable source = Playable.Null;
        internal int sourcePort;
        internal float weight = 1;
        internal object? userData;
        public string name { get; internal set; } = "";

        public bool IsOutputValid() => graph != null && graph.IsValid();
        public void SetSourcePlayable(Playable playable, int port = 0) { source = playable ?? Playable.Null; sourcePort = port; }
        public Playable GetSourcePlayable() => source;
        public void SetWeight(float value) => weight = value;
        public float GetWeight() => weight;
        public void SetUserData(object? value) => userData = value;
        public object? GetUserData() => userData;

        internal abstract void Write();
        internal virtual void Release() { }
    }

    public sealed class ScriptPlayableOutput : PlayableOutput
    {
        public static ScriptPlayableOutput Create(PlayableGraph graph, string name)
        {
            var o = new ScriptPlayableOutput { graph = graph, name = name };
            graph.outputs.Add(o);
            return o;
        }
        internal override void Write() { }
    }

    public sealed class PlayableGraph
    {
        internal readonly List<Playable> playables = new();
        internal readonly List<PlayableOutput> outputs = new();
        bool _valid = true, _playing;
        DirectorUpdateMode _mode = DirectorUpdateMode.GameTime;
        int _frame;
        public string name { get; }

        PlayableGraph(string name) { this.name = name; }
        public static PlayableGraph Create(string name = "")
        {
            var g = new PlayableGraph(name);
            PlayableGraphRegistry.Add(g);
            return g;
        }

        public bool IsValid() => _valid;
        public bool IsPlaying() => _playing && _valid;
        public bool IsDone()
        {
            foreach (var o in outputs) if (o.source != Playable.Null && !o.source.IsDone()) return false;
            return true;
        }
        // Connects output `sourcePort` of `source` to input `destinationPort` of `destination`.
        public bool Connect(Playable source, int sourcePort, Playable destination, int destinationPort)
            => destination.ConnectInput(destinationPort, source, sourcePort, destination.GetInputWeight(destinationPort));
        public void Disconnect(Playable destination, int inputPort) => destination.DisconnectInput(inputPort);

        public void SetTimeUpdateMode(DirectorUpdateMode mode) => _mode = mode;
        public DirectorUpdateMode GetTimeUpdateMode() => _mode;
        public int GetPlayableCount() => playables.Count;
        public int GetOutputCount() => outputs.Count;
        public PlayableOutput? GetOutput(int index) => index >= 0 && index < outputs.Count ? outputs[index] : null;
        public Playable GetRootPlayable(int index)
        {
            int n = 0;
            foreach (var p in playables) if (p.outputs.Count == 0 && n++ == index) return p;
            return Playable.Null;
        }

        public void Play()
        {
            if (!_valid || _playing) return;
            _playing = true;
            foreach (var p in playables.ToArray()) p.OnGraphStart();
        }

        public void Stop()
        {
            if (!_playing) return;
            _playing = false;
            foreach (var p in playables.ToArray()) p.OnGraphStop();
        }

        public void Destroy()
        {
            if (!_valid) return;
            Stop();
            foreach (var o in outputs) o.Release();
            foreach (var p in playables.ToArray()) p.Destroy();
            outputs.Clear();
            _valid = false;
            PlayableGraphRegistry.Remove(this);
        }

        readonly HashSet<Playable> _visited = new();

        // Advances by `deltaTime` and writes the outputs (Manual mode: call it yourself; 0 re-evaluates in place).
        public void Evaluate(float deltaTime = 0f)
        {
            if (!_valid) return;
            _frame++;
            _visited.Clear();
            for (int i = 0; i < outputs.Count; i++)
            {
                PlayableOutput o = outputs[i];
                if (o.source == Playable.Null || !o.source.IsValid()) continue;
                Prepare(o.source, deltaTime, o.weight, 1.0, _visited);
            }
            // Behaviours under script outputs see the output's user data.
            for (int i = 0; i < outputs.Count; i++)
            {
                PlayableOutput o = outputs[i];
                if (o.source != Playable.Null && o.source.IsValid())
                {
                    _visited.Clear();
                    Process(o.source, o.weight, o.userData, _visited);
                }
            }
            for (int i = 0; i < outputs.Count; i++) outputs[i].Write();
        }

        void Prepare(Playable p, float dt, float weight, double speed, HashSet<Playable> visited)
        {
            if (!visited.Add(p)) return;
            double eff = speed * p.speed;
            var info = new FrameData
            {
                deltaTime = dt, weight = weight, effectiveWeight = weight, effectiveSpeed = eff, frameId = _frame,
                effectivePlayState = _playing && p.state == PlayState.Playing ? PlayState.Playing : PlayState.Paused,
            };
            p.Prepare(info);
            if (_playing) p.Advance((float)(dt * speed));
            for (int i = 0; i < p.inputs.Count; i++)
                if (p.inputs[i].source is { } src) Prepare(src, dt, weight * p.inputs[i].weight, eff, visited);
        }

        void Process(Playable p, float weight, object? userData, HashSet<Playable> visited)
        {
            if (!visited.Add(p)) return;
            for (int i = 0; i < p.inputs.Count; i++)
                if (p.inputs[i].source is { } src) Process(src, weight * p.inputs[i].weight, userData, visited);
            p.Process(new FrameData { weight = weight, effectiveWeight = weight, frameId = _frame,
                                      effectivePlayState = _playing ? PlayState.Playing : PlayState.Paused }, userData);
        }

        internal void Tick(float gameDt, float unscaledDt)
        {
            if (!_playing || _mode == DirectorUpdateMode.Manual) return;
            Evaluate(_mode == DirectorUpdateMode.UnscaledGameTime ? unscaledDt : gameDt);
        }
    }

    internal static class PlayableGraphRegistry
    {
        static readonly List<PlayableGraph> s_graphs = new();
        static readonly List<PlayableGraph> s_iter = new();
        internal static void Add(PlayableGraph g) => s_graphs.Add(g);
        internal static void Remove(PlayableGraph g) => s_graphs.Remove(g);
        internal static void Update(float dt)
        {
            if (s_graphs.Count == 0) return;
            float unscaled = Time.unscaledDeltaTime;
            s_iter.Clear();
            s_iter.AddRange(s_graphs);
            for (int i = 0; i < s_iter.Count; i++) s_iter[i].Tick(dt, unscaled);
            s_iter.Clear();
        }
        internal static void DestroyAll()
        {
            foreach (var g in s_graphs.ToArray()) g.Destroy();
            s_graphs.Clear();
            s_iter.Clear();
        }
    }
}

namespace ZEngine.Animations
{
    using ZEngine.Playables;

    public sealed class AnimationClipPlayable : Playable
    {
        readonly AnimationClip _clip;
        bool _applyFootIK;
        AnimationClipPlayable(PlayableGraph g, AnimationClip clip) : base(g, 0)
        {
            _clip = clip;
            if (!clip.isLooping) duration = clip.length;
        }
        public static AnimationClipPlayable Create(PlayableGraph graph, AnimationClip clip) => new(graph, clip ?? throw new ArgumentNullException(nameof(clip)));
        public AnimationClip GetAnimationClip() => _clip;
        public bool GetApplyFootIK() => _applyFootIK;
        public void SetApplyFootIK(bool value) => _applyFootIK = value;   // kept for API compatibility (no IK)

        internal override void CollectAnimation(float weight, List<AnimLayer> layers)
        {
            if (layers.Count == 0) layers.Add(new AnimLayer());
            layers[^1].samples.Add((_clip.reference, time, weight));
        }
    }

    public sealed class AnimationMixerPlayable : Playable
    {
        readonly bool _normalize;
        AnimationMixerPlayable(PlayableGraph g, int inputCount, bool normalize) : base(g, inputCount) { _normalize = normalize; }
        public static AnimationMixerPlayable Create(PlayableGraph graph, int inputCount = 0, bool normalizeWeights = false) => new(graph, inputCount, normalizeWeights);

        internal override void CollectAnimation(float weight, List<AnimLayer> layers)
        {
            float total = 0;
            for (int i = 0; i < inputs.Count; i++) if (inputs[i].source != null) total += inputs[i].weight;
            float scale = _normalize && total > 1e-6f ? 1f / total : 1f;
            for (int i = 0; i < inputs.Count; i++)
                if (inputs[i].source is { } src && inputs[i].weight > 0) src.CollectAnimation(weight * inputs[i].weight * scale, layers);
        }
    }

    public sealed class AnimationLayerMixerPlayable : Playable
    {
        readonly Dictionary<int, bool> _additive = new();
        readonly Dictionary<int, string[]> _masks = new();
        AnimationLayerMixerPlayable(PlayableGraph g, int inputCount) : base(g, inputCount) { }
        public static new AnimationLayerMixerPlayable Create(PlayableGraph graph, int inputCount = 0) => new(graph, inputCount);

        public void SetLayerAdditive(uint layerIndex, bool value) => _additive[(int)layerIndex] = value;
        public bool IsLayerAdditive(uint layerIndex) => _additive.TryGetValue((int)layerIndex, out bool v) && v;
        // Mask by animation paths relative to the Animator ("" = root; children of a path are included).
        public void SetLayerMaskFromPaths(uint layerIndex, params string[] paths) => _masks[(int)layerIndex] = paths ?? Array.Empty<string>();

        internal override void CollectAnimation(float weight, List<AnimLayer> layers)
        {
            for (int i = 0; i < inputs.Count; i++)
            {
                if (inputs[i].source is not { } src) continue;
                var layer = new AnimLayer
                {
                    weight = i == 0 ? 1f : inputs[i].weight * weight,
                    additive = IsLayerAdditive((uint)i),
                    mask = _masks.TryGetValue(i, out string[]? m) ? m : Array.Empty<string>(),
                };
                layers.Add(layer);
                src.CollectAnimation(i == 0 ? weight * inputs[i].weight : 1f, layers);
            }
        }
    }

    // Writes the pose of its source playable to an Animator's hierarchy.
    public sealed class AnimationPlayableOutput : PlayableOutput
    {
        Animator? _target;
        string _targetIdStr = "";
        readonly List<AnimLayer> _layers = new();
        readonly StringBuilder _sb = new(256);

        public static AnimationPlayableOutput Create(PlayableGraph graph, string name, Animator target)
        {
            var o = new AnimationPlayableOutput { graph = graph, name = name };
            o.SetTarget(target);
            graph.outputs.Add(o);
            return o;
        }
        public Animator? GetTarget() => _target;
        public void SetTarget(Animator? value)
        {
            if (_target != null) Native.Service("anim.suspend", _targetIdStr, "0");
            _target = value;
            _targetIdStr = _target != null ? _target.gameObject.id.ToString(CultureInfo.InvariantCulture) : "";
            if (_target != null) Native.Service("anim.suspend", _targetIdStr, "1");
        }

        internal override void Write()
        {
            if (_target == null || source == Playable.Null || !source.IsValid() || weight <= 0) return;
            _layers.Clear();
            source.CollectAnimation(1f, _layers);
            _sb.Clear();
            _sb.AppendFormat(CultureInfo.InvariantCulture, "{0:R}\n", weight);
            for (int li = 0; li < _layers.Count; li++)
            {
                AnimLayer l = _layers[li];
                if (l.samples.Count == 0) continue;
                _sb.AppendFormat(CultureInfo.InvariantCulture, "{0:R} ", l.weight);
                _sb.Append(l.additive ? '1' : '0').Append(' ');
                for (int mi = 0; mi < l.mask.Length; mi++)
                {
                    if (mi > 0) _sb.Append(';');
                    string m = l.mask[mi];
                    _sb.Append(m.Length == 0 ? "<root>" : m);
                }
                _sb.Append('|');
                for (int i = 0; i < l.samples.Count; i++)
                {
                    if (i > 0) _sb.Append(',');
                    var (clip, t, w) = l.samples[i];
                    _sb.Append(clip).AppendFormat(CultureInfo.InvariantCulture, " {0:R} {1:R}", t, w);
                }
                _sb.Append('\n');
            }
            Native.Service("anim.applyLayers", _targetIdStr, _sb.ToString());
        }

        internal override void Release() => SetTarget(null);
    }

    public static class AnimationPlayableUtilities
    {
        // Plays one clip on an animator through a new graph (returned so it can be destroyed later).
        public static AnimationClipPlayable PlayClip(Animator animator, AnimationClip clip, out PlayableGraph graph)
        {
            graph = PlayableGraph.Create("PlayClip");
            var p = AnimationClipPlayable.Create(graph, clip);
            AnimationPlayableOutput.Create(graph, "Animation", animator).SetSourcePlayable(p);
            graph.Play();
            return p;
        }

        public static AnimationMixerPlayable PlayMixer(Animator animator, int inputCount, out PlayableGraph graph)
        {
            graph = PlayableGraph.Create("PlayMixer");
            var m = AnimationMixerPlayable.Create(graph, inputCount);
            AnimationPlayableOutput.Create(graph, "Animation", animator).SetSourcePlayable(m);
            graph.Play();
            return m;
        }
    }
}

namespace ZEngine.Audio
{
    using ZEngine.Playables;

    public sealed class AudioClipPlayable : Playable
    {
        public string clip { get; }
        public bool looped { get; set; }
        AudioClipPlayable(PlayableGraph g, string clipRef, bool loop) : base(g, 0) { clip = clipRef; looped = loop; }
        public static AudioClipPlayable Create(PlayableGraph graph, string clipRef, bool looping) => new(graph, clipRef, looping);
        public string GetClip() => clip;
    }

    // Plays the audio clip playable connected to it on an AudioSource while the playable is playing and weighted.
    public sealed class AudioPlayableOutput : PlayableOutput
    {
        AudioSource? _target;
        string _playing = "";

        public static AudioPlayableOutput Create(PlayableGraph graph, string name, AudioSource target)
        {
            var o = new AudioPlayableOutput { graph = graph, name = name, _target = target };
            graph.outputs.Add(o);
            return o;
        }
        public AudioSource? GetTarget() => _target;
        public void SetTarget(AudioSource? value) => _target = value;

        static AudioClipPlayable? Active(Playable p, float w)
        {
            if (p is AudioClipPlayable a) return w > 0 && a.GetPlayState() == PlayState.Playing && !a.IsDone() ? a : null;
            for (int i = 0; i < p.GetInputCount(); i++)
                if (p.GetInput(i) is { } src && src != Playable.Null && Active(src, w * p.GetInputWeight(i)) is { } hit) return hit;
            return null;
        }

        internal override void Write()
        {
            if (_target == null) return;
            AudioClipPlayable? a = source != Playable.Null && source.IsValid() && graph!.IsPlaying() ? Active(source, weight) : null;
            string want = a?.clip ?? "";
            if (want == _playing) return;
            if (want.Length == 0) _target.Stop();
            else { _target.clip = want; _target.loop = a!.looped; _target.Play(); }
            _playing = want;
        }

        internal override void Release()
        {
            if (_playing.Length > 0) _target?.Stop();
            _playing = "";
        }
    }
}
