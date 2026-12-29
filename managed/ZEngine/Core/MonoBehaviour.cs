using System;
using System.Collections;
using System.Collections.Generic;
using ZEngine.Interop;

namespace ZEngine
{
    // User scripts derive from this class. Lifecycle methods (Awake, OnEnable, Start, Update, LateUpdate,
    // FixedUpdate, OnDisable, OnDestroy) are discovered by name; they may be private.
    public class MonoBehaviour : Behaviour
    {
        internal ScriptInstance? instance;

        public Coroutine StartCoroutine(IEnumerator routine)
        {
            if (instance == null) throw new InvalidOperationException("StartCoroutine called on a script that is not running");
            var co = new Coroutine(routine);
            (instance.Coroutines ??= new List<Coroutine>(2)).Add(co);
            ScriptHost.RegisterCoroutineHost(instance);
            return co;
        }

        public void StopCoroutine(Coroutine? co)
        {
            if (co != null) co.Stopped = true;
        }

        public void StopAllCoroutines()
        {
            if (instance?.Coroutines == null) return;
            List<Coroutine> list = instance.Coroutines;
            for (int i = 0; i < list.Count; i++) list[i].Stopped = true;
        }

        Dictionary<string, List<Coroutine>>? _invokes;

        // Calls the method (no parameters, any visibility) after `time` seconds.
        public void Invoke(string methodName, float time) => StartInvoke(methodName, time, 0f, false);

        // Calls the method after `time` seconds and then every `repeatRate` seconds.
        public void InvokeRepeating(string methodName, float time, float repeatRate) => StartInvoke(methodName, time, repeatRate, true);

        void StartInvoke(string methodName, float time, float rate, bool repeat)
        {
            if (instance == null) return;
            Coroutine co = StartCoroutine(InvokeRoutine(methodName, time, rate, repeat));
            _invokes ??= new Dictionary<string, List<Coroutine>>();
            if (!_invokes.TryGetValue(methodName, out List<Coroutine>? list)) _invokes[methodName] = list = new List<Coroutine>();
            list.RemoveAll(c => c.Finished || c.Stopped);
            list.Add(co);
        }

        IEnumerator InvokeRoutine(string methodName, float time, float rate, bool repeat)
        {
            var m = ScriptHost.FindZeroArgMethod(GetType(), methodName);
            if (m == null)
            {
                Debug.LogError($"Failed to invoke '{methodName}' on {GetType().Name}: no such method");
                yield break;
            }
            var wait = new WaitForSeconds(time);
            yield return wait;
            while (true)
            {
                try { m.Invoke(this, null); }
                catch (Exception e) { Debug.ReportException(e); }
                if (!repeat) yield break;
                wait.remaining = rate;
                yield return wait;
            }
        }

        public void CancelInvoke()
        {
            if (_invokes == null) return;
            foreach (List<Coroutine> list in _invokes.Values)
                foreach (Coroutine c in list) c.Stopped = true;
            _invokes.Clear();
        }

        public void CancelInvoke(string methodName)
        {
            if (_invokes == null || !_invokes.TryGetValue(methodName, out List<Coroutine>? list)) return;
            foreach (Coroutine c in list) c.Stopped = true;
            _invokes.Remove(methodName);
        }

        public bool IsInvoking(string methodName)
            => _invokes != null && _invokes.TryGetValue(methodName, out List<Coroutine>? list) && list.Exists(c => !c.Finished && !c.Stopped);

        public bool IsInvoking()
        {
            if (_invokes == null) return false;
            foreach (List<Coroutine> list in _invokes.Values)
                if (list.Exists(c => !c.Finished && !c.Stopped)) return true;
            return false;
        }

        public static void print(object? message) => Debug.Log(message);
    }

    // ---- coroutines -----------------------------------------------------------------
    public class YieldInstruction { }

    public sealed class WaitForSeconds : YieldInstruction
    {
        internal float remaining;
        public WaitForSeconds(float seconds) { remaining = seconds; }
    }

    // Suspends a coroutine for `seconds` of unscaled (real) time, ignoring Time.timeScale.
    public sealed class WaitForSecondsRealtime : YieldInstruction
    {
        public float waitTime { get; set; }
        internal float remaining;
        public WaitForSecondsRealtime(float time) { waitTime = time; remaining = time; }
        public void Reset() { remaining = waitTime; }
    }

    public sealed class WaitForEndOfFrame : YieldInstruction { }
    public sealed class WaitForFixedUpdate : YieldInstruction { }

    public sealed class WaitUntil : YieldInstruction
    {
        internal readonly Func<bool> predicate;
        public WaitUntil(Func<bool> predicate) { this.predicate = predicate; }
    }

    public sealed class WaitWhile : YieldInstruction
    {
        internal readonly Func<bool> predicate;
        public WaitWhile(Func<bool> predicate) { this.predicate = predicate; }
    }

    internal enum CoroutinePhase { Update, Fixed, EndOfFrame }

    public sealed class Coroutine : YieldInstruction
    {
        internal readonly IEnumerator Routine;
        internal bool Stopped;
        internal bool Finished;
        object? _wait;
        internal bool WaitingForRender => _wait is WaitForEndOfFrame;

        internal Coroutine(IEnumerator routine) { Routine = routine; }

        // Advances the routine by one frame. Returns false when finished.
        internal bool Step(float dt, float unscaledDt = -1f, CoroutinePhase phase = CoroutinePhase.Update)
        {
            if (Stopped || Finished) return false;
            CoroutinePhase wanted = _wait switch
            {
                WaitForFixedUpdate => CoroutinePhase.Fixed,
                WaitForEndOfFrame => CoroutinePhase.EndOfFrame,
                _ => CoroutinePhase.Update
            };
            if (phase != wanted) return true;
            float udt = unscaledDt >= 0f ? unscaledDt : dt;
            switch (_wait)
            {
                case WaitForSeconds ws:
                    ws.remaining -= dt;
                    if (ws.remaining > 0f) return true;
                    break;
                case WaitForSecondsRealtime wsr:
                    wsr.remaining -= udt;
                    if (wsr.remaining > 0f) return true;
                    break;
                case WaitUntil wu:
                    if (!wu.predicate()) return true;
                    break;
                case WaitWhile ww:
                    if (ww.predicate()) return true;
                    break;
                case Coroutine inner:
                    if (!inner.Finished && !inner.Stopped) return true;
                    break;
                case AsyncOperation op:
                    if (!op.isDone) return true;
                    break;
            }
            if (!Routine.MoveNext())
            {
                Finished = true;
                return false;
            }
            _wait = Routine.Current;
            return true;
        }
    }

    internal sealed class ScriptInstance
    {
        public MonoBehaviour Target = null!;
        public ScriptHost.ScriptType Type = null!;
#if ZENGINE_AOT
        public Action? Awake, OnEnable, Start, Update, LateUpdate, FixedUpdate, OnDisable, OnDestroy;
        public Action<Collision>? OnCollisionEnter, OnCollisionStay, OnCollisionExit;
        public Action<Collider>? OnTriggerEnter, OnTriggerStay, OnTriggerExit;
        public Action<Collision2D>? OnCollisionEnter2D, OnCollisionStay2D, OnCollisionExit2D;
        public Action<Collider2D>? OnTriggerEnter2D, OnTriggerStay2D, OnTriggerExit2D;
#endif
        public List<Coroutine>? Coroutines;
        public bool Destroyed;
        public bool ActiveInPlay;
    }
}
