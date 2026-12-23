using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;
using ZEngine;
using ZEngine.Interop;

// Public C# API of the editor (FR-EXT-01): menus, windows, selection, undo and editor services. Put code that uses it
// in an "Editor" folder or an editor-only assembly definition so it is left out of player builds.
namespace ZEngineEditor
{
    // Adds a static method to the main menu ("Tools/My Tool"), a context menu ("Assets/...", "GameObject/...") or the
    // context menu of a component ("CONTEXT/Rigidbody/Reset Velocity", method takes a MenuCommand). A trailing token sets
    // a shortcut: % = Ctrl, # = Shift, & = Alt, _ = no modifier, e.g. "Tools/Frame All %#f" or "Tools/Step _F5".
    // A validate method with the same path decides whether the item is enabled.
    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public sealed class MenuItem : Attribute
    {
        public string menuItem;
        public bool validate;
        public int priority;
        public MenuItem(string itemName) : this(itemName, false, 1000) { }
        public MenuItem(string itemName, bool isValidateFunction) : this(itemName, isValidateFunction, isValidateFunction ? -1 : 1000) { }
        public MenuItem(string itemName, bool isValidateFunction, int priority) { menuItem = itemName; validate = isValidateFunction; this.priority = priority; }
    }

    public sealed class MenuCommand
    {
        public ZEngine.Object? context;
        public int userData;
        public MenuCommand(ZEngine.Object? inContext, int inUserData) { context = inContext; userData = inUserData; }
        public MenuCommand(ZEngine.Object? inContext) : this(inContext, 0) { }
    }

    public enum PlayModeStateChange { EnteredEditMode, ExitingEditMode, EnteredPlayMode, ExitingPlayMode }

    // Dockable editor window. Override OnGUI (and optionally OnEnable/OnDisable/Update/OnFocus/OnLostFocus/
    // OnSelectionChange/OnHierarchyChange/OnInspectorUpdate/OnDestroy, any accessibility). Serialized fields survive code
    // reloads and editor restarts.
    public abstract class EditorWindow
    {
        internal int windowId;
        internal bool closed, wantsFocus, enabled;
        internal int instanceIndex;
        string m_title = "";
        Rect m_position;
        internal bool positionRequested;

        public GUIContent titleContent
        {
            get => new(string.IsNullOrEmpty(m_title) ? GetType().Name : m_title);
            set => m_title = value?.text ?? "";
        }

        [Obsolete("Use titleContent instead.")]
        public string title { get => titleContent.text; set => m_title = value ?? ""; }

        public float2 minSize = new(100, 100);
        public float2 maxSize = new(4000, 4000);
        public bool wantsMouseMove;
        public bool autoRepaintOnSceneChange;

        // Screen position of the window (updated every GUI pass; setting it moves the window).
        public Rect position
        {
            get => m_position;
            set { m_position = value; positionRequested = true; }
        }
        internal void SetPositionFromHost(Rect r) => m_position = r;

        public bool hasFocus { get; internal set; }
        public bool docked => true;

        public static EditorWindow? focusedWindow => EditorHost.Windows.FirstOrDefault(w => w.hasFocus);
        public static EditorWindow? mouseOverWindow => focusedWindow;

        public static T GetWindow<T>() where T : EditorWindow => (T)GetWindow(typeof(T), false, null, true);
        public static T GetWindow<T>(string title) where T : EditorWindow => (T)GetWindow(typeof(T), false, title, true);
        public static T GetWindow<T>(string title, bool focus) where T : EditorWindow => (T)GetWindow(typeof(T), false, title, focus);
        public static T GetWindow<T>(bool utility, string? title = null, bool focus = true) where T : EditorWindow => (T)GetWindow(typeof(T), utility, title, focus);

        public static EditorWindow GetWindow(Type t, bool utility = false, string? title = null, bool focus = true)
        {
            EditorWindow? w = EditorHost.Windows.FirstOrDefault(x => x.GetType() == t);
            if (w == null) w = EditorHost.Open(t, title);
            else if (title != null) w.m_title = title;
            if (focus) w.wantsFocus = true;
            return w;
        }

        public static T CreateWindow<T>(string? title = null) where T : EditorWindow
        {
            var w = (T)EditorHost.Open(typeof(T), title);
            w.wantsFocus = true;
            return w;
        }

        public static T? GetWindowIfOpen<T>() where T : EditorWindow => (T?)EditorHost.Windows.FirstOrDefault(x => x is T);
        public static bool HasOpenInstances<T>() where T : EditorWindow => EditorHost.Windows.Any(x => x is T);

        // UI Toolkit content of the window (like Unity): CreateGUI() is called once before the first OnGUI; build the
        // window there by adding elements to rootVisualElement. OnGUI, if any, still runs (in an IMGUIContainer at the
        // top of the root).
        internal bool guiCreated;
        ZEngine.UIElements.VisualElement? m_root;
        public ZEngine.UIElements.VisualElement rootVisualElement
        {
            get
            {
                if (m_root == null)
                {
                    uint h = (uint)Native.ServiceValue("editor.window.root", windowId.ToString(CultureInfo.InvariantCulture), "");
                    m_root = ZEngine.UIElements.UITK.Wrap(h) ?? throw new InvalidOperationException("The window has no UI Toolkit panel");
                }
                return m_root;
            }
        }

        public void Show() { if (!EditorHost.Windows.Contains(this)) EditorHost.Attach(this); }
        public void ShowUtility() => Show();
        public void ShowPopup() => Show();
        public void ShowAuxWindow() => Show();
        public void Focus() => wantsFocus = true;
        public void Repaint() { }   // windows redraw every editor frame
        public void Close() => EditorHost.Close(this);
        public void ShowNotification(GUIContent notification) => EditorUtility.SetStatus(notification.text);
        public void RemoveNotification() { }
    }

    public static class Selection
    {
        public static event Action? selectionChanged;
        internal static void RaiseChanged() => EditorHost.Safe(selectionChanged);
        internal static void ClearEvents() => selectionChanged = null;

        public static GameObject? activeGameObject
        {
            get => GameObject.FromId(ParseId(Native.ServiceString("editor.selection.active")));
            set => Native.Service("editor.selection.set", value != null ? value.id.ToString(CultureInfo.InvariantCulture) : "");
        }

        public static Transform? activeTransform
        {
            get => activeGameObject?.transform;
            set => activeGameObject = value != null ? value.gameObject : null;
        }

        public static ZEngine.Object? activeObject
        {
            get => activeGameObject;
            set => activeGameObject = value switch { GameObject g => g, Component c => c.gameObject, _ => null };
        }

        public static GameObject[] gameObjects
        {
            get
            {
                var list = new List<GameObject>();
                foreach (string s in Native.ServiceStringLarge("editor.selection.all").Split(',', StringSplitOptions.RemoveEmptyEntries))
                    if (GameObject.FromId(ParseId(s)) is { } g) list.Add(g);
                return list.ToArray();
            }
        }

        public static Transform[] transforms => gameObjects.Select(g => g.transform).ToArray();

        public static ZEngine.Object[] objects
        {
            get => gameObjects;
            set => Native.Service("editor.selection.set", string.Join(",", (value ?? Array.Empty<ZEngine.Object>())
                .Select(o => o switch { GameObject g => g.id, Component c => c.goId, _ => 0u }).Where(id => id != 0)));
        }

        public static int count => gameObjects.Length;
        public static bool Contains(ZEngine.Object obj) => obj is GameObject g ? gameObjects.Any(x => x.id == g.id) : obj is Component c && gameObjects.Any(x => x.id == c.goId);

        // Project-relative path of the asset selected in the Project window ("" when none).
        public static string activeAssetPath => Native.ServiceString("editor.selection.asset");
        public static string[] assetGUIDs
        {
            get
            {
                string p = activeAssetPath;
                string guid = p.Length > 0 ? AssetDatabase.AssetPathToGUID(p) : "";
                return guid.Length > 0 ? new[] { guid } : Array.Empty<string>();
            }
        }

        static uint ParseId(string s) => uint.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out uint id) ? id : 0;
    }

    // The editor records whole-scene snapshots, so recording an object marks the scene changed and the edit becomes one
    // undo step labelled `name` once the frame ends.
    public static class Undo
    {
        public static event Action? undoRedoPerformed;
        internal static void RaisePerformed() => EditorHost.Safe(undoRedoPerformed);
        internal static void ClearEvents() => undoRedoPerformed = null;

        public static void RecordObject(ZEngine.Object? objectToUndo, string name) => Native.Service("editor.undo.record", name ?? "");
        public static void RecordObjects(ZEngine.Object[] objectsToUndo, string name) => RecordObject(null, name);
        public static void RegisterCompleteObjectUndo(ZEngine.Object objectToUndo, string name) => RecordObject(objectToUndo, name);
        public static void RegisterCreatedObjectUndo(ZEngine.Object objectToUndo, string name) => RecordObject(objectToUndo, name);
        public static void RegisterFullObjectHierarchyUndo(ZEngine.Object objectToUndo, string name) => RecordObject(objectToUndo, name);
        public static void DestroyObjectImmediate(ZEngine.Object objectToUndo)
        {
            RecordObject(objectToUndo, "Destroy " + objectToUndo.name);
            ZEngine.Object.DestroyImmediate(objectToUndo);
        }
        public static void SetTransformParent(Transform transform, Transform? newParent, string name)
        {
            RecordObject(transform, name);
            transform.parent = newParent;
        }
        public static void SetCurrentGroupName(string name) => Native.Service("editor.undo.name", name ?? "");
        public static int GetCurrentGroup() => 0;
        public static void IncrementCurrentGroup() { }
        public static void CollapseUndoOperations(int groupIndex) { }
        public static void PerformUndo() => Native.Service("editor.undo.undo");
        public static void PerformRedo() => Native.Service("editor.undo.redo");
    }

    public static class EditorApplication
    {
        public delegate void CallbackFunction();

        // Called every editor frame (edit and play mode).
        public static CallbackFunction? update;
        // Called once, on the next editor frame.
        public static CallbackFunction? delayCall;
        public static event Action? hierarchyChanged;
        public static event Action? projectChanged;
        public static event Action<PlayModeStateChange>? playModeStateChanged;

        public static bool isPlaying
        {
            get => Application.isPlaying;
            set => Native.Service(value ? "editor.play.enter" : "editor.play.exit");
        }
        public static bool isPaused
        {
            get => Native.ServiceFloat("editor.play.isPaused") != 0;
            set => Native.Service("editor.play.pause", "", "", value ? 1 : 0);
        }
        public static bool isPlayingOrWillChangePlaymode => isPlaying;
        public static bool isCompiling => false;
        public static bool isUpdating => false;
        public static double timeSinceStartup => Native.ServiceFloat("editor.time");
        public static string applicationPath => Native.ServiceString("editor.applicationPath");

        public static void EnterPlaymode() => isPlaying = true;
        public static void ExitPlaymode() => isPlaying = false;
        public static void Step() => Native.Service("editor.play.step");
        public static bool ExecuteMenuItem(string menuItemPath) => EditorHost.InvokeMenu(menuItemPath, 0);
        // Ends the editor with an exit code (used by --execute-method automation).
        public static void Exit(int returnValue) => Native.Service("editor.exit", "", "", returnValue);
        public static void Beep() { }
        public static void QueuePlayerLoopUpdate() { }
        public static void RepaintHierarchyWindow() { }
        public static void RepaintProjectWindow() { }

        internal static void ClearEvents()
        {
            update = null;
            delayCall = null;
            hierarchyChanged = null;
            projectChanged = null;
            playModeStateChanged = null;
        }

        internal static void Tick()
        {
            CallbackFunction? once = delayCall;
            delayCall = null;
            if (once != null)
                foreach (CallbackFunction f in once.GetInvocationList().Cast<CallbackFunction>())
                    try { f(); } catch (Exception e) { Debug.LogException(e); }
            if (update != null)
                foreach (CallbackFunction f in update.GetInvocationList().Cast<CallbackFunction>())
                    try { f(); } catch (Exception e) { Debug.LogException(e); }
        }

        internal static void RaiseHierarchyChanged() => EditorHost.Safe(hierarchyChanged);
        internal static void RaiseProjectChanged() => EditorHost.Safe(projectChanged);
        internal static void RaisePlayMode(PlayModeStateChange s)
        {
            if (playModeStateChanged == null) return;
            foreach (Action<PlayModeStateChange> f in playModeStateChanged.GetInvocationList().Cast<Action<PlayModeStateChange>>())
                try { f(s); } catch (Exception e) { Debug.LogException(e); }
        }
    }

    public static class EditorUtility
    {
        // Modal message box. Returns true for `ok`. Automated (scripted/batch) sessions answer `ok` without asking.
        public static bool DisplayDialog(string title, string message, string ok, string cancel = "")
            => Dialog(title, message, ok, cancel, "") == 0;

        // Returns 0 = ok, 1 = cancel, 2 = alt.
        public static int DisplayDialogComplex(string title, string message, string ok, string cancel, string alt)
            => Dialog(title, message, ok, cancel, alt);

        static int Dialog(string title, string message, string ok, string cancel, string alt)
        {
            string payload = string.Join("\u001f", message ?? "", ok ?? "OK", cancel ?? "", alt ?? "");
            float r = 0;
            unsafe
            {
                fixed (byte* s = Native.Utf8("editor.dialog"))
                fixed (byte* a = Native.Utf8(title ?? ""))
                fixed (byte* b = Native.Utf8(payload)) Native.Api.EngineCall(s, a, b, 0, &r, null, 0);
            }
            return (int)r;
        }

        public static void DisplayProgressBar(string title, string info, float progress)
            => Native.Service("editor.progress", title + ": " + info, "", Math.Clamp(progress, 0f, 1f));
        public static bool DisplayCancelableProgressBar(string title, string info, float progress)
        {
            DisplayProgressBar(title, info, progress);
            return false;
        }
        public static void ClearProgressBar() => Native.Service("editor.progress", "", "", -1);
        public static ZEngine.Object? EntityIdToObject(EntityId entityId) => Resources.EntityIdToObject(entityId);

        public static void SetDirty(ZEngine.Object target)
        {
            if (target is ScriptableObject so) { if (so.guid.Length > 0) ScriptableAssets.Dirty.Add(so); return; }   // saved by AssetDatabase.SaveAssets
            Native.Service("editor.setDirty");
        }
        public static bool IsPersistent(ZEngine.Object target) => false;
        public static void RevealInFinder(string path) => Native.Service("editor.reveal", path ?? "");
        public static void OpenWithDefaultApp(string fileName) => Native.Service("editor.open", fileName ?? "");
        public static string OpenFolderPanel(string title, string folder, string defaultName)
            => Native.ServiceStringLarge("editor.pickFolder", title ?? "");
        public static void FocusProjectWindow() { }
        internal static void SetStatus(string text) => Native.Service("editor.status", text ?? "");
    }

    public static class AssetDatabase
    {
        public static void Refresh() => Native.Service("editor.assets.refresh");
        public static void ImportAsset(string path) => Refresh();
        public static void SaveAssets()
        {
            foreach (ScriptableObject so in ScriptableAssets.Dirty)
                if (so && so.guid.Length > 0) Native.Service("asset.writeText", so.guid, ScriptableAssets.Serialize(so));
            ScriptableAssets.Dirty.Clear();
            Native.Service("editor.assets.save");
        }

        // Saves a ScriptableObject made with CreateInstance as a new asset ("Assets/Configs/Balance.asset"); later loads
        // of the asset return this instance.
        public static void CreateAsset(ZEngine.Object asset, string path)
        {
            if (asset is not ScriptableObject so) throw new ArgumentException("CreateAsset supports ScriptableObject instances");
            if (string.IsNullOrEmpty(path) || !path.EndsWith(".asset", StringComparison.OrdinalIgnoreCase))
                throw new ArgumentException("The path of a ScriptableObject asset ends with .asset: " + path);
            string guid = Native.ServiceString("editor.assets.createText", path, ScriptableAssets.Serialize(so));
            if (guid.Length == 0) throw new InvalidOperationException("Could not create " + path);
            so.name = System.IO.Path.GetFileNameWithoutExtension(path);
            ScriptableAssets.Register(so, guid);
        }

        public static T? LoadAssetAtPath<T>(string path) where T : ZEngine.Object
            => typeof(ScriptableObject).IsAssignableFrom(typeof(T)) ? ScriptableAssets.Load(typeof(T), ScriptableAssets.GuidOf(path)) as T : null;
        public static string AssetPathToGUID(string path) => Native.ServiceString("editor.assets.guidOf", path ?? "");
        public static string GUIDToAssetPath(string guid) => Native.ServiceString("editor.assets.pathOf", guid ?? "");
        public static bool IsValidFolder(string path) => Native.ServiceFloat("editor.assets.isFolder", path ?? "") != 0;
        public static string CreateFolder(string parentFolder, string newFolderName)
            => Native.ServiceString("editor.assets.createFolder", parentFolder ?? "Assets", newFolderName ?? "New Folder");
        public static string[] GetAllAssetPaths()
            => Native.ServiceStringLarge("editor.assets.all").Split('\n', StringSplitOptions.RemoveEmptyEntries);

        // Filter: words match the file name, "t:Type" the asset type (Scene, Material, Script, Prefab, ...). Returns GUIDs.
        public static string[] FindAssets(string filter, string[]? searchInFolders = null)
        {
            string folders = searchInFolders == null ? "" : string.Join("\n", searchInFolders);
            return Native.ServiceStringLarge("editor.assets.find", filter ?? "", folders).Split('\n', StringSplitOptions.RemoveEmptyEntries);
        }
    }

    // Host side of the editor API: called by the editor through ManagedApi.Call (see Lifecycle.Call).
    internal static class EditorHost
    {
        internal static readonly List<EditorWindow> Windows = new();
        static int s_nextWindowId = 1;
        static string s_savedWindows = "";

        sealed class MenuEntry
        {
            public string Path = "", Shortcut = "";
            public int Priority;
            public MethodInfo? Method, Validate;
        }
        static List<MenuEntry>? s_menus;

        internal static void Safe(Action? a)
        {
            if (a == null) return;
            foreach (Action f in a.GetInvocationList().Cast<Action>())
                try { f(); } catch (Exception e) { Debug.LogException(e); }
        }

        // ------------------------------------------------------------------ menus
        internal static IEnumerable<Type> AllTypesInternal() => AllTypes();

        static IEnumerable<Type> AllTypes()
        {
            foreach (Assembly asm in ScriptHost.Assemblies)
            {
                Type[] types;
                try { types = asm.GetTypes(); }
                catch (ReflectionTypeLoadException e) { types = e.Types.Where(t => t != null).ToArray()!; }
                foreach (Type t in types) yield return t;
            }
        }

        // "Tools/Do It %#d" -> ("Tools/Do It", "%#d").
        internal static (string path, string shortcut) SplitShortcut(string item)
        {
            int slash = item.LastIndexOf('/');
            int space = item.LastIndexOf(' ');
            if (space > slash && space + 1 < item.Length && "%#&_^".IndexOf(item[space + 1]) >= 0)
                return (item[..space].TrimEnd(), item[(space + 1)..]);
            return (item, "");
        }

        static List<MenuEntry> Menus()
        {
            if (s_menus != null) return s_menus;
            var items = new Dictionary<string, MenuEntry>(StringComparer.Ordinal);
            var validators = new Dictionary<string, MethodInfo>(StringComparer.Ordinal);
            foreach (Type t in AllTypes())
            {
                MethodInfo[] methods;
                try { methods = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly); }
                catch (Exception) { continue; }
                foreach (MethodInfo m in methods)
                    foreach (MenuItem a in m.GetCustomAttributes<MenuItem>())
                    {
                        var (path, shortcut) = SplitShortcut(a.menuItem ?? "");
                        if (path.Length == 0) continue;
                        if (a.validate) { validators[path] = m; continue; }
                        if (items.ContainsKey(path)) { Debug.LogWarning($"Menu item '{path}' is defined more than once; {t.FullName}.{m.Name} is ignored"); continue; }
                        items[path] = new MenuEntry { Path = path, Shortcut = shortcut, Priority = a.priority, Method = m };
                    }
            }
            foreach (MenuEntry e in items.Values) if (validators.TryGetValue(e.Path, out MethodInfo? v)) e.Validate = v;
            s_menus = items.Values.OrderBy(e => e.Priority).ThenBy(e => e.Path, StringComparer.Ordinal).ToList();
            return s_menus;
        }

        static object?[]? Args(MethodInfo m, uint contextComp)
        {
            ParameterInfo[] ps = m.GetParameters();
            if (ps.Length == 0) return null;
            if (ps.Length == 1 && ps[0].ParameterType == typeof(MenuCommand))
            {
                ZEngine.Object? ctx = contextComp != 0 ? (ScriptHost.FindInstance(contextComp) ?? (ZEngine.Object?)Component.FromId(contextComp)) : null;
                return new object?[] { new MenuCommand(ctx) };
            }
            return null;
        }

        internal static bool ValidateMenu(string path, uint contextComp)
        {
            MenuEntry? e = Menus().FirstOrDefault(x => x.Path == path);
            if (e?.Validate == null) return e != null;
            try { return e.Validate.Invoke(null, Args(e.Validate, contextComp)) is true; }
            catch (Exception ex) { Debug.LogException(ex.InnerException ?? ex); return false; }
        }

        internal static bool InvokeMenu(string path, uint contextComp)
        {
            (path, _) = SplitShortcut(path);
            MenuEntry? e = Menus().FirstOrDefault(x => x.Path == path);
            if (e?.Method == null) return false;
            if (!ValidateMenu(path, contextComp)) return false;
            try { e.Method.Invoke(null, Args(e.Method, contextComp)); }
            catch (Exception ex) { Debug.LogException(ex is TargetInvocationException { InnerException: { } inner } ? inner : ex); }
            ScriptHost.SyncEditModeInstances();
            return true;
        }

        internal static void WriteMenus(Utf8JsonWriter w)
        {
            w.WriteStartArray();
            foreach (MenuEntry e in Menus())
            {
                w.WriteStartObject();
                w.WriteString("path", e.Path);
                w.WriteNumber("priority", e.Priority);
                if (e.Shortcut.Length > 0) w.WriteString("shortcut", e.Shortcut);
                if (e.Validate != null) w.WriteBoolean("validate", true);
                if (e.Method!.GetParameters().Length == 1) w.WriteBoolean("command", true);
                w.WriteEndObject();
            }
            w.WriteEndArray();
        }

        // ------------------------------------------------------------------ windows
        static void Message(EditorWindow w, string name)
        {
            MethodInfo? m = null;
            for (Type? t = w.GetType(); t != null && t != typeof(EditorWindow) && m == null; t = t.BaseType)
                m = t.GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly, Type.EmptyTypes);
            if (m == null) return;
            try { m.Invoke(w, null); }
            catch (Exception ex) { Debug.LogException(ex is TargetInvocationException { InnerException: { } inner } ? inner : ex); }
        }

        internal static EditorWindow Open(Type t, string? title)
        {
            if (!typeof(EditorWindow).IsAssignableFrom(t) || t.IsAbstract) throw new ArgumentException($"{t.Name} is not an EditorWindow");
            var w = (EditorWindow)Activator.CreateInstance(t, nonPublic: true)!;
            if (title != null) w.titleContent = new GUIContent(title);
            Attach(w);
            return w;
        }

        internal static void Attach(EditorWindow w)
        {
            w.windowId = s_nextWindowId++;
            int index = 0;
            while (Windows.Any(x => x.GetType() == w.GetType() && x.instanceIndex == index)) index++;
            w.instanceIndex = index;
            w.closed = false;
            Windows.Add(w);
            w.enabled = true;
            Message(w, "OnEnable");
        }

        internal static void Close(EditorWindow w)
        {
            if (w.closed) return;
            w.closed = true;
            Windows.Remove(w);
            if (w.enabled) { w.enabled = false; Message(w, "OnDisable"); }
            Message(w, "OnDestroy");
        }

        static int s_inspectorTick;
        static readonly List<EditorWindow> s_tickWindows = new();
        [ThreadStatic] static System.Buffers.ArrayBufferWriter<byte>? t_tickBuf;
        [ThreadStatic] static Utf8JsonWriter? t_tickWriter;

        internal static string Tick(JsonElement root)
        {
            bool selection = root.TryGetProperty("selectionChanged", out JsonElement s) && s.ValueKind == JsonValueKind.True;
            bool hierarchy = root.TryGetProperty("hierarchyChanged", out JsonElement h) && h.ValueKind == JsonValueKind.True;
            bool project = root.TryGetProperty("projectChanged", out JsonElement p) && p.ValueKind == JsonValueKind.True;
            string r = Tick(selection, hierarchy, project);
            return r.Length == 0 ? "{\"windows\":[]}" : r;
        }

        // One editor frame; returns the open script windows as {"windows":[...]}, or "" when there are none.
        internal static string Tick(bool selection, bool hierarchy, bool project)
        {
            if (++ScriptHost.s_editFrame == 0) ScriptHost.s_editFrame = 1;
            ZEngine.Jobs.JobsRuntime.OnFrame();
            if (selection) Selection.RaiseChanged();
            if (hierarchy) EditorApplication.RaiseHierarchyChanged();
            if (project) EditorApplication.RaiseProjectChanged();
            EditorApplication.Tick();
            InspectorHost.Tick();
            ScriptHost.SyncEditModeInstances();
            bool inspectorUpdate = ++s_inspectorTick % 6 == 0;   // ~10 times a second at 60 fps
            if (Windows.Count > 0)
            {
                s_tickWindows.Clear();
                s_tickWindows.AddRange(Windows);
                for (int i = 0; i < s_tickWindows.Count; i++)
                {
                    EditorWindow w = s_tickWindows[i];
                    if (selection) Message(w, "OnSelectionChange");
                    if (hierarchy) Message(w, "OnHierarchyChange");
                    if (project) Message(w, "OnProjectChange");
                    Message(w, "Update");
                    if (inspectorUpdate) Message(w, "OnInspectorUpdate");
                }
                s_tickWindows.Clear();
            }

            if (Windows.Count == 0) return "";   // the usual case: no script windows open
            var buf = t_tickBuf ??= new System.Buffers.ArrayBufferWriter<byte>(512);
            buf.Clear();
            var wr = t_tickWriter ??= new Utf8JsonWriter(buf);
            wr.Reset(buf);
            wr.WriteStartObject();
            wr.WriteStartArray("windows");
            for (int i = 0; i < Windows.Count; i++)
            {
                EditorWindow w = Windows[i];
                wr.WriteStartObject();
                wr.WriteNumber("id", w.windowId);
                wr.WriteString("title", w.titleContent.text);
                wr.WriteString("type", w.GetType().FullName);
                wr.WriteNumber("index", w.instanceIndex);
                wr.WriteNumber("minW", w.minSize.x);
                wr.WriteNumber("minH", w.minSize.y);
                if (w.wantsFocus) { wr.WriteBoolean("focus", true); w.wantsFocus = false; }
                if (w.positionRequested)
                {
                    Rect r = w.position;
                    wr.WriteStartArray("rect");
                    wr.WriteNumberValue(r.x); wr.WriteNumberValue(r.y); wr.WriteNumberValue(r.width); wr.WriteNumberValue(r.height);
                    wr.WriteEndArray();
                    w.positionRequested = false;
                }
                wr.WriteEndObject();
            }
            wr.WriteEndArray();
            wr.WriteEndObject();
            wr.Flush();
            return Encoding.UTF8.GetString(buf.WrittenSpan);
        }

        internal static void WindowGUI(JsonElement root)
        {
            int id = root.GetProperty("id").GetInt32();
            EditorWindow? w = Windows.FirstOrDefault(x => x.windowId == id);
            if (w == null) return;
            if (root.TryGetProperty("rect", out JsonElement r) && r.GetArrayLength() == 4)
                w.SetPositionFromHost(new Rect(r[0].GetSingle(), r[1].GetSingle(), r[2].GetSingle(), r[3].GetSingle()));
            bool focused = root.TryGetProperty("focused", out JsonElement f) && f.ValueKind == JsonValueKind.True;
            if (focused != w.hasFocus)
            {
                w.hasFocus = focused;
                Message(w, focused ? "OnFocus" : "OnLostFocus");
            }
            if (!w.guiCreated)
            {
                w.guiCreated = true;
                Message(w, "CreateGUI");
            }
            EditorGUI.ResetState();
            Message(w, "OnGUI");
            EditorGUI.ResetState();
            ScriptHost.SyncEditModeInstances();
        }

        internal static void CloseById(int id)
        {
            EditorWindow? w = Windows.FirstOrDefault(x => x.windowId == id);
            if (w != null) Close(w);
        }

        // Open windows with their serialized fields: [{"type":..., "title":..., "fields":{...}}].
        internal static string SaveWindows()
        {
            using var ms = new MemoryStream();
            using (var wr = new Utf8JsonWriter(ms))
            {
                wr.WriteStartArray();
                foreach (EditorWindow w in Windows)
                {
                    wr.WriteStartObject();
                    wr.WriteString("type", w.GetType().FullName);
                    wr.WriteString("title", w.titleContent.text);
                    wr.WritePropertyName("fields");
                    using (JsonDocument fields = JsonDocument.Parse(ScriptHost.SerializeObject(w, typeof(EditorWindow))))
                        fields.RootElement.WriteTo(wr);
                    wr.WriteEndObject();
                }
                wr.WriteEndArray();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        internal static void RestoreWindows(string json)
        {
            if (string.IsNullOrWhiteSpace(json)) return;
            try
            {
                using JsonDocument doc = JsonDocument.Parse(json);
                if (doc.RootElement.ValueKind != JsonValueKind.Array) return;
                foreach (JsonElement e in doc.RootElement.EnumerateArray())
                {
                    string typeName = e.TryGetProperty("type", out JsonElement t) ? t.GetString() ?? "" : "";
                    Type? type = AllTypes().FirstOrDefault(x => x.FullName == typeName);
                    if (type == null || !typeof(EditorWindow).IsAssignableFrom(type) || type.IsAbstract) continue;
                    var w = (EditorWindow)Activator.CreateInstance(type, nonPublic: true)!;
                    if (e.TryGetProperty("fields", out JsonElement f)) ScriptHost.DeserializeObject(w, typeof(EditorWindow), f);
                    if (e.TryGetProperty("title", out JsonElement title)) w.titleContent = new GUIContent(title.GetString() ?? "");
                    Attach(w);
                }
            }
            catch (Exception ex) { Debug.LogWarning("Could not restore editor windows: " + ex.Message); }
        }

        // Code reload: windows, cached reflection and event subscribers belong to the old code.
        internal static void OnCodeUnloading()
        {
            if (Windows.Count > 0) s_savedWindows = SaveWindows();
            foreach (EditorWindow w in Windows.ToArray())
                if (w.enabled) { w.enabled = false; Message(w, "OnDisable"); }
            Windows.Clear();
            InspectorHost.Reset();
            SceneHost.Reset();
            EditorTools.ToolHost.Reset();
            Overlays.OverlayHost.Reset();
            SettingsHost.Reset();
            Progress.OnCodeUnloading();
            s_menus = null;
            EditorApplication.ClearEvents();
            Selection.ClearEvents();
            Undo.ClearEvents();
        }

        internal static void OnCodeLoaded()
        {
            s_menus = null;
            string saved = s_savedWindows;
            s_savedWindows = "";
            RestoreWindows(saved);
        }

        // --execute-method Namespace.Class.Method: a static, parameterless method of the project's code.
        internal static string ExecuteMethod(string fullName)
        {
            int dot = fullName.LastIndexOf('.');
            if (dot <= 0) return "{\"ok\":false,\"error\":\"expected Class.Method\"}";
            string typeName = fullName[..dot], method = fullName[(dot + 1)..];
            Type? t = AllTypes().FirstOrDefault(x => x.FullName == typeName) ?? AllTypes().FirstOrDefault(x => x.Name == typeName);
            MethodInfo? m = t?.GetMethod(method, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic, Type.EmptyTypes);
            if (m == null) return Error($"static method '{fullName}' not found");
            try { m.Invoke(null, null); }
            catch (Exception ex)
            {
                Exception inner = ex is TargetInvocationException { InnerException: { } i } ? i : ex;
                Debug.LogException(inner);
                return Error($"{inner.GetType().Name}: {inner.Message}");
            }
            finally { ScriptHost.SyncEditModeInstances(); }
            return "{\"ok\":true}";
        }

        static string Error(string message) => "{\"ok\":false,\"error\":" + JsonSerializer.Serialize(message) + "}";
    }
}
