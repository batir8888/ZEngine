@@ ZEngineEditor.AssetDatabase
# static class AssetDatabase
summary: Статический доступ к базе ассетов проекта: обновление, поиск по фильтру, перевод между путём и GUID, создание папок.
remarks: Пути указываются относительно корня проекта с прямыми слэшами (`Assets/Textures/Hero.png`). В отличие от Unity, API не содержит загрузки (`LoadAssetAtPath`), создания и удаления ассетов; `ImportAsset` и `SaveAssets` сводятся к обновлению базы либо ничего не делают.
example: Поиск ассетов и создание папки
```csharp
using ZEngine;
using ZEngineEditor;

static class AssetTools
{
    [MenuItem("Tools/Log Scenes")]
    static void LogScenes()
    {
        // GUID всех сцен из папки Assets/Scenes (и вложенных)
        string[] guids = AssetDatabase.FindAssets("t:Scene", new[] { "Assets/Scenes" });
        foreach (string guid in guids)
            Debug.Log(AssetDatabase.GUIDToAssetPath(guid));

        if (!AssetDatabase.IsValidFolder("Assets/Generated"))
            AssetDatabase.CreateFolder("Assets", "Generated");
        AssetDatabase.Refresh();
    }
}
```
members:
# public static void Refresh()
Refresh: Пересканирует файлы проекта и обновляет базу ассетов с учётом новых, изменённых и удалённых файлов.
# public static void ImportAsset(string path)
ImportAsset: Обновляет базу ассетов. Реализован как `Refresh()`, параметр `path` не используется.
# public static void SaveAssets()
SaveAssets: Ничего не делает; оставлен для совместимости с кодом в стиле Unity.
# public static string AssetPathToGUID(string path)
AssetPathToGUID: Возвращает GUID ассета по пути относительно проекта или пустую строку, если ассета нет в базе.
# public static string GUIDToAssetPath(string guid)
GUIDToAssetPath: Возвращает путь ассета по GUID или пустую строку, если такого ассета нет.
# public static bool IsValidFolder(string path)
IsValidFolder: true, если `path` начинается с `Assets` и указывает на существующую папку.
# public static string CreateFolder(string parentFolder, string newFolderName)
CreateFolder: Создаёт папку `newFolderName` внутри `parentFolder` (по умолчанию `Assets`; при занятом имени подбирается свободное), обновляет базу и возвращает GUID новой папки или пустую строку при неудаче.
# public static string[] GetAllAssetPaths()
GetAllAssetPaths: Возвращает пути всех ассетов базы, кроме папок.
# public static string[] FindAssets(string filter, string[]? searchInFolders = null)
FindAssets: Ищет ассеты и возвращает их GUID. `filter` — слова через пробел (все должны входить в имя файла без расширения, без учёта регистра) и токены `t:Тип` (`Scene`, `Material`, `Script`, `Prefab`, `Texture2D` …); `searchInFolders` ограничивает поиск перечисленными папками и их вложенными папками.
CreateAsset: Сохраняет ассет (например, `ScriptableObject`) в файл по пути `path` и создаёт `.meta`.
LoadAssetAtPath: Загружает ассет указанного типа `T` по проектному пути `path`.

@@ ZEngineEditor.AssetImporters.AssetImportContext
# sealed class AssetImportContext
summary: Контекст одного импорта, который получает `ScriptedImporter.OnImportAsset`: даёт путь исходного файла и позволяет добавить к ассету вложенные объекты (меши, текстуры, материалы, текст).
remarks: Допустимые типы вложенных объектов — `Mesh`, `Texture2D`, `Material`, `TextAsset`. Вложенные объекты доступны по ссылке `<guid>#<идентификатор>`. Если импортёр вызвал `LogImportError` или выбросил исключение, импорт считается неудачным и артефакты не записываются.
members:
# public string assetPath { get; }
assetPath: Путь импортируемого ассета относительно корня проекта (`Assets/...`).
# public string guid { get; }
guid: GUID импортируемого ассета.
# public string fullPath { get; }
fullPath: Абсолютный путь к исходному файлу на диске.
# public void AddObjectToAsset(string identifier, Object obj)
# public void AddObjectToAsset(string identifier, Object obj, Texture2D? thumbnail)
AddObjectToAsset: Добавляет объект в ассет под именем `identifier`. Идентификатор не должен быть пустым, содержать `#` или символы, недопустимые в имени файла, а тип объекта — `Mesh`, `Texture2D`, `Material` или `TextAsset`; иначе выбрасывается `ArgumentException`. Повторный идентификатор заменяет прежний объект. Параметр `thumbnail` в перегрузке игнорируется.
# public void SetMainObject(Object obj)
SetMainObject: Назначает главный объект ассета; он должен быть добавлен через `AddObjectToAsset`. Если главный объект не назначен, главным считается первый добавленный.
# public void DependsOnSourceAsset(string path)
DependsOnSourceAsset: Регистрирует зависимость: ассет будет импортирован заново при изменении файла `path`.
# public void DependsOnArtifact(string path)
DependsOnArtifact: Работает так же, как `DependsOnSourceAsset`.
# public void LogImportError(string msg)
LogImportError: Пишет ошибку в Console с префиксом пути ассета и помечает импорт как неудачный.
# public void LogImportWarning(string msg)
LogImportWarning: Пишет предупреждение в Console с префиксом пути ассета; импорт не прерывается.

@@ ZEngineEditor.AssetImporters.AssetImporter
# abstract class AssetImporter
summary: Базовый класс настроек импорта ассета. Настройки хранятся в секции `importer` файла `.meta` ассета; экземпляр получают через `AssetImporter.GetAtPath`.
remarks: `GetAtPath` создаёт только встроенные импортёры по расширению файла: `TextureImporter` (`.png`, `.jpg`, `.jpeg`, `.bmp`, `.tga`, `.psd`, `.gif`, `.hdr`), `ModelImporter` (`.gltf`, `.glb`, `.fbx`), `AudioImporter` (`.wav`, `.mp3`, `.flac`, `.ogg`); для остальных возвращает `null`. Собственные наследники не поддерживаются — для своих форматов используйте `ScriptedImporter`.
example: Изменение настроек импорта текстуры
```csharp
using ZEngine;
using ZEngineEditor;
using ZEngineEditor.AssetImporters;

static class TextureTools
{
    [MenuItem("Assets/Make Pixel Art")]
    static void MakePixelArt()
    {
        string path = Selection.activeAssetPath;
        if (AssetImporter.GetAtPath(path) is TextureImporter importer)
        {
            importer.filterMode = FilterMode.Point;
            importer.mipmapEnabled = false;
            importer.SaveAndReimport();   // записывает .meta и переимпортирует ассет
        }
    }
}
```
members:
# protected AssetImporter()
.ctor: Защищённый конструктор: класс абстрактный, экземпляры создаёт `GetAtPath`.
# public string assetPath { get; }
assetPath: Путь ассета относительно корня проекта.
# public static AssetImporter? GetAtPath(string path)
GetAtPath: Возвращает импортёр ассета по пути с уже прочитанными из `.meta` настройками или `null`, если для расширения файла нет встроенного импортёра.
# public void SaveAndReimport()
SaveAndReimport: Записывает настройки в `.meta` ассета и ставит ассет на повторный импорт.
# protected T? Get<T>(string key, T? def)
Get: Читает настройку по ключу из `.meta`; возвращает `def`, если ключа нет или значение не приводится к `T`. Для использования в наследниках.
# protected void Set<T>(string key, T? value)
Set: Записывает настройку по ключу в набор настроек и помечает импортёр изменённым (на диск попадёт при `SaveAndReimport`).

@@ ZEngineEditor.AssetImporters.AssetPostprocessor
# class AssetPostprocessor
summary: Базовый класс для реакции на импорт ассетов: наследник получает вызовы до загрузки нового или переимпортируемого ассета и после пакета импортов.
remarks: Методы находятся по имени через рефлексию, поэтому не требуют `override`. Экземплярные без параметров, любой доступности: `OnPreprocessAsset` (любой ассет), `OnPreprocessTexture`, `OnPreprocessModel`, `OnPreprocessAudio` (в них меняют настройки `assetImporter`; изменённые настройки сохраняются и ассет переимпортируется). Статический `OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved, string[] movedFrom)` вызывается после пакета. Методов `OnPostprocess*` для отдельных типов нет.
example: Принудительная настройка текстур по имени
```csharp
using ZEngine;
using ZEngineEditor.AssetImporters;

public class TexturePostprocessor : AssetPostprocessor
{
    // Вызывается для нового или переимпортируемого ассета до его загрузки.
    void OnPreprocessTexture()
    {
        if (assetPath.Contains("_nrm") && assetImporter is TextureImporter importer)
        {
            importer.textureType = TextureImporterType.NormalMap;
            importer.sRGBTexture = false;
        }
    }

    static void OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved, string[] movedFrom)
    {
        foreach (string path in imported) Debug.Log("Импортирован: " + path);
    }
}
```
members:
# public AssetPostprocessor()
.ctor: Создаёт постпроцессор; экземпляры создаёт сам редактор для каждого пакета импорта.
# public string assetPath { get; }
assetPath: Путь обрабатываемого ассета относительно корня проекта; задаётся перед вызовом `OnPreprocess*`.
# public AssetImporter? assetImporter { get; }
assetImporter: Импортёр обрабатываемого ассета (`TextureImporter`, `ModelImporter`, `AudioImporter`) или `null`, если для файла нет встроенного импортёра.
# public virtual int GetPostprocessOrder()
GetPostprocessOrder: Порядок вызова постпроцессоров: меньшее значение вызывается раньше. По умолчанию 0.
# public void LogWarning(string message)
LogWarning: Пишет предупреждение в Console с префиксом пути ассета.
# public void LogError(string message)
LogError: Пишет ошибку в Console с префиксом пути ассета.

@@ ZEngineEditor.AssetImporters.AudioClipLoadType
# enum AudioClipLoadType
summary: Способ загрузки аудиоклипа в память (настройка `AudioImporter.loadType`).
members:
# DecompressOnLoad = 0
DecompressOnLoad: Клип полностью распаковывается при загрузке: быстрое воспроизведение, больше памяти. Значение по умолчанию.
# CompressedInMemory = 1
CompressedInMemory: Клип хранится в памяти сжатым и распаковывается при воспроизведении.
# Streaming = 2
Streaming: Клип читается с диска потоком во время воспроизведения (длинные клипы, музыка).

@@ ZEngineEditor.AssetImporters.AudioImporter
# sealed class AudioImporter : AssetImporter
summary: Настройки импорта звукового файла (`.wav`, `.mp3`, `.flac`, `.ogg`). Получают через `AssetImporter.GetAtPath`.
members:
# public AudioImporter()
.ctor: Создаёт пустой импортёр; для настройки ассета используйте `AssetImporter.GetAtPath`.
# public bool forceToMono { get; set; }
forceToMono: Преобразовывать клип в моно. По умолчанию false.
# public AudioClipLoadType loadType { get; set; }
loadType: Способ загрузки клипа в память. По умолчанию `DecompressOnLoad`.

@@ ZEngineEditor.AssetImporters.ModelImporter
# sealed class ModelImporter : AssetImporter
summary: Настройки импорта модели (`.gltf`, `.glb`, `.fbx`). Получают через `AssetImporter.GetAtPath`; после изменения вызывают `SaveAndReimport`.
members:
# public ModelImporter()
.ctor: Создаёт пустой импортёр; для настройки ассета используйте `AssetImporter.GetAtPath`.
# public float globalScale { get; set; }
globalScale: Масштаб, применяемый ко всей импортируемой модели. По умолчанию 1.
# public ModelImporterNormals importNormals { get; set; }
importNormals: Откуда брать нормали: `Import` — из файла, `Calculate` — вычислять. По умолчанию `Import`.
# public float normalSmoothingAngle { get; set; }
normalSmoothingAngle: Угол сглаживания нормалей в градусах, применяется при вычислении нормалей. По умолчанию 60.
# public bool weldVertices { get; set; }
weldVertices: Объединять совпадающие вершины мешей. По умолчанию false.
# public bool addCollider { get; set; }
addCollider: Создавать коллайдеры для мешей модели. По умолчанию false.
# public ModelImporterAnimationType animationType { get; set; }
animationType: Тип анимации модели: `None` — без анимации, `Generic` — общий риг. По умолчанию `Generic`.
# public bool importAnimation { get; set; }
importAnimation: Импортировать анимационные клипы из файла. По умолчанию true.
# public ModelImporterMaterialImportMode materialImportMode { get; set; }
materialImportMode: Как импортировать материалы: `None` — не создавать, `ImportViaMaterialDescription` — по описаниям материалов из файла. По умолчанию `ImportViaMaterialDescription`.

@@ ZEngineEditor.AssetImporters.ModelImporterAnimationType
# enum ModelImporterAnimationType
summary: Тип анимации импортируемой модели (`ModelImporter.animationType`).
members:
# None = 0
None: Анимация не импортируется.
# Generic = 1
Generic: Общий (Generic) тип анимации. Значение по умолчанию.

@@ ZEngineEditor.AssetImporters.ModelImporterMaterialImportMode
# enum ModelImporterMaterialImportMode
summary: Режим импорта материалов модели (`ModelImporter.materialImportMode`).
members:
# None = 0
None: Материалы не создаются.
# ImportViaMaterialDescription = 1
ImportViaMaterialDescription: Материалы создаются по описаниям из файла модели. Значение по умолчанию.

@@ ZEngineEditor.AssetImporters.ModelImporterNormals
# enum ModelImporterNormals
summary: Источник нормалей при импорте модели (`ModelImporter.importNormals`).
members:
# Import = 0
Import: Нормали берутся из файла модели. Значение по умолчанию.
# Calculate = 1
Calculate: Нормали вычисляются по геометрии с учётом `normalSmoothingAngle`.

@@ ZEngineEditor.AssetImporters.ScriptedImporter
# abstract class ScriptedImporter
summary: Базовый класс импортёра собственного формата файла: превращает исходный файл в меши, текстуры, материалы и текст.
remarks: Класс нужно пометить `[ScriptedImporter(версия, "расширение")]`. Результаты добавляются через `AssetImportContext.AddObjectToAsset`; к ним обращаются по `<guid>#<идентификатор>`. При изменении `version` все ассеты формата переимпортируются. Экземпляр создаётся на каждый импорт.
example: Импортёр текстового формата в меш
```csharp
using System.IO;
using ZEngine;
using ZEngineEditor.AssetImporters;

[ScriptedImporter(1, "tri")]                 // версия: при изменении всё переимпортируется
public class TriangleImporter : ScriptedImporter
{
    public override void OnImportAsset(AssetImportContext ctx)
    {
        // Файл содержит размер треугольника одним числом
        float size = float.Parse(File.ReadAllText(ctx.fullPath), System.Globalization.CultureInfo.InvariantCulture);
        var mesh = new Mesh
        {
            vertices = new[] { new float3(0, 0, 0), new float3(size, 0, 0), new float3(0, size, 0) },
            triangles = new[] { 0, 1, 2 },
            uv = new[] { new float2(0, 0), new float2(1, 0), new float2(0, 1) },
        };
        mesh.RecalculateNormals();
        ctx.AddObjectToAsset("mesh", mesh);
        ctx.SetMainObject(mesh);
    }
}
```
members:
# protected ScriptedImporter()
.ctor: Защищённый конструктор; экземпляр создаёт редактор.
# public string assetPath { get; }
assetPath: Путь импортируемого файла относительно корня проекта; задаётся редактором перед `OnImportAsset`.
# public abstract void OnImportAsset(AssetImportContext ctx)
OnImportAsset: Выполняет импорт: читает исходный файл и добавляет результаты в `ctx`. Исключение или `ctx.LogImportError` помечает импорт как неудачный.

@@ ZEngineEditor.AssetImporters.ScriptedImporterAttribute
# sealed class ScriptedImporterAttribute : Attribute
summary: Помечает класс-наследник `ScriptedImporter` и задаёт версию импортёра и расширения файлов, которые он обрабатывает.
members:
# public ScriptedImporterAttribute(int version, string ext)
# public ScriptedImporterAttribute(int version, string[] exts)
.ctor: Создаёт атрибут с версией `version` и одним расширением `ext` либо массивом `exts`. Расширение указывают с точкой или без, регистр не учитывается.
# public readonly int version
version: Версия импортёра; при её изменении ассеты формата импортируются заново.
# public readonly string[] fileExtensions
fileExtensions: Расширения файлов, за которые отвечает импортёр.
# public int importQueuePriority
importQueuePriority: Приоритет в очереди импорта. Значение хранится, но в текущей реализации порядок импорта не меняет.

@@ ZEngineEditor.AssetImporters.TextureImporter
# sealed class TextureImporter : AssetImporter
summary: Настройки импорта текстуры (`.png`, `.jpg`, `.jpeg`, `.bmp`, `.tga`, `.psd`, `.gif`, `.hdr`). Получают через `AssetImporter.GetAtPath`; после изменения вызывают `SaveAndReimport`.
members:
# public TextureImporter()
.ctor: Создаёт пустой импортёр; для настройки ассета используйте `AssetImporter.GetAtPath`.
# public TextureImporterType textureType { get; set; }
textureType: Назначение текстуры: обычная, карта нормалей или спрайт. По умолчанию `Default`.
# public bool sRGBTexture { get; set; }
sRGBTexture: true, если текстура хранит цвет в sRGB (иначе — линейные данные). По умолчанию true.
# public bool mipmapEnabled { get; set; }
mipmapEnabled: Генерировать мип-уровни. По умолчанию true.
# public TextureWrapMode wrapMode { get; set; }
wrapMode: Режим повторения текстуры. По умолчанию `Repeat`.
# public FilterMode filterMode { get; set; }
filterMode: Режим фильтрации текстуры. По умолчанию `Trilinear`.
# public int anisoLevel { get; set; }
anisoLevel: Уровень анизотропной фильтрации. По умолчанию 8.
# public int maxTextureSize { get; set; }
maxTextureSize: Максимальный размер текстуры в пикселях; большие текстуры уменьшаются. По умолчанию 8192.
# public float4 spriteBorder { get; set; }
spriteBorder: Рамка спрайта для 9-slice в пикселях исходного изображения: `x` — слева, `y` — снизу, `z` — справа, `w` — сверху (как `Sprite.border` в Unity). Её используют `Image` типов `Sliced` и `Tiled`. По умолчанию нулевая.
textureCompression: Уровень сжатия текстуры (`TextureImporterCompression`).

@@ ZEngineEditor.AssetImporters.TextureImporterType
# enum TextureImporterType
summary: Назначение импортируемой текстуры (`TextureImporter.textureType`).
members:
# Default = 0
Default: Обычная текстура. Значение по умолчанию.
# NormalMap = 1
NormalMap: Карта нормалей.
# Sprite = 2
Sprite: Спрайт для 2D.
SingleChannel: Одноканальная текстура (например, маска или карта высот).

@@ ZEngineEditor.CanEditMultipleObjects
# sealed class CanEditMultipleObjects : Attribute
summary: Атрибут класса `Editor`: разрешает пользовательскому редактору работать при выделении нескольких объектов одного типа.
remarks: Без атрибута при множественном выделении `[CustomEditor]` вызывается только для одного (показываемого) компонента, а не для всех выделенных. С атрибутом `serializedObject` содержит все цели, и `ApplyModifiedProperties` записывает значения во все.
members:
# public CanEditMultipleObjects()
.ctor: Создаёт атрибут.

@@ ZEngineEditor.CustomEditor
# sealed class CustomEditor : Attribute
summary: Атрибут класса-наследника `Editor`: связывает редактор с типом компонента-скрипта, для которого он рисует Inspector.
remarks: Работает для скриптовых компонентов (`MonoBehaviour`). При нескольких подходящих редакторах выбирается наиболее близкий по иерархии типов.
members:
# public CustomEditor(Type inspectedType)
# public CustomEditor(Type inspectedType, bool editorForChildClasses)
.ctor: Создаёт атрибут для типа `inspectedType`. При `editorForChildClasses` = true редактор применяется и к наследникам типа (по умолчанию false).
# public readonly Type inspectedType
inspectedType: Тип компонента, который рисует редактор.
# public readonly bool editorForChildClasses
editorForChildClasses: true, если редактор применяется и к классам-наследникам `inspectedType`.

@@ ZEngineEditor.CustomPropertyDrawer
# sealed class CustomPropertyDrawer : Attribute
summary: Атрибут класса-наследника `PropertyDrawer`: задаёт тип поля или тип `PropertyAttribute`, который он рисует.
remarks: Рисовальщик по атрибуту поля имеет приоритет над рисовальщиком по типу значения. Работает для сериализуемых полей скриптов, в том числе элементов списков и вложенных структур.
members:
# public CustomPropertyDrawer(Type type)
# public CustomPropertyDrawer(Type type, bool useForChildren)
.ctor: Создаёт атрибут для типа `type` (тип поля или наследник `PropertyAttribute`). При `useForChildren` = true рисовальщик применяется и к наследникам типа.
# public readonly Type type
type: Тип поля или атрибута, который рисует рисовальщик.
# public readonly bool useForChildren
useForChildren: true, если рисовальщик применяется и к классам-наследникам `type`.

@@ ZEngineEditor.DrawGizmo
# sealed class DrawGizmo : Attribute
summary: Атрибут статического метода `static void Draw(MyComponent c, GizmoType type)`: рисует гизмо компонента снаружи класса, через `Gizmos` и `Handles`.
remarks: Метод должен принимать два параметра: компонент (или базовый тип) и `GizmoType`. Тип компонента берётся из первого параметра, если не указан `drawnGizmoType`. Метод вызывается, когда флаги состояния объекта пересекаются с `drawOptions`.
example: Гизмо без изменения класса компонента
```csharp
using ZEngine;
using ZEngineEditor;

public class Beacon : MonoBehaviour
{
    public float radius = 2;
}

static class BeaconGizmos
{
    // Рисуется для выделенных и невыделенных маяков.
    [DrawGizmo(GizmoType.Selected | GizmoType.NonSelected)]
    static void Draw(Beacon b, GizmoType type)
    {
        Gizmos.color = (type & GizmoType.Selected) != 0 ? Color.yellow : Color.gray;
        Gizmos.DrawWireSphere(b.transform.position, b.radius);
    }
}
```
members:
# public DrawGizmo(GizmoType gizmo)
# public DrawGizmo(GizmoType gizmo, Type drawnGizmoType)
.ctor: Создаёт атрибут с условиями рисования `gizmo`; `drawnGizmoType` задаёт тип компонента, если он не совпадает с типом первого параметра метода.
# public readonly GizmoType drawOptions
drawOptions: Когда рисовать: комбинация флагов `GizmoType` (например, `Selected | NonSelected`).
# public readonly Type? drawnType
drawnType: Явно указанный тип компонента или `null` (тогда берётся тип первого параметра метода).

@@ ZEngineEditor.Editor
# class Editor
summary: Базовый класс пользовательского Inspector компонента-скрипта. Переопределите `OnInspectorGUI` и свяжите класс с типом через `[CustomEditor]`.
remarks: Сообщения `OnEnable` и `OnDisable` вызываются, когда объект появляется в Inspector или скрывается (в том числе при перезагрузке кода); `OnSceneGUI` — каждый кадр Scene view для выделенного объекта. Все они могут быть закрытыми. В режиме редактирования `target` — экземпляр с сохранёнными значениями полей, без вызова `Awake`/`Update`; изменения полей записываются в сцену.
example: Пользовательский Inspector с кнопкой
```csharp
using ZEngine;
using ZEngineEditor;

public class Turret : MonoBehaviour
{
    public float range = 10;
}

[CustomEditor(typeof(Turret)), CanEditMultipleObjects]
public class TurretEditor : Editor
{
    SerializedProperty range;

    void OnEnable() => range = serializedObject.FindProperty("range");

    public override void OnInspectorGUI()
    {
        serializedObject.Update();
        DrawDefaultInspector();
        if (GUILayout.Button("Дальний бой")) range.floatValue = 60;
        serializedObject.ApplyModifiedProperties();   // undo, все выделенные объекты, префабы
    }
}
```
members:
# public Editor()
.ctor: Создаёт редактор; экземпляры создаёт сам редактор приложения.
# public Object target { get; }
target: Первый из редактируемых объектов (компонент-скрипт). Приведите его к своему типу.
# public Object[] targets { get; }
targets: Все редактируемые объекты (больше одного при множественном выделении и `[CanEditMultipleObjects]`).
# public SerializedObject serializedObject { get; }
serializedObject: `SerializedObject` над `targets`, создаётся при первом обращении.
# public virtual void OnInspectorGUI()
OnInspectorGUI: Рисует Inspector. По умолчанию вызывает `DrawDefaultInspector`.
# public virtual bool RequiresConstantRepaint()
RequiresConstantRepaint: Нужна ли постоянная перерисовка. По умолчанию false; значение в текущей реализации не используется (Inspector перерисовывается каждый кадр).
# public virtual bool UseDefaultMargins()
UseDefaultMargins: Использовать ли стандартные отступы. По умолчанию true; значение в текущей реализации не используется.
# public void Repaint()
Repaint: Ничего не делает: Inspector перерисовывается каждый кадр.
# public bool DrawDefaultInspector()
DrawDefaultInspector: Рисует поля стандартным образом (все видимые свойства `serializedObject`, с `[Header]`, `[Range]` и пр.), применяет изменения и возвращает true, если значение было изменено.

@@ ZEngineEditor.EditorApplication
# static class EditorApplication
summary: Состояние и события редактора: режим Play, пауза, кадровые обратные вызовы, события иерархии и проекта, выполнение пунктов меню.
remarks: Подписчики `update`, `delayCall`, `hierarchyChanged`, `projectChanged` и `playModeStateChanged` сбрасываются при перезагрузке кода — подписывайтесь заново из `[OnCodeInitializing]`. Исключение в подписчике пишется в Console и не прерывает остальных. Заглушки: `isCompiling` и `isUpdating` всегда false; `Beep`, `QueuePlayerLoopUpdate`, `RepaintHierarchyWindow`, `RepaintProjectWindow` ничего не делают.
example: Обратные вызовы и режим Play
```csharp
using ZEngine;
using ZEngine.Scripting.LifecycleManagement;
using ZEngineEditor;

static class PlayWatcher
{
    [OnCodeInitializing]
    static void Init()
    {
        EditorApplication.playModeStateChanged += OnPlayMode;
        EditorApplication.delayCall += () => Debug.Log("Один раз на следующем кадре");
    }

    static void OnPlayMode(PlayModeStateChange state)
    {
        if (state == PlayModeStateChange.EnteredPlayMode)
            Debug.Log("Игра началась, прошло " + EditorApplication.timeSinceStartup + " с");
    }
}
```
members:
# public static EditorApplication.CallbackFunction? update
update: Делегат, вызываемый каждый кадр редактора (в режимах редактирования и Play). Подписка: `update += Method`.
# public static EditorApplication.CallbackFunction? delayCall
delayCall: Делегат, вызываемый один раз на следующем кадре редактора и затем очищаемый.
# public static bool isPlaying { get; set; }
isPlaying: true, если редактор в режиме Play. Запись входит в Play или выходит из него между кадрами, не внутри текущего вызова скрипта.
# public static bool isPaused { get; set; }
isPaused: true, если игра на паузе. Запись действует только в режиме Play.
# public static bool isPlayingOrWillChangePlaymode { get; }
isPlayingOrWillChangePlaymode: Совпадает с `isPlaying`.
# public static bool isCompiling { get; }
isCompiling: Всегда false (заглушка; компиляция идёт в фоне и показывается в Background Tasks).
# public static bool isUpdating { get; }
isUpdating: Всегда false (заглушка).
# public static double timeSinceStartup { get; }
timeSinceStartup: Время в секундах с запуска редактора.
# public static string applicationPath { get; }
applicationPath: Полный путь к исполняемому файлу редактора.
# public static event Action hierarchyChanged
hierarchyChanged: Событие: изменилась иерархия сцены.
# public static event Action projectChanged
projectChanged: Событие: изменились ассеты проекта.
# public static event Action<PlayModeStateChange> playModeStateChanged
playModeStateChanged: Событие: смена состояния режима Play (`ExitingEditMode`, `EnteredPlayMode`, `ExitingPlayMode`, `EnteredEditMode`).
# public static void EnterPlaymode()
EnterPlaymode: Входит в режим Play (то же, что `isPlaying = true`).
# public static void ExitPlaymode()
ExitPlaymode: Выходит из режима Play (то же, что `isPlaying = false`).
# public static void Step()
Step: Выполняет один кадр, если игра на паузе; иначе ничего не делает.
# public static bool ExecuteMenuItem(string menuItemPath)
ExecuteMenuItem: Вызывает пункт меню по пути (без горячей клавиши в конце, например `Tools/My Tool`); возвращает true, если пункт найден и его проверка (`validate`) разрешила вызов.
# public static void Exit(int returnValue)
Exit: Завершает редактор с кодом возврата `returnValue`; применяется в автоматизации (`--execute-method`).
# public static void Beep()
Beep: Заглушка: ничего не делает.
# public static void QueuePlayerLoopUpdate()
QueuePlayerLoopUpdate: Заглушка: ничего не делает.
# public static void RepaintHierarchyWindow()
RepaintHierarchyWindow: Заглушка: ничего не делает (окна перерисовываются каждый кадр).
# public static void RepaintProjectWindow()
RepaintProjectWindow: Заглушка: ничего не делает (окна перерисовываются каждый кадр).

@@ ZEngineEditor.EditorApplication.CallbackFunction
# NESTED delegate EditorApplication.CallbackFunction
summary: Делегат без параметров и возвращаемого значения для `EditorApplication.update` и `EditorApplication.delayCall`.
members:
BeginInvoke: Начинает асинхронный вызов делегата (стандартный член делегата).
EndInvoke: Завершает асинхронный вызов делегата (стандартный член делегата).
Invoke: Вызывает делегат.

@@ ZEngineEditor.EditorGUI
# static class EditorGUI
summary: Рисование элементов редактора с явным `Rect` и вспомогательные области: проверка изменений, отключение, отступ. Используется в `PropertyDrawer.OnGUI`.
remarks: Прямоугольник `position` игнорируется: редактор раскладывает виджеты сверху вниз, и каждый вызов рисует одну строку на следующем месте. Вне редактора вызовы ничего не рисуют и возвращают переданное значение. Для обычных окон удобнее `EditorGUILayout`.
example: Рисовальщик свойства, использующий EditorGUI
```csharp
using ZEngine;
using ZEngineEditor;

public class RangeLimitAttribute : PropertyAttribute { }

[CustomPropertyDrawer(typeof(RangeLimitAttribute))]
public class RangeLimitDrawer : PropertyDrawer
{
    public override void OnGUI(Rect position, SerializedProperty property, GUIContent label)
    {
        EditorGUI.BeginChangeCheck();
        float v = EditorGUI.Slider(position, label, property.floatValue, 0, 100);
        if (EditorGUI.EndChangeCheck()) property.floatValue = v;
    }
}
```
members:
# public static int indentLevel { get; set; }
indentLevel: Уровень отступа последующих виджетов; увеличивайте на 1 для вложенных элементов и возвращайте назад. Сбрасывается в 0 в начале и в конце каждого прохода GUI.
# public static void BeginChangeCheck()
BeginChangeCheck: Начинает отслеживание изменений значений виджетов. Пары `BeginChangeCheck`/`EndChangeCheck` могут быть вложенными.
# public static bool EndChangeCheck()
EndChangeCheck: Завершает отслеживание и возвращает true, если после `BeginChangeCheck` пользователь изменил значение виджета.
# public static void BeginDisabledGroup(bool disabled)
BeginDisabledGroup: Начинает группу, в которой виджеты показываются отключёнными, если `disabled` = true.
# public static void EndDisabledGroup()
EndDisabledGroup: Завершает группу, начатую `BeginDisabledGroup`.
# public static void ProgressBar(Rect position, float value, string text)
ProgressBar: Рисует индикатор прогресса с текстом `text`; `value` в диапазоне 0..1. `position` не используется.
# public static bool PropertyField(Rect position, SerializedProperty property, GUIContent? label = null, bool includeChildren = false)
# public static bool PropertyField(Rect position, SerializedProperty property, bool includeChildren)
PropertyField: Рисует поле для свойства `SerializedProperty` по типу значения (с учётом `[Range]`, `[Min]`, `[Header]` и рисовальщиков); при `includeChildren` = true раскрывает вложенные поля структур и элементы списков. Возвращает true для раскрытого (`isExpanded`) составного свойства.
# public static void LabelField(Rect position, string label)
# public static void LabelField(Rect position, string label, string label2)
# public static void LabelField(Rect position, GUIContent label)
LabelField: Рисует текстовую метку; перегрузка с `label2` показывает пару «название — значение».
# public static int IntField(Rect position, string label, int value)
# public static int IntField(Rect position, GUIContent label, int value)
IntField: Поле ввода целого числа; возвращает новое значение.
# public static float FloatField(Rect position, string label, float value)
# public static float FloatField(Rect position, GUIContent label, float value)
FloatField: Поле ввода числа с плавающей запятой; возвращает новое значение.
# public static float Slider(Rect position, string label, float value, float leftValue, float rightValue)
# public static float Slider(Rect position, GUIContent label, float value, float leftValue, float rightValue)
Slider: Ползунок значения от `leftValue` до `rightValue`; возвращает новое значение.
# public static int IntSlider(Rect position, string label, int value, int leftValue, int rightValue)
# public static int IntSlider(Rect position, GUIContent label, int value, int leftValue, int rightValue)
IntSlider: Ползунок целого значения от `leftValue` до `rightValue`; возвращает новое значение.
# public static string TextField(Rect position, string label, string text)
# public static string TextField(Rect position, GUIContent label, string text)
TextField: Однострочное текстовое поле; возвращает новый текст.
# public static bool Toggle(Rect position, string label, bool value)
# public static bool Toggle(Rect position, GUIContent label, bool value)
Toggle: Переключатель с подписью; возвращает новое значение.
# public static int Popup(Rect position, string label, int selectedIndex, string[] displayedOptions)
Popup: Выпадающий список из строк `displayedOptions`; возвращает индекс выбранного элемента.
# public static Color ColorField(Rect position, string label, Color value)
# public static Color ColorField(Rect position, GUIContent label, Color value)
ColorField: Поле выбора цвета; возвращает новый цвет.
# public static float2 Vector2Field(Rect position, string label, float2 value)
Vector2Field: Поле ввода `float2`; возвращает новое значение.
# public static float3 Vector3Field(Rect position, string label, float3 value)
Vector3Field: Поле ввода `float3`; возвращает новое значение.
# public static Object? ObjectField(Rect position, string label, Object? obj, Type objType, bool allowSceneObjects)
ObjectField: Поле ссылки на объект сцены (`GameObject` или компонент типа `objType`); возвращает выбранный объект или исходный, если выбор не менялся.
# public static void HelpBox(Rect position, string message, MessageType type)
HelpBox: Рисует блок подсказки с сообщением и значком по `type`.
# public static GUIContent BeginProperty(Rect totalPosition, GUIContent label, SerializedProperty property)
BeginProperty: Заглушка для совместимости: возвращает `label` без изменений.
# public static void EndProperty()
EndProperty: Заглушка для совместимости: ничего не делает.
# public static Rect PrefixLabel(Rect totalPosition, GUIContent label)
PrefixLabel: Рисует метку `label` и возвращает `totalPosition` без изменений; последующий виджет рисуйте с пустой подписью.
# public static float GetPropertyHeight(SerializedProperty property, GUIContent? label = null, bool includeChildren = true)
GetPropertyHeight: Возвращает высоту одной строки (`EditorGUIUtility.singleLineHeight`); не зависит от свойства.

@@ ZEngineEditor.EditorGUI.DisabledScope
# NESTED class EditorGUI.DisabledScope
summary: Область `using`, в которой виджеты отключены: в конструкторе вызывает `BeginDisabledGroup`, в `Dispose` — `EndDisabledGroup`.
members:
Dispose: Завершает область отключения (`EndDisabledGroup`).

@@ ZEngineEditor.EditorGUI.ChangeCheckScope
# NESTED class EditorGUI.ChangeCheckScope
summary: Область `using` для отслеживания изменений: в конструкторе вызывает `BeginChangeCheck`, в `Dispose` — `EndChangeCheck`.
remarks: Особенность текущей реализации: `changed` заполняется только при `Dispose`, поэтому внутри блока `using` оно всегда false, а после блока переменная из `using (...)` недоступна. Используйте `BeginChangeCheck`/`EndChangeCheck` или `GUI.changed`.
members:
changed: true, если значение виджета изменилось внутри области; устанавливается при `Dispose` (до этого false).
Dispose: Завершает отслеживание (`EndChangeCheck`) и сохраняет результат в `changed`.

@@ ZEngineEditor.EditorGUILayout
# static class EditorGUILayout
summary: Автоматическая раскладка элементов окон и Inspector сверху вниз: метки, поля значений, ползунки, списки, группы, прокрутка, поля свойств.
remarks: Вызовы выполняются в `EditorWindow.OnGUI`, `Editor.OnInspectorGUI`, `Handles.BeginGUI`, оверлеях и страницах настроек. Каждый кадр элементы сопоставляются с вызовами по порядку, а правки пользователя возвращаются как результат вызова. Параметры `options` — `GUILayout.Width(..)` и `GUILayout.ExpandWidth(..)` (учитывается ширина); у `BeginScrollView` — `GUILayout.Height(..)`. Вне редактора вызовы возвращают переданное значение.
example: Окно редактора с полями и группами
```csharp
using ZEngine;
using ZEngineEditor;

public class StatsWindow : EditorWindow
{
    public float scale = 1;                      // сериализуемые поля переживают перезагрузку кода
    string note = "";
    bool open = true;

    [MenuItem("Window/Stats")]
    static void Open() => GetWindow<StatsWindow>("Stats");

    void OnGUI()
    {
        EditorGUILayout.BoldLabel("Сцена");
        EditorGUILayout.LabelField("Объектов", Object.FindObjectsByType<Transform>().Length.ToString());
        scale = EditorGUILayout.Slider("Масштаб", scale, 0.1f, 4);
        note = EditorGUILayout.TextField("Заметка", note);

        open = EditorGUILayout.Foldout(open, "Выделение");
        if (open)
        {
            EditorGUI.indentLevel++;
            EditorGUILayout.LabelField("Количество", Selection.count.ToString());
            EditorGUI.indentLevel--;
        }

        using (new EditorGUILayout.HorizontalScope())
        {
            if (GUILayout.Button("Сбросить")) scale = 1;
            if (GUILayout.Button("Снять выделение")) Selection.activeGameObject = null;
        }
    }
}
```
members:
# public static void LabelField(string label, params GUILayoutOption[] options)
# public static void LabelField(string label, string label2, params GUILayoutOption[] options)
# public static void LabelField(GUIContent label, params GUILayoutOption[] options)
# public static void LabelField(string label, object? style)
LabelField: Рисует метку. Перегрузки: одна строка; пара `label`/`label2` (название и значение); `GUIContent`; строка со стилем (стиль игнорируется, метка рисуется жирной).
# public static void BoldLabel(string label)
BoldLabel: Рисует жирную подпись раздела.
# public static string TextField(string label, string text, params GUILayoutOption[] options)
# public static string TextField(string text, params GUILayoutOption[] options)
TextField: Однострочное текстовое поле; возвращает новый текст. Перегрузка без `label` рисует поле без подписи.
# public static string TextArea(string text, params GUILayoutOption[] options)
TextArea: Многострочное текстовое поле (4 строки); возвращает новый текст.
# public static string DelayedTextField(string label, string text, params GUILayoutOption[] options)
DelayedTextField: Текстовое поле; в текущей реализации работает как `TextField` (значение возвращается сразу при вводе, не после подтверждения).
# public static int IntField(string label, int value, params GUILayoutOption[] options)
IntField: Поле ввода целого числа; возвращает новое значение.
# public static float FloatField(string label, float value, params GUILayoutOption[] options)
FloatField: Поле ввода числа с плавающей запятой; возвращает новое значение.
# public static bool Toggle(string label, bool value, params GUILayoutOption[] options)
Toggle: Переключатель с подписью `label`; возвращает новое значение.
# public static bool ToggleLeft(string label, bool value, params GUILayoutOption[] options)
ToggleLeft: Переключатель, у которого флажок стоит слева от подписи; возвращает новое значение.
# public static float Slider(string label, float value, float leftValue, float rightValue, params GUILayoutOption[] options)
# public static float Slider(float value, float leftValue, float rightValue, params GUILayoutOption[] options)
Slider: Ползунок значения от `leftValue` до `rightValue`; перегрузка без `label` рисует без подписи. Возвращает новое значение.
# public static int IntSlider(string label, int value, int leftValue, int rightValue, params GUILayoutOption[] options)
IntSlider: Ползунок целого значения от `leftValue` до `rightValue`; возвращает новое значение.
# public static float2 Vector2Field(string label, float2 value, params GUILayoutOption[] options)
Vector2Field: Поле ввода `float2`; возвращает новое значение.
# public static float3 Vector3Field(string label, float3 value, params GUILayoutOption[] options)
Vector3Field: Поле ввода `float3`; возвращает новое значение.
# public static float4 Vector4Field(string label, float4 value, params GUILayoutOption[] options)
Vector4Field: Поле ввода `float4`; возвращает новое значение.
# public static Color ColorField(string label, Color value, params GUILayoutOption[] options)
ColorField: Поле выбора цвета; возвращает новый цвет.
# public static bool Foldout(bool foldout, string content, bool toggleOnLabelClick = true)
Foldout: Раскрывающийся заголовок; возвращает новое состояние (`true` — раскрыт). Параметр `toggleOnLabelClick` не используется.
# public static void HelpBox(string message, MessageType type = MessageType.Info)
HelpBox: Блок подсказки с сообщением и значком по `type` (по умолчанию `Info`).
# public static int Popup(string label, int selectedIndex, string[] displayedOptions, params GUILayoutOption[] options)
# public static int Popup(int selectedIndex, string[] displayedOptions, params GUILayoutOption[] options)
Popup: Выпадающий список из строк `displayedOptions`; возвращает индекс выбранного элемента. Перегрузка без `label` — без подписи.
# public static Enum EnumPopup(string label, Enum selected, params GUILayoutOption[] options)
# public static Enum EnumPopup(Enum selected, params GUILayoutOption[] options)
EnumPopup: Выпадающий список по значениям перечисления `selected`; возвращает выбранное значение (приведите к своему типу). Флаговые перечисления как набор флагов не поддерживаются.
# public static Object? ObjectField(string label, Object? obj, Type objType, bool allowSceneObjects, params GUILayoutOption[] options)
# public static Object? ObjectField(Object? obj, Type objType, bool allowSceneObjects, params GUILayoutOption[] options)
ObjectField: Поле ссылки на объект сцены (`GameObject` или компонент типа `objType`; допускается перетаскивание строки из Hierarchy); возвращает выбранный объект или исходный, если выбор не менялся. Ассеты проекта не выбираются, `allowSceneObjects` не используется.
# public static void Space(float width = 6f)
Space: Вертикальный отступ в пикселях (по умолчанию 6).
# public static void Separator()
Separator: Горизонтальный разделитель.
# public static void BeginHorizontal(params GUILayoutOption[] options)
BeginHorizontal: Начинает горизонтальную группу; завершите вызовом `EndHorizontal`.
# public static void EndHorizontal()
EndHorizontal: Завершает горизонтальную группу.
# public static void BeginVertical(params GUILayoutOption[] options)
BeginVertical: Начинает вертикальную группу; завершите вызовом `EndVertical`.
# public static void EndVertical()
EndVertical: Завершает вертикальную группу.
# public static float2 BeginScrollView(float2 scrollPosition, params GUILayoutOption[] options)
BeginScrollView: Начинает прокручиваемую область и возвращает её текущее смещение; завершите вызовом `EndScrollView`. Высоту ограничивает `GUILayout.Height(..)`.
# public static void EndScrollView()
EndScrollView: Завершает прокручиваемую область.
# public static bool PropertyField(SerializedProperty property, params GUILayoutOption[] options)
# public static bool PropertyField(SerializedProperty property, bool includeChildren, params GUILayoutOption[] options)
# public static bool PropertyField(SerializedProperty property, GUIContent? label, params GUILayoutOption[] options)
# public static bool PropertyField(SerializedProperty property, GUIContent? label, bool includeChildren, params GUILayoutOption[] options)
PropertyField: Рисует поле для `SerializedProperty` по типу значения (с учётом `[Range]`, `[Min]`, `[Header]`, `[Space]` и рисовальщиков). Параметры: `label` — своя подпись, `includeChildren` — раскрывать вложенные поля и элементы списков. Возвращает true для раскрытого составного свойства.

@@ ZEngineEditor.EditorGUILayout.HorizontalScope
# NESTED class EditorGUILayout.HorizontalScope
summary: Область `using`, внутри которой элементы раскладываются в строку: в конструкторе вызывает `BeginHorizontal`, в `Dispose` — `EndHorizontal`.
members:
Dispose: Завершает горизонтальную группу (`EndHorizontal`).

@@ ZEngineEditor.EditorGUILayout.VerticalScope
# NESTED class EditorGUILayout.VerticalScope
summary: Область `using`, внутри которой элементы раскладываются в столбец: в конструкторе вызывает `BeginVertical`, в `Dispose` — `EndVertical`.
members:
Dispose: Завершает вертикальную группу (`EndVertical`).

@@ ZEngineEditor.EditorGUILayout.ScrollViewScope
# NESTED class EditorGUILayout.ScrollViewScope
summary: Область `using` с прокруткой: в конструкторе вызывает `BeginScrollView`, в `Dispose` — `EndScrollView`.
members:
scrollPosition: Текущее смещение прокрутки; сохраните его в поле окна и передайте в конструктор на следующем кадре.
Dispose: Завершает прокручиваемую область (`EndScrollView`).

@@ ZEngineEditor.EditorGUIUtility
# static class EditorGUIUtility
summary: Размеры и параметры раскладки редактора, используемые при рисовании своих элементов.
remarks: Это справочные значения: `singleLineHeight`, `standardVerticalSpacing`, `currentViewWidth` — константы (18, 2 и 400); `labelWidth`, `fieldWidth` и `wideMode` хранятся в скрипте, но на раскладку редактора в текущей реализации не влияют.
members:
# public static float singleLineHeight { get; }
singleLineHeight: Высота одной строки поля в пикселях (18).
# public static float standardVerticalSpacing { get; }
standardVerticalSpacing: Вертикальный промежуток между строками в пикселях (2).
# public static float labelWidth { get; set; }
labelWidth: Ширина подписи поля. Значение хранится, но на раскладку не влияет. По умолчанию 150.
# public static float fieldWidth { get; set; }
fieldWidth: Ширина поля. Значение хранится, но на раскладку не влияет. По умолчанию 50.
# public static bool wideMode { get; set; }
wideMode: Широкий режим раскладки. Значение хранится, но на раскладку не влияет. По умолчанию true.
# public static float currentViewWidth { get; }
currentViewWidth: Ширина текущей панели в пикселях; постоянное значение 400.
# public static GUIContent TrTextContent(string text, string? tooltip = null)
TrTextContent: Создаёт `GUIContent` с текстом `text` и подсказкой `tooltip` (пустой, если не задана). Локализации нет.

@@ ZEngineEditor.EditorStyles
# static class EditorStyles
summary: Заглушка: пустой статический класс без членов, оставлен для совместимости. Стилей `boldLabel` и подобных нет — используйте `EditorGUILayout.BoldLabel`.
members:

@@ ZEngineEditor.EditorTools.EditorTool
# abstract class EditorTool
summary: Базовый класс пользовательского инструмента окна Scene: появляется в панели инструментов и рисует `Handles` в `OnToolGUI`, пока активен.
remarks: Класс нужно пометить `[EditorTool("Название", typeof(Компонент))]`. Без типа инструмент доступен всегда, с типом — когда у выделения есть такой компонент. Экземпляр создаётся один раз и живёт до перезагрузки кода. Активировать инструмент из кода можно через `ToolManager`.
example: Инструмент вращения выделенных объектов
```csharp
using ZEngine;
using ZEngineEditor;
using ZEngineEditor.EditorTools;

public class Turret : MonoBehaviour { }

[EditorTool("Spin", typeof(Turret))]          // кнопка в панели, когда у выделения есть Turret
class SpinTool : EditorTool
{
    public override void OnToolGUI(EditorWindow window)
    {
        foreach (Object o in targets)
        {
            Transform tr = ((Component)o).transform;
            EditorGUI.BeginChangeCheck();
            quaternion r = Handles.RotationHandle(tr.rotation, tr.position);
            if (EditorGUI.EndChangeCheck())
            {
                Undo.RecordObject(tr, "Spin");
                tr.rotation = r;
            }
        }
    }
}
```
members:
# protected EditorTool()
.ctor: Защищённый конструктор; экземпляр создаёт редактор.
# public Object? target { get; }
target: Первый целевой объект инструмента или `null`. Для инструмента с типом компонента — компонент этого типа у первого выделенного объекта, без типа — выделенный `GameObject`.
# public IEnumerable<Object> targets { get; }
targets: Все целевые объекты инструмента (по выделенным объектам).
# public virtual GUIContent toolbarIcon { get; }
toolbarIcon: Содержимое кнопки в панели инструментов; по умолчанию текст — имя из `[EditorTool]` или имя класса. В текущей реализации панель использует имя из атрибута.
# public virtual bool IsAvailable()
IsAvailable: Доступен ли инструмент для текущего выделения. По умолчанию true; для инструмента с типом компонента он недоступен, если у выделения нет такого компонента.
# public virtual void OnActivated()
OnActivated: Вызывается при активации инструмента.
# public virtual void OnWillBeDeactivated()
OnWillBeDeactivated: Вызывается перед тем, как инструмент перестанет быть активным.
# public virtual void OnToolGUI(EditorWindow? window)
OnToolGUI: Вызывается каждый кадр Scene view, пока инструмент активен; здесь рисуют `Handles` и обрабатывают ввод. Параметр `window` в текущей реализации всегда `null` (Scene view не является `EditorWindow`).

@@ ZEngineEditor.EditorTools.EditorToolAttribute
# sealed class EditorToolAttribute : Attribute
summary: Атрибут класса-наследника `EditorTool`: регистрирует инструмент в панели Scene view и задаёт его название и необязательный тип целевого компонента.
members:
# public EditorToolAttribute(string displayName)
# public EditorToolAttribute(string displayName, Type? componentToolTarget)
.ctor: Создаёт атрибут с названием `displayName`; `componentToolTarget` — тип компонента, при наличии которого у выделения инструмент доступен (без него — доступен всегда).
# public readonly string displayName
displayName: Название инструмента в панели.
# public readonly Type? targetType
targetType: Тип компонента, для которого инструмент доступен, или `null`, если инструмент доступен всегда.

@@ ZEngineEditor.EditorTools.ToolManager
# static class ToolManager
summary: Управление активным пользовательским инструментом Scene view.
members:
# public static Type? activeToolType { get; }
activeToolType: Тип активного пользовательского инструмента или `null`, если активен стандартный инструмент (перемещение, поворот и т. д.).
# public static event Action activeToolChanged
activeToolChanged: Событие: активный инструмент сменился.
# public static void SetActiveTool<T>() where T : EditorTool
# public static void SetActiveTool(Type type)
SetActiveTool: Делает активным инструмент `EditorTool` указанного типа.
# public static void RestorePreviousTool()
RestorePreviousTool: Снимает пользовательский инструмент и возвращает стандартный.

@@ ZEngineEditor.EditorUtility
# static class EditorUtility
summary: Вспомогательные функции редактора: диалоги, индикатор прогресса, пометка изменений, открытие файлов и папок.
remarks: В пакетном и автоматическом режимах (`--execute-method` и т. п.) диалоги не показываются: `DisplayDialog` и `DisplayDialogComplex` отвечают «OK», `OpenFolderPanel` возвращает пустую строку. Заглушки: `IsPersistent` всегда false, `FocusProjectWindow` ничего не делает, `DisplayCancelableProgressBar` не позволяет отмену.
example: Диалог и индикатор прогресса
```csharp
using ZEngine;
using ZEngineEditor;

static class ExportTool
{
    [MenuItem("Tools/Export Report")]
    static void Export()
    {
        if (!EditorUtility.DisplayDialog("Экспорт", "Записать отчёт в папку проекта?", "Записать", "Отмена"))
            return;
        string[] paths = AssetDatabase.GetAllAssetPaths();
        for (int i = 0; i < paths.Length; i++)
        {
            EditorUtility.DisplayProgressBar("Экспорт", paths[i], (i + 1f) / paths.Length);
            // ... обработка ...
        }
        EditorUtility.ClearProgressBar();
    }
}
```
members:
# public static bool DisplayDialog(string title, string message, string ok, string cancel = "")
DisplayDialog: Показывает модальный диалог с заголовком, сообщением и кнопками; возвращает true, если нажата `ok`. Пустой `cancel` скрывает кнопку отмены. В пакетном режиме сразу возвращает true.
# public static int DisplayDialogComplex(string title, string message, string ok, string cancel, string alt)
DisplayDialogComplex: Диалог с тремя кнопками; возвращает 0 для `ok`, 1 для `cancel`, 2 для `alt`. В пакетном режиме возвращает 0.
# public static void DisplayProgressBar(string title, string info, float progress)
DisplayProgressBar: Показывает индикатор прогресса редактора с текстом «`title`: `info`»; `progress` в диапазоне 0..1 (значение ограничивается).
# public static bool DisplayCancelableProgressBar(string title, string info, float progress)
DisplayCancelableProgressBar: Показывает индикатор прогресса, как `DisplayProgressBar`; кнопки отмены нет, всегда возвращает false.
# public static void ClearProgressBar()
ClearProgressBar: Убирает индикатор прогресса, показанный `DisplayProgressBar`.
# public static void SetDirty(Object target)
SetDirty: Помечает сцену изменённой (в режиме редактирования), чтобы она предложила сохранение. Параметр `target` не используется.
# public static bool IsPersistent(Object target)
IsPersistent: Заглушка: всегда возвращает false.
# public static void RevealInFinder(string path)
RevealInFinder: Показывает файл или папку в проводнике ОС; `path` относительно проекта.
# public static void OpenWithDefaultApp(string fileName)
OpenWithDefaultApp: Открывает файл программой по умолчанию; `fileName` — абсолютный путь или относительно проекта.
# public static string OpenFolderPanel(string title, string folder, string defaultName)
OpenFolderPanel: Показывает диалог выбора папки и возвращает выбранный путь или пустую строку при отмене. Параметры `folder` и `defaultName` не используются.
# public static void FocusProjectWindow()
FocusProjectWindow: Заглушка: ничего не делает.
EntityIdToObject: Возвращает объект сцены по его идентификатору `EntityId` или `null`.

@@ ZEngineEditor.EditorWindow
# abstract class EditorWindow
summary: Базовый класс докируемого окна редактора. Переопределите `OnGUI` (или постройте окно на UI Toolkit в `CreateGUI`) и откройте окно через `GetWindow` из пункта меню.
remarks: Сообщения окна (могут быть закрытыми): `OnEnable`, `OnDisable`, `OnGUI`, `CreateGUI` (один раз перед первым `OnGUI`), `Update`, `OnFocus`, `OnLostFocus`, `OnSelectionChange`, `OnHierarchyChange`, `OnProjectChange`, `OnInspectorUpdate` (около 10 раз в секунду), `OnDestroy`. Сериализуемые поля окна сохраняются при перезагрузке кода и перезапуске редактора. Особенности текущей реализации: `maxSize` не применяется, `docked` всегда true, `mouseOverWindow` возвращает окно с фокусом, `Repaint` не нужен (окна перерисовываются каждый кадр), параметр `utility` у `GetWindow` не используется, `ShowUtility`/`ShowPopup`/`ShowAuxWindow` открывают обычное окно.
example: Окно на IMGUI
```csharp
using ZEngine;
using ZEngineEditor;

public class StatsWindow : EditorWindow
{
    public float scale = 1;                      // сериализуемые поля переживают перезагрузку кода

    [MenuItem("Window/Stats")]
    static void Open() => GetWindow<StatsWindow>("Stats");

    void OnSelectionChange() => Repaint();

    void OnGUI()
    {
        EditorGUILayout.LabelField("Выделено", Selection.count.ToString());
        scale = EditorGUILayout.Slider("Масштаб", scale, 0.1f, 4);
        if (GUILayout.Button("Закрыть")) Close();
    }
}
```
example: Окно на UI Toolkit
```csharp
using ZEngine;
using ZEngine.UIElements;
using ZEngineEditor;

public class ClickWindow : EditorWindow
{
    int clicks;

    [MenuItem("Window/Click Counter")]
    static void Open() => GetWindow<ClickWindow>("Clicks");

    // Вызывается один раз перед первым OnGUI.
    void CreateGUI()
    {
        var label = new Label("Нажатий: 0");
        rootVisualElement.Add(label);
        rootVisualElement.Add(new Button(() => label.text = "Нажатий: " + ++clicks) { text = "Нажать" });
    }
}
```
members:
# protected EditorWindow()
.ctor: Защищённый конструктор; окна создаёт `GetWindow` или `CreateWindow`.
# public float2 minSize
minSize: Минимальный размер окна в пикселях. По умолчанию (100, 100).
# public float2 maxSize
maxSize: Максимальный размер окна. Значение хранится, но редактор его не применяет. По умолчанию (4000, 4000).
# public bool wantsMouseMove
wantsMouseMove: Совместимость: нужны ли события движения мыши. Значение хранится и не используется.
# public bool autoRepaintOnSceneChange
autoRepaintOnSceneChange: Совместимость: перерисовывать при изменении сцены. Значение хранится и не используется.
# public GUIContent titleContent { get; set; }
titleContent: Заголовок окна во вкладке. Если не задан, берётся имя класса.
# public string title { get; set; }
title: Устарело: используйте `titleContent`. Текстовый заголовок окна.
# public Rect position { get; set; }
position: Положение и размер окна (обновляется каждый проход GUI); присвоение запрашивает перемещение окна.
# public bool hasFocus { get; }
hasFocus: true, если окно сейчас в фокусе.
# public bool docked { get; }
docked: Всегда true (заглушка).
# public static EditorWindow? focusedWindow { get; }
focusedWindow: Окно редактора, имеющее фокус, или `null`, если фокус не у скриптового окна.
# public static EditorWindow? mouseOverWindow { get; }
mouseOverWindow: Окно под курсором; в текущей реализации возвращает то же, что `focusedWindow`.
# public VisualElement rootVisualElement { get; }
rootVisualElement: Корневой элемент UI Toolkit окна; в него добавляют элементы в `CreateGUI`. Если у окна есть и `OnGUI`, его содержимое выводится над добавленными элементами.
# public static T GetWindow<T>() where T : EditorWindow
# public static T GetWindow<T>(string title) where T : EditorWindow
# public static T GetWindow<T>(string title, bool focus) where T : EditorWindow
# public static T GetWindow<T>(bool utility, string? title = null, bool focus = true) where T : EditorWindow
# public static EditorWindow GetWindow(Type t, bool utility = false, string? title = null, bool focus = true)
GetWindow: Возвращает единственное открытое окно типа `T` или открывает его, если оно не открыто, и по умолчанию выводит на передний план (`focus` = true). `title` задаёт заголовок. Перегрузка с `Type` возвращает `EditorWindow`. Параметр `utility` не используется.
# public static T CreateWindow<T>(string? title = null) where T : EditorWindow
CreateWindow: Всегда создаёт новое окно типа `T` (даже если такое уже открыто) и выводит его на передний план; `title` задаёт заголовок.
# public static T? GetWindowIfOpen<T>() where T : EditorWindow
GetWindowIfOpen: Возвращает открытое окно типа `T` или `null`, не создавая его.
# public static bool HasOpenInstances<T>() where T : EditorWindow
HasOpenInstances: true, если открыто хотя бы одно окно типа `T`.
# public void Show()
Show: Показывает окно, если оно ещё не показано.
# public void ShowUtility()
ShowUtility: Показывает окно как `Show` (отдельного служебного окна нет).
# public void ShowPopup()
ShowPopup: Показывает окно как `Show` (всплывающего окна нет).
# public void ShowAuxWindow()
ShowAuxWindow: Показывает окно как `Show` (вспомогательного окна нет).
# public void Focus()
Focus: Выводит окно на передний план и даёт ему фокус.
# public void Repaint()
Repaint: Ничего не делает: окна перерисовываются каждый кадр редактора.
# public void Close()
Close: Закрывает окно: вызывает `OnDisable` и `OnDestroy`.
# public void ShowNotification(GUIContent notification)
ShowNotification: Показывает текст уведомления `notification` в строке состояния редактора.
# public void RemoveNotification()
RemoveNotification: Заглушка: ничего не делает.

@@ ZEngineEditor.Event
# sealed class Event
summary: Входное событие текущего прохода Scene view: тип, положение мыши, кнопка и модификаторы. Доступно через `Event.current` в `OnSceneGUI`, `SceneView.duringSceneGui` и `EditorTool.OnToolGUI`.
remarks: Заполняется только проходом Scene GUI; в `EditorWindow.OnGUI` и Inspector `Event.current` содержит событие по умолчанию (`Repaint`). Клавиатурных данных (`keyCode`, `character`) нет.
members:
# public Event()
.ctor: Создаёт событие типа `Repaint` с нулевыми значениями. Обычно используется `Event.current`.
# public EventType type
type: Тип события.
# public float2 mousePosition
mousePosition: Положение курсора в пикселях от левого верхнего угла Scene view.
# public float2 delta
delta: Смещение курсора с предыдущего события в пикселях.
# public int button
button: Номер кнопки мыши (0 — левая, 1 — правая, 2 — средняя).
# public bool shift
shift: true, если зажат Shift.
# public bool control
control: true, если зажат Ctrl.
# public bool alt
alt: true, если зажат Alt.
# public int clickCount
clickCount: Количество последовательных щелчков. В текущей реализации редактор его не заполняет (всегда 0).
# public static Event current { get; }
current: Событие текущего прохода Scene view.
# public bool command { get; }
command: true, если зажата клавиша команды; на Windows совпадает с `control`.
# public void Use()
Use: Помечает событие использованным: `type` становится `Used`, редактор не обрабатывает его дальше (например, не меняет выделение щелчком).
# public EventType GetTypeForControl(int controlID)
GetTypeForControl: Возвращает тип события; идентификатор контрола не учитывается.

@@ ZEngineEditor.EventType
# enum EventType
summary: Тип события ввода или отрисовки (`Event.type`).
members:
# MouseDown = 0
MouseDown: Нажатие кнопки мыши.
# MouseUp = 1
MouseUp: Отпускание кнопки мыши.
# MouseMove = 2
MouseMove: Движение мыши без нажатых кнопок.
# MouseDrag = 3
MouseDrag: Движение мыши с нажатой кнопкой.
# KeyDown = 4
KeyDown: Нажатие клавиши.
# KeyUp = 5
KeyUp: Отпускание клавиши.
# ScrollWheel = 6
ScrollWheel: Прокрутка колеса мыши.
# Repaint = 7
Repaint: Проход отрисовки (событие по умолчанию).
# Layout = 8
Layout: Проход раскладки.
# Used = 12
Used: Событие уже использовано (`Event.Use`).

@@ ZEngineEditor.FocusType
# enum FocusType
summary: Тип фокуса контрола при запросе идентификатора через `GUIUtility.GetControlID`.
remarks: Значение передаётся для совместимости и в текущей реализации на поведение не влияет.
members:
# Native = 0
Native: Контрол получает фокус по системным правилам.
# Keyboard = 1
Keyboard: Контрол принимает ввод с клавиатуры.
# Passive = 2
Passive: Контрол не принимает фокус.

@@ ZEngineEditor.GizmoType
# enum GizmoType
summary: Флаги состояния объекта, при которых рисуется гизмо (`[DrawGizmo]`); в метод рисования передаётся комбинация состояний объекта.
members:
# Pickable = 1
Pickable: Гизмо можно выбирать щелчком. Для условия рисования не учитывается.
# NotInSelectionHierarchy = 2
NotInSelectionHierarchy: Объект не входит в выделенную иерархию.
# Selected = 4
Selected: Объект выделен.
# Active = 8
Active: Объект выделен и является активным (основным выделенным).
# InSelectionHierarchy = 16
InSelectionHierarchy: Объект выделен или является потомком выделенного.
# NonSelected = 32
NonSelected: Объект не выделен.

@@ ZEngineEditor.GUIDrawer
# abstract class GUIDrawer
summary: Абстрактная база рисовальщиков Inspector; от неё наследуется `PropertyDrawer`. Собственных членов не содержит.
members:
# protected GUIDrawer()
.ctor: Защищённый конструктор базового класса.

@@ ZEngineEditor.GUIUtility
# static class GUIUtility
summary: Низкоуровневые идентификаторы контролов для своих манипуляторов в Scene view.
members:
# public static int hotControl { get; set; }
hotControl: Идентификатор «горячего» контрола (того, что сейчас перетаскивают). Значение хранится в скрипте; встроенные манипуляторы его не используют.
# public static int keyboardControl { get; set; }
keyboardControl: Идентификатор контрола, имеющего клавиатурный фокус. Значение хранится в скрипте; встроенные манипуляторы его не используют.
# public static int GetControlID(FocusType focus)
# public static int GetControlID(int hint, FocusType focus)
GetControlID: Возвращает новый уникальный идентификатор контрола (счётчик с 1, сбрасывается в начале каждого прохода Scene view). `hint` и `focus` не учитываются.

@@ ZEngineEditor.Handles
# static class Handles
summary: Рисование в окне Scene из `OnSceneGUI`, `SceneView.duringSceneGui` и `EditorTool.OnToolGUI`: линии, диски, дуги, подписи и интерактивные манипуляторы (положение, поворот, радиус, ползунок).
remarks: Цвет `Handles.color` и матрица `Handles.matrix` сбрасываются (белый, единичная) в начале каждого прохода. Размеры (`radius`, `size`) масштабируются по матрице. Интерактивные манипуляторы возвращают новое значение при перетаскивании и исходное — в остальное время; при изменении выставляют `GUI.changed`, поэтому их удобно оборачивать в `EditorGUI.BeginChangeCheck`/`EndChangeCheck`. Шапки `*HandleCap` как `CapFunction` распознаются только стандартные; своя функция рисуется точкой. Заглушки: `lighting`, `lineThickness`.
example: Манипуляторы в окне Scene
```csharp
using ZEngine;
using ZEngine.Scripting.LifecycleManagement;
using ZEngineEditor;

static class SelectionHandles
{
    [OnCodeInitializing]
    static void Init() => SceneView.duringSceneGui += OnScene;

    static void OnScene(SceneView view)
    {
        Transform t = Selection.activeTransform;
        if (t == null) return;

        Handles.color = Color.cyan;
        Handles.DrawWireDisc(t.position, math.up(), 2f);
        Handles.Label(t.position + math.up() * 2.2f, t.name);

        EditorGUI.BeginChangeCheck();
        float3 p = Handles.PositionHandle(t.position, t.rotation);
        if (EditorGUI.EndChangeCheck())
        {
            Undo.RecordObject(t, "Move");
            t.position = p;
        }
    }
}
```
members:
# public static Color color
color: Цвет рисуемых линий, фигур, подписей и шапок. По умолчанию белый.
# public static float4x4 matrix
matrix: Матрица, применяемая ко всем координатам рисования и манипуляторов (локальное пространство -> мировое). По умолчанию единичная.
# public static bool lighting
lighting: Совместимость: значение хранится, но на отрисовку не влияет. По умолчанию true.
# public static float lineThickness
lineThickness: Совместимость: значение хранится, но на отрисовку не влияет (толщину задают параметры методов). По умолчанию 1.
# public static float4x4 inverseMatrix { get; }
inverseMatrix: Матрица, обратная `matrix`.
# public static Color xAxisColor { get; }
xAxisColor: Цвет оси X (красный).
# public static Color yAxisColor { get; }
yAxisColor: Цвет оси Y (зелёный).
# public static Color zAxisColor { get; }
zAxisColor: Цвет оси Z (синий).
# public static Color centerColor { get; }
centerColor: Цвет центрального манипулятора (светло-серый).
# public static Color selectedColor { get; }
selectedColor: Цвет выбранного манипулятора (жёлтый).
# public static void DrawLine(float3 p1, float3 p2)
# public static void DrawLine(float3 p1, float3 p2, float thickness)
DrawLine: Рисует отрезок от `p1` до `p2` цветом `color`. `thickness` — толщина в пикселях (0 — стандартная).
# public static void DrawLines(float3[] lineSegments)
DrawLines: Рисует набор отрезков по парам точек массива (0–1, 2–3 и т. д.); нечётная последняя точка игнорируется.
# public static void DrawPolyLine(params float3[] points)
DrawPolyLine: Рисует ломаную через точки `points` стандартной толщиной.
# public static void DrawAAPolyLine(params float3[] points)
# public static void DrawAAPolyLine(float width, params float3[] points)
DrawAAPolyLine: Рисует сглаженную ломаную через точки `points`; `width` — толщина в пикселях (без аргумента 2).
# public static void DrawDottedLine(float3 p1, float3 p2, float screenSpaceSize)
DrawDottedLine: Рисует пунктирный отрезок; `screenSpaceSize` — размер штриха в пикселях экрана.
# public static void DrawWireDisc(float3 center, float3 normal, float radius, float thickness = 0f)
DrawWireDisc: Рисует контур окружности с центром `center`, плоскостью с нормалью `normal` и радиусом `radius`; `thickness` — толщина (0 — стандартная).
# public static void DrawSolidDisc(float3 center, float3 normal, float radius)
DrawSolidDisc: Рисует закрашенный диск с центром `center`, нормалью `normal` и радиусом `radius`.
# public static void DrawWireArc(float3 center, float3 normal, float3 from, float angle, float radius, float thickness = 0f)
DrawWireArc: Рисует контур дуги: от направления `from` на угол `angle` (градусы) вокруг `normal`; `thickness` — толщина (0 — стандартная).
# public static void DrawSolidArc(float3 center, float3 normal, float3 from, float angle, float radius)
DrawSolidArc: Рисует закрашенный сектор: от направления `from` на угол `angle` (градусы) вокруг `normal`.
# public static void DrawWireCube(float3 center, float3 size)
DrawWireCube: Рисует контур параллелепипеда с центром `center` и размерами `size`, выровненного по осям `matrix`.
# public static void Label(float3 position, string text)
# public static void Label(float3 position, GUIContent content)
Label: Рисует текст в точке мира `position` цветом `color`. Перегрузка с `GUIContent` использует только `text`.
# public static void DotHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType)
DotHandleCap: Рисует шапку-точку в `position` при `eventType` = `Repaint`; для других событий ничего не делает. `rotation` и `controlID` не используются.
# public static void RectangleHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType)
RectangleHandleCap: Рисует шапку-прямоугольник в `position` при `eventType` = `Repaint`; для других событий ничего не делает.
# public static void CircleHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType)
CircleHandleCap: Рисует шапку-окружность в `position` при `eventType` = `Repaint`; для других событий ничего не делает.
# public static void SphereHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType)
SphereHandleCap: Рисует шапку-сферу в `position` при `eventType` = `Repaint`; для других событий ничего не делает.
# public static void CubeHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType)
CubeHandleCap: Рисует шапку-куб в `position` при `eventType` = `Repaint`; для других событий ничего не делает.
# public static void ArrowHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType)
ArrowHandleCap: Рисует стрелку длиной `size` из `position` вдоль `math.mul(rotation, math.forward())` при `eventType` = `Repaint`; для других событий ничего не делает.
# public static void ConeHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType)
ConeHandleCap: Рисует шапку-конус в `position` при `eventType` = `Repaint`; для других событий ничего не делает.
# public static float3 FreeMoveHandle(float3 position, float size, float3 snap, Handles.CapFunction capFunction)
# public static float3 FreeMoveHandle(float3 position, quaternion rotation, float size, float3 snap, Handles.CapFunction capFunction)
FreeMoveHandle: Рисует манипулятор свободного перемещения и возвращает новую позицию при перетаскивании или `position`, если не двигают. `size` — размер шапки, `capFunction` — стандартная шапка `Handles.*HandleCap`. `snap` и `rotation` не учитываются.
# public static float3 Slider(float3 position, float3 direction)
# public static float3 Slider(float3 position, float3 direction, float size, Handles.CapFunction capFunction, float snap)
Slider: Рисует манипулятор перемещения вдоль `direction` и возвращает новую позицию. Перегрузка без шапки использует стрелку размера `HandleUtility.GetHandleSize(position)`. `snap` — шаг привязки вдоль направления (0 — без привязки).
# public static float3 PositionHandle(float3 position, quaternion rotation)
PositionHandle: Рисует три оси перемещения в `position`, ориентированные по `rotation`; возвращает новую позицию.
# public static quaternion RotationHandle(quaternion rotation, float3 position)
RotationHandle: Рисует манипулятор вращения в `position` с ориентацией `rotation`; возвращает новый поворот.
# public static float RadiusHandle(quaternion rotation, float3 position, float radius)
RadiusHandle: Рисует манипулятор радиуса в `position`; возвращает новый радиус (не меньше 0) или `radius`, если его не меняют.
# public static bool Button(float3 position, quaternion direction, float size, float pickSize, Handles.CapFunction capFunction)
Button: Рисует кнопку-шапку и возвращает true в кадре, когда по ней щёлкнули. `size` — размер шапки, `pickSize` — размер зоны выбора; `direction` не используется.
# public static void BeginGUI()
BeginGUI: Начинает 2D-панель в левом верхнем углу окна Scene, в которой работают `GUILayout`/`EditorGUILayout`; завершите вызовом `EndGUI`.
# public static void EndGUI()
EndGUI: Завершает панель, начатую `BeginGUI`.

@@ ZEngineEditor.Handles.CapFunction
# NESTED delegate Handles.CapFunction
summary: Делегат рисования шапки манипулятора; методы `Handles.DotHandleCap`, `CubeHandleCap` и другие `*HandleCap` подходят как значения.
members:
BeginInvoke: Начинает асинхронный вызов делегата (стандартный член делегата).
EndInvoke: Завершает асинхронный вызов делегата (стандартный член делегата).
Invoke: Вызывает делегат.

@@ ZEngineEditor.Handles.DrawingScope
# NESTED class Handles.DrawingScope
summary: Область `using`, временно меняющая `Handles.color` и `Handles.matrix`; при `Dispose` восстанавливает прежние значения. Конструкторы принимают цвет, матрицу или оба значения.
example: Рисование в локальном пространстве объекта
```csharp
using ZEngine;
using ZEngineEditor;

public class Gate : MonoBehaviour
{
    public float3 size = new float3(2, 3, 0.2f);

    void OnDrawGizmosSelected()
    {
        float4x4 local = float4x4.TRS(transform.position, transform.rotation, new float3(1f));
        using (new Handles.DrawingScope(Color.green, local))
            Handles.DrawWireCube(float3.zero, size);   // внутри — локальные координаты
    }
}
```
members:
originalColor: Цвет `Handles.color`, действовавший до входа в область.
originalMatrix: Матрица `Handles.matrix`, действовавшая до входа в область.
Dispose: Восстанавливает прежние `Handles.color` и `Handles.matrix`.

@@ ZEngineEditor.HandleUtility
# static class HandleUtility
summary: Вспомогательные функции для манипуляторов Scene view: размер на экране и преобразование мировых точек в экранные.
members:
# public static float GetHandleSize(float3 position)
GetHandleSize: Возвращает мировой размер, при котором объект в точке `position` выглядит на экране постоянным (около 80 пикселей). Нужен для размера шапок.
# public static float2 WorldToGUIPoint(float3 world)
WorldToGUIPoint: Переводит мировую точку в пиксели окна Scene от левого верхнего угла (для `Event.mousePosition` и `Handles.BeginGUI`).
# public static void Repaint()
Repaint: Заглушка: ничего не делает (Scene view перерисовывается каждый кадр).
# public static void AddDefaultControl(int controlId)
AddDefaultControl: Заглушка: ничего не делает.

@@ ZEngineEditor.MenuCommand
# sealed class MenuCommand
summary: Параметр метода контекстного меню компонента (`[MenuItem("CONTEXT/...")]`): содержит компонент, для которого вызвано меню.
members:
# public MenuCommand(Object? inContext, int inUserData)
# public MenuCommand(Object? inContext)
.ctor: Создаёт команду с контекстным объектом `inContext` и пользовательскими данными `inUserData` (по умолчанию 0).
# public Object? context
context: Компонент, для которого вызвано контекстное меню, или `null`, если контекста нет.
# public int userData
userData: Произвольное число; редактор оставляет 0.

@@ ZEngineEditor.MenuItem
# sealed class MenuItem : Attribute
summary: Атрибут статического метода: добавляет пункт в главное меню, контекстное меню (`Assets/...`, `GameObject/...`) или меню компонента (`CONTEXT/Тип/Пункт`).
remarks: В конце пути можно задать горячую клавишу: `%` — Ctrl, `#` — Shift, `&` — Alt, `_` — без модификатора (`Tools/Frame All %#f`, `Tools/Step _F5`). Метод-проверка — статический метод с тем же путём и `isValidateFunction` = true, возвращающий `bool`: при false пункт отключён. Для `CONTEXT/...` метод принимает один `MenuCommand`. Приоритеты, различающиеся более чем на 10, разделяются чертой. Повторное определение одного пути игнорируется с предупреждением. Пункты `File/`, `Edit/`, `Assets/`, `GameObject/`, `Window/` добавляются в существующие меню, прочие корни создают новые.
example: Пункты меню с проверкой и горячей клавишей
```csharp
using ZEngine;
using ZEngineEditor;

static class Tools
{
    // Ctrl+Shift+T; приоритет 10
    [MenuItem("Tools/Create Pillar %#t", false, 10)]
    static void Pillar()
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cylinder);
        Undo.RegisterCreatedObjectUndo(go, "Create Pillar");
        Selection.activeGameObject = go;
    }

    [MenuItem("Tools/Clear Selection", true)]       // проверка: пункт активен при выделении
    static bool CanClear() => Selection.activeGameObject != null;

    [MenuItem("Tools/Clear Selection")]
    static void Clear() => Selection.activeGameObject = null;

    [MenuItem("CONTEXT/Light/Log Light")]            // меню компонента Light
    static void LogLight(MenuCommand cmd) => Debug.Log(cmd.context);
}
```
members:
# public MenuItem(string itemName)
# public MenuItem(string itemName, bool isValidateFunction)
# public MenuItem(string itemName, bool isValidateFunction, int priority)
.ctor: Создаёт атрибут для пути `itemName`. `isValidateFunction` — метод является проверкой доступности (по умолчанию false); `priority` — порядок пунктов (по умолчанию 1000; для проверки -1).
# public string menuItem
menuItem: Путь пункта меню вместе с необязательной горячей клавишей в конце.
# public bool validate
validate: true, если метод служит проверкой доступности пункта, а не его действием.
# public int priority
priority: Приоритет пункта: меньшее значение — выше в меню.

@@ ZEngineEditor.MessageType
# enum MessageType
summary: Тип сообщения для `HelpBox`: определяет значок и цвет блока.
members:
# None = 0
None: Без значка.
# Info = 1
Info: Информационное сообщение.
# Warning = 2
Warning: Предупреждение.
# Error = 3
Error: Ошибка.

@@ ZEngineEditor.ObjectNames
# static class ObjectNames
summary: Функции для имён объектов и переменных в интерфейсе редактора.
members:
# public static string NicifyVariableName(string name)
NicifyVariableName: Превращает имя переменной в читаемое: убирает префикс `m_` или `_`, делает первую букву заглавной и разделяет слова пробелами (`moveSpeed` → `Move Speed`).

@@ ZEngineEditor.Overlays.IMGUIOverlay
# abstract class IMGUIOverlay : Overlay
summary: Базовый класс оверлея окна Scene, который рисуется кодом в стиле IMGUI в методе `OnGUI` через `GUILayout` и `EditorGUILayout`.
remarks: Класс нужно пометить `[Overlay(typeof(SceneView), "id", "Название")]`. Редактор сам размещает оверлей, позволяет сворачивать и перетаскивать его и запоминает состояние. Экземпляр создаётся при первом показе и живёт до перезагрузки кода.
example: Оверлей с кнопкой в окне Scene
```csharp
using ZEngine;
using ZEngineEditor;
using ZEngineEditor.Overlays;

[Overlay(typeof(SceneView), "my-stats", "Scene Stats")]
public class StatsOverlay : IMGUIOverlay
{
    public override void OnGUI()
    {
        GUILayout.Label("Выделено: " + Selection.count);
        if (GUILayout.Button("Снять выделение")) Selection.activeGameObject = null;
    }
}
```
members:
# protected IMGUIOverlay()
.ctor: Защищённый конструктор; экземпляр создаёт редактор.
# public abstract void OnGUI()
OnGUI: Рисует содержимое оверлея; вызывается каждый кадр, пока оверлей показан.

@@ ZEngineEditor.Overlays.Overlay
# abstract class Overlay
summary: Базовый класс оверлея окна Scene. Для своих оверлеев наследуйтесь от `IMGUIOverlay`.
members:
# protected Overlay()
.ctor: Защищённый конструктор; экземпляр создаёт редактор.
# public string displayName { get; }
displayName: Отображаемое название оверлея из `[Overlay]` (имя класса, если атрибута нет).
# public string id { get; }
id: Идентификатор оверлея из `[Overlay]` (имя класса, если атрибута нет).
# public virtual void OnCreated()
OnCreated: Вызывается один раз после создания оверлея, перед первым `OnGUI`.
# public virtual void OnWillBeDestroyed()
OnWillBeDestroyed: Вызывается перед уничтожением оверлея при перезагрузке кода.

@@ ZEngineEditor.Overlays.OverlayAttribute
# sealed class OverlayAttribute : Attribute
summary: Атрибут класса-наследника `IMGUIOverlay`: регистрирует оверлей и задаёт его идентификатор, название и видимость по умолчанию.
remarks: Оверлеи показываются в окне Scene; значение `editorWindowType` хранится, но на выбор окна в текущей реализации не влияет.
members:
# public OverlayAttribute(Type editorWindowType, string id, string displayName, bool defaultDisplay = true)
.ctor: Создаёт атрибут: `editorWindowType` — тип окна (обычно `typeof(SceneView)`), `id` — уникальный идентификатор, `displayName` — название, `defaultDisplay` — показывать ли оверлей по умолчанию.
# public readonly Type? editorWindowType
editorWindowType: Тип окна, для которого создан оверлей.
# public readonly string id
id: Уникальный идентификатор оверлея.
# public readonly string displayName
displayName: Название оверлея в меню и заголовке.
# public readonly bool defaultDisplay
defaultDisplay: true, если оверлей показан по умолчанию.

@@ ZEngineEditor.PlayModeStateChange
# enum PlayModeStateChange
summary: Переход режима Play редактора; передаётся в `EditorApplication.playModeStateChanged`.
members:
# EnteredEditMode = 0
EnteredEditMode: Редактор вошёл в режим редактирования (после выхода из Play).
# ExitingEditMode = 1
ExitingEditMode: Редактор выходит из режима редактирования (перед входом в Play).
# EnteredPlayMode = 2
EnteredPlayMode: Редактор вошёл в режим Play.
# ExitingPlayMode = 3
ExitingPlayMode: Редактор выходит из режима Play.

@@ ZEngineEditor.Progress
# static class Progress
summary: Фоновые задачи с индикатором: их ход показывается в строке состояния и в окне Window → Background Tasks, с возможностью отмены.
remarks: Класс потокобезопасен: `Report` и `Finish` можно вызывать из рабочих потоков; обратные вызовы отмены выполняются в потоке редактора. Завершённые задачи остаются в списке: с `Options.Sticky` — до `Remove`, остальные — около 8 секунд. Обратные вызовы отмены сбрасываются при перезагрузке кода.
example: Фоновая задача с отменой
```csharp
using System.Threading.Tasks;
using ZEngine;
using ZEngineEditor;

static class BackgroundWork
{
    [MenuItem("Tools/Run Background Task")]
    static void Run()
    {
        int id = Progress.Start("Importing data", "Подготовка");
        bool cancel = false;
        // Вызывается, когда пользователь нажимает отмену в окне Background Tasks.
        Progress.RegisterCancelCallback(id, () => { cancel = true; return true; });

        Task.Run(async () =>
        {
            for (int i = 0; i <= 100 && !cancel; i++)
            {
                Progress.Report(id, i, 100, "Шаг " + i);
                await Task.Delay(40);
            }
            if (!cancel) Progress.Finish(id);
        });
    }
}
```
members:
# public static bool running { get; }
running: true, если есть хотя бы одна выполняющаяся (не завершённая) задача.
# public static int Start(string name, string? description = null, Progress.Options options = Progress.Options.None, int parentId = -1)
Start: Создаёт задачу и возвращает её идентификатор. `name` — название, `description` — пояснение, `options` — флаги, `parentId` — родительская задача (-1 — нет). С `Options.Indefinite` прогресс неопределённый.
# public static void Report(int id, float progress, string? description = null)
# public static void Report(int id, int currentStep, int totalSteps, string? description = null)
Report: Обновляет прогресс выполняющейся задачи и, при наличии, описание. Значение `progress` от 0 до 1 (ограничивается); перегрузка принимает шаг `currentStep` из `totalSteps`. Для задачи с `Indefinite` значение не меняется.
# public static void SetDescription(int id, string description)
SetDescription: Задаёт описание задачи.
# public static void Finish(int id, Progress.Status status = Progress.Status.Succeeded)
Finish: Завершает задачу с заданным статусом (по умолчанию `Succeeded`; `Running` трактуется как `Succeeded`). Успешная задача получает прогресс 1.
# public static int Remove(int id)
Remove: Удаляет задачу из списка; возвращает её `id` или -1, если задачи нет.
# public static bool Exists(int id)
Exists: true, если задача с таким идентификатором есть в списке.
# public static float GetProgress(int id)
GetProgress: Возвращает прогресс задачи 0..1, -1 для неопределённого прогресса, 0 — если задачи нет.
# public static Progress.Status GetStatus(int id)
GetStatus: Возвращает статус задачи; для несуществующей задачи — `Failed`.
# public static string GetDescription(int id)
GetDescription: Возвращает описание задачи или пустую строку, если задачи нет.
# public static int GetCount()
GetCount: Возвращает число задач в списке, включая завершённые, ещё не удалённые.
# public static void RegisterCancelCallback(int id, Func<bool> callback)
RegisterCancelCallback: Регистрирует обратный вызов отмены; он должен вернуть true, если задача принимает отмену. После регистрации в окне задач появляется кнопка отмены.
# public static void UnregisterCancelCallback(int id)
UnregisterCancelCallback: Убирает обратный вызов отмены; задача становится неотменяемой.
# public static bool IsCancellable(int id)
IsCancellable: true, если для задачи зарегистрирован обратный вызов отмены.
# public static bool Cancel(int id)
Cancel: Запрашивает отмену выполняющейся задачи: вызывает обратный вызов (если он есть) и при согласии завершает задачу со статусом `Canceled`. Возвращает true, если отмена принята.

@@ ZEngineEditor.Progress.Status
# NESTED enum Progress.Status
summary: Состояние фоновой задачи `Progress`.
members:
Running: Задача выполняется.
Succeeded: Задача успешно завершена.
Failed: Задача завершилась с ошибкой (также статус несуществующей задачи).
Canceled: Задача отменена.
Paused: Задача приостановлена.

@@ ZEngineEditor.Progress.Options
# NESTED enum Progress.Options
summary: Флаги, задаваемые при создании задачи `Progress.Start`.
remarks: Значения `Synchronous`, `Managed` и `Unmanaged` хранятся для совместимости и на поведение не влияют.
members:
None: Без флагов.
Sticky: Задача остаётся в списке после завершения, пока её не удалят через `Progress.Remove`.
Indefinite: Прогресс неопределённый (индикатор без процента); `Report` его не меняет.
Synchronous: Совместимость: задача синхронная. Не используется.
Managed: Совместимость: задача управляется системой. Не используется.
Unmanaged: Совместимость: задача не управляется системой. Не используется.

@@ ZEngineEditor.PropertyDrawer
# abstract class PropertyDrawer : GUIDrawer
summary: Базовый класс рисовальщика одного поля в Inspector: для всех полей определённого типа или для полей с заданным `PropertyAttribute`. Связывается с типом через `[CustomPropertyDrawer]`.
remarks: Редактор раскладывает виджеты сверху вниз, поэтому `position` носит справочный характер: каждый вызов `EditorGUI.*` рисует одну строку, а `GetPropertyHeight` на раскладку не влияет. Для списков и вложенных структур рисовальщик применяется к каждому элементу.
example: Рисовальщик по атрибуту: поле только для чтения
```csharp
using ZEngine;
using ZEngineEditor;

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

public class Player : MonoBehaviour
{
    [ReadOnly] public string id = "player-1";
}
```
members:
# protected PropertyDrawer()
.ctor: Защищённый конструктор; рисовальщик создаёт редактор.
# public PropertyAttribute? attribute { get; }
attribute: Атрибут `PropertyAttribute` поля, для которого создан рисовальщик, или `null`, если рисовальщик выбран по типу значения.
# public FieldInfo? fieldInfo { get; }
fieldInfo: Описание рисуемого поля (`FieldInfo`) или `null`.
# public virtual void OnGUI(Rect position, SerializedProperty property, GUIContent label)
OnGUI: Рисует поле. По умолчанию выводит метку «No GUI implemented». Переопределите для своего вида.
# public virtual float GetPropertyHeight(SerializedProperty property, GUIContent label)
GetPropertyHeight: Высота поля в пикселях; по умолчанию высота одной строки. На раскладку редактора не влияет.
# public virtual bool CanCacheInspectorGUI(SerializedProperty property)
CanCacheInspectorGUI: Можно ли кешировать вид; по умолчанию true. Значение не используется.

@@ ZEngineEditor.SceneView
# sealed class SceneView
summary: Окно Scene: даёт параметры камеры вида и событие отрисовки для добавления своих `Handles` и 2D-панелей.
remarks: Существует один экземпляр (`lastActiveSceneView`); создавать его не нужно. Данные камеры обновляются каждый проход Scene GUI и доступны внутри `OnSceneGUI`, `duringSceneGui` и `EditorTool.OnToolGUI`. Подписчики `duringSceneGui` сбрасываются при перезагрузке кода. `Repaint` и `RepaintAll` ничего не делают: окно перерисовывается каждый кадр.
example: Подпись у точки вращения камеры
```csharp
using ZEngine;
using ZEngine.Scripting.LifecycleManagement;
using ZEngineEditor;

static class PivotLabel
{
    [OnCodeInitializing]
    static void Init() => SceneView.duringSceneGui += Draw;

    static void Draw(SceneView view)
    {
        Handles.color = Color.yellow;
        Handles.DrawWireDisc(view.pivot, math.up(), 0.25f);
        string mode = view.orthographic ? "ortho" : "persp";
        Handles.Label(view.pivot + math.up() * 0.4f, mode);
    }
}
```
members:
# public SceneView()
.ctor: Конструктор общего вида; используйте `lastActiveSceneView`. Созданный вручную экземпляр данных камеры не получает.
# public static SceneView? lastActiveSceneView { get; }
lastActiveSceneView: Окно Scene, с которым работает редактор (последнее активное).
# public static SceneView? currentDrawingSceneView { get; }
currentDrawingSceneView: Окно Scene, которое сейчас рисуется; в текущей реализации то же, что `lastActiveSceneView`.
# public float3 pivot { get; }
pivot: Точка в мире, вокруг которой вращается камера вида.
# public float3 cameraPosition { get; }
cameraPosition: Положение камеры вида в мировых координатах.
# public float3 cameraForward { get; }
cameraForward: Направление взгляда камеры вида в мировых координатах.
# public bool orthographic { get; }
orthographic: true, если вид ортографический (2D).
# public static event Action<SceneView> duringSceneGui
duringSceneGui: Событие: вызывается каждый проход Scene GUI; в обработчике рисуют `Handles` и обрабатывают `Event.current`.
# public void Repaint()
Repaint: Заглушка: ничего не делает.
# public static void RepaintAll()
RepaintAll: Заглушка: ничего не делает.

@@ ZEngineEditor.Selection
# static class Selection
summary: Выделение в редакторе: объекты сцены в Hierarchy и ассет, выбранный в Project, а также событие изменения выделения.
remarks: Выделяются только `GameObject`: `objects` и `gameObjects` возвращают объекты сцены, а присвоение компонента выделяет его `GameObject`. Объекты, не относящиеся к сцене, игнорируются. Первый элемент выделения — активный. Подписчики `selectionChanged` сбрасываются при перезагрузке кода.
example: Реакция на изменение выделения
```csharp
using ZEngine;
using ZEngine.Scripting.LifecycleManagement;
using ZEngineEditor;

static class SelectionLogger
{
    [OnCodeInitializing]
    static void Init() => Selection.selectionChanged += OnChanged;

    static void OnChanged()
    {
        if (Selection.activeGameObject != null)
            Debug.Log($"Выделено {Selection.count}, активный: {Selection.activeGameObject.name}");
        else if (Selection.activeAssetPath.Length > 0)
            Debug.Log("Ассет: " + Selection.activeAssetPath);
    }

    [MenuItem("Tools/Select Children")]
    static void SelectChildren()
    {
        Transform root = Selection.activeTransform;
        if (root == null) return;
        var list = new System.Collections.Generic.List<Object>();
        foreach (Transform child in root) list.Add(child.gameObject);
        Selection.objects = list.ToArray();
    }
}
```
members:
# public static GameObject? activeGameObject { get; set; }
activeGameObject: Активный (основной) выделенный объект сцены или `null`. Присвоение `null` снимает выделение.
# public static Transform? activeTransform { get; set; }
activeTransform: `Transform` активного выделенного объекта или `null`.
# public static Object? activeObject { get; set; }
activeObject: Активный выделенный объект (`GameObject`) или `null`. При присвоении `Component` выделяется его `GameObject`; другие типы снимают выделение.
# public static GameObject[] gameObjects { get; }
gameObjects: Все выделенные объекты сцены.
# public static Transform[] transforms { get; }
transforms: Компоненты `Transform` всех выделенных объектов.
# public static Object[] objects { get; set; }
objects: Все выделенные объекты (только `GameObject`). При присвоении принимает `GameObject` и компоненты (выделяется их `GameObject`); прочие объекты игнорируются.
# public static int count { get; }
count: Количество выделенных объектов сцены.
# public static string activeAssetPath { get; }
activeAssetPath: Путь ассета, выбранного в окне Project, относительно проекта, или пустая строка.
# public static string[] assetGUIDs { get; }
assetGUIDs: GUID выбранного в Project ассета (массив из одного элемента) или пустой массив.
# public static event Action selectionChanged
selectionChanged: Событие: выделение изменилось.
# public static bool Contains(Object obj)
Contains: true, если `obj` — выделенный `GameObject` либо компонент выделенного объекта.

@@ ZEngineEditor.SerializedObject
# sealed class SerializedObject
summary: Доступ к сериализуемым полям объекта-скрипта через `SerializedProperty`: изменения записываются разом методом `ApplyModifiedProperties` с поддержкой undo, нескольких объектов и переопределений префаба.
remarks: Рассчитан на компоненты-скрипты (`MonoBehaviour`); набор свойств — те же поля, что показывает Inspector. Если переданы объекты разных типов, берутся только объекты того же типа, что первый. Изменения свойств хранятся в копии и не попадают в объекты, пока не вызван `ApplyModifiedProperties`; `Update` отбрасывает неприменённые правки. Если не вызывать `Dispose`, ничего не теряется (метод пуст).
example: Правка поля нескольких компонентов
```csharp
using System.Linq;
using ZEngine;
using ZEngineEditor;

public class Turret : MonoBehaviour
{
    public float range = 10;
}

static class TurretTools
{
    [MenuItem("Tools/Double Turret Range")]
    static void DoubleRange()
    {
        Turret[] turrets = Selection.gameObjects
            .Select(g => g.GetComponent<Turret>()).Where(t => t != null).ToArray();
        if (turrets.Length == 0) return;

        var so = new SerializedObject(turrets);       // все цели одного типа
        SerializedProperty range = so.FindProperty("range");
        range.floatValue *= 2;
        so.ApplyModifiedProperties();                  // запись во все цели с undo

        // Обход всех видимых свойств
        SerializedProperty it = so.GetIterator();
        for (bool enter = true; it.NextVisible(enter); enter = false)
            Debug.Log(it.propertyPath + " : " + it.propertyType);
    }
}
```
members:
# public SerializedObject(Object obj)
# public SerializedObject(Object[] objs)
.ctor: Создаёт обёртку над одним объектом или массивом объектов (объекты другого типа, чем первый, отбрасываются) и читает их значения. Бросает `ArgumentException` для пустого массива или `null` в нём.
# public Object targetObject { get; }
targetObject: Первый из редактируемых объектов.
# public Object[] targetObjects { get; }
targetObjects: Все редактируемые объекты.
# public bool isEditingMultipleObjects { get; }
isEditingMultipleObjects: true, если редактируется несколько объектов.
# public bool hasModifiedProperties { get; }
hasModifiedProperties: true, если есть изменённые, но ещё не применённые свойства.
# public void Update()
Update: Заново читает значения из объектов и отбрасывает неприменённые изменения. Вызывайте в начале `OnInspectorGUI`.
# public void UpdateIfRequiredOrScript()
UpdateIfRequiredOrScript: Совместимость: работает как `Update`.
# public SerializedProperty? FindProperty(string propertyPath)
FindProperty: Возвращает свойство по пути (`range`, `items.Array.data[2].name`) или `null`, если поля нет.
# public SerializedProperty GetIterator()
GetIterator: Возвращает итератор по свойствам, стоящий перед первым; перейдите к первому вызовом `Next(true)` или `NextVisible(true)`.
# public bool ApplyModifiedProperties()
ApplyModifiedProperties: Записывает изменения во все целевые объекты (с записью в историю undo под именем «Modify Properties»); возвращает true, если были изменения.
# public bool ApplyModifiedPropertiesWithoutUndo()
ApplyModifiedPropertiesWithoutUndo: Записывает изменения во все целевые объекты без записи в undo; возвращает true, если были изменения.
# public void Dispose()
Dispose: Ничего не делает; оставлен для совместимости с `using`.

@@ ZEngineEditor.SerializedProperty
# sealed class SerializedProperty
summary: Одно свойство (сериализуемое поле, элемент списка или вложенного класса) объекта `SerializedObject`, позиция в дереве полей: даёт чтение и запись значения и навигацию.
remarks: Путь свойства имеет вид `items.Array.data[2].name`; путь `Array.size` не поддерживается — используйте `arraySize`. `propertyType` для вложенных классов, структур и списков равен `Generic`; значения `Rect`, `LayerMask`, `ArraySize`, `Character` не возвращаются. Значения записываются во все цели `SerializedObject`; на объекты они попадают после `ApplyModifiedProperties`.
example: Правка списка через свойства
```csharp
using System.Collections.Generic;
using ZEngine;
using ZEngineEditor;

public class Waypoints : MonoBehaviour
{
    public List<float3> points = new List<float3>();
}

static class WaypointTools
{
    [MenuItem("CONTEXT/Waypoints/Add Point")]
    static void AddPoint(MenuCommand cmd)
    {
        var so = new SerializedObject(cmd.context);
        SerializedProperty points = so.FindProperty("points");
        points.InsertArrayElementAtIndex(points.arraySize);   // копия последнего элемента
        points.GetArrayElementAtIndex(points.arraySize - 1).vector3Value = math.up();
        so.ApplyModifiedProperties();
    }
}
```
members:
# public SerializedObject serializedObject { get; }
serializedObject: `SerializedObject`, которому принадлежит свойство.
# public string name { get; }
name: Имя поля; для элемента списка — `data[N]`.
# public string displayName { get; }
displayName: Читаемое имя: без префикса `m_`/`_`, с пробелами между словами (`moveSpeed` → `Move Speed`); для элемента списка — `Element N`.
# public string tooltip { get; }
tooltip: Подсказка из атрибута `[Tooltip]` поля или пустая строка.
# public string propertyPath { get; }
propertyPath: Полный путь свойства от корня объекта (`items.Array.data[2].name`).
# public int depth { get; }
depth: Глубина вложенности: 0 для поля верхнего уровня.
# public bool editable { get; }
editable: Всегда true.
# public SerializedPropertyType propertyType { get; }
propertyType: Тип значения свойства: `Integer`, `Float`, `Boolean`, `String`, `Vector2`/`3`/`4` (поля `float2`/`float3`/`float4`), `Color`, `Enum`, `ObjectReference` или `Generic` для составных.
# public string type { get; }
type: Имя типа поля (`Type.Name`), например `Single`, `float3`.
# public bool isArray { get; }
isArray: true, если свойство — список или массив.
# public bool hasChildren { get; }
hasChildren: true, если свойство составное (список или вложенный класс/структура).
# public bool hasVisibleChildren { get; }
hasVisibleChildren: Совпадает с `hasChildren`.
# public bool isExpanded { get; set; }
isExpanded: Развёрнуто ли свойство в Inspector; значение хранится в редакторе по типу объекта и пути свойства.
# public bool hasMultipleDifferentValues { get; }
hasMultipleDifferentValues: true, если у выбранных объектов значения свойства различаются.
# public int intValue { get; set; }
intValue: Значение целого поля; для нечисловых — 0. Присвоение записывает целое.
# public long longValue { get; set; }
longValue: Значение поля `long` (округляется); для нечисловых — 0.
# public float floatValue { get; set; }
floatValue: Значение поля `float`; для нечисловых — 0.
# public double doubleValue { get; set; }
doubleValue: Значение поля `double`; для нечисловых — 0.
# public bool boolValue { get; set; }
boolValue: Значение поля `bool`; для не-логических — false.
# public string stringValue { get; set; }
stringValue: Значение поля `string`; для не-строковых — пустая строка. Присвоение `null` записывает пустую строку.
# public float2 vector2Value { get; set; }
vector2Value: Значение поля `float2`.
# public float3 vector3Value { get; set; }
vector3Value: Значение поля `float3`.
# public float4 vector4Value { get; set; }
vector4Value: Значение поля `float4`.
# public Color colorValue { get; set; }
colorValue: Значение поля `Color`; если поле не цвет, — белый.
# public string[] enumNames { get; }
enumNames: Имена элементов перечисления, пустой массив для не-перечислений.
# public string[] enumDisplayNames { get; }
enumDisplayNames: Читаемые имена элементов перечисления (в формате `displayName`).
# public int enumValueIndex { get; set; }
enumValueIndex: Индекс текущего элемента в `enumNames` (-1, если не найден). Присвоение вне диапазона игнорируется.
# public int enumValueFlag { get; set; }
enumValueFlag: Числовое значение текущего элемента перечисления (не индекс).
# public int objectReferenceInstanceIDValue { get; set; }
objectReferenceInstanceIDValue: Идентификатор объекта сцены (`GameObject`), на который ссылается поле; 0 — нет ссылки.
# public Object? objectReferenceValue { get; set; }
objectReferenceValue: Объект, на который ссылается поле: `GameObject`, `Transform` или компонент типа поля. Присвоение принимает `GameObject` или `Component` (сохраняется ссылка на его `GameObject`); `null` очищает ссылку.
# public int arraySize { get; set; }
arraySize: Размер списка или массива. Присвоение меняет размер: лишние элементы удаляются, новые копируют последний (или создаются по умолчанию).
# public SerializedProperty? GetArrayElementAtIndex(int index)
GetArrayElementAtIndex: Возвращает свойство элемента списка или `null`, если свойство не список либо индекс вне диапазона.
# public void InsertArrayElementAtIndex(int index)
InsertArrayElementAtIndex: Вставляет в список копию предыдущего элемента (или первого, либо новый по умолчанию, если список пуст) на позицию `index`.
# public void DeleteArrayElementAtIndex(int index)
DeleteArrayElementAtIndex: Удаляет элемент списка по индексу; индекс вне диапазона игнорируется.
# public bool MoveArrayElement(int srcIndex, int dstIndex)
MoveArrayElement: Перемещает элемент с позиции `srcIndex` на `dstIndex`; возвращает true, если индексы верны.
# public void ClearArray()
ClearArray: Очищает список (`arraySize = 0`).
# public SerializedProperty? FindPropertyRelative(string relativePropertyPath)
FindPropertyRelative: Возвращает дочернее свойство по пути относительно текущего (`name`, `list.Array.data[0].x`) или `null`.
# public SerializedProperty Copy()
Copy: Возвращает копию свойства с тем же положением; используется, чтобы сохранить позицию итератора.
# public bool Next(bool enterChildren)
Next: Переходит к следующему свойству в порядке обхода в глубину; `enterChildren` входит в дочерние (поля класса, элементы списка). Возвращает false, когда свойства закончились. Для итератора из `GetIterator` первый вызов ставит на первое свойство.
# public bool NextVisible(bool enterChildren)
NextVisible: Как `Next`, но пропускает скрытые в Inspector поля (`[HideInInspector]`).
# public void Reset()
Reset: Возвращает итератор в положение до первого свойства.
# public override string ToString()
ToString: Возвращает `propertyPath`.

@@ ZEngineEditor.SerializedPropertyType
# enum SerializedPropertyType
summary: Тип значения `SerializedProperty` (`propertyType`).
remarks: Реально возвращаются `Generic`, `Integer`, `Boolean`, `Float`, `String`, `Color`, `ObjectReference`, `Enum`, `Vector2`, `Vector3`, `Vector4` (для полей `float2`, `float3`, `float4`); `LayerMask`, `Rect`, `ArraySize` и `Character` определены для совместимости.
members:
# Generic = -1
Generic: Составное значение (вложенный класс, структура, список).
# Integer = 0
Integer: Целое число.
# Boolean = 1
Boolean: Логическое значение.
# Float = 2
Float: Число с плавающей запятой.
# String = 3
String: Строка.
# Color = 4
Color: Цвет.
# ObjectReference = 5
ObjectReference: Ссылка на объект сцены.
# LayerMask = 6
LayerMask: Маска слоёв (в текущей реализации не возвращается).
# Enum = 7
Enum: Перечисление.
# Vector2 = 8
Vector2: Двумерный вектор (`float2`).
# Vector3 = 9
Vector3: Трёхмерный вектор (`float3`).
# Vector4 = 10
Vector4: Четырёхмерный вектор (`float4`).
# Rect = 11
Rect: Прямоугольник (в текущей реализации не возвращается).
# ArraySize = 12
ArraySize: Размер массива (в текущей реализации не возвращается).
# Character = 13
Character: Символ (в текущей реализации не возвращается).

@@ ZEngineEditor.SettingsProvider
# class SettingsProvider
summary: Страница в Project Settings (`Project/...`) или Preferences (`Preferences/...`): путь, область, ключевые слова для поиска и обработчик отрисовки.
remarks: Объект создаётся в статическом методе с атрибутом `[SettingsProvider]`, который возвращает `SettingsProvider` или `IEnumerable<SettingsProvider>`. Метод вызывается один раз при загрузке кода. Содержимое рисуют через `guiHandler` или переопределённый `OnGUI` средствами `EditorGUILayout`.
example: Страница в Project Settings
```csharp
using ZEngine;
using ZEngineEditor;

static class MyToolSettings
{
    static float s_speed = 1;

    [SettingsProvider]
    static SettingsProvider Create()
    {
        var provider = new SettingsProvider("Project/My Tool", SettingsScope.Project, new[] { "speed", "tool" });
        provider.guiHandler = searchContext =>
        {
            s_speed = EditorGUILayout.Slider("Speed", s_speed, 0, 10);
        };
        return provider;
    }
}
```
members:
# public SettingsProvider(string path, SettingsScope scopes, IEnumerable<string>? keywords = null)
.ctor: Создаёт страницу: `path` — путь (`Project/Мой инструмент` или `Preferences/...`), `scopes` — область, `keywords` — слова для поиска по настройкам. Название страницы берётся из последнего сегмента пути.
# public string settingsPath { get; }
settingsPath: Путь страницы в дереве настроек.
# public SettingsScope scope { get; }
scope: Область: `User` (Preferences) или `Project` (Project Settings).
# public string label { get; set; }
label: Название страницы в списке; по умолчанию последний сегмент пути.
# public IEnumerable<string>? keywords { get; set; }
keywords: Ключевые слова, по которым страница находится поиском.
# public Action<string>? guiHandler { get; set; }
guiHandler: Обработчик отрисовки страницы; получает строку поиска. Вызывается из `OnGUI` по умолчанию.
# public virtual void OnGUI(string searchContext)
OnGUI: Рисует содержимое страницы; `searchContext` — текущая строка поиска. По умолчанию вызывает `guiHandler`.

@@ ZEngineEditor.SettingsProviderAttribute
# sealed class SettingsProviderAttribute : Attribute
summary: Атрибут статического метода без параметров, который возвращает `SettingsProvider` (или `IEnumerable<SettingsProvider>`) и регистрирует страницу настроек.
members:
# public SettingsProviderAttribute()
.ctor: Создаёт атрибут.

@@ ZEngineEditor.SettingsScope
# enum SettingsScope
summary: Область страницы настроек: Preferences или Project Settings.
members:
# User = 0
User: Пользовательские настройки (окно Preferences, путь `Preferences/...`).
# Project = 1
Project: Настройки проекта (окно Project Settings, путь `Project/...`).

@@ ZEngineEditor.ShortcutAttribute
# sealed class ShortcutAttribute : Attribute
summary: Атрибут статического метода без параметров: регистрирует команду в менеджере горячих клавиш (Edit → Shortcuts), которую пользователь может переназначить.
example: Команда с горячей клавишей
```csharp
using ZEngine;
using ZEngineEditor;

static class MyShortcuts
{
    // Ctrl+Alt+D; пользователь может переназначить в менеджере горячих клавиш
    [Shortcut("My Tools/Deselect", "Ctrl+Alt+D")]
    static void Deselect() => Selection.activeGameObject = null;
}
```
members:
# public ShortcutAttribute(string id, string defaultKey = "")
.ctor: Создаёт атрибут: `id` — идентификатор команды (`Группа/Название`), `defaultKey` — клавиша по умолчанию (например `Ctrl+Alt+S`; пусто — без клавиши).
# public readonly string identifier
identifier: Идентификатор команды в менеджере горячих клавиш.
# public readonly string defaultKey
defaultKey: Сочетание клавиш по умолчанию.

@@ ZEngineEditor.Undo
# static class Undo
summary: Запись изменений в историю отмены редактора и вызов отмены и повтора.
remarks: Редактор хранит снимки всей сцены, поэтому запись объекта помечает сцену изменённой, а правки кадра становятся одним шагом отмены с именем `name`. Вызывайте `Record*` до изменения. Параметр объекта не определяет, что сохраняется: снимок охватывает сцену. Заглушки: `RecordObjects` игнорирует массив объектов, `GetCurrentGroup` возвращает 0, `IncrementCurrentGroup` и `CollapseUndoOperations` ничего не делают.
example: Отмена для правки Transform
```csharp
using ZEngine;
using ZEngineEditor;

static class RotateTools
{
    [MenuItem("Tools/Randomize Rotation")]
    static void Randomize()
    {
        foreach (Transform t in Selection.transforms)
        {
            Undo.RecordObject(t, "Randomize Rotation");   // до изменения
            t.eulerAngles = new float3(0, Random.Range(0f, 360f), 0);
        }
    }
}
```
members:
# public static event Action undoRedoPerformed
undoRedoPerformed: Событие: выполнена отмена или повтор.
# public static void RecordObject(Object? objectToUndo, string name)
RecordObject: Записывает шаг отмены перед изменением объекта: помечает сцену изменённой и называет шаг `name`.
# public static void RecordObjects(Object[] objectsToUndo, string name)
RecordObjects: Записывает шаг отмены для нескольких объектов; в текущей реализации массив не используется, работает как запись шага с именем `name`.
# public static void RegisterCompleteObjectUndo(Object objectToUndo, string name)
RegisterCompleteObjectUndo: Работает как `RecordObject`.
# public static void RegisterCreatedObjectUndo(Object objectToUndo, string name)
RegisterCreatedObjectUndo: Записывает шаг отмены для только что созданного объекта (работает как `RecordObject`).
# public static void RegisterFullObjectHierarchyUndo(Object objectToUndo, string name)
RegisterFullObjectHierarchyUndo: Работает как `RecordObject`.
# public static void DestroyObjectImmediate(Object objectToUndo)
DestroyObjectImmediate: Записывает шаг отмены «Destroy <имя>» и немедленно уничтожает объект.
# public static void SetTransformParent(Transform transform, Transform? newParent, string name)
SetTransformParent: Записывает шаг отмены и меняет родителя `Transform` (`newParent` = `null` — в корень).
# public static void SetCurrentGroupName(string name)
SetCurrentGroupName: Задаёт имя текущего шага отмены.
# public static int GetCurrentGroup()
GetCurrentGroup: Заглушка: всегда возвращает 0.
# public static void IncrementCurrentGroup()
IncrementCurrentGroup: Заглушка: ничего не делает.
# public static void CollapseUndoOperations(int groupIndex)
CollapseUndoOperations: Заглушка: ничего не делает.
# public static void PerformUndo()
PerformUndo: Выполняет отмену последнего шага (как Ctrl+Z).
# public static void PerformRedo()
PerformRedo: Выполняет повтор отменённого шага (как Ctrl+Y).
