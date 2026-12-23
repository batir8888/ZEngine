using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json;
using ZEngine;

namespace ZEngineEditor
{
    // Background task progress shown in the editor's status bar and Window > Background Tasks (FR-UI-11).
    // Thread-safe: tasks may report from worker threads; cancel callbacks run on the editor thread.
    public static class Progress
    {
        public enum Status { Running = 0, Succeeded = 1, Failed = 2, Canceled = 3, Paused = 4 }

        [Flags]
        public enum Options { None = 0, Sticky = 1, Indefinite = 2, Synchronous = 4, Managed = 8, Unmanaged = 16 }

        sealed class Item
        {
            public int id, parent;
            public string name = "", description = "";
            public float progress;
            public Options options;
            public Status status;
            public DateTime start = DateTime.UtcNow, end;
            public Func<bool>? cancel;
        }

        static readonly object s_lock = new();
        static readonly Dictionary<int, Item> s_items = new();
        static int s_next = 1;
        static int s_hasItems;

        internal static bool HasItems => System.Threading.Volatile.Read(ref s_hasItems) != 0;

        public static int Start(string name, string? description = null, Options options = Options.None, int parentId = -1)
        {
            lock (s_lock)
            {
                var it = new Item { id = s_next++, parent = parentId, name = name ?? "", description = description ?? "", options = options };
                if ((options & Options.Indefinite) != 0) it.progress = -1;
                s_items[it.id] = it;
                System.Threading.Volatile.Write(ref s_hasItems, 1);
                return it.id;
            }
        }

        public static void Report(int id, float progress, string? description = null)
        {
            lock (s_lock)
            {
                if (!s_items.TryGetValue(id, out Item? it) || it.status != Status.Running) return;
                if ((it.options & Options.Indefinite) == 0) it.progress = Math.Clamp(progress, 0f, 1f);
                if (description != null) it.description = description;
            }
        }

        public static void Report(int id, int currentStep, int totalSteps, string? description = null)
            => Report(id, totalSteps > 0 ? currentStep / (float)totalSteps : 0f, description);

        public static void SetDescription(int id, string description)
        {
            lock (s_lock) if (s_items.TryGetValue(id, out Item? it)) it.description = description ?? "";
        }

        // Finished tasks stay listed (Sticky ones until removed, others for a few seconds).
        public static void Finish(int id, Status status = Status.Succeeded)
        {
            lock (s_lock)
            {
                if (!s_items.TryGetValue(id, out Item? it)) return;
                it.status = status == Status.Running ? Status.Succeeded : status;
                it.end = DateTime.UtcNow;
                if (it.status == Status.Succeeded && it.progress >= 0) it.progress = 1;
            }
        }

        public static int Remove(int id)
        {
            lock (s_lock)
            {
                bool removed = s_items.Remove(id);
                if (s_items.Count == 0) System.Threading.Volatile.Write(ref s_hasItems, 0);
                return removed ? id : -1;
            }
        }

        public static bool Exists(int id) { lock (s_lock) return s_items.ContainsKey(id); }
        public static float GetProgress(int id) { lock (s_lock) return s_items.TryGetValue(id, out Item? it) ? it.progress : 0; }
        public static Status GetStatus(int id) { lock (s_lock) return s_items.TryGetValue(id, out Item? it) ? it.status : Status.Failed; }
        public static string GetDescription(int id) { lock (s_lock) return s_items.TryGetValue(id, out Item? it) ? it.description : ""; }
        public static int GetCount() { lock (s_lock) return s_items.Count; }
        public static bool running { get { lock (s_lock) return s_items.Values.Any(i => i.status == Status.Running); } }

        // The callback returns true when the task accepted the cancellation.
        public static void RegisterCancelCallback(int id, Func<bool> callback)
        {
            lock (s_lock) if (s_items.TryGetValue(id, out Item? it)) it.cancel = callback;
        }
        public static void UnregisterCancelCallback(int id)
        {
            lock (s_lock) if (s_items.TryGetValue(id, out Item? it)) it.cancel = null;
        }
        public static bool IsCancellable(int id) { lock (s_lock) return s_items.TryGetValue(id, out Item? it) && it.cancel != null; }

        public static bool Cancel(int id)
        {
            Func<bool>? cb;
            lock (s_lock)
            {
                if (!s_items.TryGetValue(id, out Item? it) || it.status != Status.Running) return false;
                cb = it.cancel;
            }
            bool accepted = true;
            if (cb != null)
            {
                try { accepted = cb(); }
                catch (Exception e) { Debug.LogException(e); accepted = false; }
            }
            if (accepted) Finish(id, Status.Canceled);
            return accepted;
        }

        internal static string ListJson()
        {
            if (!HasItems) return "[]";
            var now = DateTime.UtcNow;
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartArray();
                lock (s_lock)
                {
                    foreach (int dead in s_items.Values.Where(i => i.status != Status.Running && (i.options & Options.Sticky) == 0 && (now - i.end).TotalSeconds > 8).Select(i => i.id).ToList())
                        s_items.Remove(dead);
                    if (s_items.Count == 0) System.Threading.Volatile.Write(ref s_hasItems, 0);
                    foreach (Item it in s_items.Values.OrderBy(i => i.id))
                    {
                        w.WriteStartObject();
                        w.WriteNumber("id", it.id);
                        w.WriteNumber("parent", it.parent);
                        w.WriteString("name", it.name);
                        w.WriteString("description", it.description);
                        w.WriteNumber("progress", it.progress);
                        w.WriteNumber("status", (int)it.status);
                        w.WriteNumber("elapsed", ((it.status == Status.Running ? now : it.end) - it.start).TotalSeconds);
                        w.WriteBoolean("cancellable", it.cancel != null);
                        w.WriteEndObject();
                    }
                }
                w.WriteEndArray();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // Code reload: callbacks belong to the old code.
        internal static void OnCodeUnloading()
        {
            lock (s_lock) foreach (Item it in s_items.Values) it.cancel = null;
        }
    }
}
