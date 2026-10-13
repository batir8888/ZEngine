using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Text.Json;
using PrismEngine;
using PrismEngine.Interop;

// Custom Scene view tools (FR-SV-02): a class derived from EditorTool with [EditorTool] appears in the toolbar (always,
// or when the selection has the target component) and draws its Handles in OnToolGUI while it is the active tool.
namespace PrismEditor.EditorTools
{
    [AttributeUsage(AttributeTargets.Class)]
    public sealed class EditorToolAttribute : Attribute
    {
        public readonly string displayName;
        public readonly Type? targetType;
        public EditorToolAttribute(string displayName) : this(displayName, null) { }
        public EditorToolAttribute(string displayName, Type? componentToolTarget) { this.displayName = displayName; targetType = componentToolTarget; }
    }

    public abstract class EditorTool
    {
        internal PrismEngine.Object[] m_targets = Array.Empty<PrismEngine.Object>();
        public PrismEngine.Object? target => m_targets.Length > 0 ? m_targets[0] : null;
        public IEnumerable<PrismEngine.Object> targets => m_targets;
        public virtual GUIContent toolbarIcon => new(GetType().GetCustomAttribute<EditorToolAttribute>()?.displayName ?? GetType().Name);
        public virtual bool IsAvailable() => true;
        public virtual void OnActivated() { }
        public virtual void OnWillBeDeactivated() { }
        // `window` is null: the Scene view is not an EditorWindow here.
        public virtual void OnToolGUI(EditorWindow? window) { }
    }

    public static class ToolManager
    {
        public static event Action? activeToolChanged;
        public static Type? activeToolType => ToolHost.TypeByName(Native.ServiceString("editor.tool.get"));
        public static void SetActiveTool<T>() where T : EditorTool => SetActiveTool(typeof(T));
        public static void SetActiveTool(Type type) => Native.Service("editor.tool.set", type.FullName ?? type.Name);
        public static void RestorePreviousTool() => Native.Service("editor.tool.set", "");
        internal static void RaiseChanged() => EditorHost.Safe(activeToolChanged);
        internal static void ClearEvents() => activeToolChanged = null;
    }

    internal static class ToolHost
    {
        static readonly Dictionary<string, EditorTool> s_instances = new();
        static string s_active = "";

        internal static Type? TypeByName(string name)
            => string.IsNullOrEmpty(name) ? null : EditorHost.AllTypesInternal().FirstOrDefault(t => t.FullName == name && typeof(EditorTool).IsAssignableFrom(t));

        static EditorTool? Instance(string typeName)
        {
            if (s_instances.TryGetValue(typeName, out EditorTool? t)) return t;
            Type? type = TypeByName(typeName);
            if (type == null || type.IsAbstract) return null;
            try { t = (EditorTool)Activator.CreateInstance(type, nonPublic: true)!; }
            catch (Exception e) { Debug.LogException(e.InnerException ?? e); return null; }
            s_instances[typeName] = t;
            return t;
        }

        // [{"type","name","target"}] — target: component class name or "" (always available).
        internal static string List()
        {
            var list = new List<object>();
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                if (!typeof(EditorTool).IsAssignableFrom(t) || t.IsAbstract) continue;
                var a = t.GetCustomAttribute<EditorToolAttribute>();
                if (a == null) continue;
                string target = a.targetType == null ? "" : Component.NativeTypeName(a.targetType) ?? a.targetType.FullName ?? a.targetType.Name;
                list.Add(new { type = t.FullName, name = a.displayName, target });
            }
            return JsonSerializer.Serialize(list);
        }

        static PrismEngine.Object[] Targets(Type toolType, JsonElement selection)
        {
            Type? targetType = toolType.GetCustomAttribute<EditorToolAttribute>()?.targetType;
            var objs = new List<PrismEngine.Object>();
            foreach (JsonElement e in selection.EnumerateArray())
            {
                GameObject? go = GameObject.FromId(e.GetUInt32());
                if (go == null) continue;
                if (targetType == null) objs.Add(go);
                else if ((targetType == typeof(Transform) ? go.transform : go.GetComponent(targetType)) is { } c) objs.Add(c);
            }
            return objs.ToArray();
        }

        // Activation changes (the editor's toolbar or ToolManager.SetActiveTool).
        internal static void SetActive(string typeName)
        {
            if (typeName == s_active) return;
            if (s_active.Length > 0 && s_instances.TryGetValue(s_active, out EditorTool? old))
                try { old.OnWillBeDeactivated(); } catch (Exception e) { Debug.LogException(e); }
            s_active = typeName;
            if (typeName.Length > 0 && Instance(typeName) is { } now)
                try { now.OnActivated(); } catch (Exception e) { Debug.LogException(e); }
            ToolManager.RaiseChanged();
        }

        internal static bool Available(string typeName, JsonElement selection)
        {
            EditorTool? t = Instance(typeName);
            if (t == null) return false;
            t.m_targets = Targets(t.GetType(), selection);
            Type? targetType = t.GetType().GetCustomAttribute<EditorToolAttribute>()?.targetType;
            if (targetType != null && t.m_targets.Length == 0) return false;
            try { return t.IsAvailable(); } catch (Exception) { return false; }
        }

        internal static void ToolGUI(string typeName, JsonElement selection)
        {
            EditorTool? t = Instance(typeName);
            if (t == null) return;
            if (s_active != typeName) SetActive(typeName);
            t.m_targets = Targets(t.GetType(), selection);
            Handles.Reset();
            try { t.OnToolGUI(null); }
            catch (Exception e) { Debug.LogException(e); }
            Handles.Reset();
        }

        internal static void Reset()
        {
            s_instances.Clear();
            s_active = "";
            ToolManager.ClearEvents();
        }
    }
}
