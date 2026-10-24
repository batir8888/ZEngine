# Расширение редактора

API редактора живёт в пространстве имён `ZEngineEditor` (и вложенных `AssetImporters`, `EditorTools`, `Overlays`).
Код, использующий `ZEngineEditor`, кладите в папку **`Editor`** (любого уровня, сборка `Assembly-CSharp-Editor`) или в
сборку `.asmdef` с `"includePlatforms": ["Editor"]` — в игру он не попадёт.

| Задача | Тип |
|---|---|
| Пункт меню, контекстное меню, горячая клавиша | [[Editor-MenuItem\|MenuItem]], [[Editor-ShortcutAttribute\|Shortcut]] |
| Своё окно | [[Editor-EditorWindow\|EditorWindow]] |
| Свой Inspector компонента | [[Editor-Editor\|Editor]] + [[Editor-CustomEditor\|CustomEditor]] |
| Своё поле для атрибута/типа | [[Editor-PropertyDrawer\|PropertyDrawer]] + [[Editor-CustomPropertyDrawer\|CustomPropertyDrawer]] |
| Чтение/запись полей с undo | [[Editor-SerializedObject\|SerializedObject]], [[Editor-SerializedProperty\|SerializedProperty]] |
| Рисование в Scene | [[Gizmos]], [[Editor-Handles\|Handles]], [[Editor-DrawGizmo\|DrawGizmo]] |
| Инструмент сцены | [[Editor-EditorTool\|EditorTool]], [[Editor-ToolManager\|ToolManager]] |
| Оверлей Scene | [[Editor-Overlay\|Overlay]], [[Editor-IMGUIOverlay\|IMGUIOverlay]] |
| Импорт файлов | [[Editor-ScriptedImporter\|ScriptedImporter]], [[Editor-AssetPostprocessor\|AssetPostprocessor]] |
| Настройки | [[Editor-SettingsProvider\|SettingsProvider]] |
| Фоновые задачи | [[Editor-Progress\|Progress]] |

## Меню и команды

```csharp
using ZEngine;
using ZEngineEditor;

static class Tools
{
    // % Ctrl, # Shift, & Alt, _ без модификатора: "%#t" = Ctrl+Shift+T.
    // Приоритет: разница > 10 рисует разделитель.
    [MenuItem("Tools/Create Pillar %#t", false, 10)]
    static void Pillar()
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cylinder);
        Undo.RegisterCreatedObjectUndo(go, "Create Pillar");
        Selection.activeGameObject = go;
    }

    [MenuItem("Tools/Clear Selection", true)]                 // функция проверки доступности
    static bool CanClear() => Selection.activeGameObject != null;

    [MenuItem("Tools/Clear Selection")]
    static void Clear() => Selection.activeGameObject = null;

    [MenuItem("CONTEXT/Light/Make Warm")]                     // меню «...» компонента
    static void Warm(MenuCommand cmd) => Debug.Log(cmd.context);

    // zengine-editor --project P --execute-method Tools.Ci
    public static void Ci() { EditorApplication.Exit(0); }
}
```

Пункты `File/`, `Edit/`, `Assets/`, `GameObject/`, `Window/` добавляются в существующие меню (`Assets/` и
`GameObject/` — также в контекстные меню Project и Hierarchy), прочие корни — новые меню.

## Окна

```csharp
using ZEngine;
using ZEngineEditor;

public class StatsWindow : EditorWindow
{
    public float scale = 1;                 // сериализуемые поля переживают перезагрузку кода и перезапуск

    [MenuItem("Window/Stats")]
    static void Open() => GetWindow<StatsWindow>("Stats");

    void OnGUI()
    {
        EditorGUILayout.LabelField("Objects", Object.FindObjectsByType<Transform>().Length.ToString());
        scale = EditorGUILayout.Slider("Scale", scale, 0.1f, 4);
        using (new EditorGUILayout.HorizontalScope())
            if (GUILayout.Button("Ping")) Debug.Log("ping");
    }
}
```

Сообщения окна: `OnEnable`, `OnDisable`, `OnGUI`, `Update`, `OnFocus`, `OnLostFocus`, `OnSelectionChange`,
`OnHierarchyChange`, `OnProjectChange`, `OnInspectorUpdate`, `OnDestroy`.

Вызовы `GUILayout` / `EditorGUILayout` в `OnGUI`, `OnInspectorGUI`, `Handles.BeginGUI`, оверлеях и страницах
настроек редактор показывает элементами UI Toolkit: изменения пользователя возвращаются скрипту как результат
соответствующего вызова — код в стиле IMGUI менять не нужно.

### Окно на UI Toolkit

`CreateGUI()` вызывается один раз перед первым `OnGUI`; элементы добавляются в `rootVisualElement`.

```csharp
using ZEngine;
using ZEngineEditor;
using ZEngine.UIElements;

public class ToolkitWindow : EditorWindow
{
    int clicks;

    [MenuItem("Tools/Toolkit Window")]
    static void Open() => GetWindow<ToolkitWindow>("Toolkit");

    public void CreateGUI()
    {
        var count = new Label("Clicks: 0");
        rootVisualElement.Add(count);
        rootVisualElement.Add(new Button(() => count.text = "Clicks: " + ++clicks) { text = "Click me" });
        var toggle = new Toggle("Enabled") { value = true };
        toggle.RegisterValueChangedCallback(e => Debug.Log(e.newValue));
        rootVisualElement.Add(toggle);
    }
}
```

## Инспекторы, `SerializedObject`, рисовальщики

```csharp
using ZEngine;
using ZEngineEditor;

public class Turret : MonoBehaviour { public float range = 10; }

[CustomEditor(typeof(Turret)), CanEditMultipleObjects]
public class TurretEditor : Editor
{
    SerializedProperty range = null!;
    void OnEnable() => range = serializedObject.FindProperty("range");

    public override void OnInspectorGUI()
    {
        serializedObject.Update();
        DrawDefaultInspector();
        if (GUILayout.Button("Long range")) range.floatValue = 60;
        serializedObject.ApplyModifiedProperties();        // undo, все выделенные объекты, префабы
    }

    void OnSceneGUI()                                      // Handles в окне Scene для выделенного объекта
    {
        var t = (Turret)target;
        t.range = Handles.RadiusHandle(quaternion.identity, t.transform.position, t.range);
        Handles.Label(t.transform.position, "range " + t.range);
    }
}

public class ReadOnlyAttribute : PropertyAttribute { }

[CustomPropertyDrawer(typeof(ReadOnlyAttribute))]
public class ReadOnlyDrawer : PropertyDrawer
{
    public override void OnGUI(Rect position, SerializedProperty property, GUIContent label)
    {
        using (new EditorGUI.DisabledScope(true))
            EditorGUI.TextField(position, label.text, property.stringValue);
    }
}
```

`SerializedProperty`: `propertyPath` (`items.Array.data[2].name`), `Next`/`NextVisible`, `FindPropertyRelative`,
значения `intValue`, `floatValue`, `boolValue`, `stringValue`, `vector2/3/4Value`, `colorValue`, `enumValueIndex`,
`objectReferenceValue`; массивы — `arraySize`, `GetArrayElementAtIndex`, `InsertArrayElementAtIndex`,
`DeleteArrayElementAtIndex`, `MoveArrayElement`.

Редакторы получают `target` — работающий экземпляр в Play и экземпляр с сохранёнными значениями в Edit mode;
изменения полей возвращаются в сцену.

## Гизмо и Handles

```csharp
using ZEngine;
using ZEngineEditor;

public class Beacon : MonoBehaviour
{
    public float radius = 2;

    void OnDrawGizmos()
    {
        Gizmos.color = Color.red;
        Gizmos.DrawWireSphere(transform.position, radius);
    }

    void OnDrawGizmosSelected()
    {
        Gizmos.matrix = float4x4.TRS(transform.position, transform.rotation, new float3(1f));
        Gizmos.DrawFrustum(float3.zero, 60, 5, 0.3f, 1.7f);
    }
}

static class BeaconGizmos
{
    [DrawGizmo(GizmoType.Selected | GizmoType.NonSelected)]
    static void Draw(Beacon b, GizmoType type) => Gizmos.DrawRay(b.transform.position, math.up());
}
```

| Тип | Что есть |
|---|---|
| [[Gizmos]] | `DrawLine`, `DrawRay`, `DrawWireCube`/`DrawCube`, `DrawWireSphere`/`DrawSphere`, `DrawWireDisc`, `DrawFrustum`, `DrawLineList`, `DrawLineStrip`, `DrawIcon`; `color`, `matrix` |
| [[Editor-Handles\|Handles]] | Линии, диски, дуги, кубы, подписи; манипуляторы `PositionHandle`, `RotationHandle`, `RadiusHandle`, `Slider`, `FreeMoveHandle`, `Button`; `BeginGUI`/`EndGUI` — панель с `GUILayout` поверх сцены |

Видимость гизмо по категориям и классам настраивается меню ▾ рядом с переключателем Gizmos в окне Scene.

## Инструменты сцены

```csharp
using ZEngine;
using ZEngineEditor;
using ZEngineEditor.EditorTools;

public class Turret2 : MonoBehaviour { }

[EditorTool("Spin", typeof(Turret2))]          // кнопка в панели, когда у выделения есть Turret2
class SpinTool : EditorTool
{
    public override void OnToolGUI(EditorWindow window)
    {
        foreach (var t in targets)
        {
            var tr = ((Component)t).transform;
            quaternion r = Handles.RotationHandle(tr.rotation, tr.position);
            if (math.dot(r, tr.rotation) <= 1f - 1e-6f) { Undo.RecordObject(tr, "Spin"); tr.rotation = r; }
        }
    }
}
```

Переключение из кода: `ToolManager.SetActiveTool<SpinTool>()`, события — `ToolManager.activeToolChanged`.

## Импорт ассетов

`ScriptedImporter` превращает файл своего формата в меши, текстуры, материалы и текст; объекты доступны как
`<guid>#<идентификатор>`.

```csharp
using System.IO;
using ZEngine;
using ZEngineEditor.AssetImporters;

[ScriptedImporter(1, "cubedesc")]               // версия: при изменении всё переимпортируется
public class CubeDescImporter : ScriptedImporter
{
    public override void OnImportAsset(AssetImportContext ctx)
    {
        float size = float.Parse(File.ReadAllText(ctx.fullPath));
        var mesh = new Mesh();
        var tex = new Texture2D(2, 2);
        tex.SetPixel(0, 0, Color.red);
        ctx.AddObjectToAsset("mesh", mesh);
        ctx.AddObjectToAsset("tex", tex);
        ctx.AddObjectToAsset("mat", new Material { color = Color.white, mainTexture = tex });
        ctx.SetMainObject(mesh);
        ctx.DependsOnSourceAsset("Assets/Data/palette.txt");   // переимпорт при изменении этого файла
    }
}

public class NormalMapNaming : AssetPostprocessor
{
    void OnPreprocessTexture()                   // новый или переимпортируемый ассет, до загрузки
    {
        if (assetPath.Contains("_nrm"))
            ((TextureImporter)assetImporter).textureType = TextureImporterType.NormalMap;
    }
}
```

Настройки импорта из кода: `AssetImporter.GetAtPath(path)` → `TextureImporter`, `ModelImporter`
(`globalScale`, `importNormals`, `addCollider`, `animationType`, `materialImportMode`), `AudioImporter`; затем
`SaveAndReimport()`.

## Фоновые задачи

```csharp
using System.Threading.Tasks;
using ZEngineEditor;

static class Importer
{
    static bool cancel;

    public static void Run()
    {
        int id = Progress.Start("Importing data");
        Progress.RegisterCancelCallback(id, () => { cancel = true; return true; });
        Task.Run(async () =>
        {
            for (int i = 0; i <= 100 && !cancel; i++) { Progress.Report(id, i, 100); await Task.Delay(40); }
            Progress.Finish(id);
        });
    }
}
```

Задачи видны в строке состояния и в **Window → Background Tasks** (с отменой).

## Прочее

* [[Editor-Selection|Selection]]: `activeGameObject`, `gameObjects`, `objects`, `activeAssetPath`, событие `selectionChanged`.
* [[Editor-Undo|Undo]]: `RecordObject`, `RegisterCreatedObjectUndo`, `DestroyObjectImmediate`, `PerformUndo/Redo`.
* [[Editor-EditorApplication|EditorApplication]]: `update`, `delayCall`, `hierarchyChanged`, `projectChanged`,
  `playModeStateChanged`, `isPlaying`, `isPaused`, `ExecuteMenuItem`, `Exit`.
* [[Editor-EditorUtility|EditorUtility]]: `DisplayDialog` (в пакетном режиме отвечает «OK»), `DisplayProgressBar`, `SetDirty`.
* [[Editor-AssetDatabase|AssetDatabase]]: `Refresh`, `FindAssets("t:Scene name")`, `GUIDToAssetPath`, `AssetPathToGUID`,
  `CreateFolder`, `IsValidFolder`, `GetAllAssetPaths`.

## Особенности реализации

Редакторное API повторяет привычные имена, но в ряде мест упрощено:

* **Подписки сбрасываются при перезагрузке кода.** События `EditorApplication.update`, `Selection.selectionChanged`,
  `SceneView.duringSceneGui` и подобные нужно подключать заново — например, в методе с `[OnCodeInitializing]`.
* **Undo работает снимками всей сцены:** `Undo.RecordObject(obj, name)` сохраняет сцену целиком, аргумент объекта не
  используется.
* **Пользовательские инспекторы и рисовальщики** работают для скриптовых компонентов (`MonoBehaviour`), а не для
  встроенных.
* **`EditorGUI.*` с `Rect`** игнорирует прямоугольник и рисует строку в автораскладке; для типичного кода
  `PropertyDrawer` это не мешает.
* **`EditorGUILayout.ObjectField`** выбирает только объекты сцены.
* **`EditorGUI.ChangeCheckScope.changed`** становится верным только после `Dispose` — внутри блока используйте
  `BeginChangeCheck` / `EndChangeCheck`.
* **`AssetImporter.GetAtPath`** возвращает `TextureImporter`, `ModelImporter` или `AudioImporter` (по расширению),
  для прочих файлов — `null`; `AssetPostprocessor` поддерживает `OnPreprocessAsset/Texture/Model/Audio` и статический
  `OnPostprocessAllAssets`.
* **`AssetImportContext.AddObjectToAsset`** принимает `Mesh`, `Texture2D`, `Material`, `TextAsset`.
* **`AssetDatabase`:** `CreateAsset` и `LoadAssetAtPath` — только для `ScriptableObject`; удаления ассетов нет.
