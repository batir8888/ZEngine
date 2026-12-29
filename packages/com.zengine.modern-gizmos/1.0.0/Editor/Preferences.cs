using System;
using System.IO;
using System.Text.Json;
using ZEngine;
using ZEngineEditor;
using ZEngineEditor.EditorTools;

namespace ZEnginePackages.ModernGizmos;

internal sealed class Preferences
{
    public float Size = 100;
    public float Width = 2.5f;
    public Color X = new(1f, 0.30f, 0.38f);
    public Color Y = new(0.52f, 0.91f, 0.30f);
    public Color Z = new(0.25f, 0.63f, 1f);
    public Color Highlight = new(1f, 0.81f, 0.28f);
    public bool Local;
    public bool Ticks = true;
    public bool Readouts = true;
    public bool Guides = true;
    public float MoveStep = 0.5f;
    public float AngleStep = 15;
    public float ScaleStep = 0.1f;

    internal Color Axis(int index) => index switch { 0 => X, 1 => Y, 2 => Z, _ => Color.white };

    // The package owns this file. Keep personal preferences out of game saves and version control.
    static string FileName => Path.GetFullPath(Path.Combine(Application.dataPath, "..", "Library", "ModernGizmos.json"));
    static readonly JsonSerializerOptions Options = new() { IncludeFields = true, IgnoreReadOnlyProperties = true };
    internal static Preferences Current { get; private set; } = Load();

    internal void Clamp()
    {
        Size = Math.Clamp(Size, 65, 160);
        Width = Math.Clamp(Width, 1, 5);
        MoveStep = Math.Clamp(MoveStep, 0.001f, 1000);
        AngleStep = Math.Clamp(AngleStep, 1, 180);
        ScaleStep = Math.Clamp(ScaleStep, 0.01f, 1);
    }

    static Preferences Load()
    {
        try
        {
            if (File.Exists(FileName))
            {
                var prefs = JsonSerializer.Deserialize<Preferences>(File.ReadAllText(FileName), Options) ?? new();
                prefs.Clamp();
                return prefs;
            }
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or JsonException)
        {
            Debug.LogWarning("Modern Gizmos could not load preferences. " + e.Message);
        }
        return new();
    }

    static void Save()
    {
        Current.Clamp();
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(FileName));
            File.WriteAllText(FileName, JsonSerializer.Serialize(Current, Options));
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or ArgumentException)
        {
            Debug.LogWarning("Modern Gizmos could not save preferences. " + e.Message);
        }
    }

    [SettingsProvider]
    static SettingsProvider Page() => new("Preferences/Modern Gizmos", SettingsScope.User)
    {
        guiHandler = _ => DrawSettings()
    };

    static void DrawSettings()
    {
        var p = Current;
        EditorGUI.BeginChangeCheck();
        EditorGUILayout.BoldLabel("Transform handles");
        p.Size = EditorGUILayout.Slider("Size (px)", p.Size, 65, 160);
        p.Width = EditorGUILayout.Slider("Stroke (px)", p.Width, 1, 5);
        p.X = EditorGUILayout.ColorField("X axis", p.X);
        p.Y = EditorGUILayout.ColorField("Y axis", p.Y);
        p.Z = EditorGUILayout.ColorField("Z axis", p.Z);
        p.Highlight = EditorGUILayout.ColorField("Highlight", p.Highlight);
        p.Local = EditorGUILayout.Toggle("Local move and rotation", p.Local);
        p.Ticks = EditorGUILayout.Toggle("Angle ticks", p.Ticks);
        p.Readouts = EditorGUILayout.Toggle("Drag values", p.Readouts);
        p.Guides = EditorGUILayout.Toggle("Component guides", p.Guides);
        EditorGUILayout.Space();
        EditorGUILayout.BoldLabel("Snap while holding Ctrl");
        p.MoveStep = EditorGUILayout.FloatField("Move (units)", p.MoveStep);
        p.AngleStep = EditorGUILayout.FloatField("Rotate (degrees)", p.AngleStep);
        p.ScaleStep = EditorGUILayout.FloatField("Scale (factor)", p.ScaleStep);
        bool changed = EditorGUI.EndChangeCheck();
        if (GUILayout.Button("Restore defaults"))
        {
            Current = new();
            changed = true;
        }
        if (changed) Save();
    }

    [MenuItem("Tools/Modern Gizmos/Move"), Shortcut("Modern Gizmos/Move", "Shift+W")]
    static void Move() => ToolManager.SetActiveTool<MoveTool>();

    [MenuItem("Tools/Modern Gizmos/Rotate"), Shortcut("Modern Gizmos/Rotate", "Shift+E")]
    static void Rotate() => ToolManager.SetActiveTool<RotateTool>();

    [MenuItem("Tools/Modern Gizmos/Scale"), Shortcut("Modern Gizmos/Scale", "Shift+R")]
    static void Scale() => ToolManager.SetActiveTool<ScaleTool>();

    [MenuItem("Tools/Modern Gizmos/Toggle Local Axes")]
    static void ToggleLocal()
    {
        Current.Local = !Current.Local;
        Save();
    }

    [MenuItem("Tools/Modern Gizmos/Toggle Component Guides")]
    static void ToggleGuides()
    {
        Current.Guides = !Current.Guides;
        Save();
    }
}
