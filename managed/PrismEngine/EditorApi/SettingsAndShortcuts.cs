using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Text.Json;
using PrismEngine;

namespace PrismEditor
{
    public enum SettingsScope { User = 0, Project = 1 }

    // A page in Project Settings (scope Project, path "Project/...") or Preferences (scope User, "Preferences/...").
    // Create it in a static method marked [SettingsProvider].
    public class SettingsProvider
    {
        public string settingsPath { get; }
        public SettingsScope scope { get; }
        public string label { get; set; }
        public IEnumerable<string>? keywords { get; set; }
        public Action<string>? guiHandler { get; set; }
        public SettingsProvider(string path, SettingsScope scopes, IEnumerable<string>? keywords = null)
        {
            settingsPath = path;
            scope = scopes;
            this.keywords = keywords;
            label = path.Contains('/') ? path[(path.LastIndexOf('/') + 1)..] : path;
        }
        public virtual void OnGUI(string searchContext) => guiHandler?.Invoke(searchContext);
    }

    [AttributeUsage(AttributeTargets.Method)]
    public sealed class SettingsProviderAttribute : Attribute { }

    // A command for the shortcut manager (Edit > Shortcuts): static void Method() with a default key, e.g.
    // [Shortcut("My Tools/Spawn", "Ctrl+Alt+S")]. Users can rebind it like any editor command.
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class ShortcutAttribute : Attribute
    {
        public readonly string identifier;
        public readonly string defaultKey;
        public ShortcutAttribute(string id, string defaultKey = "") { identifier = id; this.defaultKey = defaultKey ?? ""; }
    }

    internal static class SettingsHost
    {
        static List<SettingsProvider>? s_providers;

        static List<SettingsProvider> Providers()
        {
            if (s_providers != null) return s_providers;
            s_providers = new();
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                MethodInfo[] ms;
                try { ms = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly); }
                catch (Exception) { continue; }
                foreach (MethodInfo m in ms)
                {
                    if (!m.IsDefined(typeof(SettingsProviderAttribute)) || m.GetParameters().Length != 0) continue;
                    try
                    {
                        object? r = m.Invoke(null, null);
                        if (r is SettingsProvider p) s_providers.Add(p);
                        else if (r is IEnumerable<SettingsProvider> many) s_providers.AddRange(many);
                    }
                    catch (Exception e) { Debug.LogException(e.InnerException ?? e); }
                }
            }
            return s_providers;
        }

        internal static string List()
            => JsonSerializer.Serialize(Providers().Select((p, i) => new { index = i, path = p.settingsPath, label = p.label, scope = (int)p.scope,
                                                                            keywords = p.keywords?.ToArray() ?? Array.Empty<string>() }));

        internal static void OnGUI(int index, string search)
        {
            var list = Providers();
            if (index < 0 || index >= list.Count) return;
            EditorGUI.ResetState();
            try { list[index].OnGUI(search); }
            catch (Exception e) { Debug.LogException(e); }
            EditorGUI.ResetState();
            ScriptHost.SyncEditModeInstances();
        }

        internal static string Shortcuts()
        {
            var list = new List<object>();
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                MethodInfo[] ms;
                try { ms = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly); }
                catch (Exception) { continue; }
                foreach (MethodInfo m in ms)
                    if (m.GetCustomAttribute<ShortcutAttribute>() is { } a && m.GetParameters().Length == 0)
                        list.Add(new { id = a.identifier, key = a.defaultKey, method = t.FullName + "." + m.Name });
            }
            return JsonSerializer.Serialize(list);
        }

        internal static bool RunShortcut(string id)
        {
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                MethodInfo[] ms;
                try { ms = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly); }
                catch (Exception) { continue; }
                foreach (MethodInfo m in ms)
                    if (m.GetCustomAttribute<ShortcutAttribute>() is { } a && a.identifier == id && m.GetParameters().Length == 0)
                    {
                        try { m.Invoke(null, null); }
                        catch (Exception e) { Debug.LogException(e.InnerException ?? e); }
                        ScriptHost.SyncEditModeInstances();
                        return true;
                    }
            }
            return false;
        }

        internal static void Reset() => s_providers = null;
    }
}
