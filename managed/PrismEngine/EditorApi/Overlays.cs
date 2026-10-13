using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Text.Json;
using PrismEngine;

// Custom Scene view overlays (FR-UI-04): [Overlay(typeof(SceneView), "id", "Name")] on a class derived from
// IMGUIOverlay; OnGUI draws with GUILayout / EditorGUILayout. The editor docks, collapses and remembers it.
namespace PrismEditor.Overlays
{
    [AttributeUsage(AttributeTargets.Class)]
    public sealed class OverlayAttribute : Attribute
    {
        public readonly Type? editorWindowType;
        public readonly string id;
        public readonly string displayName;
        public readonly bool defaultDisplay;
        public OverlayAttribute(Type editorWindowType, string id, string displayName, bool defaultDisplay = true)
        {
            this.editorWindowType = editorWindowType;
            this.id = id;
            this.displayName = displayName;
            this.defaultDisplay = defaultDisplay;
        }
    }

    public abstract class Overlay
    {
        public string displayName { get; internal set; } = "";
        public string id { get; internal set; } = "";
        public virtual void OnCreated() { }
        public virtual void OnWillBeDestroyed() { }
    }

    public abstract class IMGUIOverlay : Overlay
    {
        public abstract void OnGUI();
    }

    internal static class OverlayHost
    {
        static readonly Dictionary<string, IMGUIOverlay> s_instances = new();

        internal static string List()
        {
            var list = new List<object>();
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                if (!typeof(IMGUIOverlay).IsAssignableFrom(t) || t.IsAbstract) continue;
                if (t.GetCustomAttribute<OverlayAttribute>() is not { } a) continue;
                list.Add(new { type = t.FullName, id = a.id, name = a.displayName, display = a.defaultDisplay });
            }
            return JsonSerializer.Serialize(list);
        }

        internal static void OnGUI(string typeName)
        {
            if (!s_instances.TryGetValue(typeName, out IMGUIOverlay? o))
            {
                Type? t = EditorHost.AllTypesInternal().FirstOrDefault(x => x.FullName == typeName);
                if (t == null || !typeof(IMGUIOverlay).IsAssignableFrom(t) || t.IsAbstract) return;
                try { o = (IMGUIOverlay)Activator.CreateInstance(t, nonPublic: true)!; }
                catch (Exception e) { Debug.LogException(e.InnerException ?? e); return; }
                var a = t.GetCustomAttribute<OverlayAttribute>();
                o.id = a?.id ?? t.Name;
                o.displayName = a?.displayName ?? t.Name;
                s_instances[typeName] = o;
                try { o.OnCreated(); } catch (Exception e) { Debug.LogException(e); }
            }
            EditorGUI.ResetState();
            try { o.OnGUI(); }
            catch (Exception e) { Debug.LogException(e); }
            EditorGUI.ResetState();
            ScriptHost.SyncEditModeInstances();
        }

        internal static void Reset()
        {
            foreach (IMGUIOverlay o in s_instances.Values)
                try { o.OnWillBeDestroyed(); } catch (Exception) { }
            s_instances.Clear();
        }
    }
}
