@@ ZEngine.Camera
# sealed class Camera : Behaviour
summary: Камера: определяет, откуда и как рисуется игровой вид, и переводит координаты между мировым, экранным и вьюпорт-пространствами.
remarks: Экранные координаты — пиксели игрового экрана с началом в левом нижнем углу (как `Input.mousePosition`), `z` — расстояние от плоскости камеры вдоль её оси; координаты вьюпорта — 0..1. Матрицы следуют соглашениям OpenGL (камера смотрит в −Z, глубина клипа −1..1). Несколько камер сортируются по `depth`; `current` всегда совпадает с `main`.
example: Выбор объекта мышью и точка на плоскости земли
```csharp
using ZEngine;

public class ClickPicker : MonoBehaviour
{
    void Update()
    {
        if (!Input.GetMouseButtonDown(0)) return;

        // Луч начинается на ближней плоскости камеры и идёт через точку курсора.
        Ray ray = Camera.main.ScreenPointToRay(Input.mousePosition);
        if (Physics.Raycast(ray, out RaycastHit hit, 100f))
            Debug.Log($"Попали в {hit.gameObject.name} в точке {hit.point}");

        // Пересечение луча с горизонтальной плоскостью y = 0.
        var ground = new Plane(math.up(), float3.zero);
        if (ground.Raycast(ray, out float t))
            transform.position = ray.GetPoint(t);
    }
}
```
example: Проверка, что объект виден камере, и экранная позиция
```csharp
using ZEngine;

public class OffscreenMarker : MonoBehaviour
{
    public Transform target;

    void Update()
    {
        Camera cam = Camera.main;
        if (cam == null || target == null) return;

        // x, y — 0..1 в пределах экрана; z < 0, если точка позади камеры.
        float3 vp = cam.WorldToViewportPoint(target.position);
        bool visible = vp.z > 0f && vp.x >= 0f && vp.x <= 1f && vp.y >= 0f && vp.y <= 1f;
        if (!visible) return;

        float3 px = cam.WorldToScreenPoint(target.position);
        Debug.Log($"Цель на экране в пикселях: {px.x:F0}, {px.y:F0}");
    }
}
```
members:
.ctor: Создаёт компонент `Camera`; обычно компонент добавляют через `AddComponent<Camera>()` или в редакторе.
cullingMask: Битовая маска слоёв, которые видит камера (бит `n` — слой `n`); по умолчанию −1 — все слои.
pixelWidth: Ширина игрового экрана в пикселях (равна `Screen.width`).
pixelHeight: Высота игрового экрана в пикселях (равна `Screen.height`).
pixelRect: Прямоугольник камеры в пикселях: `(0, 0, pixelWidth, pixelHeight)`.
aspect: Соотношение ширины к высоте; пока не задано явно, вычисляется как `pixelWidth / pixelHeight`. Присвоение фиксирует значение до вызова `ResetAspect`.
worldToCameraMatrix: Матрица вида: переводит мировые координаты в пространство камеры (OpenGL: камера смотрит в −Z).
cameraToWorldMatrix: Матрица, обратная `worldToCameraMatrix`: из пространства камеры в мировое.
projectionMatrix: Матрица проекции (перспективная или ортографическая по `orthographic`) на основе `fieldOfView`/`orthographicSize`, `aspect` и плоскостей отсечения.
cameraToClipMatrix: Произведение `math.mul(projectionMatrix, worldToCameraMatrix)`, то есть преобразование из мировых координат сразу в clip-пространство (название не совпадает с Unity, где такого свойства нет).
allCameras: Включённые камеры активных объектов сцены, отсортированные по возрастанию `depth`; массив создаётся заново при каждом обращении.
allCamerasCount: Количество элементов в `allCameras` (массив при этом создаётся заново).
current: Камера, рендерящая игровой вид; в этом движке совпадает с `main`. `null`, если камер нет.
main: Камера объекта с тегом `MainCamera`; если такого нет — первая найденная в сцене камера, иначе `null`. Поиск выполняется при каждом обращении, значение лучше кешировать.
fieldOfView: Вертикальный угол обзора перспективной камеры в градусах; по умолчанию 60.
nearClipPlane: Расстояние до ближней плоскости отсечения; по умолчанию 0.1.
farClipPlane: Расстояние до дальней плоскости отсечения; по умолчанию 1000.
orthographic: true, если камера ортографическая (без перспективы), false — перспективная.
orthographicSize: Половина высоты видимой области ортографической камеры в мировых единицах; по умолчанию 5.
backgroundColor: Цвет фона, которым очищается экран перед отрисовкой камеры.
depth: Порядок отрисовки камер: камеры с меньшим значением рисуются раньше (и идут раньше в `allCameras`).
ResetAspect: Сбрасывает явно заданный `aspect`, возвращая вычисление по размеру экрана.
ScreenToWorldPoint: Переводит точку экрана (пиксели; `z` — расстояние от плоскости камеры вдоль оси) в мировые координаты.
ViewportToWorldPoint: Переводит точку вьюпорта (x, y в 0..1; `z` — расстояние от плоскости камеры) в мировые координаты.
ScreenToViewportPoint: Переводит пиксельные координаты в нормализованные 0..1; `z` сохраняется.
ViewportToScreenPoint: Переводит нормализованные координаты вьюпорта в пиксели; `z` сохраняется.
WorldToViewportPoint: Переводит мировую точку в координаты вьюпорта (0..1); `z` — расстояние до плоскости камеры, отрицательное для точек позади камеры.
WorldToScreenPoint: Переводит мировую точку в пиксели экрана; `z` — расстояние до плоскости камеры, отрицательное для точек позади камеры.
ScreenPointToRay: Возвращает луч, начинающийся на ближней плоскости камеры и проходящий через точку экрана (`pos.x`, `pos.y` в пикселях; `z` игнорируется).
ViewportPointToRay: Возвращает луч, начинающийся на ближней плоскости и проходящий через точку вьюпорта (`pos.x`, `pos.y` в 0..1).
GetAllCameras: Копирует включённые камеры (по возрастанию `depth`) в переданный массив и возвращает число записанных; лишние камеры отбрасываются.

@@ ZEngine.Light
# sealed class Light : Behaviour
summary: Источник света: направленный, точечный или прожектор; управляет цветом, яркостью, дальностью и параметрами теней.
example: Мерцание света факела
```csharp
using ZEngine;

public class TorchFlicker : MonoBehaviour
{
    public float baseIntensity = 1.5f;
    public float amplitude = 0.4f;
    public float speed = 8f;
    Light lightSource;

    void Start()
    {
        lightSource = GetComponent<Light>();
        lightSource.type = LightType.Point;
        lightSource.color = new Color(1f, 0.6f, 0.25f);
        lightSource.range = 8f;
    }

    void Update()
    {
        float n = noise.perlin(new float2(Time.time * speed, 0f));
        lightSource.intensity = baseIntensity + (n - 0.5f) * 2f * amplitude;
    }
}
```
members:
.ctor: Создаёт компонент `Light`; обычно добавляется через `AddComponent<Light>()` или в редакторе.
type: Тип источника: `Directional`, `Point` или `Spot`.
color: Цвет света.
intensity: Множитель яркости света; по умолчанию 1.
range: Дальность действия точечного света и прожектора в мировых единицах; по умолчанию 10. Для направленного света не используется.
spotAngle: Полный угол конуса прожектора (`Spot`) в градусах; по умолчанию 40 (диапазон в Inspector 1..179).
shadows: true, если источник отбрасывает тени; по умолчанию true.
shadowStrength: Сила тени: 0 — тень не видна, 1 — полностью тёмная (по умолчанию 1).
shadowBias: Масштаб смещения по нормали для теней прожекторов и точечных источников в текселях карты теней; по умолчанию 1 (диапазон в Inspector 0..4).
innerSpotAngle: Внутренний угол конуса прожектора в градусах (полная яркость).
areaSize: Размеры запекаемого источника-области (`Rectangle` или `Disc`).
shadowRadius: Радиус точечного/прожекторного источника для мягких теней PCSS и запекания.
shadowAngle: Угловой размер направленного источника в градусах для мягких теней PCSS и запекания.
lightmapBakeType: Режим участия источника в освещении (`Realtime`, `Mixed`, `Baked`).

@@ ZEngine.LightType
# enum LightType
summary: Тип источника света.
members:
# Directional = 0
Directional: Направленный свет (солнце): лучи параллельны, положение не важно, дальность не используется.
# Point = 1
Point: Точечный свет: излучает во все стороны из позиции объекта, затухает на расстоянии `range`.
# Spot = 2
Spot: Прожектор: конус света вдоль оси объекта с углом `spotAngle` и дальностью `range`.
Rectangle: Прямоугольный источник-область (только запечённый свет).
Disc: Дисковый источник-область (только запечённый свет).

@@ ZEngine.Renderer
# abstract class Renderer : Behaviour
summary: Общее у рендереров мешей (`MeshRenderer`, `SkinnedMeshRenderer`): оттенок, тени, меш и материал. `GetComponent<Renderer>()` находит любой из них.
remarks: Меш и материал задаются строковыми ссылками на ассеты (`"builtin:<Имя>"` или GUID). Выключенный рендерер (`enabled = false`) не рисуется.
members:
color: Оттенок объекта; умножается на базовый цвет материала. По умолчанию белый.
castShadows: true, если объект отбрасывает тени; по умолчанию true.
receiveShadows: true, если на объект падают тени; по умолчанию true.
mesh: Ссылка на ассет меша: `"builtin:<Имя>"` или GUID ассета. Пустая строка, если не задан.
material: Ссылка на ассет материала: `"builtin:<Имя>"` или GUID ассета. Пустая строка, если не задан.

@@ ZEngine.SkinnedMeshRenderer
# sealed class SkinnedMeshRenderer : Renderer
summary: Рисует меш, деформируемый костями (скелетная анимация). Импорт моделей со скиннингом (glTF, FBX) создаёт его сам, по одному на каждый меш со скином.
remarks: Кости — объекты сцены, по одному на сустав скина меша; их позы каждый кадр задают палитру скиннинга. Оттенок `color` позволяет, например, подкрасить персонажа при уроне. Свойства шейдера на один объект (`MaterialPropertyBlock`) и ключевые слова есть только у `MeshRenderer`.
example: Красная вспышка персонажа при уроне
```csharp
using ZEngine;

public class DamageTint : MonoBehaviour
{
    SkinnedMeshRenderer[] skins;
    float timer;

    void Start() => skins = GetComponentsInChildren<SkinnedMeshRenderer>();

    public void Hit() => timer = 0.2f;

    void Update()
    {
        timer -= Time.deltaTime;
        Color c = timer > 0f ? new Color(1f, 0.4f, 0.4f, 1f) : Color.white;
        foreach (var s in skins) s.color = c;
    }
}
```
members:
.ctor: Создаёт компонент; обычно его создаёт импорт модели.
bones: Объекты-кости, по одному на сустав скина (`null`, если объект кости удалён). Присваивание заменяет список; изменение порядка или числа костей сразу меняет деформацию.

@@ ZEngine.MeshRenderer
# sealed class MeshRenderer : Renderer
summary: Компонент, рисующий меш с материалом; позволяет тонировать объект, управлять тенями и задавать значения свойств шейдера для одного объекта.
remarks: Меш и материал задаются строковыми ссылками на ассеты (`"builtin:<Имя>"` или GUID), а не объектами `Mesh`/`Material`: классы `Mesh` и `Material` — это данные для импортёров и в рендерер напрямую не назначаются.
example: Вспышка при попадании через MaterialPropertyBlock
```csharp
using ZEngine;

public class HitFlash : MonoBehaviour
{
    public float duration = 0.15f;
    MeshRenderer rend;
    MaterialPropertyBlock block;
    float timer;

    void Start()
    {
        rend = GetComponent<MeshRenderer>();
        block = new MaterialPropertyBlock();
    }

    public void Hit() => timer = duration;

    void Update()
    {
        if (timer > 0f) timer -= Time.deltaTime;
        float k = math.saturate(timer / duration);
        // Переопределяем только для этого рендерера; материал остаётся общим.
        block.SetColor("_FlashColor", new Color(1f, 1f, 1f, k));
        rend.SetPropertyBlock(block);
    }
}
```
members:
.ctor: Создаёт компонент `MeshRenderer`; обычно добавляется через `AddComponent<MeshRenderer>()` или в редакторе.
SetPropertyBlock: Задаёт значения свойств шейдера для этого рендерера (они приоритетнее значений материала и глобальных); `null` очищает блок.
GetPropertyBlock: Заполняет переданный `MaterialPropertyBlock` текущими значениями этого рендерера, заменяя его содержимое.
HasPropertyBlock: true, если у рендерера задан непустой блок свойств.
EnableKeyword: Включает ключевое слово шейдера только для этого рендерера (дополнительно к ключевым словам материала и глобальным).
DisableKeyword: Отключает ключевое слово, включённое для этого рендерера через `EnableKeyword`.
sharedMesh: Назначает меш рендереру (сеттер).
scaleInLightmap: Масштаб плотности текселей объекта на лайтмапе.
SetMesh: Назначает или сбрасывает меш рендерера (`null` очищает).

@@ ZEngine.Material
# sealed class Material : AssetObject
summary: Данные материала (шейдер `Standard` или `Unlit`, цвет, текстура, параметры отражения), создаваемые скриптом — например, в `ScriptedImporter`.
remarks: Это объект-данные ассета: он не связан с рендерерами сцены и не назначается в `MeshRenderer.material` (там строка-ссылка). Для изменения внешнего вида объекта в игре используйте `MeshRenderer.color` и `MaterialPropertyBlock`.
example: Описание материала с процедурной текстурой
```csharp
using ZEngine;

public static class MaterialFactory
{
    public static Material CreateChecker()
    {
        var tex = new Texture2D(8, 8) { filterMode = FilterMode.Point };
        for (int y = 0; y < 8; y++)
            for (int x = 0; x < 8; x++)
                tex.SetPixel(x, y, ((x + y) & 1) == 0 ? Color.white : Color.gray);
        tex.Apply();

        return new Material("Standard")
        {
            color = Color.white,
            mainTexture = tex,
            metallic = 0f,
            roughness = 0.8f,
        };
    }
}
```
members:
.ctor: Создаёт материал: без аргументов — с шейдером `Standard`, с `shaderName` — с указанным шейдером (`Standard`, `Unlit`).
shader: Имя шейдера материала; по умолчанию `"Standard"` (освещаемый), также `"Unlit"`.
color: Базовый цвет; по умолчанию белый.
mainTexture: Основная текстура (альбедо) или `null`.
emission: Цвет самосвечения; по умолчанию чёрный (нет свечения).
specular: Сила блика; по умолчанию 0.25.
shininess: Резкость блика (чем больше, тем он меньше); по умолчанию 32.
metallic: Металличность 0..1; по умолчанию 0.
roughness: Шероховатость 0..1; по умолчанию 0.5.
doubleSided: true, если рисуются обе стороны полигонов; по умолчанию false.
emissionMap: Текстура свечения (умножается на цвет свечения).
FromRef: Загружает или получает ссылку на `Material` по пути или GUID ассета.

@@ ZEngine.MaterialPropertyBlock
# sealed class MaterialPropertyBlock
summary: Набор значений свойств шейдера для одного рендерера: позволяет менять параметры без создания отдельного материала.
remarks: Применяется через `MeshRenderer.SetPropertyBlock`. Целые значения хранятся как `float`. Геттеры возвращают 0/`default`, если свойства нет или оно другого типа; чтения текстуры нет.
members:
.ctor: Создаёт пустой блок свойств.
isEmpty: true, если в блоке нет ни одного значения.
Clear: Удаляет все значения из блока.
SetFloat: Задаёт значение типа `float` для свойства шейдера с указанным именем.
SetInt: Задаёт целое значение (хранится как `float`).
SetVector: Задаёт значение `float4`.
SetColor: Задаёт значение `Color`.
SetTexture: Задаёт текстуру по ссылке на ассет (`"builtin:<Имя>"` или GUID).
GetFloat: Возвращает число по имени свойства; 0, если свойства нет или оно не числовое.
GetVector: Возвращает `float4` по имени свойства; нулевой вектор, если свойства нет или оно другого типа.
GetColor: Возвращает `Color` по имени свойства; `default` (прозрачный чёрный), если свойства нет или оно другого типа.
HasProperty: true, если в блоке задано свойство с таким именем.

@@ ZEngine.Mesh
# sealed class Mesh : AssetObject
summary: Данные меша (вершины, нормали, UV, индексы треугольников), создаваемые скриптом — например, в `ScriptedImporter`.
remarks: Простой контейнер массивов без отдельного GPU-представления. `SetUVs` принимает только канал 0, номер подмеша в `SetTriangles` игнорируется (один набор треугольников), `RecalculateBounds` ничего не делает. Напрямую в `MeshRenderer.mesh` (строка-ссылка) не назначается.
example: Данные квадрата с нормалями
```csharp
using ZEngine;

public static class QuadBuilder
{
    public static Mesh Build(float size)
    {
        float h = size * 0.5f;
        var mesh = new Mesh { name = "Quad" };
        mesh.vertices = new[]
        {
            new float3(-h, -h, 0), new float3(h, -h, 0),
            new float3(h, h, 0),   new float3(-h, h, 0),
        };
        mesh.uv = new[] { new float2(0, 0), new float2(1, 0), new float2(1, 1), new float2(0, 1) };
        mesh.triangles = new[] { 0, 2, 1, 0, 3, 2 };   // два треугольника по индексам вершин
        mesh.RecalculateNormals();
        return mesh;
    }
}
```
members:
.ctor: Создаёт пустой меш.
vertices: Позиции вершин.
normals: Нормали вершин (по одной на вершину); заполняются вручную или `RecalculateNormals`.
uv: Текстурные координаты вершин (канал 0).
triangles: Индексы вершин: по три на каждый треугольник.
vertexCount: Количество вершин (длина `vertices`).
Clear: Очищает вершины, нормали, UV и треугольники.
SetVertices: Задаёт вершины, копируя содержимое списка в массив `vertices`.
SetNormals: Задаёт нормали, копируя содержимое списка в массив `normals`.
SetUVs: Задаёт UV из списка; учитывается только `channel == 0`, остальные каналы игнорируются.
SetTriangles: Задаёт индексы треугольников (массив или список); номер `submesh` игнорируется.
RecalculateNormals: Пересчитывает гладкие нормали по вершинам: нормали граней вокруг вершины, взвешенные по площади.
RecalculateBounds: Заглушка: ничего не делает.
uv2: Второй канал текстурных координат (например, для лайтмапов или detail-карт).
bounds: Ограничивающий параллелепипед меша в локальных координатах.
reference: Внутренний идентификатор ресурса меша в движке.
UploadMeshData: Загружает геометрию меша на GPU и возвращает строковый ключ ресурса.
Apply: Применяет изменения массивов вершин/индексов на GPU и возвращает ключ ресурса.
Release: Освобождает ресурсы GPU, связанные с процедурным мешем.

@@ ZEngine.Texture2D
# sealed class Texture2D : AssetObject
summary: Двумерная текстура в памяти (массив пикселей RGBA 8 бит), создаваемая скриптом — например, в `ScriptedImporter`.
remarks: Пиксели хранятся снизу вверх: (0, 0) — левый нижний пиксель. `Apply` — заглушка (изменения применяются сразу к массиву в памяти). Объект не назначается напрямую рендерерам сцены; используется как `Material.mainTexture` в данных импортёра.
example: Процедурный градиент
```csharp
using ZEngine;

public static class GradientTexture
{
    public static Texture2D Create(int width, int height)
    {
        var tex = new Texture2D(width, height)
        {
            filterMode = FilterMode.Bilinear,
            wrapMode = TextureWrapMode.Clamp,
            mipmaps = false,
        };
        var pixels = new Color32[width * height];
        for (int y = 0; y < height; y++)
            for (int x = 0; x < width; x++)
                pixels[y * width + x] = Color.Lerp(Color.black, Color.red, x / (float)(width - 1));
        tex.SetPixels32(pixels);
        tex.Apply();
        return tex;
    }
}
```
members:
.ctor: Создаёт текстуру `width` x `height`, заполненную прозрачным чёрным; бросает `ArgumentException`, если размер не положителен.
sRGB: true, если данные в sRGB (цвет), false — линейные данные (например, нормали); по умолчанию true.
mipmaps: true, если нужны мип-уровни; по умолчанию true.
filterMode: Режим фильтрации текстуры; по умолчанию `Trilinear`.
wrapMode: Режим обработки координат вне 0..1; по умолчанию `Repeat`.
width: Ширина текстуры в пикселях.
height: Высота текстуры в пикселях.
LoadImage: Декодирует изображение PNG/JPEG/TGA/BMP из байтов, заменяя размер и содержимое; возвращает false при пустых данных или ошибке декодирования.
SetPixel: Задаёт цвет пикселя; (0, 0) — левый нижний. Координаты вне текстуры игнорируются.
GetPixel: Возвращает цвет пикселя; для координат вне текстуры — `default` (прозрачный чёрный).
SetPixels32: Копирует цвета в текстуру подряд, начиная с (0, 0), строка за строкой снизу вверх; лишние элементы отбрасываются.
GetPixels32: Возвращает копию всех пикселей (строка за строкой снизу вверх).
SetPixels: Задаёт пиксели из массива `Color` подряд (с округлением до 8 бит на канал); лишние элементы отбрасываются.
Apply: Заглушка: ничего не делает (изменения пикселей действуют сразу).

@@ ZEngine.FilterMode
# enum FilterMode
summary: Режим фильтрации текстуры при выборке.
members:
# Point = 0
Point: Без сглаживания — ближайший тексель (пиксельная графика).
# Bilinear = 1
Bilinear: Билинейная фильтрация внутри одного мип-уровня.
# Trilinear = 2
Trilinear: Билинейная фильтрация с плавным смешиванием соседних мип-уровней.

@@ ZEngine.TextureWrapMode
# enum TextureWrapMode
summary: Поведение текстурных координат за пределами 0..1.
members:
# Repeat = 0
Repeat: Текстура повторяется.
# Clamp = 1
Clamp: Координаты ограничиваются краем текстуры (крайние пиксели растягиваются).
# Mirror = 2
Mirror: Текстура повторяется с зеркальным отражением на каждом повторе.

@@ ZEngine.Shader
# static class Shader
summary: Глобальное состояние шейдеров: ключевые слова, выбирающие варианты всех пользовательских шейдеров, и глобальные значения свойств.
remarks: Значения свойств, заданные в материале или `MaterialPropertyBlock` рендерера, переопределяют глобальные. Целые передаются как `float`.
example: Глобальные параметры: ветер и ключевое слово
```csharp
using ZEngine;

public class WindController : MonoBehaviour
{
    public float strength = 1f;
    public bool glow;

    void Update()
    {
        // Доступно в шейдерах как _Wind и _WindDir.
        Shader.SetGlobalFloat("_Wind", strength);
        Shader.SetGlobalVector("_WindDir", new float4(1f, 0f, 0.3f, 0f));

        // Выбор варианта шейдера (#pragma multi_compile _ GLOW_ON).
        if (glow) Shader.EnableKeyword("GLOW_ON");
        else Shader.DisableKeyword("GLOW_ON");
    }
}
```
members:
EnableKeyword: Включает глобальное ключевое слово шейдера (`#pragma multi_compile`).
DisableKeyword: Отключает глобальное ключевое слово шейдера.
IsKeywordEnabled: true, если глобальное ключевое слово включено.
SetGlobalFloat: Задаёт глобальное числовое свойство шейдеров с указанным именем.
SetGlobalInt: Задаёт глобальное целое свойство (хранится как `float`).
SetGlobalVector: Задаёт глобальное свойство `float4`.
SetGlobalColor: Задаёт глобальное свойство `Color`.
SetGlobalTexture: Назначает глобальную текстуру шейдеров по имени (по `Texture` или ссылке на ассет).
ClearGlobalTexture: Сбрасывает глобальную текстуру по имени.
PropertyToID: Возвращает целочисленный идентификатор свойства шейдера по имени.

@@ ZEngine.ComputeShader
# sealed class ComputeShader
summary: Вычислительный шейдер (`.compute`): ядра, объявленные через `#pragma kernel`, запускаются на GPU методом `Dispatch`.
remarks: Требует графическое устройство: в пакетном режиме (batch mode) `supported` равно false, а `ComputeBuffer` создать нельзя. `Find` только создаёт обёртку и не проверяет существование ассета — ошибка проявится в `FindKernel`.
example: Запуск ядра и чтение результата
```csharp
using ZEngine;

public class ComputeDemo : MonoBehaviour
{
    void Start()
    {
        if (!ComputeShader.supported) return;

        ComputeShader cs = ComputeShader.Find("Assets/Shaders/Particles.compute");
        if (cs == null || !cs.HasKernel("CSMain")) return;

        int kernel = cs.FindKernel("CSMain");
        cs.GetKernelThreadGroupSizes(kernel, out uint x, out _, out _);

        const int count = 1024;
        var buffer = new ComputeBuffer(count, sizeof(float) * 4);
        cs.SetBuffer(kernel, "Result", buffer);
        cs.SetFloat("time", Time.time);
        cs.Dispatch(kernel, count / (int)x, 1, 1);

        var results = new float4[count];
        buffer.GetData(results);
        buffer.Release();
        Debug.Log($"Первый элемент: {results[0]}");
    }
}
```
members:
assetPath: Путь проекта или GUID, по которому найден шейдер.
supported: true, если есть графическое устройство с поддержкой вычислительных шейдеров (в пакетном режиме false).
Find: Возвращает обёртку над `.compute`-ассетом по пути проекта (`"Assets/Shaders/Blur.compute"`) или GUID; `null` для пустой строки.
FindKernel: Возвращает индекс ядра по имени; бросает `ArgumentException`, если ядра нет или шейдер не скомпилировался.
HasKernel: true, если ядро с таким именем найдено.
GetKernelThreadGroupSizes: Возвращает размеры группы потоков ядра (`numthreads`) по осям X, Y, Z.
SetFloat: Задаёт скалярную переменную `float` шейдера по имени.
SetFloats: Задаёт переменную-массив или вектор из нескольких `float`.
SetInt: Задаёт скалярную переменную `int` шейдера по имени.
SetInts: Задаёт переменную-массив или вектор из нескольких `int`.
SetBool: Задаёт булеву переменную (передаётся как 0/1).
SetVector: Задаёт переменную `float4` из `float4`.
SetMatrix: Задаёт матричную переменную `float4x4` из `float4x4`.
SetBuffer: Привязывает `ComputeBuffer` к буферу шейдера с указанным именем для данного ядра.
Dispatch: Запускает ядро на заданном числе групп потоков по X, Y, Z; при ошибке пишет сообщение в лог (исключения нет).

@@ ZEngine.ComputeBuffer
# sealed class ComputeBuffer
summary: Структурированный буфер в памяти GPU для обмена данными с вычислительными шейдерами.
remarks: Размер буфера — `count * stride` байт. Финализатор память не освобождает: вызывайте `Release()`/`Dispose()` (или `using`).
members:
.ctor: Создаёт буфер из `count` элементов по `stride` байт; `stride` должен быть кратен 4 и лежать в 4..2048. Бросает `ArgumentException` при неверных параметрах и `InvalidOperationException`, если нет графического устройства.
count: Количество элементов в буфере.
stride: Размер одного элемента в байтах.
IsValid: true, пока буфер создан и не освобождён.
SetData: Копирует массив в буфер (целиком или `count` элементов с `managedStart` в позицию `bufferStart` буфера); бросает `ArgumentException`, если данные не помещаются.
GetData: Копирует данные буфера в массив (целиком или `count` элементов с позиции `bufferStart` в `data` с `managedStart`); бросает `ArgumentException`, если диапазон вне буфера.
Release: Освобождает память GPU; повторный вызов безопасен, после него `IsValid()` возвращает false.
Dispose: То же, что `Release()`; позволяет использовать буфер в `using`.

@@ ZEngine.ParticleSystem
# sealed class ParticleSystem : Behaviour
summary: Система частиц: излучает частицы с заданными временем жизни, скоростью, размером и цветом.
remarks: Параметры в паре `...Min`/`...Max` выбираются случайно в этом диапазоне для каждой частицы. Остальные настройки (форма излучателя, текстура, режим смешивания, `maxParticles`, burst) доступны в Inspector. `Emit` создаёт частицы и у остановленной системы.
example: Взрыв частиц по требованию
```csharp
using ZEngine;

public class Explosion : MonoBehaviour
{
    ParticleSystem fx;

    void Start()
    {
        fx = GetComponent<ParticleSystem>();
        fx.loop = false;
        fx.emissionRate = 0f;              // выпускаем частицы только вручную
        fx.startLifetimeMin = 0.5f;
        fx.startLifetimeMax = 1.2f;
        fx.startSpeedMin = 2f;
        fx.startSpeedMax = 6f;
        fx.startColor = new Color(1f, 0.8f, 0.2f, 1f);
        fx.endColor = new Color(1f, 0.1f, 0f, 0f);
        fx.gravityModifier = 0.3f;
    }

    void OnTriggerEnter(Collider other)
    {
        fx.Emit(60);
        Debug.Log($"Частиц: {fx.particleCount}");
    }
}
```
members:
.ctor: Создаёт компонент `ParticleSystem`; обычно добавляется через меню GameObject → Particle System или `AddComponent`.
isPlaying: true, пока система излучает частицы (после `Play`, до `Stop` или конца нелупящейся длительности).
particleCount: Количество живых частиц.
emissionRate: Число частиц в секунду; по умолчанию 20.
duration: Длительность цикла излучения в секундах; по умолчанию 5.
loop: true, если излучение повторяется по окончании `duration`; по умолчанию true.
startLifetimeMin: Минимальное время жизни частицы в секундах; по умолчанию 1.
startLifetimeMax: Максимальное время жизни частицы в секундах; по умолчанию 2.
startSpeedMin: Минимальная начальная скорость частицы; по умолчанию 1.
startSpeedMax: Максимальная начальная скорость частицы; по умолчанию 3.
startSizeMin: Минимальный начальный размер частицы; по умолчанию 0.1.
startSizeMax: Максимальный начальный размер частицы; по умолчанию 0.2.
gravityModifier: Множитель мировой гравитации, действующей на частицы; 0 — без гравитации.
startColor: Цвет частицы в момент появления.
endColor: Цвет частицы в конце жизни (цвет плавно меняется от `startColor` к `endColor`).
Play: Запускает излучение с начала цикла (сбрасывает время системы и выпускает burst, если он задан).
Stop: Прекращает излучение; уже существующие частицы доживают, если `clear` равно false, и удаляются сразу при true.
Clear: Мгновенно удаляет все живые частицы, не останавливая излучение.
Emit: Немедленно создаёт `count` частиц (в пределах `maxParticles`), независимо от состояния `isPlaying`.

@@ ZEngine.Animator
# sealed class Animator : Behaviour
summary: Проигрывает анимации объекта: ведёт конечный автомат контроллера (состояния, переходы, слои) и параметры, управляющие переходами.
remarks: События клипов вызывают методы скриптов объекта по имени; параметр метода — `AnimationEvent`, `string`, `float` или `int` (либо без параметра). `SetBool` и `SetInteger` записывают значение как `float` (`GetBool`/`GetInteger` читают то же значение), поэтому параметры разных типов с одним именем в скрипте не различаются.
example: Параметры контроллера и триггер
```csharp
using ZEngine;

public class HeroAnimation : MonoBehaviour
{
    Animator anim;

    void Start() => anim = GetComponent<Animator>();

    void Update()
    {
        float move = math.abs(Input.GetAxis("Vertical"));
        anim.SetFloat("speed", move);
        anim.SetBool("running", move > 0.5f);

        if (Input.GetKeyDown(KeyCode.Space)) anim.SetTrigger("jump");
        if (Input.GetKeyDown(KeyCode.F)) anim.Play("Attack");
    }
}
```
example: Слой анимации с весом
```csharp
using ZEngine;

public class WaveLayer : MonoBehaviour
{
    Animator anim;

    void Start()
    {
        anim = GetComponent<Animator>();
        Debug.Log($"Слоёв: {anim.layerCount}");
    }

    void Update()
    {
        // Слой 1 накладывается на базовый; вес 0..1 управляется скриптом.
        if (anim.layerCount > 1)
        {
            float target = Input.GetKey(KeyCode.G) ? 1f : 0f;
            float w = math.movetowards(anim.GetLayerWeight(1), target, Time.deltaTime * 4f);
            anim.SetLayerWeight(1, w);
        }
        if (Input.GetKeyDown(KeyCode.G)) anim.Play("Wave", 1, 0f);
    }
}
```
members:
.ctor: Создаёт компонент `Animator`; обычно добавляется через `AddComponent<Animator>()` или в редакторе.
speed: Множитель скорости воспроизведения; по умолчанию 1.
controller: Ссылка на ассет контроллера (или одиночного клипа): `"builtin:..."` или GUID; присвоение GUID меняет контроллер во время игры.
layerCount: Количество слоёв контроллера (0, если контроллер не загружен).
currentStateName: Имя состояния, играющего в базовом слое; пустая строка до первого обновления.
normalizedTime: Нормализованное время текущего состояния (1.0 — один полный цикл клипа); 0, если состояния нет.
isInTransition: true, пока идёт перекрёстное затухание между состояниями.
Play: Мгновенно переключается на состояние `stateName` с нормализованным временем `normalizedTime` (в базовом слое или в слое `layer`); возвращает false, если такого состояния или слоя нет.
GetLayerWeight: Возвращает вес слоя; для базового слоя (0) всегда 1, для несуществующего слоя 0.
SetLayerWeight: Задаёт вес слоя (отрицательные значения обрезаются до 0); для базового слоя (0) и несуществующих слоёв игнорируется.
GetCurrentStateName: Возвращает имя текущего состояния указанного слоя; пустая строка, если слоя нет.
SetFloat: Задаёт числовой параметр контроллера.
GetFloat: Возвращает числовой параметр контроллера; 0, если параметра нет.
SetBool: Задаёт булев параметр контроллера (хранится как 1/0).
GetBool: Возвращает булев параметр (true, если значение не 0).
SetInteger: Задаёт целочисленный параметр контроллера.
GetInteger: Возвращает целочисленный параметр; 0, если параметра нет.
SetTrigger: Взводит триггер; он сбрасывается, когда его использует переход.
ResetTrigger: Сбрасывает триггер, не дожидаясь перехода.

@@ ZEngine.AnimationClip
# sealed class AnimationClip
summary: Описание анимационного клипа (`.anim`): ссылка на ассет, длительность и признак зацикливания; позволяет узнать эти данные из скрипта.
example: Узнать длительность клипа
```csharp
using ZEngine;

public class ClipInfo : MonoBehaviour
{
    void Start()
    {
        AnimationClip clip = AnimationClip.Find("Assets/Animations/Run.anim");
        if (clip == null)
        {
            Debug.LogWarning("Клип не найден");
            return;
        }
        Debug.Log($"{clip.reference}: {clip.length:F2} c, зацикленный: {clip.isLooping}");
    }
}
```
members:
reference: GUID ассета клипа.
length: Длительность клипа в секундах.
isLooping: true, если клип зациклен.
Find: Возвращает клип по пути проекта или GUID; `null`, если ассет не найден.

@@ ZEngine.AnimationEvent
# sealed class AnimationEvent
summary: Данные события анимационного клипа; передаётся в метод скрипта объекта, который клип вызывает по имени `functionName`.
example: Обработчик события клипа
```csharp
using ZEngine;

public class FootstepEvents : MonoBehaviour
{
    // Вызывается событием клипа с именем функции "OnFootstep".
    void OnFootstep(AnimationEvent e)
    {
        Debug.Log($"Шаг {e.stringParameter} на {e.time:F2} c, сила {e.floatParameter}, индекс {e.intParameter}");
    }

    // Вариант без объекта события: параметр — int, string или float.
    void OnStep(int foot) => Debug.Log($"Нога {foot}");
}
```
members:
.ctor: Создаёт пустое событие с нулевыми значениями.
time: Время события в клипе в секундах.
functionName: Имя вызываемого метода.
stringParameter: Строковый параметр события.
floatParameter: Числовой параметр события (`float`).
intParameter: Целочисленный параметр события.

@@ ZEngine.AudioSource
# sealed class AudioSource : Behaviour
summary: Источник звука: проигрывает аудиоклип в 2D или 3D, с настройкой громкости, высоты тона, затухания по расстоянию и группы микшера.
remarks: Клип и группа задаются строками (GUID ассета клипа и имя группы микшера), а не объектами. Когда активных источников больше лимита голосов (Project Settings → Audio), наименее важные по `priority` звучат беззвучно.
example: Воспроизведение клипа с пространственным звуком
```csharp
using ZEngine;

public class Beacon : MonoBehaviour
{
    public string clipGuid;      // GUID аудиоклипа из проекта
    AudioSource src;

    void Start()
    {
        src = GetComponent<AudioSource>();
        if (src == null) src = gameObject.AddComponent<AudioSource>();

        src.clip = clipGuid;
        src.loop = true;
        src.playOnAwake = false;
        src.volume = 0.8f;
        src.spatialBlend = 1f;                 // полностью 3D
        src.rolloffMode = AudioRolloffMode.Logarithmic;
        src.minDistance = 2f;
        src.maxDistance = 40f;
        src.Play();
    }

    void Update()
    {
        // Подстройка высоты тона по скорости времени.
        src.pitch = Time.timeScale;
    }
}
```
members:
.ctor: Создаёт компонент `AudioSource`; обычно добавляется через `AddComponent<AudioSource>()` или в редакторе.
volume: Громкость источника, 0..1; по умолчанию 1.
pitch: Множитель высоты тона и скорости воспроизведения; по умолчанию 1.
loop: true, если клип проигрывается по кругу.
playOnAwake: true, если источник начинает играть при входе в Play; по умолчанию true.
spatialBlend: Смешивание 2D и 3D: 0 — полностью 2D (без позиции), 1 — полностью 3D; по умолчанию 0.
clip: Ссылка на аудиоклип (GUID ассета); пустая строка, если клип не назначен.
group: Имя группы микшера (Project Settings → Audio), в которую направлен звук.
mute: true, если источник заглушён.
priority: Важность источника: 0 — самый важный, чем больше значение, тем менее важен; по умолчанию 128. При превышении лимита голосов наименее важные звучат беззвучно.
dopplerLevel: Сила эффекта Доплера; 0 — отключён, по умолчанию 1.
minDistance: Расстояние, до которого громкость не затухает; по умолчанию 1.
maxDistance: Расстояние, на котором затухание прекращается (при линейном режиме звук полностью затихает); по умолчанию 50.
rolloffMode: Режим затухания громкости с расстоянием: `Logarithmic`, `Linear` или `Custom`.
isPlaying: true, пока источник проигрывает клип.
Play: Начинает проигрывание назначенного клипа.
Stop: Останавливает проигрывание.
clipAsset: Назначенный ассет звукового клипа `AudioClip`.
ignoreListenerPause: Если `true`, источник продолжает играть при `AudioListener.pause = true`.
time: Текущая позиция воспроизведения в секундах.
Pause: Ставит воспроизведение источника на паузу.
UnPause: Возобновляет воспроизведение с позиции паузы.
PlayOneShot: Проигрывает клип поверх текущего источника с масштабом громкости `volumeScale`.
PlayClipAtPoint: Проигрывает одноразовый звук в заданной мировой точке `position`.

@@ ZEngine.AudioListener
# sealed class AudioListener : Behaviour
summary: Слушатель звука — «уши» сцены; определяет положение, с которого воспринимается 3D-звук. Статическое свойство `volume` задаёт общую громкость игры.
members:
.ctor: Создаёт компонент `AudioListener`; обычно висит на главной камере.
volume: Общая (мастер) громкость всей игры, 0..1; по умолчанию 1.
pause: Ставит на паузу или возобновляет воспроизведение всех источников (кроме `ignoreListenerPause`).

@@ ZEngine.AudioMixer
# static class AudioMixer
summary: Доступ к микшеру проекта (Project Settings → Audio) из скриптов: громкости групп, снапшоты и параметры эффектов.
example: Снапшот паузы и управление громкостью группы
```csharp
using ZEngine;

public class AudioControl : MonoBehaviour
{
    bool paused;

    void Update()
    {
        if (Input.GetKeyDown(KeyCode.Escape))
        {
            paused = !paused;
            // Плавный переход ко всем значениям снапшота за 0.5 с.
            AudioMixer.TransitionToSnapshot(paused ? "Paused" : "Normal", 0.5f);
        }

        if (Input.GetKeyDown(KeyCode.M))
        {
            float v = AudioMixer.GetVolume("Music");
            AudioMixer.SetVolume("Music", v > 0.5f ? 0f : 1f);
        }

        // Экспортированный параметр микшера или ключ "Группа.volume".
        AudioMixer.SetFloat("MusicCutoff", paused ? 800f : 22000f);
    }
}
```
members:
SetVolume: Задаёт множитель громкости (линейный) группы микшера по имени поверх значения самого микшера.
GetVolume: Возвращает множитель громкости группы; 1, если не менялся.
TransitionToSnapshot: Плавно переводит все значения микшера к снапшоту за `seconds` секунд; возвращает false, если снапшота нет.
SetFloat: Задаёт экспортированный параметр микшера по имени либо значение по ключу (`"Группа.volume"` в дБ, `"Группа.<индекс эффекта>.<параметр>"`); возвращает false, если параметра нет.
GetFloat: Читает экспортированный параметр микшера или значение по ключу; возвращает false (а `value` — NaN), если параметра нет.

@@ ZEngine.AudioReverbZone
# sealed class AudioReverbZone : Behaviour
summary: Зона реверберации: применяет реверберацию ко всему звуку, пока слушатель находится внутри зоны; к границе эффект затухает.
members:
.ctor: Создаёт компонент `AudioReverbZone`; обычно добавляется в редакторе или через `AddComponent`.
minDistance: Радиус, внутри которого реверберация действует в полную силу; по умолчанию 10.
maxDistance: Радиус, за которым реверберации нет; между `minDistance` и `maxDistance` эффект плавно затухает. По умолчанию 15.
roomSize: Размер помещения 0..1: чем больше, тем дольше хвост реверберации; по умолчанию 0.7.
damping: Демпфирование высоких частот 0..1; по умолчанию 0.5.
wet: Доля обработанного (реверберированного) сигнала в смеси; по умолчанию 0.4.

@@ ZEngine.AudioRolloffMode
# enum AudioRolloffMode
summary: Режим затухания громкости `AudioSource` с расстоянием между `minDistance` и `maxDistance`.
members:
# Logarithmic = 0
Logarithmic: Логарифмическое затухание: громкость быстро падает вблизи источника и медленнее вдали.
# Linear = 1
Linear: Линейное затухание от `minDistance` до `maxDistance`.
# Custom = 2
Custom: Пользовательская кривая затухания.

@@ ZEngine.Gizmos
# static class Gizmos
summary: Рисование отладочных линий и фигур в окне Scene из `OnDrawGizmos`, `OnDrawGizmosSelected` и методов `[DrawGizmo]`.
remarks: Рисует только в редакторе и только во время этих обратных вызовов; в остальное время и в плеере вызовы игнорируются. Все фигуры строятся из линий: «сплошные» `DrawCube`/`DrawSphere` — плотный каркас, а не заливка. Перед каждым обратным вызовом `color` и `matrix` сбрасываются.
example: Гизмо радиуса и зоны обзора
```csharp
using ZEngine;

public class Sentry : MonoBehaviour
{
    public float radius = 5f;
    public float fov = 60f;

    void OnDrawGizmos()
    {
        Gizmos.color = Color.yellow;
        Gizmos.DrawWireSphere(transform.position, radius);
    }

    void OnDrawGizmosSelected()
    {
        // Рисуем в локальных координатах объекта: конус зрения вдоль +Z.
        Gizmos.matrix = float4x4.TRS(transform.position, transform.rotation, new float3(1f));
        Gizmos.color = new Color(1f, 0.3f, 0.3f, 1f);
        Gizmos.DrawFrustum(float3.zero, fov, radius, 0.5f, 1.7f);
        Gizmos.DrawRay(float3.zero, math.forward() * radius);
    }
}
```
members:
color: Цвет, которым рисуются последующие линии; по умолчанию белый.
matrix: Матрица, применяемая к точкам фигур (локальные координаты в мировые); по умолчанию единичная.
enabled: true, если в данный момент идёт сбор гизмо (внутри обратных вызовов отрисовки в редакторе).
DrawLine: Рисует отрезок между двумя точками.
DrawRay: Рисует отрезок из точки `from` в направлении `direction` (длина вектора = длина отрезка) или луч `Ray` длиной `direction`.
DrawLineList: Рисует отрезки попарно: (p0, p1), (p2, p3)…; лишняя последняя точка игнорируется.
DrawLineStrip: Рисует ломаную через точки; при `looped` замыкает её от последней точки к первой.
DrawWireCube: Рисует каркас прямоугольного параллелепипеда с центром `center` и размерами `size`.
DrawCube: Рисует параллелепипед плотным каркасом (линии-сетка вместо заливки).
DrawWireSphere: Рисует каркас сферы тремя окружностями по осям.
DrawSphere: Рисует сферу плотным каркасом (линии-сетка вместо заливки).
DrawWireDisc: Рисует окружность радиуса `radius` с центром `center` в плоскости с нормалью `normal`.
DrawFrustum: Рисует усечённую пирамиду камеры из точки `center` вдоль +Z (в пространстве `matrix`): `fov` в градусах, `minRange`/`maxRange` — расстояния плоскостей, `aspect` — ширина к высоте.
DrawIcon: Рисует небольшой крест-маркер в точке `center` (имя иконки и `allowScaling` игнорируются).

@@ ZEngine.GUI
# static class GUI
summary: Общее состояние IMGUI: признак изменения значения и признак доступности виджетов `GUILayout`/`EditorGUILayout`.
remarks: IMGUI работает только в редакторе (`OnGUI` окон, инспекторов, оверлеев); в плеере вызовы виджетов ничего не рисуют и возвращают переданное значение.
members:
changed: true, если какой-либо виджет изменил значение в текущем проходе (см. `EditorGUI.BeginChangeCheck`/`EndChangeCheck`).
enabled: Если false, последующие виджеты рисуются неактивными; по умолчанию true.

@@ ZEngine.GUILayout
# static class GUILayout
summary: Виджеты IMGUI с автоматической раскладкой: метки, кнопки, поля ввода, слайдеры, прокрутка и группы; используется в `OnGUI` окон и инспекторов редактора.
remarks: Работает только в редакторе (в плеере вызовы ничего не рисуют и возвращают переданное значение). Из опций раскладки учитываются ширина (`Width`, `MinWidth`, `MaxWidth`), `ExpandWidth` и высота прокрутки (`Height`); `FlexibleSpace`, `ExpandHeight` ничего не делают.
example: Простая панель в окне редактора
```csharp
using ZEngine;

public class PanelDrawer
{
    string playerName = "Hero";
    float volume = 0.5f;
    int tab;
    float2 scroll;

    // Вызывается из OnGUI окна редактора или инспектора.
    public void Draw()
    {
        tab = GUILayout.Toolbar(tab, new[] { "Общее", "Звук" });
        if (tab == 0)
        {
            playerName = GUILayout.TextField(playerName, GUILayout.Width(200));
            GUILayout.BeginHorizontal();
            if (GUILayout.Button("OK")) Log("OK: " + playerName);
            GUILayout.Space(8);
            GUILayout.Label("Имя игрока");
            GUILayout.EndHorizontal();
        }
        else
        {
            volume = GUILayout.HorizontalSlider(volume, 0f, 1f);
            scroll = GUILayout.BeginScrollView(scroll, GUILayout.Height(80));
            for (int i = 0; i < 10; i++) GUILayout.Label("Строка " + i);
            GUILayout.EndScrollView();
        }
    }

    static void Log(string s) => Debug.Log(s);
}
```
members:
Label: Выводит текстовую метку (строка или `GUIContent`).
Box: Выводит блок с текстом (в этой реализации отображается как метка).
Button: Рисует кнопку; возвращает true в кадре, когда она нажата.
Toggle: Рисует переключатель с подписью `text`; возвращает новое значение.
TextField: Рисует однострочное поле ввода; возвращает введённый текст.
TextArea: Рисует многострочное поле ввода (4 строки); возвращает введённый текст.
HorizontalSlider: Рисует горизонтальный слайдер от `leftValue` до `rightValue`; возвращает текущее значение.
Toolbar: Рисует ряд кнопок-вкладок; возвращает индекс выбранной.
Space: Добавляет пустой отступ в `pixels` пикселей.
FlexibleSpace: Заглушка: ничего не делает.
BeginHorizontal: Начинает группу, элементы которой выводятся в строку; закрывается `EndHorizontal`.
EndHorizontal: Заканчивает горизонтальную группу.
BeginVertical: Начинает вертикальную группу элементов; закрывается `EndVertical`.
EndVertical: Заканчивает вертикальную группу.
BeginScrollView: Начинает прокручиваемую область (высота берётся из `Height`); возвращает новое положение прокрутки.
EndScrollView: Заканчивает прокручиваемую область.
Width: Опция раскладки: фиксированная ширина в пикселях.
MinWidth: Опция раскладки: ширина в пикселях (в этой реализации действует как фиксированная).
MaxWidth: Опция раскладки: ширина в пикселях (в этой реализации действует как фиксированная).
Height: Опция раскладки: фиксированная высота в пикселях (учитывается в `BeginScrollView`).
MinHeight: Опция раскладки: высота в пикселях (учитывается в `BeginScrollView`).
MaxHeight: Опция раскладки: высота в пикселях (учитывается в `BeginScrollView`).
ExpandWidth: Опция раскладки: растягивать элемент на всю доступную ширину.
ExpandHeight: Опция раскладки: заглушка, не имеет эффекта.

@@ ZEngine.GUILayoutOption
# sealed class GUILayoutOption
summary: Опция раскладки виджета `GUILayout` (ширина, высота, растягивание); создаётся статическими методами `GUILayout.Width`, `GUILayout.Height` и т. п.
members:
.ctor: Создаёт пустую опцию без ограничений; на практике опции получают через фабрики `GUILayout.Width` и др.

@@ ZEngine.GUIContent
# class GUIContent
summary: Содержимое виджета IMGUI: текст и всплывающая подсказка.
members:
.ctor: Создаёт содержимое: пустое, с текстом `text` или с текстом и подсказкой `tooltip` (`null` заменяется пустой строкой).
text: Отображаемый текст.
tooltip: Текст всплывающей подсказки.
none: Пустое содержимое (новый экземпляр без текста и подсказки).
operator Implicit: Неявно создаёт `GUIContent` из строки, поэтому строку можно передавать везде, где ожидается `GUIContent`.

@@ ZEngine.Tile
# class Tile : TileBase
summary: Тайл-ассет (`.tile`) для `Tilemap`: простой, с правилами или анимированный; может быть загружен из проекта или создан во время игры.
example: Создание тайла во время игры
```csharp
using ZEngine;
using ZEngine.Tilemaps;

public class TileSpawner : MonoBehaviour
{
    public Tilemap map;

    void Start()
    {
        // Загрузка готового ассета.
        Tile floor = Tile.Load("Assets/Tiles/Floor.tile");

        // Тайл из листа спрайтов 4x4, кадр 5, с коллайдером по форме спрайта.
        Tile wall = Tile.Create("Assets/Sprites/Walls.png", 4, 4, 5, Tile.ColliderType.Sprite);

        for (int x = 0; x < 8; x++)
        {
            map.SetTile(new int3(x, 0, 0), floor);
            map.SetTile(new int3(x, 1, 0), wall);
        }
    }
}
```
members:
kind: Вид тайла: простой, с правилами или анимированный.
colliderType: Тип коллайдера, который тайл создаёт для `TilemapCollider2D`.
color: Цвет-оттенок тайла.
spriteSheet: Ссылка (GUID) на текстуру-лист спрайтов тайла.
Load: Загружает `.tile`-ассет по пути проекта или GUID; `null`, если ассет не найден.
Create: Создаёт в рантайме простой тайл, показывающий ячейку `frame` листа спрайтов `spriteSheet` (путь или GUID) с сеткой `columns` x `rows`; по умолчанию 1x1, кадр 0, коллайдер `Sprite`, белый цвет.

@@ ZEngine.Tile.ColliderType
# NESTED enum Tile.ColliderType
summary: Какой коллайдер тайл создаёт для `TilemapCollider2D`.
members:
None: Без коллайдера.
Sprite: Коллайдер по форме спрайта тайла.
Grid: Коллайдер размером с ячейку сетки.

@@ ZEngine.TileBase
# abstract class TileBase
summary: Базовый класс тайлов; хранит ссылку на ассет и имя. Все тайлы, принимаемые `Tilemap`, наследуются от него.
remarks: Сериализуемые поля `TileBase`/`Tile` в скриптах назначаются в Inspector перетаскиванием `.tile` из Project.
members:
.ctor: Создаёт тайл со ссылкой на ассет `reference` (вызывается наследниками).
reference: Ссылка (GUID) на ассет тайла.
name: Имя тайла (у созданного `Tile.Create` — `"Runtime Tile"`).
ToString: Возвращает `name`, а если оно пустое — `reference`.

@@ ZEngine.TileKind
# enum TileKind
summary: Вид тайл-ассета.
members:
# Simple = 0
Simple: Простой тайл с одним спрайтом.
# Rule = 1
Rule: Тайл с правилами (авто-тайлинг по соседним ячейкам).
# Animated = 2
Animated: Анимированный тайл (смена кадров).

@@ ZEngine.Grid
# sealed class Grid : GridLayout
summary: Сетка, задающая размер, зазор и расположение ячеек (прямоугольная, гексагональная, изометрическая) для дочерних `Tilemap`.
members:
.ctor: Создаёт компонент `Grid`; обычно создаётся командой GameObject → 2D Object → Tilemap.

@@ ZEngine.GridLayout
# class GridLayout : Behaviour
summary: Базовый класс сеток: параметры ячейки и преобразования между мировыми координатами и ячейками.
remarks: Для `Tilemap` параметры ячейки берутся у `Grid` в родителях. Преобразования учитывают трансформ самого объекта (тайлы живут в пространстве слоя). Ячейки двумерные: `z` всегда 0.
example: Ячейка под курсором мыши
```csharp
using ZEngine;
using ZEngine.Tilemaps;

public class CellCursor : MonoBehaviour
{
    public Tilemap map;
    public Transform marker;

    void Update()
    {
        Ray ray = Camera.main.ScreenPointToRay(Input.mousePosition);
        var plane = new Plane(math.forward(), float3.zero);   // плоскость XY
        if (!plane.Raycast(ray, out float t)) return;

        int3 cell = map.WorldToCell(ray.GetPoint(t));
        marker.position = map.GetCellCenterWorld(cell);
        Debug.Log($"Ячейка {cell}, тайл: {map.GetTile(cell)}");
    }
}
```
members:
.ctor: Создаёт компонент; используйте наследников `Grid` и `Tilemap`.
cellSize: Размер ячейки в мировых единицах.
cellGap: Зазор между ячейками.
cellLayout: Расположение ячеек: прямоугольное, гексагональное или изометрическое.
WorldToCell: Возвращает ячейку, в которую попадает мировая точка.
LocalToCell: Возвращает ячейку для точки в локальных координатах объекта.
GetCellCenterWorld: Возвращает центр ячейки в мировых координатах.
GetCellCenterLocal: Возвращает центр ячейки в локальных координатах объекта.
CellToWorld: Возвращает мировую позицию ячейки: для прямоугольной сетки — её левый нижний угол, для остальных раскладок — центр.
CellToLocal: Возвращает локальную позицию ячейки (угол или центр, как в `CellToWorld`).

@@ ZEngine.GridLayout.CellLayout
# NESTED enum GridLayout.CellLayout
summary: Расположение ячеек сетки.
members:
Rectangle: Прямоугольная сетка.
Hexagon: Гексагональная сетка (ориентация ячеек как у `Hexagon` в Unity).
Isometric: Изометрическая сетка (ромбовидные ячейки).
HexagonFlat: Гексагональная сетка с «плоской» ориентацией ячеек (flat-top).

@@ ZEngine.Tilemaps.Tilemap
# sealed class Tilemap : GridLayout
summary: Слой тайлов: хранит тайлы по целочисленным ячейкам и позволяет их читать, ставить, заливать и красить.
remarks: Ячейки хранятся в пространстве объекта слоя: смещение слоя смещает тайлы. Позиция — `int3`, но координата `z` игнорируется (плоская карта). `CompressBounds`, `RefreshAllTiles` и `RefreshTile` — заглушки: границы считаются по занятым ячейкам автоматически, обновление не требуется.
example: Заполнение области и копание
```csharp
using ZEngine;
using ZEngine.Tilemaps;

public class Digger : MonoBehaviour
{
    public Tilemap map;
    public TileBase rock;      // ассет .tile, назначается в Inspector

    void Start()
    {
        // Прямоугольник ячеек от (-10, -5) до (10, -1) относительно (0, 0).
        map.BoxFill(int3.zero, rock, -10, -5, 10, -1);
        Debug.Log($"Тайлов: {map.GetUsedTilesCount()}, границы: {map.cellBounds}");
    }

    void Update()
    {
        int3 cell = map.WorldToCell(transform.position + math.down());
        if (Input.GetKeyDown(KeyCode.Space) && map.HasTile(cell))
            map.SetTile(cell, null);      // null удаляет тайл
    }
}
```
example: Окраска и поворот ячеек
```csharp
using ZEngine;
using ZEngine.Tilemaps;

public class TileEffects : MonoBehaviour
{
    public Tilemap map;

    void Start()
    {
        var p = new int3(2, 3, 0);
        map.SetColor(p, new Color(1f, 0.5f, 0.5f, 1f));
        map.SetTileOrientation(p, 1, flipX: true);          // поворот на 90° и отражение

        (int turns, bool flipX, bool flipY) = map.GetTileOrientation(p);
        Debug.Log($"Поворотов: {turns}, flipX: {flipX}, flipY: {flipY}, цвет: {map.GetColor(p)}");
    }
}
```
members:
.ctor: Создаёт компонент `Tilemap`; обычно создаётся командой GameObject → 2D Object → Tilemap.
color: Цвет-оттенок всего слоя.
animationFrameRate: Скорость смены кадров анимированных тайлов, кадров в секунду; по умолчанию 1.
tileAnchor: Смещение точки привязки тайлов внутри ячейки.
layoutGrid: Компонент `Grid` в этом объекте или родителях; `null`, если его нет.
cellBounds: Границы занятых ячеек как `BoundsInt` (по `z` размер 1); пустые границы, если тайлов нет.
SetTile: Ставит тайл в ячейку; `null` удаляет тайл.
SetTiles: Ставит набор тайлов по массивам позиций и тайлов (длина берётся по меньшему массиву); `null`-элементы удаляют тайлы.
GetTile: Возвращает тайл ячейки (в обобщённой версии — приведённый к `T`, иначе `null`); `null`, если ячейка пуста.
HasTile: true, если в ячейке есть тайл.
BoxFill: Заполняет прямоугольник ячеек тайлом (или очищает при `null`); границы `startX..endX`, `startY..endY` задаются относительно `position`.
FloodFill: Заливает тайлом связную область, начиная с ячейки `position`.
SwapTile: Заменяет все тайлы `changeTile` в слое на `newTile`.
ClearAllTiles: Удаляет все тайлы слоя.
GetUsedTilesCount: Возвращает количество занятых ячеек.
CompressBounds: Заглушка: ничего не делает (границы считаются автоматически).
RefreshAllTiles: Заглушка: ничего не делает.
RefreshTile: Заглушка: ничего не делает.
GetColor: Возвращает цвет ячейки; белый, если ячейка пуста или цвет не задан.
SetColor: Задаёт цвет отдельной ячейки.
SetTileOrientation: Задаёт ориентацию тайла в ячейке: поворот на `quarterTurns` четвертей оборота против часовой стрелки (значение берётся по модулю 4) и отражения по X и Y.
GetTileOrientation: Возвращает ориентацию тайла в ячейке: число четвертей оборота (0..3), отражение по X и по Y.
SetTransformMatrix: Задаёт ориентацию тайла матрицей: учитывается только поворот на кратный 90° угол и отражение (масштаб и смещение игнорируются).

@@ ZEngine.Tilemaps.TilemapCollider2D
# sealed class TilemapCollider2D : Collider2D
summary: Коллайдер 2D для `Tilemap`: превращает ячейки слоя в статические коллайдеры (тип определяется `Tile.colliderType`).
members:
.ctor: Создаёт компонент `TilemapCollider2D`; добавляется на объект с `Tilemap`.

@@ ZEngine.Tilemaps.TilemapRenderer
# sealed class TilemapRenderer : Behaviour
summary: Рендерер слоя `Tilemap`: определяет порядок сортировки при отрисовке.
members:
.ctor: Создаёт компонент `TilemapRenderer`; добавляется на объект с `Tilemap`.
sortingLayerName: Имя слоя сортировки, в котором рисуется тайлмап.
sortingOrder: Порядок внутри слоя сортировки: больше — рисуется поверх.
