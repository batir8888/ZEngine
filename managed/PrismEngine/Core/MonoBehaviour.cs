using System;
using System.Collections;
using System.Collections.Generic;
using PrismEngine.Interop;

namespace PrismEngine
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
            instance.Coroutines.Add(co);
            return co;
        }

        public void StopCoroutine(Coroutine? co)
        {
            if (co != null) co.Stopped = true;
        }

        public void StopAllCoroutines()
        {
            if (instance == null) return;
            foreach (Coroutine c in instance.Coroutines) c.Stopped = true;
        }

        Dictionary<string, List<Coroutine>>? m_Invokes;

        // Calls the method (no parameters, any visibility) after `time` seconds.
        public void Invoke(string methodName, float time) => StartInvoke(methodName, time, 0f, false);

        // Calls the method after `time` seconds and then every `repeatRate` seconds.
        public void InvokeRepeating(string methodName, float time, float repeatRate) => StartInvoke(methodName, time, repeatRate, true);

        void StartInvoke(string methodName, float time, float rate, bool repeat)
        {
            if (instance == null) return;
            Coroutine co = StartCoroutine(InvokeRoutine(methodName, time, rate, repeat));
            m_Invokes ??= new Dictionary<string, List<Coroutine>>();
            if (!m_Invokes.TryGetValue(methodName, out List<Coroutine>? list)) m_Invokes[methodName] = list = new List<Coroutine>();
            list.RemoveAll(c => c.Finished || c.Stopped);
            list.Add(co);
        }

        IEnumerator InvokeRoutine(string methodName, float time, float rate, bool repeat)
        {
            var m = GetType().GetMethod(methodName, System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public |
                                                    System.Reflection.BindingFlags.NonPublic);
            if (m == null)
            {
                Debug.LogError($"Failed to invoke '{methodName}' on {GetType().Name}: no such method");
                yield break;
            }
            yield return new WaitForSeconds(time);
            while (true)
            {
                try { m.Invoke(this, null); }
                catch (Exception e) { Debug.ReportException(e); }
                if (!repeat) yield break;
                yield return new WaitForSeconds(rate);
            }
        }

        public void CancelInvoke()
        {
            if (m_Invokes == null) return;
            foreach (List<Coroutine> list in m_Invokes.Values)
                foreach (Coroutine c in list) c.Stopped = true;
            m_Invokes.Clear();
        }

        public void CancelInvoke(string methodName)
        {
            if (m_Invokes == null || !m_Invokes.TryGetValue(methodName, out List<Coroutine>? list)) return;
            foreach (Coroutine c in list) c.Stopped = true;
            m_Invokes.Remove(methodName);
        }

        public bool IsInvoking(string methodName)
            => m_Invokes != null && m_Invokes.TryGetValue(methodName, out List<Coroutine>? list) && list.Exists(c => !c.Finished && !c.Stopped);

        public bool IsInvoking()
        {
            if (m_Invokes == null) return false;
            foreach (List<Coroutine> list in m_Invokes.Values)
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

    public sealed class Coroutine : YieldInstruction
    {
        internal readonly IEnumerator Routine;
        internal bool Stopped;
        internal bool Finished;
        object? _wait;

        internal Coroutine(IEnumerator routine) { Routine = routine; }

        // Advances the routine by one frame. Returns false when finished.
        internal bool Step(float dt)
        {
            if (Stopped || Finished) return false;
            switch (_wait)
            {
                case WaitForSeconds ws:
                    ws.remaining -= dt;
                    if (ws.remaining > 0f) return true;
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
        public Action? Awake, OnEnable, Start, Update, LateUpdate, FixedUpdate, OnDisable, OnDestroy;
        public Action<Collision>? OnCollisionEnter, OnCollisionExit;
        public Action<Collider>? OnTriggerEnter, OnTriggerExit;
        public Action<Collision2D>? OnCollisionEnter2D, OnCollisionExit2D;
        public Action<Collider2D>? OnTriggerEnter2D, OnTriggerExit2D;
        public readonly List<Coroutine> Coroutines = new();
        public bool Destroyed;
    }
}
