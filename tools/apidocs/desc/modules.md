@@ ZEngine.AI.NavMesh
# static class NavMesh
summary: Статический класс запросов к навигационной сетке (NavMesh) сцены: поиск пути, ближайшей точки на сетке, проверка проходимости по прямой и работа со стоимостью областей.
remarks: Подсистема навигации состоит из пяти частей: `NavMeshSurface` запекает проходимое пространство в сетку (Bake в Inspector или `BuildNavMesh()` из скрипта), `NavMeshAgent` ходит по сетке, `NavMeshObstacle` вырезает в ней проходы, `OffMeshLink` соединяет несвязанные участки (прыжок, лестница), а `NavMesh` отвечает на запросы. Области навигации нумеруются с нуля (0 — Walkable, 1 — Not Walkable, 2 — Jump, всего до 32), а маска областей — битовая (`1 << area`); `NavMesh.AllAreas` включает все. Сетки подключаются к сцене при запуске игры, поэтому запросы рассчитаны на Play Mode; все вызовы синхронные, координаты мировые.
example: Запросы к сетке: ближайшая точка, длина пути, проходимость по прямой
```csharp
using ZEngine;
using ZEngine.AI;

public class NavQueries : MonoBehaviour
{
    public float3 desired;
    public float3 goal;

    void Start()
    {
        // Ближайшая точка сетки не дальше 5 м от желаемой позиции.
        if (NavMesh.SamplePosition(desired, out NavMeshHit hit, 5f, NavMesh.AllAreas))
            transform.position = hit.position;

        // Длина пути до цели (только если цель достижима).
        var path = new NavMeshPath();
        if (NavMesh.CalculatePath(transform.position, goal, NavMesh.AllAreas, path) &&
            path.status == NavMeshPathStatus.PathComplete)
        {
            float length = 0f;
            for (int i = 1; i < path.corners.Length; i++)
                length += math.distance(path.corners[i - 1], path.corners[i]);
            Debug.Log($"Путь: {length:F1} м, углов: {path.corners.Length}");
        }

        // true — прямой путь по сетке заблокирован; edge.position — точка остановки.
        if (NavMesh.Raycast(transform.position, goal, out NavMeshHit edge, NavMesh.AllAreas))
            Debug.Log($"Прямой путь упирается в {edge.position}");
    }
}
```
members:
# public const int AllAreas = -1
AllAreas: Маска областей, включающая все области навигации (`-1`: установлены все биты).
# public static bool CalculatePath(float3 sourcePosition, float3 targetPosition, int areaMask, NavMeshPath path)
CalculatePath: Строит путь по навигационной сетке от `sourcePosition` до `targetPosition` и записывает углы и статус в `path`; `areaMask` — битовая маска допустимых областей. Возвращает `true`, если найден путь хотя бы с одним углом (`PathComplete` или `PathPartial`); если цель недостижима, строится частичный путь к ближайшей достижимой точке.
# public static bool SamplePosition(float3 sourcePosition, out NavMeshHit hit, float maxDistance, int areaMask)
SamplePosition: Ищет ближайшую точку навигационной сетки к `sourcePosition` в радиусе `maxDistance` среди областей из `areaMask`. Возвращает `true` и заполняет `hit` (`position`, `distance`, `mask`), если точка найдена.
# public static bool Raycast(float3 sourcePosition, float3 targetPosition, out NavMeshHit hit, int areaMask)
Raycast: Трассирует прямую по навигационной сетке от `sourcePosition` к `targetPosition`. Возвращает `true`, если прямая заблокирована (край сетки, вырезанный участок или запрещённая область), и тогда `hit.position` — точка остановки; `false`, если прямая проходима целиком. Если начало не лежит на сетке, возвращается `true` с позицией начала.
# public static int GetAreaFromName(string areaName)
GetAreaFromName: Возвращает индекс области навигации по имени из настроек проекта или `-1`, если такой области нет.
# public static float GetAreaCost(int areaIndex)
GetAreaCost: Возвращает стоимость прохода по области `areaIndex` с учётом переопределения через `SetAreaCost` (по умолчанию — значение из настроек проекта).
# public static void SetAreaCost(int areaIndex, float cost)
SetAreaCost: Переопределяет стоимость области `areaIndex` для всех агентов и запросов; настройки проекта не меняются. Новая стоимость учитывается при следующих расчётах путей.

@@ ZEngine.AI.NavMeshAgent
# sealed class NavMeshAgent : Component
summary: Компонент агента, который сам перемещает объект по навигационной сетке к заданной цели, огибая препятствия и других агентов.
remarks: Агент каждый кадр обновляет позицию и поворот `Transform` (это отключается через `updatePosition` и `updateRotation`). Путь строится сразу при `SetDestination`, поэтому `pathPending` всегда `false`; при изменении сетки (вырезание препятствий) путь перестраивается, если включён `autoRepath`. Желаемой скорости отдельно нет: `desiredVelocity` равно `velocity`. Агент работает только в Play Mode и только на запечённой сетке (`NavMeshSurface`).
example: Патрулирование по точкам
```csharp
using ZEngine;
using ZEngine.AI;

public class Patrol : MonoBehaviour
{
    public Transform[] points;
    NavMeshAgent agent;
    int index;

    void Start()
    {
        agent = GetComponent<NavMeshAgent>();
        agent.autoBraking = false;   // не замедляться у точек
        agent.speed = 3f;
        GoNext();
    }

    void Update()
    {
        // Почти дошли до текущей точки — выбираем следующую.
        if (!agent.pathPending && agent.remainingDistance < 0.5f) GoNext();
    }

    void GoNext()
    {
        if (points == null || points.Length == 0) return;
        agent.SetDestination(points[index].position);
        index = (index + 1) % points.Length;
    }
}
```
example: Преследование цели с остановкой на дистанции
```csharp
using ZEngine;
using ZEngine.AI;

public class Chaser : MonoBehaviour
{
    public Transform target;
    public float attackRange = 2f;
    NavMeshAgent agent;

    void Awake() => agent = GetComponent<NavMeshAgent>();

    void Update()
    {
        if (target == null) return;
        float distance = math.distance(transform.position, target.position);
        agent.isStopped = distance <= attackRange;     // в зоне атаки стоим
        if (!agent.isStopped) agent.SetDestination(target.position);
        if (agent.pathStatus == NavMeshPathStatus.PathInvalid)
            Debug.Log("Цель недостижима");
    }
}
```
members:
# public NavMeshAgent()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<NavMeshAgent>()` или в Inspector.
# public float speed { get; set; }
speed: Максимальная скорость движения, м/с. По умолчанию 3.5.
# public float angularSpeed { get; set; }
angularSpeed: Максимальная скорость поворота, градусов в секунду. По умолчанию 120.
# public float acceleration { get; set; }
acceleration: Максимальное ускорение, м/с². По умолчанию 8.
# public float stoppingDistance { get; set; }
stoppingDistance: Расстояние до цели, на котором агент останавливается, м. По умолчанию 0.
# public bool autoBraking { get; set; }
autoBraking: Если `true` (по умолчанию), агент замедляется при подходе к цели; при `false` идёт на полной скорости до конца пути (удобно для патрулирования).
# public float radius { get; set; }
radius: Радиус агента, м; учитывается при обходе других агентов и препятствий. По умолчанию 0.5.
# public float height { get; set; }
height: Высота агента, м; половина высоты используется как допуск при определении `isOnNavMesh`. По умолчанию 2.
# public float baseOffset { get; set; }
baseOffset: Вертикальное смещение объекта относительно поверхности сетки, м: позиция на сетке равна позиции объекта минус `baseOffset` по Y. По умолчанию 0.
# public int avoidancePriority { get; set; }
avoidancePriority: Приоритет обхода: чем меньше число, тем важнее агент и тем меньше он уступает дорогу другим. По умолчанию 50.
# public int areaMask { get; set; }
areaMask: Битовая маска областей (`1 << area`), по которым агент может ходить. По умолчанию `-1` — все области.
# public bool updatePosition { get; set; }
updatePosition: Если `true` (по умолчанию), агент сам обновляет позицию объекта; при `false` позиция рассчитывается в `nextPosition`, а объект остаётся на месте.
# public bool updateRotation { get; set; }
updateRotation: Если `true` (по умолчанию), агент поворачивает объект по направлению движения.
# public bool autoTraverseOffMeshLink { get; set; }
autoTraverseOffMeshLink: Если `true` (по умолчанию), агент сам проходит `OffMeshLink`; при `false` он ждёт на связи вызова `CompleteOffMeshLink()`.
# public bool autoRepath { get; set; }
autoRepath: Если `true` (по умолчанию), агент перестраивает путь, когда сетка изменилась (например, вырезано препятствие).
# public bool hasPath { get; }
hasPath: `true`, если у агента есть цель и построенный путь с углами.
# public bool pathPending { get; }
pathPending: Всегда `false`: путь вычисляется сразу в `SetDestination`.
# public float remainingDistance { get; }
remainingDistance: Оставшаяся длина пути до цели, м (по углам пути от текущей позиции); `Infinity`, если цели нет.
# public bool isStopped { get; set; }
isStopped: Если `true`, агент остановлен и не движется по пути (цель и путь сохраняются); `false` возобновляет движение.
# public NavMeshPathStatus pathStatus { get; }
pathStatus: Статус текущего пути: `PathComplete`, `PathPartial` (цель недостижима, путь ведёт к ближайшей достижимой точке) или `PathInvalid`.
# public float3 velocity { get; }
velocity: Текущая скорость агента в мировых координатах, м/с.
# public float3 desiredVelocity { get; }
desiredVelocity: Желаемая скорость; в текущей реализации совпадает с `velocity`.
# public bool isOnOffMeshLink { get; }
isOnOffMeshLink: `true`, пока агент проходит `OffMeshLink`.
# public bool isOnNavMesh { get; }
isOnNavMesh: `true`, если агент стоит на навигационной сетке (в пределах половины своей высоты).
# public float3 destination { get; set; }
destination: Текущая цель в мировых координатах; присваивание равносильно `SetDestination`.
# public float3 nextPosition { get; }
nextPosition: Позиция агента на сетке, рассчитанная навигацией (без `baseOffset`); при `updatePosition = false` объект на неё не переставляется.
# public float3 steeringTarget { get; }
steeringTarget: Ближайший угол пути, к которому агент движется сейчас; без пути — `nextPosition`.
# public NavMeshPath path { get; }
path: Копия текущего пути агента (`NavMeshPath`) с углами и статусом; каждое обращение создаёт новый объект.
# public bool SetDestination(float3 target)
SetDestination: Задаёт цель и сразу строит путь. Возвращает `true`, если путь найден; при `false` путь сбрасывается, а `pathStatus` становится `PathInvalid`.
# public bool CalculatePath(float3 targetPosition, NavMeshPath p)
CalculatePath: Строит путь от позиции агента до `targetPosition` с учётом `areaMask` агента и записывает его в `p`, не меняя цель агента. Возвращает `true`, если путь найден.
# public void ResetPath()
ResetPath: Сбрасывает цель и текущий путь; агент останавливается.
# public bool Warp(float3 newPosition)
Warp: Мгновенно переносит агента в `newPosition` (по высоте прижимает к сетке), сбрасывает скорость, цель и путь. Возвращает `true` при успехе.
# public void Move(float3 offset)
Move: Сдвигает агента на `offset` (мировые координаты), не позволяя выйти за границу сетки; цель и путь не меняются.
# public void CompleteOffMeshLink()
CompleteOffMeshLink: Завершает проход по `OffMeshLink`: переносит агента в конец связи и продолжает путь. Нужен при `autoTraverseOffMeshLink = false`.
# public void SetAreaCost(int areaIndex, float cost)
SetAreaCost: Задаёт стоимость области `areaIndex`; вызывает `NavMesh.SetAreaCost` и действует глобально, а не только для этого агента.
updateUpAxis: Ориентирует ось вверх агента по нормали поверхности (для 2D-режима или наклонов).

@@ ZEngine.AI.NavMeshHit
# struct NavMeshHit
summary: Результат запросов `NavMesh.SamplePosition` и `NavMesh.Raycast`.
members:
# public float3 position
position: Найденная точка на сетке (мировые координаты) или точка, в которой остановился луч.
# public float3 normal
normal: Нормаль поверхности; в текущей реализации всегда `math.up()`.
# public float distance
distance: Расстояние от исходной точки до `position`, м.
# public int mask
mask: Битовая маска области найденной точки (`1 << индекс области`).
# public bool hit
hit: `true`, если запрос что-то нашёл (для `Raycast` — луч остановлен препятствием).

@@ ZEngine.AI.NavMeshObstacle
# sealed class NavMeshObstacle : Component
summary: Препятствие для навигации: объём, который агенты обходят и, при включённом `carving`, вырезают из навигационной сетки.
remarks: Без `carving` препятствие только отталкивает агентов при движении. С `carving` сетка в объёме (с запасом на радиус агента) становится непроходимой, а агенты с `autoRepath` перестраивают пути. Вырез обновляется, когда объект сместился больше чем на `carvingMoveThreshold` или повернулся.
example: Дверь, перекрывающая проход
```csharp
using ZEngine;
using ZEngine.AI;

public class DoorBlocker : MonoBehaviour
{
    NavMeshObstacle obstacle;

    void Awake()
    {
        obstacle = GetComponent<NavMeshObstacle>();
        obstacle.shape = NavMeshObstacleShape.Box;
        obstacle.size = new float3(2f, 3f, 0.3f);
        obstacle.carvingMoveThreshold = 0.05f;
    }

    // Закрытая дверь вырезает проход: агенты ищут обход.
    public void Close() => obstacle.carving = true;
    public void Open() => obstacle.carving = false;
}
```
members:
# public NavMeshObstacle()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<NavMeshObstacle>()` или в Inspector.
# public NavMeshObstacleShape shape { get; set; }
shape: Форма объёма: `Capsule` или `Box`. По умолчанию `Box`.
# public float3 center { get; set; }
center: Центр объёма в локальных координатах объекта.
# public float3 size { get; set; }
size: Размер объёма. Для `Box` — полные размеры по осям; для `Capsule` `x` — диаметр (радиус × 2), `y` — высота.
# public bool carving { get; set; }
carving: Если `true`, препятствие вырезает область из навигационной сетки. По умолчанию `false`.
# public float carvingMoveThreshold { get; set; }
carvingMoveThreshold: Расстояние в метрах, на которое должен сместиться объект, чтобы вырез был пересчитан. По умолчанию 0.1.

@@ ZEngine.AI.NavMeshObstacleShape
# enum NavMeshObstacleShape
summary: Форма объёма `NavMeshObstacle`.
members:
# Capsule = 0
Capsule: Капсула: `size.x` — диаметр, `size.y` — высота.
# Box = 1
Box: Параллелепипед с размерами `size`.

@@ ZEngine.AI.NavMeshPath
# sealed class NavMeshPath
summary: Путь по навигационной сетке: список угловых точек и статус. Заполняется методами `NavMesh.CalculatePath` и `NavMeshAgent.CalculatePath`.
members:
# public NavMeshPath()
.ctor: Создаёт пустой путь со статусом `PathInvalid`.
# public float3[] corners { get; }
corners: Угловые точки пути в мировых координатах от начала к цели; пустой массив, если пути нет.
# public NavMeshPathStatus status { get; }
status: Статус пути; по умолчанию `PathInvalid`.
# public void ClearCorners()
ClearCorners: Очищает углы и сбрасывает статус в `PathInvalid`.
# public int GetCornersNonAlloc(float3[] results)
GetCornersNonAlloc: Копирует углы пути в `results` без выделения памяти (не больше длины массива) и возвращает число скопированных углов.

@@ ZEngine.AI.NavMeshPathStatus
# enum NavMeshPathStatus
summary: Статус пути по навигационной сетке.
members:
# PathComplete = 0
PathComplete: Путь доходит до цели.
# PathPartial = 1
PathPartial: Цель недостижима: путь ведёт к ближайшей достижимой точке.
# PathInvalid = 2
PathInvalid: Путь не найден (начало не на сетке или нет проходимого соединения).

@@ ZEngine.AI.NavMeshSurface
# sealed class NavMeshSurface : Component
summary: Источник навигационной сетки: хранит параметры агента и слои геометрии, из которых запекается сетка (данные `.navmesh`).
remarks: Запекание выполняется кнопкой Bake в Inspector (данные сохраняются в `Assets/Scenes/<сцена>/NavMesh-<объект>.navmesh`) или из скрипта через `BuildNavMesh()`, в том числе во время игры. Параметры агента влияют только на следующее запекание; уже запечённую сетку они не меняют.
example: Перестроить сетку после изменения уровня
```csharp
using ZEngine;
using ZEngine.AI;

public class RebuildNavMesh : MonoBehaviour
{
    public NavMeshSurface surface;

    public void OnLevelChanged()
    {
        surface.agentRadius = 0.4f;          // применится при запекании
        if (!surface.BuildNavMesh())
            Debug.LogWarning("Нет проходимой геометрии для сетки");
    }
}
```
members:
# public NavMeshSurface()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<NavMeshSurface>()` или в Inspector.
# public float agentRadius { get; set; }
agentRadius: Радиус агента, для которого запекается сетка, м: сетка отступает от стен на этот радиус. По умолчанию 0.5.
# public float agentHeight { get; set; }
agentHeight: Высота агента при запекании, м; пространство ниже этой высоты считается непроходимым. По умолчанию 2.
# public float maxSlope { get; set; }
maxSlope: Максимальный уклон проходимой поверхности, градусов. По умолчанию 45.
# public float stepHeight { get; set; }
stepHeight: Максимальная высота ступеньки, которую агент может преодолеть, м. По умолчанию 0.4.
# public int defaultArea { get; set; }
defaultArea: Индекс области навигации для запечённой геометрии по умолчанию (0 — Walkable).
# public int layerMask { get; set; }
layerMask: Маска слоёв объектов, участвующих в запекании. По умолчанию `-1` — все слои.
# public bool BuildNavMesh()
BuildNavMesh: Запекает сетку этой поверхности сейчас (в том числе во время игры) и подключает данные: агенты используют новую сетку сразу. Возвращает `true`, если получена непустая сетка.
# public void UpdateNavMesh()
UpdateNavMesh: Перестраивает сетку; то же, что `BuildNavMesh()`, но без результата.
# public void RemoveData()
RemoveData: Удаляет запечённые данные поверхности (сетка в памяти и ссылка на `.navmesh` очищаются).
cellSize: Размер вокселя/ячейки при построении навмеша.
is2D: Включает режим построения навмеша в плоскости XY для 2D-игр.

@@ ZEngine.AI.OffMeshLink
# sealed class OffMeshLink : Component
summary: Связь между двумя точками сетки, не соединёнными проходимой поверхностью: прыжок, лестница, телепорт.
remarks: Начальная и конечная точки задаются в Inspector (по умолчанию начало — сам объект); без конечной точки связь не создаётся. Обе точки должны лежать на одной сетке. Агент проходит связь сам, пока включён `autoTraverseOffMeshLink`.
members:
# public OffMeshLink()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<OffMeshLink>()` или в Inspector.
# public bool activated { get; set; }
activated: Участвует ли связь в построении путей. По умолчанию `true`.
# public bool biDirectional { get; set; }
biDirectional: Если `true` (по умолчанию), связь можно проходить в обе стороны.
# public float costOverride { get; set; }
costOverride: Стоимость прохода по связи; отрицательное значение (по умолчанию `-1`) означает «длина связи × стоимость области».
# public int area { get; set; }
area: Индекс области связи (по умолчанию 2 — Jump); влияет на `areaMask` агента и стоимость.

@@ ZEngine.Animations.AnimationClipPlayable
# sealed class AnimationClipPlayable : Playable
summary: Узел графа, проигрывающий анимационный клип (`AnimationClip`) со своим локальным временем.
remarks: У не зацикленного клипа длительность узла равна длине клипа, и по достижении конца узел помечается как завершённый (`IsDone()`); у зацикленного (`isLooping`) длительность не ограничена. Узел сам позу не применяет: её записывает `AnimationPlayableOutput` либо микшеры, подключённые выше по графу.
members:
# public static AnimationClipPlayable Create(PlayableGraph graph, AnimationClip clip)
Create: Создаёт узел для клипа `clip` в графе `graph`. Выбрасывает `ArgumentNullException`, если `clip` равен `null`.
# public AnimationClip GetAnimationClip()
GetAnimationClip: Возвращает клип, который проигрывает узел.
# public bool GetApplyFootIK()
GetApplyFootIK: Возвращает значение флага Foot IK. Флаг хранится только для совместимости с API, IK не применяется.
# public void SetApplyFootIK(bool value)
SetApplyFootIK: Задаёт флаг Foot IK; сохраняется для совместимости с API и на анимацию не влияет.

@@ ZEngine.Animations.AnimationLayerMixerPlayable
# sealed class AnimationLayerMixerPlayable : Playable
summary: Узел, смешивающий входы как слои анимации: каждый вход — слой со своим весом, режимом (Override или Additive) и маской по путям объектов.
remarks: Вход 0 — базовый слой, остальные накладываются поверх с весами своих входов (`SetInputWeight`). Индекс слоя `layerIndex` совпадает с индексом входа.
example: Верхняя часть тела поверх базовой анимации
```csharp
using ZEngine;
using ZEngine.Animations;
using ZEngine.Playables;

public class UpperBodyLayer : MonoBehaviour
{
    public string baseClip = "Assets/Animations/Run.anim";
    public string wavingClip = "Assets/Animations/Wave.anim";
    PlayableGraph graph;

    void Start()
    {
        graph = PlayableGraph.Create("Layers");
        var mixer = AnimationLayerMixerPlayable.Create(graph, 2);
        mixer.ConnectInput(0, AnimationClipPlayable.Create(graph, AnimationClip.Find(baseClip)!), 0, 1f);
        mixer.ConnectInput(1, AnimationClipPlayable.Create(graph, AnimationClip.Find(wavingClip)!), 0, 1f);
        mixer.SetLayerMaskFromPaths(1, "Spine");      // слой 1 действует только на Spine и его дочерние объекты
        mixer.SetLayerAdditive(1, false);

        AnimationPlayableOutput.Create(graph, "Animation", GetComponent<Animator>()).SetSourcePlayable(mixer);
        graph.Play();
    }

    void OnDestroy() => graph.Destroy();
}
```
members:
# public static AnimationLayerMixerPlayable Create(PlayableGraph graph, int inputCount = 0)
Create: Создаёт узел с `inputCount` входов (по умолчанию 0; входы добавляются через `ConnectInput` или `AddInput`).
# public void SetLayerAdditive(uint layerIndex, bool value)
SetLayerAdditive: Включает или выключает аддитивный режим слоя `layerIndex`.
# public bool IsLayerAdditive(uint layerIndex)
IsLayerAdditive: Возвращает `true`, если слой `layerIndex` аддитивный; по умолчанию слои не аддитивные.
# public void SetLayerMaskFromPaths(uint layerIndex, params string[] paths)
SetLayerMaskFromPaths: Ограничивает слой `layerIndex` объектами с указанными путями относительно `Animator` (пустая строка — корень; дочерние объекты пути включаются). Без путей маска не ограничивает слой.

@@ ZEngine.Animations.AnimationMixerPlayable
# sealed class AnimationMixerPlayable : Playable
summary: Узел, смешивающий несколько входящих анимаций по весам входов (кросс-фейд, блендинг).
remarks: Результат — взвешенное смешивание анимаций входов; веса задаются `SetInputWeight`. При `normalizeWeights = true` веса перед смешиванием делятся на их сумму.
example: Плавный переход между двумя клипами
```csharp
using ZEngine;
using ZEngine.Animations;
using ZEngine.Playables;

public class CrossFade : MonoBehaviour
{
    public string idleClip = "Assets/Animations/Idle.anim";
    public string runClip = "Assets/Animations/Run.anim";
    PlayableGraph graph;
    AnimationMixerPlayable mixer;

    void Start()
    {
        graph = PlayableGraph.Create("CrossFade");
        mixer = AnimationMixerPlayable.Create(graph, 2);
        mixer.ConnectInput(0, AnimationClipPlayable.Create(graph, AnimationClip.Find(idleClip)!), 0, 1f);
        mixer.ConnectInput(1, AnimationClipPlayable.Create(graph, AnimationClip.Find(runClip)!), 0, 0f);
        AnimationPlayableOutput.Create(graph, "Animation", GetComponent<Animator>()).SetSourcePlayable(mixer);
        graph.Play();
    }

    void Update()
    {
        float w = math.pingpong(Time.time * 0.5f, 1f);   // 0..1..0
        mixer.SetInputWeight(0, 1f - w);
        mixer.SetInputWeight(1, w);
    }

    void OnDestroy() => graph.Destroy();
}
```
members:
# public static AnimationMixerPlayable Create(PlayableGraph graph, int inputCount = 0, bool normalizeWeights = false)
Create: Создаёт микшер с `inputCount` входов (по умолчанию 0); `normalizeWeights` включает нормализацию весов входов.

@@ ZEngine.Animations.AnimationPlayableOutput
# sealed class AnimationPlayableOutput : PlayableOutput
summary: Выход графа, записывающий итоговую позу источника в иерархию объекта `Animator`.
remarks: Анимационные узлы (`AnimationClipPlayable`, `AnimationMixerPlayable`, `AnimationLayerMixerPlayable`) строят позу, а этот выход применяет её к аниматору. Пока выход подключён, контроллер самого `Animator` приостановлен; при смене цели или уничтожении графа контроллер возобновляется. Вес выхода (`SetWeight`) задаёт степень влияния графа.
members:
# public AnimationPlayableOutput()
.ctor: Конструктор по умолчанию; выходы создаются методом `Create`, который регистрирует выход в графе.
# public static AnimationPlayableOutput Create(PlayableGraph graph, string name, Animator target)
Create: Создаёт выход с именем `name`, применяющий позу к аниматору `target`, и регистрирует его в графе. Источник задаётся методом `SetSourcePlayable`.
# public Animator? GetTarget()
GetTarget: Возвращает аниматор, на который выход записывает позу, или `null`.
# public void SetTarget(Animator? value)
SetTarget: Назначает целевой аниматор. У прежней цели контроллер возобновляется, у новой приостанавливается; `null` отпускает цель.

@@ ZEngine.Animations.AnimationPlayableUtilities
# static class AnimationPlayableUtilities
summary: Вспомогательные методы для быстрого проигрывания клипа или микшера на `Animator` без ручной сборки графа.
example: Проиграть клип поверх контроллера
```csharp
using ZEngine;
using ZEngine.Animations;
using ZEngine.Playables;

public class PlayOneClip : MonoBehaviour
{
    public string clipPath = "Assets/Animations/Wave.anim";
    PlayableGraph graph;

    void Start()
    {
        AnimationClip? clip = AnimationClip.Find(clipPath);
        if (clip == null) { Debug.LogWarning("Клип не найден: " + clipPath); return; }

        AnimationClipPlayable playable = AnimationPlayableUtilities.PlayClip(GetComponent<Animator>(), clip, out graph);
        playable.SetSpeed(1.5);   // в полтора раза быстрее
    }

    void OnDestroy()
    {
        if (graph != null && graph.IsValid()) graph.Destroy();
    }
}
```
members:
# public static AnimationClipPlayable PlayClip(Animator animator, AnimationClip clip, out PlayableGraph graph)
PlayClip: Создаёт граф с одним `AnimationClipPlayable`, подключает его к `animator` и запускает граф. Возвращает узел клипа; граф возвращается через `graph` и должен быть уничтожен вызовом `graph.Destroy()`.
# public static AnimationMixerPlayable PlayMixer(Animator animator, int inputCount, out PlayableGraph graph)
PlayMixer: Создаёт граф с `AnimationMixerPlayable` на `inputCount` входов, подключает его к `animator` и запускает граф. Входы подключает вызывающий код; граф возвращается через `graph` и должен быть уничтожен вызовом `graph.Destroy()`.

@@ ZEngine.Audio.AudioClipPlayable
# sealed class AudioClipPlayable : Playable
summary: Узел графа, представляющий аудиоклип; воспроизводится выходом `AudioPlayableOutput` через `AudioSource`.
remarks: Клип задаётся строкой — ссылкой на ассет (путь или GUID), как `AudioSource.clip`. Сам узел звук не издаёт: его воспроизводит подключённый `AudioPlayableOutput`, пока узел играет (`Play`), не завершён и имеет положительный вес.
members:
# public string clip { get; }
clip: Ссылка на аудиоклип (путь или GUID ассета).
# public bool looped { get; set; }
looped: Зациклено ли воспроизведение клипа.
# public static AudioClipPlayable Create(PlayableGraph graph, string clipRef, bool looping)
Create: Создаёт узел для клипа `clipRef` в графе `graph`; `looping` задаёт зацикливание.
# public string GetClip()
GetClip: Возвращает ссылку на клип (то же, что `clip`).

@@ ZEngine.Audio.AudioPlayableOutput
# sealed class AudioPlayableOutput : PlayableOutput
summary: Выход графа, проигрывающий активный `AudioClipPlayable` источника на заданном `AudioSource`.
remarks: Выход ищет в дереве входов первый `AudioClipPlayable`, который играет, не завершён и имеет положительный вес; при смене клипа он назначает `AudioSource.clip` и `loop` и вызывает `Play`, а при отсутствии активного клипа или остановке графа останавливает источник. Звук идёт только пока граф запущен (`PlayableGraph.Play`).
example: Проиграть клип через граф
```csharp
using ZEngine;
using ZEngine.Audio;
using ZEngine.Playables;

public class GraphAudio : MonoBehaviour
{
    public string clip = "Assets/Audio/Jingle.wav";
    PlayableGraph graph;

    void Start()
    {
        graph = PlayableGraph.Create("Audio");
        var source = AudioClipPlayable.Create(graph, clip, false);
        AudioPlayableOutput.Create(graph, "Audio", GetComponent<AudioSource>()).SetSourcePlayable(source);
        graph.Play();
    }

    void OnDestroy() => graph.Destroy();
}
```
members:
# public AudioPlayableOutput()
.ctor: Конструктор по умолчанию; выходы создаются методом `Create`, который регистрирует выход в графе.
# public static AudioPlayableOutput Create(PlayableGraph graph, string name, AudioSource target)
Create: Создаёт выход с именем `name`, проигрывающий звук на источнике `target`, и регистрирует его в графе. Источник данных задаётся методом `SetSourcePlayable`.
# public AudioSource? GetTarget()
GetTarget: Возвращает `AudioSource`, на котором выход проигрывает звук, или `null`.
# public void SetTarget(AudioSource? value)
SetTarget: Назначает целевой `AudioSource`; `null` отключает вывод.

@@ ZEngine.Build.BuildFailedException
# sealed class BuildFailedException : Exception
summary: Исключение, которым pre-process колбэк останавливает сборку; его сообщение попадает в отчёт.
members:
# public BuildFailedException(string message)
.ctor: Создаёт исключение с сообщением `message`.

@@ ZEngine.Build.BuildFileInfo
# sealed class BuildFileInfo
summary: Описание одного файла готовой сборки (элемент `BuildReport.files`).
members:
# public BuildFileInfo()
.ctor: Создаёт пустое описание файла.
# public string path
path: Путь файла относительно папки вывода.
# public string category
category: Категория файла в отчёте (по типу содержимого).
# public long size
size: Размер файла, байт.

@@ ZEngine.Build.BuildReport
# sealed class BuildReport
summary: Отчёт о сборке игрока, передаваемый в колбэки `IPreprocessBuildWithReport` и `IPostprocessBuildWithReport`: сводка, этапы и список файлов.
remarks: В pre-process отчёт ещё неполон: известны `summary.outputPath`, `platform`, `developmentBuild`, `scenes` и уже выполненные `steps`, а `files` пуст, `totalSize` равен 0, и `result` пока содержит `Failed` (итог ещё неизвестен). В post-process отчёт полный и `result` равен `Succeeded` (post-колбэки вызываются только после успешной сборки). Строки `messages` показываются в отчёте редактора как предупреждения.
members:
# public BuildReport()
.ctor: Создаёт пустой отчёт.
# public BuildSummary summary
summary: Общая сводка: папка вывода, платформа, результат, размер, время и сцены.
# public BuildStepInfo[] steps
steps: Этапы сборки с длительностью.
# public BuildFileInfo[] files
files: Файлы готовой сборки (заполняется в post-process).
# public readonly List<string> messages
messages: Сообщения, которые колбэки добавляют в отчёт редактора.

@@ ZEngine.Build.BuildResult
# enum BuildResult
summary: Итог сборки игрока.
members:
# Unknown = 0
Unknown: Результат не определён.
# Succeeded = 1
Succeeded: Сборка завершилась успешно.
# Failed = 2
Failed: Сборка завершилась ошибкой.
# Cancelled = 3
Cancelled: Сборка отменена.

@@ ZEngine.Build.BuildStepInfo
# sealed class BuildStepInfo
summary: Этап сборки с названием и длительностью (элемент `BuildReport.steps`).
members:
# public BuildStepInfo()
.ctor: Создаёт пустое описание этапа.
# public string name
name: Название этапа сборки.
# public double durationMs
durationMs: Длительность этапа, мс.

@@ ZEngine.Build.BuildSummary
# sealed class BuildSummary
summary: Общая сводка о сборке игрока (`BuildReport.summary`).
members:
# public BuildSummary()
.ctor: Создаёт пустую сводку (платформа по умолчанию `WindowsStandalone64`).
# public string outputPath
outputPath: Папка вывода сборки.
# public string platform
platform: Целевая платформа (сейчас всегда `WindowsStandalone64`).
# public bool developmentBuild
developmentBuild: `true` для Development Build (определён символ `DEVELOPMENT_BUILD`).
# public BuildResult result
result: Итог сборки; в pre-process пока равен `Failed` (итог ещё неизвестен), в post-process — `Succeeded`.
# public long totalSize
totalSize: Суммарный размер файлов сборки, байт (в pre-process равен 0).
# public double totalTimeMs
totalTimeMs: Время сборки, мс, на момент вызова колбэка.
# public int totalWarnings
totalWarnings: Число предупреждений; в текущей реализации не заполняется и остаётся 0.
# public string[] scenes
scenes: Сцены сборки в порядке индексов из Build Settings (пути относительно проекта).
profile: Имя профиля сборки из Build Profiles.

@@ ZEngine.Build.IOrderedCallback
# interface IOrderedCallback
summary: Базовый интерфейс колбэков сборки: задаёт порядок их вызова.
members:
# public abstract int callbackOrder { get; }
callbackOrder: Порядок вызова: колбэки выполняются по возрастанию значения.

@@ ZEngine.Build.IPostprocessBuildWithReport
# interface IPostprocessBuildWithReport
summary: Колбэк, который вызывается после успешной сборки игрока и получает полный отчёт.
remarks: Реализующие классы находятся в сборках скриптов проекта автоматически и создаются конструктором без параметров (он может быть закрытым). Исключения, выброшенные колбэком, логируются и попадают в `report.messages`.
members:
# public abstract void OnPostprocessBuild(BuildReport report)
OnPostprocessBuild: Вызывается после завершения сборки; `report` содержит итоговую сводку и список файлов.

@@ ZEngine.Build.IPreprocessBuildWithReport
# interface IPreprocessBuildWithReport
summary: Колбэк, который вызывается перед сборкой игрока; выбросив `BuildFailedException`, можно остановить сборку.
remarks: Хуки сборки работают при любой сборке игрока: из редактора (окно Build Settings, Build And Run) и из командной строки (`--build`). Реализующие классы находятся в сборках скриптов проекта автоматически и создаются конструктором без параметров; порядок вызова задаёт `callbackOrder` (по возрастанию). Любое другое исключение логируется, добавляется в `report.messages`, и сборка продолжается.
example: Проверка перед сборкой и отчёт после
```csharp
using ZEngine;
using ZEngine.Build;

public class BuildGuard : IPreprocessBuildWithReport, IPostprocessBuildWithReport
{
    public int callbackOrder => 0;

    public void OnPreprocessBuild(BuildReport report)
    {
        if (report.summary.scenes.Length == 0)
            throw new BuildFailedException("В сборку не добавлено ни одной сцены");
        Debug.Log("Сборка начинается: " + report.summary.outputPath);
    }

    public void OnPostprocessBuild(BuildReport report)
    {
        double mb = report.summary.totalSize / (1024.0 * 1024.0);
        report.messages.Add($"Файлов: {report.files.Length}, размер: {mb:F1} МБ");
    }
}
```
members:
# public abstract void OnPreprocessBuild(BuildReport report)
OnPreprocessBuild: Вызывается перед сборкой; `report` содержит только исходные параметры (сцены, папка вывода, режим Development).

@@ ZEngine.InputSystem.CallbackContext
# struct CallbackContext
summary: Контекст события действия, который передаётся в обработчики `started`, `performed` и `canceled` объекта `InputAction`.
members:
# public InputAction action
action: Действие, вызвавшее событие.
# public InputActionPhase phase
phase: Фаза действия в момент события.
# public double time
time: Игровое время (`Time.time`) момента события, с.
# public bool started { get; }
started: `true`, если событие — начало воздействия (`phase == Started`).
# public bool performed { get; }
performed: `true`, если событие — срабатывание действия (`phase == Performed`).
# public bool canceled { get; }
canceled: `true`, если событие — отмена воздействия (`phase == Canceled`).
# public T ReadValue<T>() where T : struct
ReadValue: Читает текущее значение действия (`float2`, `float3`, `float` или `bool`); то же, что `action.ReadValue<T>()`.
# public bool ReadValueAsButton()
ReadValueAsButton: Возвращает `true`, если действие сейчас нажато (`action.IsPressed()`).

@@ ZEngine.InputSystem.InputAction
# sealed class InputAction
summary: Именованное действие игрока («Прыжок», «Движение»), привязанное к одному или нескольким контролам устройств; позволяет читать значение и подписываться на события.
remarks: Подсистема действий отделяет логику игры от конкретных клавиш: действия объединяются в карты (`InputActionMap`) и ассеты `.inputactions` (`InputActionAsset`); привязки (`InputBinding`) указывают пути контролов вроде `<Keyboard>/space`, `<Mouse>/delta`, `<Gamepad>/leftStick`, а композиты (`2DVector`, `1DAxis`, `ButtonWithOneModifier`) собирают значение из нескольких контролов. Включённые действия (`Enable`) вычисляются движком один раз за кадр перед `Update`; побеждает привязка с наибольшей величиной. Тип значения определяет `expectedControlType`: для `"float2"` сохраняются обе компоненты, иначе используется только `x`. Классический `Input` продолжает работать независимо.
example: Действие, созданное в коде: прыжок и движение
```csharp
using ZEngine;
using ZEngine.InputSystem;

public class HeroInput : MonoBehaviour
{
    InputAction jump;
    InputAction move;

    void OnEnable()
    {
        jump = new InputAction("Jump", InputActionType.Button, "<Keyboard>/space");
        jump.AddBinding("<Gamepad>/buttonSouth");
        jump.performed += ctx => Debug.Log("Прыжок");

        move = new InputAction("Move", InputActionType.Value) { expectedControlType = "Vector2" };
        move.AddCompositeBinding("2DVector")
            .With("up", "<Keyboard>/w")
            .With("down", "<Keyboard>/s")
            .With("left", "<Keyboard>/a")
            .With("right", "<Keyboard>/d");
        move.AddBinding("<Gamepad>/leftStick");

        jump.Enable();
        move.Enable();
    }

    void OnDisable()
    {
        jump.Disable();
        move.Disable();
    }

    void Update()
    {
        float2 dir = move.ReadValue<float2>();
        transform.Translate(new float3(dir.x, 0f, dir.y) * (5f * Time.deltaTime));
    }
}
```
example: Удержание кнопки как отдельное действие
```csharp
using ZEngine;
using ZEngine.InputSystem;

public class ChargeShot : MonoBehaviour
{
    InputAction charge;

    void OnEnable()
    {
        charge = new InputAction("Charge", InputActionType.Button, "<Mouse>/leftButton");
        charge.interactions = "hold(duration=1)";          // performed — после секунды удержания
        charge.started += _ => Debug.Log("Начали заряжать");
        charge.performed += _ => Debug.Log("Заряд готов");
        charge.canceled += _ => Debug.Log("Отпустили");
        charge.Enable();
    }

    void OnDisable() => charge.Disable();
}
```
members:
# public InputAction()
# public InputAction(string name, InputActionType type = InputActionType.Button, string? binding = null)
.ctor: Создаёт действие: без аргументов — пустое; `name` — имя, `type` — тип (по умолчанию `Button`), `binding` — путь контрола, который сразу добавляется как привязка (`null` — без привязки).
# public string name
name: Имя действия; по нему действие ищется в карте и ассете.
# public InputActionType type
type: Тип действия: `Value`, `Button` или `PassThrough`. По умолчанию `Button`.
# public string expectedControlType
expectedControlType: Ожидаемый тип значения: `"Button"` (по умолчанию), `"Axis"` или `"Vector2"` (строка, как в Unity; значение читается как `float2`). Только для `"Vector2"` сохраняются обе компоненты значения; иначе значение читается из `x`.
# public string processors
processors: Процессоры, применяемые к значению действия, через `;`: `invert`, `scale(factor=2)`, `normalize`, `clamp(min,max)`, `axisDeadzone`, `stickDeadzone`.
# public string interactions
interactions: Взаимодействия через `;`: `press`, `hold(duration=0.4)`, `tap(duration=0.2)`. Используется первое; если у действия пусто, берётся первое непустое значение из привязок.
# public readonly List<InputBinding> bindings
bindings: Список привязок действия. Части композита следуют сразу за записью композита и занимают собственные индексы.
# public InputActionMap? actionMap { get; }
actionMap: Карта, которой принадлежит действие, или `null` для отдельного действия.
# public bool enabled { get; }
enabled: `true`, если действие включено (`Enable`).
# public InputActionPhase phase { get; }
phase: Текущая фаза действия: `Disabled`, `Waiting`, `Started`, `Performed` или `Canceled`.
# public bool triggered { get; }
triggered: `true` в кадре, когда действие сработало (то же, что `WasPerformedThisFrame()`).
# public event Action<CallbackContext> started
started: Событие: воздействие началось (контрол превысил порог `InputSystem.pressPoint`).
# public event Action<CallbackContext> performed
performed: Событие: действие сработало. Для `Button` без взаимодействий — сразу при нажатии, для `hold` — по истечении удержания, для `tap` — при быстром отпускании, для `Value` и `PassThrough` — при каждом изменении значения.
# public event Action<CallbackContext> canceled
canceled: Событие: воздействие закончилось (контрол отпущен или действие отключено во время удержания).
# public InputBinding AddBinding(string path, string groups = "")
AddBinding: Добавляет привязку к контролу `path` (например `<Keyboard>/space`); `groups` — схемы управления через `;`. Возвращает созданный `InputBinding`.
# public InputAction.CompositeBuilder AddCompositeBinding(string composite)
AddCompositeBinding: Добавляет композит (`2DVector`, `1DAxis`, `ButtonWithOneModifier`) и возвращает построитель; части добавляются цепочкой `.With(part, path)`.
# public void Enable()
Enable: Включает действие: оно начинает обновляться каждый кадр и вызывать события.
# public void Disable()
Disable: Отключает действие; если оно было нажато, вызывается `canceled`, а значение сбрасывается.
# public T ReadValue<T>() where T : struct
ReadValue: Читает текущее значение действия: `float2`, `float3` (z = 0), `float` (компонента `x`) или `bool` (нажато ли). Другие типы вызывают `InvalidOperationException`.
# public bool IsPressed()
IsPressed: `true`, пока контрол удерживается выше порога `InputSystem.pressPoint`.
# public bool WasPressedThisFrame()
WasPressedThisFrame: `true` в кадре, когда контрол перешёл порог нажатия.
# public bool WasReleasedThisFrame()
WasReleasedThisFrame: `true` в кадре, когда контрол опустился ниже порога.
# public bool WasPerformedThisFrame()
WasPerformedThisFrame: `true` в кадре, когда действие сработало (`performed`).
# public void ApplyBindingOverride(int bindingIndex, string path)
ApplyBindingOverride: Подменяет путь привязки с индексом `bindingIndex` в `bindings` на `path` (перепривязка); неверный индекс игнорируется.
# public void RemoveAllBindingOverrides()
RemoveAllBindingOverrides: Сбрасывает все подмены привязок действия.
# public RebindingOperation PerformInteractiveRebinding(int bindingIndex = 0)
PerformInteractiveRebinding: Создаёт операцию интерактивной перепривязки привязки `bindingIndex`: после `Start()` ждёт нажатия контрола и подменяет им привязку.
# public string GetBindingDisplayString(int bindingIndex = 0)
GetBindingDisplayString: Возвращает путь привязки `bindingIndex` (с учётом подмены) без префикса устройства, например `space`; пустую строку, если индекс неверный.

@@ ZEngine.InputSystem.InputAction.CompositeBuilder
# NESTED struct InputAction.CompositeBuilder
summary: Построитель частей композитной привязки; возвращается из `InputAction.AddCompositeBinding`.
members:
With: Добавляет часть композита: `part` — имя части (`up`, `down`, `left`, `right` для `2DVector`; `negative`, `positive` для `1DAxis`; `modifier`, `button` для `ButtonWithOneModifier`), `path` — контрол, `groups` — схемы управления через `;`. Возвращает построитель для цепочки вызовов.

@@ ZEngine.InputSystem.InputActionAsset
# sealed class InputActionAsset
summary: Набор карт действий и схем управления, загруженный из файла `.inputactions` или созданный в коде.
remarks: Загружается из файла `Assets/.../Имя.inputactions` через `Load` (путь относительно папки проекта) или из JSON через `FromJson`. Поиск действий не зависит от регистра. `bindingMask` ограничивает ассет привязками одной схемы управления; привязки без групп работают всегда. Переопределённые привязки сохраняются в JSON методом `SaveBindingOverridesAsJson`, например в `PlayerPrefs`.
example: Загрузка ассета и чтение действий
```csharp
using ZEngine;
using ZEngine.InputSystem;

public class PlayerControls : MonoBehaviour
{
    InputActionAsset input;
    InputAction move, jump;

    void Awake()
    {
        input = InputActionAsset.Load("Assets/Input/Player.inputactions");
        move = input.FindAction("Player/Move")!;     // "Карта/Действие" или просто имя
        jump = input["Jump"];                         // индексатор бросает исключение, если действия нет
        jump.performed += ctx => Debug.Log("jump");

        // Восстановить пользовательские привязки.
        string saved = PlayerPrefs.GetString("binds", "");
        if (saved.Length > 0) input.LoadBindingOverridesFromJson(saved);
    }

    void OnEnable() => input.Enable();
    void OnDisable() => input.Disable();

    void Update()
    {
        float2 m = move.ReadValue<float2>();
        if (jump.WasPressedThisFrame()) Debug.Log($"прыжок при движении {m}");
    }
}
```
members:
# public InputActionAsset()
.ctor: Создаёт пустой ассет без карт и схем.
# public string name
name: Имя ассета; при загрузке из файла по умолчанию — имя файла без расширения.
# public readonly List<InputActionMap> actionMaps
actionMaps: Карты действий ассета.
# public readonly List<InputControlScheme> controlSchemes
controlSchemes: Схемы управления ассета.
# public string? bindingMask { get; set; }
bindingMask: Группа привязок (схема управления), которая используется; `null` — все привязки. Привязки без групп учитываются всегда.
# public InputAction this[string path] { get; }
this[]: Возвращает действие по пути `Карта/Действие` или по имени; выбрасывает `KeyNotFoundException`, если действия нет.
# public InputActionMap? FindActionMap(string mapName)
FindActionMap: Находит карту по имени без учёта регистра или возвращает `null`.
# public InputAction? FindAction(string path)
FindAction: Находит действие по пути `Карта/Действие` либо по имени (первое совпадение во всех картах); `null`, если не найдено.
# public void Enable()
Enable: Включает все действия всех карт ассета.
# public void Disable()
Disable: Отключает все действия всех карт ассета.
# public string SaveBindingOverridesAsJson()
SaveBindingOverridesAsJson: Возвращает JSON-массив подмен привязок (`action`, `index`, `path`); подходит для сохранения в `PlayerPrefs`.
# public void LoadBindingOverridesFromJson(string json)
LoadBindingOverridesFromJson: Применяет подмены привязок из JSON, полученного от `SaveBindingOverridesAsJson`; ненайденные действия пропускаются.
# public static InputActionAsset FromJson(string json)
FromJson: Создаёт ассет из JSON формата `.inputactions` (карты, действия, привязки, схемы управления).
# public static InputActionAsset Load(string projectRelativePath)
Load: Загружает ассет из файла `.inputactions` по пути относительно папки проекта (например `Assets/Input/Player.inputactions`). Если файла нет, выбрасывается исключение ввода-вывода.

@@ ZEngine.InputSystem.InputActionMap
# sealed class InputActionMap
summary: Именованная группа действий (например «Player», «UI»), которую можно включать и отключать целиком.
example: Карта действий, собранная в коде
```csharp
using ZEngine;
using ZEngine.InputSystem;

public class MenuInput : MonoBehaviour
{
    InputActionMap map;

    void OnEnable()
    {
        map = new InputActionMap("Menu");
        map.AddAction("Submit", binding: "<Keyboard>/enter").performed += _ => Debug.Log("OK");
        map.AddAction("Cancel", binding: "<Keyboard>/escape").performed += _ => Debug.Log("Назад");
        var navigate = map.AddAction("Navigate", InputActionType.Value, expectedControlType: "Vector2");
        navigate.AddCompositeBinding("2DVector")
                .With("up", "<Keyboard>/upArrow").With("down", "<Keyboard>/downArrow")
                .With("left", "<Keyboard>/leftArrow").With("right", "<Keyboard>/rightArrow");
        map.Enable();
    }

    void OnDisable() => map.Disable();
}
```
members:
# public InputActionMap()
# public InputActionMap(string name)
.ctor: Создаёт карту: без аргументов — пустую, иначе с именем `name`.
# public string name
name: Имя карты.
# public readonly List<InputAction> actions
actions: Действия карты.
# public InputActionAsset? asset { get; }
asset: Ассет, которому принадлежит карта, или `null`.
# public bool enabled { get; }
enabled: `true`, если в карте есть действия и все они включены.
# public InputAction this[string actionName] { get; }
this[]: Возвращает действие по имени; выбрасывает `KeyNotFoundException`, если действия нет.
# public InputAction AddAction(string name, InputActionType type = InputActionType.Button, string? binding = null, string expectedControlType = "Button")
AddAction: Создаёт действие с именем `name`, типом `type`, необязательной привязкой `binding` и ожидаемым типом значения `expectedControlType` (по умолчанию `"Button"`) и добавляет его в карту.
# public InputAction? FindAction(string actionName)
FindAction: Находит действие по имени без учёта регистра или возвращает `null`.
# public void Enable()
Enable: Включает все действия карты.
# public void Disable()
Disable: Отключает все действия карты.

@@ ZEngine.InputSystem.InputActionPhase
# enum InputActionPhase
summary: Фаза жизненного цикла действия.
members:
# Disabled = 0
Disabled: Действие отключено (`Disable` или ещё не включалось).
# Waiting = 1
Waiting: Действие включено и ждёт воздействия.
# Started = 2
Started: Воздействие началось: контрол превысил порог нажатия.
# Performed = 3
Performed: Действие сработало.
# Canceled = 4
Canceled: Воздействие закончилось; сразу после события фаза возвращается в `Waiting`.

@@ ZEngine.InputSystem.InputActionType
# enum InputActionType
summary: Тип действия, определяющий, как оно реагирует на ввод.
members:
# Value = 0
Value: Непрерывное значение: `performed` вызывается при каждом изменении, пока контрол актуирован.
# Button = 1
Button: Кнопка: `started` при нажатии, `performed` по взаимодействию (по умолчанию сразу), `canceled` при отпускании.
# PassThrough = 2
PassThrough: Значение передаётся как есть: `performed` при каждом изменении или актуации, без `started` и `canceled` и без взаимодействий.

@@ ZEngine.InputSystem.InputBinding
# sealed class InputBinding
summary: Привязка действия к контролу устройства (или композиту и его части) вместе с процессорами, взаимодействиями и группами.
members:
# public InputBinding()
.ctor: Создаёт пустую привязку.
# public string name
name: Имя части композита (`up`, `down`, `negative`, `modifier`...) или пустая строка для обычной привязки.
# public string path
path: Путь контрола (`<Keyboard>/space`) либо имя композита (`2DVector`, `1DAxis`, `ButtonWithOneModifier`).
# public string? overridePath
overridePath: Путь, подменяющий `path` при перепривязке во время игры; `null` — подмены нет.
# public string processors
processors: Процессоры привязки через `;`, например `invert;scale(factor=2)`.
# public string interactions
interactions: Взаимодействия привязки, например `hold(duration=0.5)`.
# public string groups
groups: Группы привязки (схемы управления) через `;`; пусто — привязка относится ко всем.
# public bool isComposite
isComposite: `true`, если запись — композит (его части идут следующими записями).
# public bool isPartOfComposite
isPartOfComposite: `true`, если запись — часть композита.
# public string effectivePath { get; }
effectivePath: Действующий путь: `overridePath`, если он задан, иначе `path`.
# public static string MaskByGroup(string group)
MaskByGroup: Возвращает маску привязок для группы `group`; в текущей реализации это сама строка, пригодная для `InputActionAsset.bindingMask`.

@@ ZEngine.InputSystem.InputControls
# static class InputControls
summary: Прямое чтение состояния устройств по путям контролов (`<Keyboard>/space`, `<Mouse>/delta`, `<Gamepad>/leftStick`, `<Touchscreen>/primaryTouch/position`, `<Pen>/pressure`).
remarks: Значение любого контрола представлено как `float2`: кнопки и одномерные оси используют `x`, стики, позиция и дельта мыши — обе компоненты. Неизвестный путь или неизвестное устройство читаются как `(0, 0)`. Чтение `Read` напрямую опрашивает устройства и не учитывает значения, заданные `InputSystem.SetSimulatedValue`.
members:
# public static IEnumerable<string> AllControls()
AllControls: Перечисляет известные пути контролов клавиатуры, мыши, геймпада, сенсорного экрана и пера.
# public static string DeviceOf(string path)
DeviceOf: Возвращает имя устройства из пути (`Keyboard`, `Mouse`, `Gamepad`...) или пустую строку, если путь неправильный.
# public static float2 Read(string path)
Read: Возвращает текущее значение контрола как `float2`: у кнопок `x` равно 0 или 1, у осей значение в `x`, у стиков, позиции и дельты — обе компоненты.
# public static bool IsButton(string path)
IsButton: `true`, если контрол — кнопка (клавиша, кнопка мыши или геймпада, триггер геймпада, нажатие экрана, перо: `tip`, `barrelButton`, `eraser`, `inRange`).

@@ ZEngine.InputSystem.InputControlScheme
# sealed class InputControlScheme
summary: Схема управления («Клавиатура и мышь», «Геймпад»): имя, группа привязок и список устройств.
members:
# public InputControlScheme()
.ctor: Создаёт пустую схему.
# public string name
name: Название схемы.
# public string bindingGroup
bindingGroup: Группа привязок схемы; значение `InputBinding.groups` и `InputActionAsset.bindingMask`. При загрузке из JSON без группы равна `name`.
# public List<string> devices
devices: Пути устройств, входящих в схему.

@@ ZEngine.InputSystem.InputSystem
# static class InputSystem
summary: Статические настройки подсистемы действий и тестовые методы подмены значений контролов.
members:
# public static float pressPoint
pressPoint: Порог актуации, начиная с которого контрол считается нажатым (по умолчанию 0.5).
# public static float defaultDeadzoneMin
defaultDeadzoneMin: Нижняя граница мёртвой зоны по умолчанию для процессоров `axisDeadzone` и `stickDeadzone` (0.125).
# public static float defaultDeadzoneMax
defaultDeadzoneMax: Верхняя граница мёртвой зоны по умолчанию для тех же процессоров (0.925).
# public static void SetSimulatedValue(string controlPath, float2 value)
# public static void SetSimulatedValue(string controlPath, float value)
SetSimulatedValue: Подменяет значение контрола `controlPath` на `value` (`float2` либо `float` — в `x`) до вызова `ClearSimulatedValues`; предназначено для тестов. Подмена действует на действия, но не на `InputControls.Read`.
# public static void ClearSimulatedValues()
ClearSimulatedValues: Снимает все подменённые значения контролов.

@@ ZEngine.InputSystem.RebindingOperation
# sealed class RebindingOperation
summary: Интерактивная перепривязка: ждёт, пока игрок нажмёт контрол, и подменяет им выбранную привязку действия.
remarks: Создаётся методом `InputAction.PerformInteractiveRebinding`; ждёт кнопку или стик с величиной не меньше 0.6. По умолчанию исключены `<Mouse>/position` и `<Mouse>/delta`, а отмена выполняется клавишей `Escape`. Цепочка вызовов настраивает операцию, `Start()` запускает ожидание.
example: Перепривязка клавиши с сохранением
```csharp
using ZEngine;
using ZEngine.InputSystem;

public class RebindJump : MonoBehaviour
{
    public InputActionAsset input = null!;
    RebindingOperation? op;

    public void StartRebind()
    {
        InputAction jump = input["Jump"];
        jump.Disable();                              // на время перепривязки действие отключаем
        op = jump.PerformInteractiveRebinding(0)
                 .WithControlsExcluding("<Mouse>/leftButton")
                 .OnComplete(o =>
                 {
                     Debug.Log("Новая клавиша: " + o.selectedControl);
                     PlayerPrefs.SetString("binds", input.SaveBindingOverridesAsJson());
                     o.action.Enable();
                 })
                 .OnCancel(o => o.action.Enable())
                 .Start();
    }
}
```
members:
# public string? selectedControl { get; }
selectedControl: Путь выбранного контрола после завершения операции, иначе `null`.
# public bool completed { get; }
completed: `true`, если контрол выбран и привязка подменена.
# public bool canceled { get; }
canceled: `true`, если операция отменена.
# public InputAction action { get; }
action: Действие, привязка которого перепривязывается.
# public RebindingOperation WithControlsExcluding(string path)
WithControlsExcluding: Исключает контрол `path` из кандидатов; возвращает операцию для цепочки вызовов.
# public RebindingOperation WithCancelingThrough(string path)
WithCancelingThrough: Задаёт контрол отмены вместо `<Keyboard>/escape`; возвращает операцию.
# public RebindingOperation OnComplete(Action<RebindingOperation> cb)
OnComplete: Задаёт обработчик успешного завершения; возвращает операцию.
# public RebindingOperation OnCancel(Action<RebindingOperation> cb)
OnCancel: Задаёт обработчик отмены; возвращает операцию.
# public RebindingOperation Start()
Start: Запускает ожидание нажатия; возвращает операцию.
# public void Cancel()
Cancel: Отменяет операцию, помечает её `canceled` и вызывает обработчик `OnCancel`.
# public void Dispose()
Dispose: Прекращает ожидание нажатия без вызова обработчиков.

@@ ZEngine.Networking.DownloadHandler
# class DownloadHandler
summary: Базовый обработчик полученных данных запроса `WebRequest`: хранит тело ответа как байты и как UTF-8 текст.
remarks: Обработчик заполняется, когда запрос завершён; до этого `data` пуст, а `text` — пустая строка. Для разных типов содержимого используйте наследников: `DownloadHandlerBuffer`, `DownloadHandlerTexture`, `DownloadHandlerFile`.
members:
# public DownloadHandler()
.ctor: Создаёт обработчик, сохраняющий тело ответа как есть.
# public byte[] data { get; }
data: Тело ответа в виде байтов; пустой массив, пока данных нет.
# public string text { get; }
text: Тело ответа как строка в кодировке UTF-8; пустая строка, пока данных нет.
# public bool isDone { get; }
isDone: `true`, когда ответ получен и обработан.
# public string error { get; }
error: Текст ошибки обработки данных; пустая строка, если ошибки нет.
# public void Dispose()
Dispose: Освобождает обработчик (для базового класса действий не требует).

@@ ZEngine.Networking.DownloadHandlerBuffer
# sealed class DownloadHandlerBuffer : DownloadHandler
summary: Обработчик, который хранит ответ в памяти; используется по умолчанию в `WebRequest.Get`, `Post` и `Put`.
members:
# public DownloadHandlerBuffer()
.ctor: Создаёт буферный обработчик.
# public static string GetContent(WebRequest www)
GetContent: Возвращает текст ответа запроса `www` (пустую строку, если обработчика нет).

@@ ZEngine.Networking.DownloadHandlerFile
# sealed class DownloadHandlerFile : DownloadHandler
summary: Обработчик, который сохраняет тело ответа в файл.
remarks: Ответ сначала целиком получается в память и записывается в файл по завершении запроса. Если запись не удалась (нет прав, неверный путь), запрос завершится с `DataProcessingError`, а текст ошибки будет в `error`.
members:
# public DownloadHandlerFile(string path)
.ctor: Создаёт обработчик, который запишет ответ в файл `path`.

@@ ZEngine.Networking.DownloadHandlerTexture
# sealed class DownloadHandlerTexture : DownloadHandler
summary: Обработчик, который декодирует ответ как изображение (PNG, JPEG, TGA, BMP) в `Texture2D`.
remarks: Если данные не удалось декодировать, запрос завершается с `DataProcessingError`, а `texture` остаётся `null`. Обычно создаётся через `WebRequestTexture.GetTexture`.
members:
# public DownloadHandlerTexture()
.ctor: Создаёт обработчик текстуры.
# public Texture2D? texture { get; }
texture: Декодированная текстура или `null`, пока ответ не получен или не удалось декодировать.
# public static Texture2D? GetContent(WebRequest www)
GetContent: Возвращает текстуру из обработчика запроса `www` или `null`, если обработчик не `DownloadHandlerTexture` либо данных нет.

@@ ZEngine.Networking.UploadHandler
# class UploadHandler
summary: Базовый обработчик отправляемых данных запроса `WebRequest`: тело запроса и его MIME-тип.
members:
# public UploadHandler()
.ctor: Создаёт пустой обработчик.
# public byte[] data { get; set; }
data: Отправляемые байты.
# public string? contentType { get; set; }
contentType: MIME-тип тела (заголовок `Content-Type`); используется, если заголовок не задан через `SetRequestHeader`.
# public void Dispose()
Dispose: Освобождает обработчик (для базового класса действий не требует).

@@ ZEngine.Networking.UploadHandlerRaw
# sealed class UploadHandlerRaw : UploadHandler
summary: Обработчик, отправляющий переданный массив байтов как тело запроса.
members:
# public UploadHandlerRaw(byte[]? data)
.ctor: Создаёт обработчик с телом `data`; `null` означает пустое тело.

@@ ZEngine.Networking.WebRequest
# sealed class WebRequest
summary: HTTP(S)-запрос и запрос файла (`file://`), выполняемый в фоне: создаётся фабричными методами, отправляется `SendWebRequest()` и ожидается в корутине или через `await`.
remarks: Схема работы: создайте запрос (`Get`, `Post`, `Put`, `Delete`, `Head` или конструктор), при необходимости задайте заголовки и `timeout`, вызовите `SendWebRequest()` и дождитесь операции (`yield return` или `await`), затем читайте `result`, `responseCode`, `error` и `downloadHandler`. Один запрос отправляется один раз: повторный `SendWebRequest()` бросает `InvalidOperationException`. HTTP-статус 400 и выше даёт `ProtocolError`, но тело ответа всё равно доступно. Для `Delete` и `Head` обработчик ответа по умолчанию не создаётся (`downloadHandler` равен `null`). Запрос стоит освобождать `Dispose()` (удобно через `using`).
example: GET в корутине и разбор результата
```csharp
using System.Collections;
using ZEngine;
using ZEngine.Networking;

public class LoadJson : MonoBehaviour
{
    IEnumerator Start()
    {
        using var req = WebRequest.Get("https://example.com/data.json");
        req.timeout = 10;                               // секунд
        req.SetRequestHeader("Accept", "application/json");
        yield return req.SendWebRequest();

        if (req.result == WebRequestResult.Success)
            Debug.Log(req.downloadHandler!.text);
        else
            Debug.LogError($"{req.responseCode} {req.error}");
    }
}
```
example: Отправка JSON и загрузка картинки
```csharp
using System.Collections;
using ZEngine;
using ZEngine.Networking;

public class Api : MonoBehaviour
{
    IEnumerator Start()
    {
        // POST с JSON-телом.
        using (var post = WebRequest.Post("https://example.com/api/score", "{\"score\":42}", "application/json"))
        {
            yield return post.SendWebRequest();
            Debug.Log($"POST: {post.result}, код {post.responseCode}");
        }

        // Картинка из сети.
        using (var tex = WebRequestTexture.GetTexture("https://example.com/icon.png"))
        {
            yield return tex.SendWebRequest();
            Texture2D? icon = DownloadHandlerTexture.GetContent(tex);
            if (icon != null) Debug.Log($"Иконка {icon.width}x{icon.height}");
        }
    }
}
```
members:
# public WebRequest(string url, string method = "GET", DownloadHandler? downloadHandler = null, UploadHandler? uploadHandler = null)
.ctor: Создаёт запрос на `url` с HTTP-методом `method` (по умолчанию GET), обработчиком ответа `downloadHandler` и обработчиком отправки `uploadHandler` (оба необязательны). Запрос не отправляется до `SendWebRequest()`.
# public const string kHttpVerbGET = "GET"
kHttpVerbGET: Метод `GET`.
# public const string kHttpVerbPOST = "POST"
kHttpVerbPOST: Метод `POST`.
# public const string kHttpVerbPUT = "PUT"
kHttpVerbPUT: Метод `PUT`.
# public const string kHttpVerbDELETE = "DELETE"
kHttpVerbDELETE: Метод `DELETE`.
# public const string kHttpVerbHEAD = "HEAD"
kHttpVerbHEAD: Метод `HEAD`.
# public string url { get; set; }
url: Адрес запроса: `http://`, `https://` или `file://`.
# public string method { get; set; }
method: HTTP-метод запроса (регистр не важен).
# public int timeout { get; set; }
timeout: Тайм-аут, секунд; 0 (по умолчанию) — без тайм-аута.
# public int redirectLimit { get; set; }
redirectLimit: Следовать ли перенаправлениям: 0 — не следовать, положительное значение (по умолчанию 32) включает следование. Точное число переходов не ограничивается.
# public DownloadHandler? downloadHandler { get; set; }
downloadHandler: Обработчик ответа; по умолчанию у `Get`, `Post`, `Put` — `DownloadHandlerBuffer`.
# public UploadHandler? uploadHandler { get; set; }
uploadHandler: Обработчик отправляемого тела; у `Post` и `Put` — `UploadHandlerRaw`.
# public bool disposeDownloadHandlerOnDispose { get; set; }
disposeDownloadHandlerOnDispose: Если `true` (по умолчанию), `Dispose()` освобождает и `downloadHandler`.
# public WebRequestResult result { get; }
result: Итог запроса: `InProgress` до завершения, затем `Success`, `ConnectionError`, `ProtocolError` или `DataProcessingError`.
# public long responseCode { get; }
responseCode: HTTP-код ответа; 0, если ответа нет.
# public string? error { get; }
error: Текст ошибки или `null`, если запрос завершился успешно (или ещё выполняется).
# public bool isDone { get; }
isDone: `true`, когда запрос завершён (успешно или с ошибкой).
# public float downloadProgress { get; }
downloadProgress: Прогресс получения ответа от 0 до 1; 0, пока размер ответа неизвестен.
# public float uploadProgress { get; }
uploadProgress: Прогресс отправки тела запроса от 0 до 1.
# public ulong downloadedBytes { get; }
downloadedBytes: Число уже полученных байтов ответа.
# public static WebRequest Get(string uri)
Get: Создаёт GET-запрос с обработчиком `DownloadHandlerBuffer`.
# public static WebRequest Delete(string uri)
Delete: Создаёт DELETE-запрос; обработчик ответа не создаётся.
# public static WebRequest Head(string uri)
Head: Создаёт HEAD-запрос; тела ответа нет, интересны заголовки (`GetResponseHeader`).
# public static WebRequest Put(string uri, byte[] data)
# public static WebRequest Put(string uri, string data)
Put: Создаёт PUT-запрос с телом `data`: для `byte[]` тип содержимого `application/octet-stream`, для `string` (UTF-8) — `text/plain`.
# public static WebRequest Post(string uri, string postData, string contentType)
# public static WebRequest Post(string uri, WWWForm form)
Post: Создаёт POST-запрос: либо с текстовым телом `postData` и типом `contentType`, либо с формой `form` (`WWWForm`; тип содержимого выбирается по её содержимому).
# public static WebRequest PostWwwForm(string uri, string form)
PostWwwForm: Создаёт POST-запрос с готовой строкой формы `form` (`a=1&b=2`) и типом `application/x-www-form-urlencoded`.
# public void SetRequestHeader(string name, string value)
SetRequestHeader: Устанавливает заголовок запроса, заменяя прежнее значение; имя заголовка не должно быть пустым.
# public string? GetRequestHeader(string name)
GetRequestHeader: Возвращает значение заданного заголовка запроса или `null`.
# public string? GetResponseHeader(string name)
GetResponseHeader: Возвращает значение заголовка ответа (без учёта регистра) или `null`, если ответа ещё нет или заголовка нет.
# public Dictionary<string, string>? GetResponseHeaders()
GetResponseHeaders: Возвращает все заголовки ответа или `null`, пока запрос не завершён.
# public WebRequestAsyncOperation SendWebRequest()
SendWebRequest: Отправляет запрос в фоне и возвращает операцию, которую можно вернуть из корутины (`yield return`) или ожидать через `await`. Повторная отправка бросает `InvalidOperationException`.
# public void Abort()
Abort: Прерывает незавершённый запрос: он завершается с `ConnectionError` и текстом `Request aborted`.
# public void Dispose()
Dispose: Освобождает ресурсы запроса, а также обработчик отправки и (при `disposeDownloadHandlerOnDispose`) обработчик ответа.
# public static string EscapeURL(string s)
EscapeURL: Кодирует строку для использования в URL (процентное кодирование).
# public static string UnEscapeURL(string s)
UnEscapeURL: Декодирует строку, закодированную `EscapeURL`.

@@ ZEngine.Networking.WebRequestAsyncOperation
# sealed class WebRequestAsyncOperation : AsyncOperation
summary: Асинхронная операция отправленного запроса: её можно вернуть из корутины или ожидать через `await`.
members:
# public WebRequest webRequest { get; }
webRequest: Запрос, которому принадлежит операция.
# public override bool isDone { get; }
isDone: `true`, когда запрос завершён.
# public override float progress { get; }
progress: Прогресс операции от 0 до 1 (получение ответа занимает до 0.9; по завершении 1).

@@ ZEngine.Networking.WebRequestResult
# enum WebRequestResult
summary: Итог выполнения `WebRequest`.
members:
# InProgress = 0
InProgress: Запрос ещё выполняется.
# Success = 1
Success: Запрос выполнен: HTTP-статус ниже 400, данные обработаны.
# ConnectionError = 2
ConnectionError: Не удалось соединиться или передать данные (сеть, DNS, неподдерживаемый протокол, прерывание через `Abort`).
# ProtocolError = 3
ProtocolError: Сервер вернул HTTP-статус 400 и выше; `responseCode` и `error` содержат подробности.
# DataProcessingError = 4
DataProcessingError: Ответ получен, но обработчик (`DownloadHandlerTexture`, `DownloadHandlerFile`) не смог его обработать.

@@ ZEngine.Networking.WebRequestTexture
# static class WebRequestTexture
summary: Фабрика запросов для загрузки текстур.
members:
# public static WebRequest GetTexture(string uri)
GetTexture: Создаёт GET-запрос с обработчиком `DownloadHandlerTexture`; результат читается через `DownloadHandlerTexture.GetContent(request)`.

@@ ZEngine.Networking.WWWForm
# sealed class WWWForm
summary: Форма для POST-запроса: поля и бинарные данные, кодируются как `application/x-www-form-urlencoded` или как `multipart/form-data`.
remarks: Пока добавлены только текстовые поля, форма кодируется как urlencoded; после `AddBinaryData` — как multipart (с границей, которая подставляется в `headers`).
example: Отправка формы с файлом
```csharp
using System.Collections;
using ZEngine;
using ZEngine.Networking;

public class Upload : MonoBehaviour
{
    public IEnumerator SendScore(string player, int score, byte[] screenshot)
    {
        var form = new WWWForm();
        form.AddField("player", player);
        form.AddField("score", score);
        form.AddBinaryData("screenshot", screenshot, "shot.png", "image/png");

        using var req = WebRequest.Post("https://example.com/upload", form);
        yield return req.SendWebRequest();
        Debug.Log(req.result == WebRequestResult.Success ? "Отправлено" : "Ошибка: " + req.error);
    }
}
```
members:
# public WWWForm()
.ctor: Создаёт пустую форму.
# public Dictionary<string, string> headers { get; }
headers: Заголовки для запроса (`Content-Type` с нужным типом и границей); при каждом обращении возвращается новый словарь.
# public byte[] data { get; }
data: Тело формы в виде байтов.
# public void AddField(string fieldName, string value)
# public void AddField(string fieldName, int i)
AddField: Добавляет текстовое поле формы: `fieldName` — имя, значение — строка или целое число.
# public void AddBinaryData(string fieldName, byte[] contents, string? fileName = null, string? mimeType = null)
AddBinaryData: Добавляет бинарное поле (файл) `contents`; `fileName` (по умолчанию `file.dat`) и `mimeType` (по умолчанию `application/octet-stream`). Форма переключается в режим `multipart/form-data`.

@@ ZEngine.Playables.DirectorUpdateMode
# enum DirectorUpdateMode
summary: Режим обновления времени графа `PlayableGraph` или `PlayableDirector`.
members:
# GameTime = 0
GameTime: Время продвигается на `Time.deltaTime` (с учётом `Time.timeScale`).
# UnscaledGameTime = 1
UnscaledGameTime: Время продвигается на `Time.unscaledDeltaTime` (не зависит от `timeScale`).
# Manual = 2
Manual: Время не продвигается само: обновление вызывается вручную (`PlayableGraph.Evaluate`, `PlayableDirector.Evaluate`).

@@ ZEngine.Playables.FrameData
# struct FrameData
summary: Данные кадра, передаваемые в методы `PlayableBehaviour`: прошедшее время, веса, скорость и состояние.
members:
# public float deltaTime
deltaTime: Время, прошедшее с прошлого обновления графа, с. Заполняется для `OnBehaviourPlay`, `OnBehaviourPause` и `PrepareFrame`; в `ProcessFrame` равно 0.
# public float weight
weight: Вес узла относительно выхода, с учётом весов входов по пути до выхода.
# public float effectiveWeight
effectiveWeight: Эффективный вес узла (в текущей реализации совпадает с `weight`).
# public double effectiveSpeed
effectiveSpeed: Эффективная скорость узла: произведение скоростей узлов по пути от выхода. В `ProcessFrame` равна 0.
# public PlayState effectivePlayState
effectivePlayState: Эффективное состояние воспроизведения: `Playing`, если граф и узел играют.
# public bool seekOccurred
seekOccurred: Был ли скачок по времени (в текущей реализации не используется).
# public int frameId
frameId: Номер обновления графа (растёт при каждом `Evaluate`).

@@ ZEngine.Playables.Playable
# class Playable
summary: Узел графа воспроизведения: время, скорость, длительность, состояние воспроизведения и входы с весами. Базовый класс всех узлов.
remarks: Узлы создаются в графе `PlayableGraph` фабричными методами `Create` производных типов. Входы связываются через `ConnectInput`/`AddInput` (вес входа задаёт вклад источника), а корневой узел подключается к выходу `PlayableOutput`. Время узла продвигается, только пока он играет и граф запущен. Простой `Playable.Create` создаёт пустой узел, который лишь смешивает входы по весам. Узел остаётся действительным, пока не вызван `Destroy()` или не уничтожен граф.
members:
# protected Playable()
.ctor: Защищённый конструктор для производных узлов; создавайте узлы через `Create` производных типов.
# public static Playable Null { get; }
Null: Специальный пустой узел: «ничего не подключено»; `IsNull()` равно `true`.
# public static Playable Create(PlayableGraph graph, int inputCount = 0)
Create: Создаёт простой узел в графе `graph` с `inputCount` пустых входов.
# public bool IsValid()
IsValid: `true`, если узел принадлежит действительному графу и не уничтожен.
# public bool IsNull()
IsNull: `true`, если узел недействителен (`Playable.Null`, уничтожен или граф уничтожен).
# public PlayableGraph GetGraph()
GetGraph: Возвращает граф узла; для `Playable.Null` выбрасывает `InvalidOperationException`.
# public int GetInputCount()
GetInputCount: Возвращает число входов узла.
# public void SetInputCount(int count)
SetInputCount: Меняет число входов: лишние отключаются и удаляются, недостающие добавляются пустыми.
# public Playable GetInput(int index)
GetInput: Возвращает узел, подключённый ко входу `index`, или `Playable.Null`.
# public float GetInputWeight(int index)
GetInputWeight: Возвращает вес входа `index` (0, если индекса нет).
# public void SetInputWeight(int index, float weight)
# public void SetInputWeight(Playable input, float weight)
SetInputWeight: Задаёт вес входа: по индексу `index` либо для всех входов, к которым подключён узел `input`.
# public int GetOutputCount()
GetOutputCount: Возвращает число узлов, к которым подключён этот узел.
# public bool ConnectInput(int inputIndex, Playable source, int sourceOutputPort = 0, float weight = 0f)
ConnectInput: Подключает `source` ко входу `inputIndex` этого узла (недостающие входы добавляются) с весом `weight`; прежний источник отключается. Возвращает `false`, если узел из другого графа, `null` или `Playable.Null`.
# public int AddInput(Playable source, int sourceOutputPort = 0, float weight = 0f)
AddInput: Добавляет новый вход, подключает к нему `source` с весом `weight` и возвращает индекс входа.
# public void DisconnectInput(int inputIndex)
DisconnectInput: Отключает источник от входа `inputIndex`, вход остаётся пустым с нулевым весом.
# public double GetTime()
GetTime: Возвращает локальное время узла, с.
# public void SetTime(double value)
SetTime: Задаёт локальное время узла и сбрасывает признак завершения.
# public double GetSpeed()
GetSpeed: Возвращает скорость узла (множитель времени; по умолчанию 1).
# public void SetSpeed(double value)
SetSpeed: Задаёт скорость узла.
# public double GetDuration()
GetDuration: Возвращает длительность узла, с (по умолчанию `Infinity`).
# public void SetDuration(double value)
SetDuration: Задаёт длительность; по достижении времени, равного длительности, узел помечается завершённым.
# public PlayState GetPlayState()
GetPlayState: Возвращает состояние узла: `Playing` (по умолчанию) или `Paused`.
# public void Play()
Play: Переводит узел в состояние `Playing`.
# public void Pause()
Pause: Переводит узел в состояние `Paused`; время не продвигается.
# public bool IsDone()
IsDone: `true`, если узел завершён (время достигло длительности или вызван `SetDone(true)`).
# public void SetDone(bool value)
SetDone: Устанавливает или сбрасывает признак завершения узла.
# public void Destroy()
Destroy: Уничтожает узел: отключает его входы и выходы и удаляет из графа.
# public override string ToString()
ToString: Возвращает имя типа узла.

@@ ZEngine.Playables.PlayableBehaviour
# class PlayableBehaviour
summary: Базовый класс поведения узла `ScriptPlayable<T>`: переопределите нужные методы, чтобы выполнять свой код при запуске графа, смене состояния и каждом кадре.
remarks: Исключения в методах перехватываются и пишутся в Console. `PrepareFrame` вызывается для всех узлов дерева перед обработкой, `ProcessFrame` — после подготовки, и в `playerData` приходят пользовательские данные выхода (`PlayableOutput.SetUserData`), например привязанный объект. `OnBehaviourPlay` и `OnBehaviourPause` вызываются при смене эффективного состояния воспроизведения.
example: Своё поведение узла: счётчик и перемещение привязанного объекта
```csharp
using ZEngine;
using ZEngine.Playables;

public class MoveBehaviour : PlayableBehaviour
{
    public float3 target;
    float3 start;
    bool started;

    public override void OnBehaviourPlay(Playable playable, FrameData info)
    {
        Debug.Log("Узел начал играть");
    }

    public override void ProcessFrame(Playable playable, FrameData info, object? playerData)
    {
        if (playerData is not Transform tr) return;      // данные выхода: привязанный Transform
        if (!started) { start = tr.position; started = true; }
        float t = (float)(playable.GetTime() / 2.0);      // за 2 секунды
        tr.position = math.lerp(start, target, math.saturate(t));
    }
}

public class MoveRunner : MonoBehaviour
{
    public float3 target = new float3(0, 3, 0);
    PlayableGraph graph;

    void Start()
    {
        graph = PlayableGraph.Create("Move");
        var node = ScriptPlayable<MoveBehaviour>.Create(graph);
        node.GetBehaviour().target = target;
        var output = ScriptPlayableOutput.Create(graph, "Out");
        output.SetUserData(transform);
        output.SetSourcePlayable(node);
        graph.Play();
    }

    void OnDestroy() => graph.Destroy();
}
```
members:
# public PlayableBehaviour()
.ctor: Создаёт поведение; обычно вызывается через `ScriptPlayable<T>.Create`.
# public virtual void OnGraphStart(Playable playable)
OnGraphStart: Вызывается при запуске графа (`PlayableGraph.Play`).
# public virtual void OnGraphStop(Playable playable)
OnGraphStop: Вызывается при остановке графа (`PlayableGraph.Stop`).
# public virtual void OnPlayableCreate(Playable playable)
OnPlayableCreate: Вызывается после создания узла, к которому привязано поведение.
# public virtual void OnPlayableDestroy(Playable playable)
OnPlayableDestroy: Вызывается при уничтожении узла.
# public virtual void OnBehaviourPlay(Playable playable, FrameData info)
OnBehaviourPlay: Вызывается, когда узел и граф начинают играть.
# public virtual void OnBehaviourPause(Playable playable, FrameData info)
OnBehaviourPause: Вызывается, когда узел или граф перестают играть.
# public virtual void PrepareFrame(Playable playable, FrameData info)
PrepareFrame: Вызывается при каждом обновлении графа до продвижения времени узла и до `ProcessFrame`; здесь доступны `deltaTime` и `effectiveSpeed`.
# public virtual void ProcessFrame(Playable playable, FrameData info, object? playerData)
ProcessFrame: Вызывается при каждом обновлении после подготовки всех узлов (время узла уже продвинуто); `playerData` — пользовательские данные выхода (`PlayableOutput.SetUserData`) или `null`. В `info` доступны `weight` и `effectiveWeight`, а `deltaTime` равен 0.

@@ ZEngine.Playables.PlayableGraph
# sealed class PlayableGraph
summary: Граф воспроизведения: набор узлов `Playable` и выходов `PlayableOutput`, который обновляется каждый кадр и записывает результат в выходы.
remarks: Подсистема Playables — общий механизм «дерева узлов с временем и весами», на котором построены Timeline (`PlayableDirector`), смешивание анимаций (`AnimationMixerPlayable`, `AnimationLayerMixerPlayable`) и звук (`AudioPlayableOutput`). Типичная последовательность: `PlayableGraph.Create` → создать узлы и связать входы → создать выход и назначить ему корневой узел (`SetSourcePlayable`) → `Play()`. Граф обновляется автоматически согласно режиму `DirectorUpdateMode`, либо вручную через `Evaluate`. Граф нужно уничтожать (`Destroy()`), когда он больше не нужен; при сбросе подсистемы (выход из Play Mode) все оставшиеся графы уничтожаются.
example: Ручное обновление графа
```csharp
using ZEngine;
using ZEngine.Playables;

public class ManualGraph : MonoBehaviour
{
    PlayableGraph graph;

    void Start()
    {
        graph = PlayableGraph.Create("Manual");
        graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);   // не обновлять само

        var node = ScriptPlayable<LogBehaviour>.Create(graph);
        ScriptPlayableOutput.Create(graph, "Out").SetSourcePlayable(node);
        graph.Play();
    }

    void Update()
    {
        // Продвигаем граф сами, например в такт игровой логике.
        if (Input.GetKeyDown(KeyCode.Space)) graph.Evaluate(0.1f);
    }

    void OnDestroy()
    {
        if (graph.IsValid()) graph.Destroy();
    }
}

public class LogBehaviour : PlayableBehaviour
{
    public override void PrepareFrame(Playable playable, FrameData info)
        => Debug.Log($"t = {playable.GetTime():F1}, кадр {info.frameId}");
}
```
members:
# public string name { get; }
name: Имя графа, заданное при создании.
# public static PlayableGraph Create(string name = "")
Create: Создаёт новый граф с именем `name` (может быть пустым). Граф сразу регистрируется и обновляется системой, пока запущен.
# public bool IsValid()
IsValid: `true`, пока граф не уничтожен.
# public bool IsPlaying()
IsPlaying: `true`, если граф запущен (`Play`) и действителен.
# public bool IsDone()
IsDone: `true`, если все узлы-источники выходов завершены (у графа без источников — `true`).
# public bool Connect(Playable source, int sourcePort, Playable destination, int destinationPort)
Connect: Подключает выход узла `source` к входу `destinationPort` узла `destination`, сохраняя вес входа. Возвращает `false`, если узлы из разных графов.
# public void Disconnect(Playable destination, int inputPort)
Disconnect: Отключает источник от входа `inputPort` узла `destination`.
# public void SetTimeUpdateMode(DirectorUpdateMode mode)
SetTimeUpdateMode: Задаёт режим продвижения времени: `GameTime` (по умолчанию), `UnscaledGameTime` или `Manual`.
# public DirectorUpdateMode GetTimeUpdateMode()
GetTimeUpdateMode: Возвращает режим продвижения времени.
# public int GetPlayableCount()
GetPlayableCount: Возвращает число узлов в графе.
# public int GetOutputCount()
GetOutputCount: Возвращает число выходов графа.
# public PlayableOutput? GetOutput(int index)
GetOutput: Возвращает выход по индексу или `null`, если индекс вне диапазона.
# public Playable GetRootPlayable(int index)
GetRootPlayable: Возвращает узел с номером `index` среди узлов, которые ни к чему не подключены (корневых); `Playable.Null`, если такого нет.
# public void Play()
Play: Запускает граф: он начнёт обновляться, а узлы получат `OnGraphStart`.
# public void Stop()
Stop: Останавливает граф; узлы получают `OnGraphStop` (граф и узлы остаются).
# public void Destroy()
Destroy: Останавливает граф, освобождает его выходы и уничтожает все узлы; после этого граф недействителен.
# public void Evaluate(float deltaTime = 0f)
Evaluate: Продвигает граф на `deltaTime` секунд и записывает выходы. Нужен в режиме `Manual`; с нулевым `deltaTime` перерисовывает текущее состояние без продвижения времени.

@@ ZEngine.Playables.PlayableOutput
# abstract class PlayableOutput
summary: Базовый класс выходов графа: связывает корневой узел с получателем результата (аниматор, источник звука, пользовательский код).
members:
# protected PlayableOutput()
.ctor: Защищённый конструктор для производных выходов; создавайте выходы через `Create` производных типов.
# public string name { get; }
name: Имя выхода, заданное при создании.
# public bool IsOutputValid()
IsOutputValid: `true`, если выход принадлежит действительному графу.
# public void SetSourcePlayable(Playable playable, int port = 0)
SetSourcePlayable: Назначает источник выхода: узел `playable` и номер его выходного порта `port` (по умолчанию 0).
# public Playable GetSourcePlayable()
GetSourcePlayable: Возвращает источник выхода (`Playable.Null`, если не задан).
# public void SetWeight(float value)
SetWeight: Задаёт вес выхода от 0 до 1; при 0 выход ничего не применяет.
# public float GetWeight()
GetWeight: Возвращает вес выхода (по умолчанию 1).
# public void SetUserData(object? value)
SetUserData: Сохраняет произвольные данные, которые передаются в `PlayableBehaviour.ProcessFrame` как `playerData`.
# public object? GetUserData()
GetUserData: Возвращает данные, заданные `SetUserData`, или `null`.

@@ ZEngine.Playables.PlayState
# enum PlayState
summary: Состояние воспроизведения узла или графа.
members:
# Paused = 0
Paused: Воспроизведение приостановлено: время узла не продвигается.
# Playing = 1
Playing: Воспроизведение идёт.

@@ ZEngine.Playables.ScriptPlayable<T>
# sealed class ScriptPlayable<T> : Playable
summary: Узел графа, в котором работает ваш `PlayableBehaviour`: типизированный доступ к поведению через `GetBehaviour()`.
remarks: Параметр `T` — наследник `PlayableBehaviour` с конструктором по умолчанию. Узел не вычисляет позу сам: он вызывает методы поведения (`PrepareFrame`, `ProcessFrame`, `OnBehaviourPlay` и т. д.); входы смешиваются по весам для анимации, если под узлом лежат анимационные узлы.
members:
# public static ScriptPlayable<T> Create(PlayableGraph graph, int inputCount = 0)
# public static ScriptPlayable<T> Create(PlayableGraph graph, T template, int inputCount = 0)
Create: Создаёт узел в графе `graph` с `inputCount` входов. Вариант без `template` создаёт новый экземпляр `T`; с `template` использует переданный экземпляр поведения.
# public T GetBehaviour()
GetBehaviour: Возвращает экземпляр `T`, выполняемый узлом, чтобы задавать ему поля.

@@ ZEngine.Playables.ScriptPlayableOutput
# sealed class ScriptPlayableOutput : PlayableOutput
summary: Выход графа без получателя: вызывает поведения узлов и передаёт им `userData` как `playerData`.
members:
# public ScriptPlayableOutput()
.ctor: Конструктор по умолчанию; выходы создаются методом `Create`, который регистрирует выход в графе.
# public static ScriptPlayableOutput Create(PlayableGraph graph, string name)
Create: Создаёт выход с именем `name` и регистрирует его в графе. Источник задаётся методом `SetSourcePlayable`, а данные для поведений — `SetUserData`.

@@ ZEngine.Scripting.LifecycleManagement.OnCodeDeinitializingAttribute
# sealed class OnCodeDeinitializingAttribute : Attribute
summary: Помечает статический метод без параметров, который вызывается перед сохранением состояния объектов для перезагрузки кода.
remarks: Это первый шаг цепочки перезагрузки (затем `OnCodeUnloading`, `OnCodeLoaded`, `OnCodeInitializing`). Подробнее о порядке см. `OnCodeLoadedAttribute`.
members:
# public OnCodeDeinitializingAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Scripting.LifecycleManagement.OnCodeInitializingAttribute
# sealed class OnCodeInitializingAttribute : Attribute
summary: Помечает статический метод без параметров, который вызывается после того, как объекты восстановлены после загрузки или перезагрузки кода; замена устаревших `InitializeOnLoad` и `InitializeOnLoadMethod`.
remarks: Подходит для регистрации обработчиков событий и инициализации статических данных, которым нужны уже восстановленные объекты. Подробнее о порядке см. `OnCodeLoadedAttribute`.
members:
# public OnCodeInitializingAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Scripting.LifecycleManagement.OnCodeLoadedAttribute
# sealed class OnCodeLoadedAttribute : Attribute
summary: Помечает статический метод без параметров, который вызывается после загрузки кода: при старте редактора или плеера и после каждой перезагрузки кода.
remarks: Атрибуты пространства имён `LifecycleManagement` отмечают статические методы без параметров (любой видимости, в любых классах сборок проекта); исключения методов пишутся в Console. Порядок при перезагрузке кода: `OnCodeDeinitializing` (до сохранения состояния объектов) → `OnCodeUnloading` (перед выгрузкой старого кода) → `OnCodeLoaded` (после загрузки) → `OnCodeInitializing` (после восстановления объектов). Вход в Play Mode: `OnExitingEditMode` → цепочка перезагрузки (если включено «Reset script statics on Play») → `OnEnteringPlayMode` (`ZEngine`) → `RuntimeInitializeOnLoadMethod`; выход из Play Mode: `OnExitingPlayMode` → `OnEnteringEditMode`. `[InitializeOnLoad]` и `[InitializeOnLoadMethod]` работают, но устарели.
example: Хуки жизненного цикла кода
```csharp
using ZEngine;
using ZEngine.Scripting.LifecycleManagement;

static class CodeLifecycle
{
    static int instances;

    [OnCodeUnloading]
    static void BeforeUnload()
    {
        // Последний шанс освободить статические ресурсы старого кода.
        Debug.Log("Код выгружается");
    }

    [OnCodeLoaded]
    static void Loaded() => Debug.Log("Код загружен");

    [OnCodeInitializing]
    static void Init()
    {
        instances = 0;
        Debug.Log("Объекты восстановлены, можно подписываться на события");
    }

    [OnExitingEditMode]
    static void LeavingEditMode() => Debug.Log("Входим в Play Mode");

    [OnEnteringEditMode]
    static void BackToEditMode() => Debug.Log("Вернулись в Edit Mode");
}
```
members:
# public OnCodeLoadedAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Scripting.LifecycleManagement.OnCodeUnloadingAttribute
# sealed class OnCodeUnloadingAttribute : Attribute
summary: Помечает статический метод без параметров, который вызывается непосредственно перед выгрузкой старого кода.
remarks: Последний момент, чтобы отписаться от событий, остановить фоновые задачи и освободить статические ресурсы старого кода. Подробнее о порядке см. `OnCodeLoadedAttribute`.
members:
# public OnCodeUnloadingAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Scripting.LifecycleManagement.OnEnteringEditModeAttribute
# sealed class OnEnteringEditModeAttribute : Attribute
summary: Помечает статический метод без параметров, который вызывается при возврате редактора в Edit Mode после выхода из Play Mode.
remarks: Подробнее о порядке см. `OnCodeLoadedAttribute`.
members:
# public OnEnteringEditModeAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Scripting.LifecycleManagement.OnExitingEditModeAttribute
# sealed class OnExitingEditModeAttribute : Attribute
summary: Помечает статический метод без параметров, который вызывается при выходе редактора из Edit Mode, то есть перед входом в Play Mode.
remarks: Подробнее о порядке см. `OnCodeLoadedAttribute`.
members:
# public OnExitingEditModeAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Testing.Assert
# static class Assert
summary: Набор статических проверок для тестов: при невыполнении условия выбрасывается `AssertionException`, и тест считается проваленным.
remarks: Сообщение `message`, если задано, добавляется к описанию ошибки. Числа сравниваются по значению независимо от типа (`int` и `double` равны, если значения совпадают); коллекции сравниваются поэлементно; уничтоженные объекты движка считаются равными `null`. Помимо проверок есть методы завершения теста: `Pass`, `Ignore`, `Inconclusive`, `Fail`.
example: Типичные проверки
```csharp
using System;
using ZEngine;
using ZEngine.Testing;

public class MathTests
{
    [Test]
    public void Clamp_Works()
    {
        Assert.AreEqual(1f, math.saturate(5f));
        Assert.AreApproximatelyEqual(0.5f, math.lerp(0f, 1f, 0.5f), 1e-4f);
        Assert.IsTrue(math.distance(float3.zero, new float3(1f)) > 1f, "диагональ куба длиннее ребра");
    }

    [Test]
    public void Throws_OnBadArgument()
    {
        var ex = Assert.Throws<ArgumentNullException>(() => new System.IO.StreamReader((System.IO.Stream)null!));
        Assert.IsNotNull(ex);
        Assert.DoesNotThrow(() => math.clamp(1, 0, 2));
    }

    [Test]
    public void Collections()
    {
        var list = new[] { 1, 2, 3 };
        Assert.Contains(2, list);
        Assert.IsNotEmpty(list);
        Assert.AreEqual(new[] { 1, 2, 3 }, list);   // поэлементное сравнение
    }
}
```
members:
# public static void Fail(string message = "")
Fail: Проваливает тест с сообщением `message`.
# public static void Pass(string message = "")
Pass: Немедленно завершает тест как пройденный (остальной код теста не выполняется).
# public static void Ignore(string message = "")
Ignore: Завершает тест как пропущенный (`Skipped`) с сообщением `message`.
# public static void Inconclusive(string message = "")
Inconclusive: Завершает тест с результатом «неопределённо» (`Inconclusive`).
# public static void IsTrue(bool condition, string? message = null)
IsTrue: Проверяет, что `condition` равно `true`.
# public static void True(bool condition, string? message = null)
True: Синоним `IsTrue`.
# public static void IsFalse(bool condition, string? message = null)
IsFalse: Проверяет, что `condition` равно `false`.
# public static void False(bool condition, string? message = null)
False: Синоним `IsFalse`.
# public static void IsNull(object? value, string? message = null)
IsNull: Проверяет, что значение равно `null` (уничтоженный объект движка тоже считается `null`).
# public static void IsNotNull(object? value, string? message = null)
IsNotNull: Проверяет, что значение не `null` (уничтоженный объект движка считается `null`).
# public static void AreEqual(object? expected, object? actual, string? message = null)
# public static void AreEqual(double expected, double actual, double delta, string? message = null)
AreEqual: Проверяет равенство: для объектов — числа сравниваются по значению, коллекции поэлементно; для `double` с параметром `delta` допустимо расхождение не больше `delta`.
# public static void AreNotEqual(object? expected, object? actual, string? message = null)
AreNotEqual: Проверяет, что значения не равны (по тем же правилам, что `AreEqual`).
# public static void AreApproximatelyEqual(float expected, float actual, float tolerance = 1E-05f, string? message = null)
AreApproximatelyEqual: Проверяет равенство чисел `float` с допуском `tolerance` (по умолчанию 1e-5).
# public static void AreSame(object? expected, object? actual, string? message = null)
AreSame: Проверяет, что оба аргумента — один и тот же объект (по ссылке).
# public static void Greater(IComparable a, IComparable b, string? message = null)
Greater: Проверяет, что `a` строго больше `b`.
# public static void Less(IComparable a, IComparable b, string? message = null)
Less: Проверяет, что `a` строго меньше `b`.
# public static void Contains(object? expected, IEnumerable collection, string? message = null)
Contains: Проверяет, что коллекция содержит элемент, равный `expected`.
# public static void IsEmpty(IEnumerable collection, string? message = null)
IsEmpty: Проверяет, что коллекция пуста.
# public static void IsNotEmpty(IEnumerable collection, string? message = null)
IsNotEmpty: Проверяет, что в коллекции есть хотя бы один элемент.
# public static T Throws<T>(Action code, string? message = null) where T : Exception
Throws: Проверяет, что `code` выбрасывает исключение точно типа `T` (производные типы не подходят) и возвращает его.
# public static T Catch<T>(Action code, string? message = null) where T : Exception
Catch: Проверяет, что `code` выбрасывает исключение типа `T` или производного от него, и возвращает его.
# public static void DoesNotThrow(Action code, string? message = null)
DoesNotThrow: Проверяет, что `code` не выбрасывает исключений.

@@ ZEngine.Testing.AssertionException
# class AssertionException : Exception
summary: Исключение, которым проверки `Assert` сообщают о провале теста.
members:
# public AssertionException(string message)
.ctor: Создаёт исключение с сообщением `message`.

@@ ZEngine.Testing.CategoryAttribute
# sealed class CategoryAttribute : Attribute
summary: Относит тест или класс с тестами к категории; категории можно использовать для фильтрации запуска.
remarks: Можно указывать несколько раз; категории класса и метода объединяются.
members:
# public CategoryAttribute(string name)
.ctor: Создаёт атрибут с именем категории `name`.
# public readonly string Name
Name: Имя категории.

@@ ZEngine.Testing.IgnoreAttribute
# sealed class IgnoreAttribute : Attribute
summary: Помечает тест или весь класс как пропускаемый; тест получает статус «Skipped» с указанной причиной.
members:
# public IgnoreAttribute(string reason)
.ctor: Создаёт атрибут с причиной `reason`.
# public readonly string Reason
Reason: Причина пропуска, которая показывается в отчёте.

@@ ZEngine.Testing.IgnoreException
# sealed class IgnoreException : Exception
summary: Исключение, которое `Assert.Ignore` выбрасывает, чтобы пропустить тест.
members:
# public IgnoreException(string message)
.ctor: Создаёт исключение с сообщением `message`.

@@ ZEngine.Testing.InconclusiveException
# sealed class InconclusiveException : Exception
summary: Исключение, которое `Assert.Inconclusive` выбрасывает, чтобы завершить тест с результатом «неопределённо».
members:
# public InconclusiveException(string message)
.ctor: Создаёт исключение с сообщением `message`.

@@ ZEngine.Testing.LogAssert
# static class LogAssert
summary: Проверка сообщений, записанных в лог во время теста: ожидаемые ошибки не проваливают тест, а неожиданные проваливают.
remarks: Ошибки (`Error`), исключения (`Exception`) и `Assert`, записанные в лог во время теста, проваливают его, если не были объявлены заранее через `Expect`. Предупреждения (`Warning`) и обычные сообщения тест не проваливают. Ожидания сбрасываются в начале каждого теста.
example: Тест, ожидающий ошибку в логе
```csharp
using ZEngine;
using ZEngine.Testing;

public class LogTests
{
    [Test]
    public void ExpectedErrorDoesNotFail()
    {
        LogAssert.Expect(LogType.Error, "boom");
        Debug.LogError("boom");                // ожидалось — тест не падает
    }

    [Test]
    public void RegexExpectation()
    {
        LogAssert.Expect(LogType.Error, new System.Text.RegularExpressions.Regex("^failed: \\d+$"));
        Debug.LogError("failed: 42");
    }
}
```
members:
# public static bool ignoreFailingMessages { get; set; }
ignoreFailingMessages: Если `true`, ошибки и исключения в логе не проваливают текущий тест. Сбрасывается в `false` перед каждым тестом.
# public static void Expect(LogType type, string message)
# public static void Expect(LogType type, Regex message)
Expect: Объявляет, что в лог будет записано сообщение типа `type`: точное `message` или совпадающее с регулярным выражением. Совпадение сравнивается с первой строкой сообщения. Если сообщение не появилось до конца теста, тест проваливается.
# public static void NoUnexpectedReceived()
NoUnexpectedReceived: Проверяет немедленно, что все объявленные ожидания выполнены; иначе бросает `AssertionException`.

@@ ZEngine.Testing.LogType
# enum LogType
summary: Тип сообщения лога для `LogAssert.Expect`.
members:
# Log = 0
Log: Обычное сообщение.
# Warning = 1
Warning: Предупреждение.
# Error = 2
Error: Ошибка.
# Exception = 3
Exception: Исключение.
# Assert = 4
Assert: Сбой проверки; для ожиданий приравнивается к `Error`.

@@ ZEngine.Testing.Measure
# static class Measure
summary: Измерение производительности для тестов с атрибутом `[Performance]`: замеры времени метода и произвольные значения попадают в отчёт тестов.
example: Замер времени
```csharp
using ZEngine;
using ZEngine.Testing;

public class PerfTests
{
    [Test, Performance]
    public void Raycast_IsFast()
    {
        SampleGroup g = Measure.Method(
            () => Physics.Raycast(float3.zero, math.down()),
            warmupCount: 3, measurementCount: 20, iterationsPerMeasurement: 10);
        Assert.Less(g.Median, 1.0, "медиана замера, мс");   // 1 мс на вызов
        Measure.Custom("Samples", g.Samples.Count, "count");
    }
}
```
members:
# public static SampleGroup Method(Action action, int warmupCount = 3, int measurementCount = 10, int iterationsPerMeasurement = 1, string name = "Time")
Method: Замеряет время выполнения `action`: сначала `warmupCount` прогревочных запусков (не учитываются), затем `measurementCount` замеров, в каждом `iterationsPerMeasurement` запусков; в `Samples` лежит время одного запуска в миллисекундах. Результат записывается в отчёт и возвращается.
# public static void Custom(string name, double value, string unit = "Undefined")
Custom: Записывает в отчёт одно произвольное значение `value` с именем `name` и единицей `unit` (память, счётчики и т. п.).

@@ ZEngine.Testing.OneTimeSetUpAttribute
# sealed class OneTimeSetUpAttribute : Attribute
summary: Помечает метод, который выполняется один раз перед первым тестом класса.
remarks: Экземпляр класса теста создаётся один раз на запуск и разделяется всеми его тестами. Исключение в методе проваливает все тесты класса.
members:
# public OneTimeSetUpAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Testing.OneTimeTearDownAttribute
# sealed class OneTimeTearDownAttribute : Attribute
summary: Помечает метод, который выполняется один раз после последнего теста класса.
members:
# public OneTimeTearDownAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Testing.PerformanceAttribute
# sealed class PerformanceAttribute : Attribute
summary: Помечает тест как тест производительности: он попадает в категорию `Performance`, а замеры `Measure` попадают в отчёт.
members:
# public PerformanceAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Testing.ZEngineTestAttribute
# sealed class ZEngineTestAttribute : Attribute
summary: Помечает тест, который выполняется на протяжении нескольких кадров: метод возвращает `IEnumerator`, а `yield return null` ждёт следующего кадра.
remarks: Допустимы те же ожидания, что в корутинах (`WaitForSeconds` и другие). Такие тесты выполняются в Play Mode: игра идёт по-настоящему, а созданные тестом корневые объекты после него уничтожаются.
example: Тест на несколько кадров
```csharp
using System.Collections;
using ZEngine;
using ZEngine.Testing;

public class FrameTests
{
    [ZEngineTest]
    public IEnumerator Object_Falls()
    {
        var go = new GameObject("Ball");
        go.AddComponent<Rigidbody>();
        float startY = go.transform.position.y;

        yield return new WaitForSeconds(0.5f);

        Assert.Less(go.transform.position.y, startY);
    }
}
```
members:
# public ZEngineTestAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Testing.SampleGroup
# sealed class SampleGroup
summary: Группа замеров производительности: имя, единица измерения и набор значений со статистикой.
members:
# public SampleGroup()
.ctor: Создаёт пустую группу с именем `Time` и единицей `Millisecond`.
# public string Name
Name: Имя группы замеров.
# public string Unit
Unit: Единица измерения значений.
# public readonly List<double> Samples
Samples: Значения замеров.
# public double Min { get; }
Min: Минимальное значение (0, если замеров нет).
# public double Max { get; }
Max: Максимальное значение (0, если замеров нет).
# public double Average { get; }
Average: Среднее значение (0, если замеров нет).
# public double Median { get; }
Median: Медиана значений (0, если замеров нет).

@@ ZEngine.Testing.SetUpAttribute
# sealed class SetUpAttribute : Attribute
summary: Помечает метод, который выполняется перед каждым тестом класса.
members:
# public SetUpAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Testing.TearDownAttribute
# sealed class TearDownAttribute : Attribute
summary: Помечает метод, который выполняется после каждого теста класса, даже если тест провален.
members:
# public TearDownAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.Testing.TestAttribute
# sealed class TestAttribute : Attribute
summary: Помечает открытый метод как тест. Метод может быть синхронным, возвращать `Task` (асинхронный тест) или `IEnumerator` (на несколько кадров).
remarks: Тесты пишутся в сборках скриптов проекта и запускаются из окна Window → Test Runner или командой `zengine-editor --run-tests`. Тесты из сборок, помеченных `"includePlatforms": ["Editor"]`, выполняются в Edit Mode, остальные — в Play Mode в пустой сцене. Для каждого запуска создаётся один экземпляр класса; методы `[SetUp]`/`[TearDown]` вызываются вокруг каждого теста, `[OneTimeSetUp]`/`[OneTimeTearDown]` — вокруг всего класса. Ошибки в логе во время теста проваливают его (см. `LogAssert`); по умолчанию тест ограничен 30 секундами реального времени (`[Timeout]`).
example: Простой набор тестов
```csharp
using System.Threading.Tasks;
using ZEngine;
using ZEngine.Testing;

public class InventoryTests
{
    int count;

    [SetUp] public void Before() { count = 0; }

    [Test]
    public void Adds()
    {
        count += 2;
        Assert.AreEqual(2, count);
    }

    [Test(Description = "асинхронный тест")]
    public async Task Loads()
    {
        await Task.Delay(10);
        Assert.Pass();
    }

    [Test, Category("Slow"), Timeout(5000)]
    public void SlowCase() => Assert.IsTrue(true);
}
```
members:
# public TestAttribute()
.ctor: Создаёт атрибут.
# public string? Description { get; set; }
Description: Описание теста (информационное; на выполнение не влияет).
# public object? ExpectedResult { get; set; }
ExpectedResult: Ожидаемое значение, с которым сравнивается результат метода (для методов, возвращающих значение или `Task<T>`).

@@ ZEngine.Testing.TestCaseAttribute
# sealed class TestCaseAttribute : Attribute
summary: Параметризованный тест: каждый атрибут задаёт один набор аргументов, и метод выполняется отдельным тестом для каждого.
remarks: Допускается несколько атрибутов на один метод. Если задан `ExpectedResult`, возвращаемое значение метода сравнивается с ним.
example: Параметризованный тест с ожидаемым результатом
```csharp
using ZEngine.Testing;

public class SumTests
{
    [TestCase(2, 3, ExpectedResult = 5)]
    [TestCase(-1, 1, ExpectedResult = 0, TestName = "Sum_Opposites")]
    public int Sum(int a, int b) => a + b;
}
```
members:
# public TestCaseAttribute(params object[] arguments)
.ctor: Создаёт атрибут с аргументами теста `arguments`.
# public readonly object[] Arguments
Arguments: Аргументы, передаваемые в метод теста.
# public object? ExpectedResult { get; set; }
ExpectedResult: Ожидаемый результат метода для этого набора аргументов.
# public string? TestName { get; set; }
TestName: Имя теста в списке; по умолчанию — имя метода с аргументами.

@@ ZEngine.Testing.TestCaseSourceAttribute
# sealed class TestCaseSourceAttribute : Attribute
summary: Источник наборов аргументов для параметризованного теста: статическое поле, свойство или метод того же класса.
remarks: Источник возвращает `IEnumerable`: каждый элемент — либо `object[]` (набор аргументов), либо одно значение (метод с одним параметром).
example: Тест с источником данных
```csharp
using System.Collections.Generic;
using ZEngine.Testing;

public class SourceTests
{
    static IEnumerable<object[]> Cases()
    {
        yield return new object[] { 1, 2, 3 };
        yield return new object[] { 10, 20, 30 };
    }

    [TestCaseSource("Cases")]
    public void Adds(int a, int b, int sum) => Assert.AreEqual(sum, a + b);
}
```
members:
# public TestCaseSourceAttribute(string sourceName)
.ctor: Создаёт атрибут, указывающий имя источника `sourceName`.
# public readonly string SourceName
SourceName: Имя статического поля, свойства или метода без параметров, возвращающего наборы аргументов.

@@ ZEngine.Testing.TimeoutAttribute
# sealed class TimeoutAttribute : Attribute
summary: Ограничивает время выполнения теста (или всех тестов класса) в миллисекундах реального времени.
remarks: По умолчанию лимит равен 30 000 мс. При превышении тест завершается ошибкой.
members:
# public TimeoutAttribute(int milliseconds)
.ctor: Создаёт атрибут с лимитом `milliseconds`.
# public readonly int Milliseconds
Milliseconds: Лимит времени, мс.

@@ ZEngine.Timeline.ActivationTrack
# sealed class ActivationTrack : TrackAsset
summary: Дорожка Timeline, которая включает привязанный `GameObject` на время своих клипов и выключает вне их.
remarks: Привязка — `GameObject`. Объект активен, пока вес какого-либо клипа больше нуля. После остановки состояние объекта определяет `postPlaybackState`.
members:
# public ActivationTrack()
.ctor: Создаёт дорожку (обычно создаётся при загрузке `TimelineAsset`).
# public PostPlaybackState postPlaybackState
postPlaybackState: Состояние привязанного объекта после остановки Timeline: `Revert` (по умолчанию) возвращает исходное, `Active` и `Inactive` включают или выключают, `LeaveAsIs` оставляет как есть.
# public override Playable CreateTrackMixer(PlayableGraph g, GameObject go, int n)
CreateTrackMixer: Создаёт микшер дорожки — узел-скрипт, включающий объект, если вес какого-либо входа положителен.

@@ ZEngine.Timeline.AnimationTrack
# sealed class AnimationTrack : TrackAsset
summary: Дорожка Timeline, проигрывающая анимационные клипы на привязанном `Animator` со смешиванием перекрывающихся клипов.
remarks: Привязка — `Animator`. Клип дорожки хранит ссылку на `.anim` в `TimelineClip.assetReference`. Пока дорожка работает, контроллер аниматора приостановлен, а позу применяет граф.
members:
# public AnimationTrack()
.ctor: Создаёт дорожку (обычно создаётся при загрузке `TimelineAsset`).
# public override Playable CreateTrackMixer(PlayableGraph g, GameObject go, int n)
CreateTrackMixer: Создаёт микшер дорожки — `AnimationMixerPlayable` с входом на каждый клип.
# public override Playable CreateClipPlayable(PlayableGraph g, TimelineClip clip, GameObject owner)
CreateClipPlayable: Создаёт `AnimationClipPlayable` для клипа по `assetReference`; если клип не найден, возвращает пустой узел.

@@ ZEngine.Timeline.AudioTrack
# sealed class AudioTrack : TrackAsset
summary: Дорожка Timeline, проигрывающая аудиоклипы на привязанном `AudioSource`.
remarks: Привязка — `AudioSource`. Клипы берутся из `TimelineClip.assetReference`. В режиме предпросмотра в редакторе (Edit Mode) звук не воспроизводится.
members:
# public AudioTrack()
.ctor: Создаёт дорожку (обычно создаётся при загрузке `TimelineAsset`).
# public override Playable CreateClipPlayable(PlayableGraph g, TimelineClip clip, GameObject owner)
CreateClipPlayable: Создаёт `AudioClipPlayable` без зацикливания для клипа по `assetReference`.

@@ ZEngine.Timeline.ControlTrack
# sealed class ControlTrack : TrackAsset
summary: Дорожка Timeline, которая во время клипа включает другой объект сцены, запускает его частицы и управляет вложенным `PlayableDirector`.
remarks: Объект задаётся в клипе (`TimelineClip.targetObject`). На время клипа объект активируется, `ParticleSystem` объекта и его потомков запускаются, а по окончании останавливаются; если на объекте есть `PlayableDirector`, его время следует за временем клипа. У дорожки нет привязки.
members:
# public ControlTrack()
.ctor: Создаёт дорожку (обычно создаётся при загрузке `TimelineAsset`).
# public override Playable CreateClipPlayable(PlayableGraph g, TimelineClip clip, GameObject owner)
CreateClipPlayable: Создаёт узел клипа, управляющий объектом `clip.targetObject`.

@@ ZEngine.Timeline.DirectorWrapMode
# enum DirectorWrapMode
summary: Поведение `PlayableDirector` при достижении конца Timeline.
members:
# Hold = 0
Hold: Остаётся на последнем кадре; воспроизведение не завершается.
# Loop = 1
Loop: Повторяется с начала.
# None = 2
None: Останавливается: вызывается `stopped`, время сбрасывается в 0, а состояние объектов восстанавливается по правилам дорожек.

@@ ZEngine.Timeline.ITimelineClipAsset
# interface ITimelineClipAsset
summary: Маркерный интерфейс для типов-ресурсов клипов Timeline.
remarks: Интерфейс не содержит членов и текущей реализацией Timeline не используется; он оставлен для совместимости с API.
members:

@@ ZEngine.Timeline.Marker
# sealed class Marker
summary: Маркер на дорожке: момент времени, в который проигрыватель отправляет сообщение привязанному объекту.
remarks: Маркеры срабатывают при воспроизведении вперёд, когда время проходит `time`, и только на дорожках, привязанных к объекту `GameObject` (например `SignalTrack`). Сообщение отправляется как `GameObject.SendMessage(method, parameter)`; если `parameter` пуст, передаётся `null`.
members:
# public Marker()
.ctor: Создаёт пустой маркер.
# public double time
time: Время маркера на шкале Timeline, с.
# public string name
name: Имя маркера; используется как имя метода, если `method` пуст.
# public string method
method: Имя метода, который вызывается у привязанного объекта (через `SendMessage`); пусто — используется `name`.
# public string parameter
parameter: Строковый параметр метода; пусто — метод вызывается без параметра.

@@ ZEngine.Timeline.PlayableAsset
# abstract class PlayableAsset
summary: Базовый класс содержимого клипа Timeline: создаёт узел графа, который работает, пока клип активен.
remarks: Наследуйте класс, чтобы сделать собственный тип клипа: открытые поля примитивных типов, `float3`, `Color` и перечислений заполняются из данных клипа. Привяжите тип к своей дорожке атрибутом `[TrackClipType]`.
members:
# protected PlayableAsset()
.ctor: Защищённый конструктор для производных типов.
# public virtual double duration { get; }
duration: Длительность клипа по умолчанию, с (по умолчанию 1); можно переопределить.
# public abstract Playable CreatePlayable(PlayableGraph graph, GameObject owner)
CreatePlayable: Создаёт узел графа для клипа; `owner` — объект с `PlayableDirector`. Обычно возвращает `ScriptPlayable<T>`.

@@ ZEngine.Timeline.PlayableDirector
# sealed class PlayableDirector : Behaviour
summary: Компонент, воспроизводящий ресурс Timeline (`.timeline`): управляет временем, режимом завершения, привязками дорожек и событиями.
remarks: Подсистема Timeline: ресурс `.timeline` (`TimelineAsset`) состоит из дорожек (`TrackAsset`) с клипами (`TimelineClip`) и маркерами (`Marker`); `PlayableDirector` строит по нему граф `PlayableGraph`, продвигает время по `timeUpdateMode` и применяет результат к объектам, привязанным к дорожкам. Встроенные дорожки: `AnimationTrack`, `AudioTrack`, `ActivationTrack`, `ControlTrack`, `SignalTrack`; свои дорожки и клипы создаются наследованием от `TrackAsset` и `PlayableAsset`. Привязки (какой объект управляется какой дорожкой) хранятся в компоненте и меняются через `SetGenericBinding`. Событие `stopped` при естественном завершении (`extrapolationMode = None`) вызывается только для директора, который запускался методом `Play()`; при автозапуске `playOnAwake` без вызова `Play()` подписчики этого события при завершении не уведомляются.
example: Запуск катсцены и ожидание завершения
```csharp
using ZEngine;
using ZEngine.Timeline;

public class Cutscene : MonoBehaviour
{
    public PlayableDirector director;

    void Start()
    {
        director.playOnAwake = false;
        director.extrapolationMode = DirectorWrapMode.None;
        director.stopped += OnStopped;
    }

    public void Play() => director.Play();

    void OnStopped(PlayableDirector d)
    {
        Debug.Log("Катсцена завершена");
        d.stopped -= OnStopped;
    }
}
```
example: Привязка объекта к дорожке из кода
```csharp
using System.Linq;
using ZEngine;
using ZEngine.Timeline;

public class BindActor : MonoBehaviour
{
    public PlayableDirector director;
    public Animator actor;

    void Start()
    {
        TimelineAsset? timeline = director.timeline;
        if (timeline == null) return;

        // Привязываем актёра ко всем дорожкам анимации.
        foreach (TrackAsset track in timeline.GetOutputTracks().OfType<AnimationTrack>())
            director.SetGenericBinding(track, actor);

        director.time = 2.0;      // начать с 2-й секунды
        director.Play();
    }
}
```
members:
# public PlayableDirector()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<PlayableDirector>()` или в Inspector.
# public string playableAsset { get; set; }
playableAsset: Ссылка (путь или GUID) на ресурс `.timeline`, который воспроизводится; присваивание перезагружает ресурс и пересоздаёт граф.
# public TimelineAsset? timeline { get; }
timeline: Загруженный `TimelineAsset` или `null`, если ресурс не задан или не загружен.
# public double duration { get; }
duration: Длительность Timeline, с (0, если ресурса нет).
# public double time { get; set; }
time: Текущее время воспроизведения, с; присваивание перемещает проигрыватель (применяется при следующем `Evaluate` или обновлении).
# public PlayState state { get; }
state: Состояние: `Playing`, пока директор играет и не на паузе, иначе `Paused`.
# public DirectorWrapMode extrapolationMode { get; set; }
extrapolationMode: Что делать по достижении конца: `Hold`, `Loop` или `None`.
# public DirectorUpdateMode timeUpdateMode { get; set; }
timeUpdateMode: Как продвигается время: `GameTime`, `UnscaledGameTime` или `Manual` (только вызовом `Evaluate`).
# public bool playOnAwake { get; set; }
playOnAwake: Если `true` (по умолчанию), воспроизведение начинается автоматически при запуске сцены.
# public PlayableGraph? playableGraph { get; }
playableGraph: Граф, построенный для воспроизведения, или `null`, пока он не создан (создаётся при первом `Play`/`Evaluate`).
# public event Action<PlayableDirector> played
played: Событие: воспроизведение начато методом `Play()`.
# public event Action<PlayableDirector> paused
paused: Событие: воспроизведение поставлено на паузу методом `Pause()`.
# public event Action<PlayableDirector> stopped
stopped: Событие: воспроизведение остановлено методом `Stop()` либо завершилось при `extrapolationMode = None` (для директора, запущенного через `Play()`).
# public void Play()
Play: Запускает воспроизведение с текущего времени и вызывает `played`; ничего не делает, если ресурс не задан.
# public void Pause()
Pause: Приостанавливает воспроизведение и вызывает `paused` (только если оно идёт).
# public void Resume()
Resume: Снимает паузу; событий не вызывает.
# public void Stop()
Stop: Останавливает воспроизведение, сбрасывает время в 0, разбирает граф (объекты возвращаются по правилам дорожек) и вызывает `stopped`.
# public void Evaluate()
Evaluate: Применяет Timeline в текущем времени без его продвижения: нужно в режиме `Manual` и для предпросмотра.
# public void RebuildGraph()
RebuildGraph: Разбирает граф; он будет создан заново при следующем `Play`/`Evaluate` (нужно после смены привязок или содержимого дорожек).
# public void SetGenericBinding(TrackAsset track, Object? value)
SetGenericBinding: Привязывает объект (`GameObject` или компонент) к дорожке `track`; граф пересоздаётся, `null` снимает привязку.
# public Object? GetGenericBinding(TrackAsset track)
GetGenericBinding: Возвращает `GameObject`, привязанный к дорожке, или `null`.

@@ ZEngine.Timeline.PostPlaybackState
# enum PostPlaybackState
summary: Состояние объекта `ActivationTrack` после остановки Timeline.
members:
# Active = 0
Active: Объект остаётся включённым.
# Inactive = 1
Inactive: Объект выключается.
# Revert = 2
Revert: Объекту возвращается состояние, которое было до воспроизведения (по умолчанию).
# LeaveAsIs = 3
LeaveAsIs: Состояние не меняется: объект остаётся в том виде, в каком его оставила дорожка.

@@ ZEngine.Timeline.SignalTrack
# sealed class SignalTrack : TrackAsset
summary: Дорожка Timeline для маркеров: при прохождении маркера отправляет сообщение привязанному `GameObject`.
remarks: Клипов у дорожки нет; используйте `markers`. Привязка — `GameObject`: у него вызывается метод `Marker.method` (или `Marker.name`), у скриптов объекта, как при `SendMessage`.
members:
# public SignalTrack()
.ctor: Создаёт дорожку (обычно создаётся при загрузке `TimelineAsset`).

@@ ZEngine.Timeline.TimelineAsset
# sealed class TimelineAsset
summary: Загруженный ресурс Timeline: список дорожек, частота кадров и длительность.
remarks: Создаётся загрузкой файла `.timeline` (`Load`) или используется через `PlayableDirector.timeline`. Редактируется в окне Window → Timeline; из скриптов в основном читается.
example: Чтение ресурса Timeline
```csharp
using ZEngine;
using ZEngine.Timeline;

public class TimelineInfo : MonoBehaviour
{
    void Start()
    {
        TimelineAsset? asset = TimelineAsset.Load("Assets/Cutscenes/Intro.timeline");
        if (asset == null) { Debug.LogWarning("Timeline не найден"); return; }

        Debug.Log($"Длительность {asset.duration:F1} с, кадров/с: {asset.frameRate}");
        foreach (TrackAsset track in asset.GetOutputTracks())
            Debug.Log($"{track.name}: клипов {track.clips.Count}, маркеров {track.markers.Count}");
    }
}
```
members:
# public TimelineAsset()
.ctor: Создаёт пустой ресурс без дорожек.
# public string reference
reference: Ссылка (GUID) на файл ресурса.
# public double frameRate
frameRate: Частота кадров шкалы, кадров/с (по умолчанию 60).
# public double fixedDuration
fixedDuration: Фиксированная длительность, с; 0 — длительность определяется содержимым.
# public readonly List<TrackAsset> tracks
tracks: Дорожки ресурса.
# public double duration { get; }
duration: Длительность: `fixedDuration`, если она больше нуля, иначе конец самого позднего клипа или маркера.
# public IEnumerable<TrackAsset> GetOutputTracks()
GetOutputTracks: Возвращает дорожки ресурса (тот же набор, что `tracks`).
# public static TimelineAsset? Load(string pathOrGuid)
Load: Загружает ресурс `.timeline` по пути проекта или GUID. Возвращает `null`, если файл не найден или не разобран (ошибка пишется в Console).

@@ ZEngine.Timeline.TimelineClip
# sealed class TimelineClip
summary: Клип на дорожке: интервал времени, смещение и скорость внутреннего времени, плавное появление и исчезновение, ссылка на содержимое.
members:
# public TimelineClip()
.ctor: Создаёт клип с длительностью 1 и единичной скоростью.
# public double start
start: Время начала клипа на шкале Timeline, с.
# public double duration
duration: Длительность клипа на шкале, с (по умолчанию 1).
# public double clipIn
clipIn: Смещение во внутреннем времени содержимого, с которого начинается клип, с.
# public double timeScale
timeScale: Скорость клипа относительно шкалы (по умолчанию 1).
# public double easeInDuration
easeInDuration: Длительность плавного нарастания веса в начале клипа, с.
# public double easeOutDuration
easeOutDuration: Длительность плавного спада веса в конце клипа, с.
# public string displayName
displayName: Название клипа в окне Timeline.
# public PlayableAsset? asset
asset: Содержимое пользовательского клипа (`PlayableAsset`), если у дорожки задан `[TrackClipType]`; иначе `null`.
# public string assetReference
assetReference: Ссылка на ресурс клипа (путь или GUID): анимацию или звук.
# public uint targetObject
targetObject: Идентификатор `GameObject`, которым управляет клип `ControlTrack`.
# public double end { get; }
end: Время окончания клипа (`start + duration`).
# public TrackAsset? parentTrack { get; }
parentTrack: Дорожка, которой принадлежит клип.
# public float WeightAt(double t)
WeightAt: Возвращает вес клипа в момент `t` шкалы (0 вне клипа) с учётом плавного нарастания и спада и перекрытия с соседними клипами.
# public double ToLocalTime(double t)
ToLocalTime: Преобразует время шкалы `t` во внутреннее время содержимого: `clipIn + (t − start) × timeScale`.

@@ ZEngine.Timeline.TrackAsset
# abstract class TrackAsset
summary: Базовый класс дорожки Timeline: имя, клипы, маркеры и фабрики узлов графа для клипов и микшера дорожки.
remarks: Чтобы сделать свою дорожку, наследуйтесь от `TrackAsset`, укажите тип клипа атрибутом `[TrackClipType]`, привязку — `[TrackBindingType]`, цвет — `[TrackColor]`. Тип дорожки в редакторе выбирается по имени класса; поддерживается один атрибут `[TrackClipType]` на дорожку.
example: Своя дорожка с клипом, меняющим цвет света
```csharp
using ZEngine;
using ZEngine.Playables;
using ZEngine.Timeline;

// Клип: параметры задаются в окне Timeline.
public class LightColorClip : PlayableAsset
{
    public Color color = Color.white;
    public float intensity = 1f;

    public override Playable CreatePlayable(PlayableGraph graph, GameObject owner)
    {
        var node = ScriptPlayable<LightColorBehaviour>.Create(graph);
        node.GetBehaviour().color = color;
        node.GetBehaviour().intensity = intensity;
        return node;
    }
}

public class LightColorBehaviour : PlayableBehaviour
{
    public Color color;
    public float intensity;

    public override void ProcessFrame(Playable playable, FrameData info, object? playerData)
    {
        if (playerData is Light light && info.weight > 0f)
        {
            light.color = Color.Lerp(light.color, color, info.weight);
            light.intensity = math.lerp(light.intensity, intensity, math.saturate(info.weight));
        }
    }
}

[TrackClipType(typeof(LightColorClip))]
[TrackBindingType(typeof(Light))]
[TrackColor(1f, 0.8f, 0.2f)]
public class LightColorTrack : TrackAsset { }
```
members:
# protected TrackAsset()
.ctor: Защищённый конструктор для производных дорожек.
# public int id
id: Идентификатор дорожки в ресурсе; по нему хранятся привязки (`PlayableDirector.SetGenericBinding`).
# public string name
name: Название дорожки.
# public bool muted
muted: Если `true`, дорожка не участвует в воспроизведении.
# public bool locked
locked: Если `true`, дорожка заблокирована от изменений в редакторе.
# public readonly List<TimelineClip> clips
clips: Клипы дорожки, отсортированные по `start` при загрузке.
# public readonly List<Marker> markers
markers: Маркеры дорожки.
# public TimelineAsset? timelineAsset { get; }
timelineAsset: Ресурс, которому принадлежит дорожка.
# public virtual Type? bindingType { get; }
bindingType: Тип объекта, который привязывается к дорожке (из `[TrackBindingType]`), или `null`.
# public IEnumerable<TimelineClip> GetClips()
GetClips: Возвращает клипы дорожки.
# public virtual Playable CreateTrackMixer(PlayableGraph graph, GameObject go, int inputCount)
CreateTrackMixer: Создаёт микшер дорожки с `inputCount` входами (по одному на клип); по умолчанию — простой узел, смешивающий входы по весам. Переопределите, чтобы объединять клипы по-своему.
# public virtual Playable CreateClipPlayable(PlayableGraph graph, TimelineClip clip, GameObject owner)
CreateClipPlayable: Создаёт узел для клипа `clip`; по умолчанию вызывает `clip.asset.CreatePlayable(...)` или возвращает пустой узел, если у клипа нет `asset`.

@@ ZEngine.Timeline.TrackBindingTypeAttribute
# sealed class TrackBindingTypeAttribute : Attribute
summary: Задаёт тип объекта, который можно привязать к пользовательской дорожке (`GameObject` или компонент, например `Light`).
members:
# public TrackBindingTypeAttribute(Type t)
.ctor: Создаёт атрибут для типа `t`.
# public readonly Type type
type: Тип привязки.

@@ ZEngine.Timeline.TrackClipTypeAttribute
# sealed class TrackClipTypeAttribute : Attribute
summary: Задаёт тип клипа (наследник `PlayableAsset`), содержимое которого хранят клипы пользовательской дорожки.
remarks: Открытые поля типа клипа заполняются значениями из ресурса Timeline и показываются в окне Timeline. Несмотря на `AllowMultiple`, поддерживается один атрибут на дорожку.
members:
# public TrackClipTypeAttribute(Type t)
.ctor: Создаёт атрибут для типа `t`.
# public readonly Type type
type: Тип содержимого клипа.

@@ ZEngine.Timeline.TrackColorAttribute
# sealed class TrackColorAttribute : Attribute
summary: Задаёт цвет пользовательской дорожки в окне Timeline.
members:
# public TrackColorAttribute(float r, float g, float b)
.ctor: Создаёт атрибут с компонентами цвета `r`, `g`, `b` (0..1), альфа равна 1.
# public readonly Color color
color: Цвет дорожки.

@@ ZEngine.UI.Button
# sealed class Button : Behaviour
summary: Кнопка интерфейса: реагирует на нажатие указателя и вызывает событие `onClick`.
remarks: Событие вызывается при щелчке по элементу в Play Mode; программное изменение состояния других элементов его не вызывает. Для того чтобы элемент принимал нажатия, у него должен быть графический элемент (`Image` с включённым `raycastTarget` или `Text`) и `RectTransform` под `Canvas`.
example: Подписка на нажатие кнопки
```csharp
using ZEngine;
using ZEngine.UI;

public class MainMenu : MonoBehaviour
{
    public Button playButton;
    public Button quitButton;

    void OnEnable()
    {
        playButton.onClick += OnPlay;
        quitButton.onClick += OnQuit;
    }

    void OnDisable()
    {
        playButton.onClick -= OnPlay;
        quitButton.onClick -= OnQuit;
    }

    void OnPlay() => Debug.Log("Игра началась");
    void OnQuit() => Application.Quit();
}
```
members:
# public Button()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<Button>()` или меню GameObject → UI.
# public bool interactable { get; set; }
interactable: Принимает ли кнопка нажатия (по умолчанию `true`); неактивная кнопка отображается приглушённой.
# public event Action onClick
onClick: Событие: кнопка нажата и отпущена над ней.

@@ ZEngine.UI.Canvas
# sealed class Canvas : Behaviour
summary: Корень иерархии интерфейса: экранный холст, который рисуется поверх 3D-сцены (screen space overlay) и задаёт масштаб элементов.
remarks: Интерфейс строится из обычных объектов с `RectTransform` под объектом с `Canvas`; меню GameObject → UI создаёт Canvas, Panel, Text, Image, Button, Toggle и Slider. Элементы размещаются в единицах холста, а холст переводит их в пиксели: в режиме `ConstantPixelSize` — множителем `scaleFactor`, в режиме `ScaleWithScreenSize` — по отношению размера экрана к `referenceResolution`. `EventSystem.isPointerOverGameObject` сообщает, что указатель над интерфейсом. Для интерфейса, построенного на UI Toolkit, используйте `UIDocument` (`ZEngine.UIElements`).
example: Масштабирование интерфейса по размеру экрана
```csharp
using ZEngine;
using ZEngine.UI;

public class SetupCanvas : MonoBehaviour
{
    void Awake()
    {
        var canvas = GetComponent<Canvas>();
        canvas.scaleMode = CanvasScaleMode.ScaleWithScreenSize;
        canvas.referenceResolution = new float2(1920, 1080);
        canvas.matchWidthOrHeight = 0.5f;   // поровну по ширине и высоте
        canvas.sortingOrder = 10;           // поверх других холстов
    }
}
```
members:
# public Canvas()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<Canvas>()` или меню GameObject → UI.
# public int sortingOrder { get; set; }
sortingOrder: Порядок отрисовки холстов: больше — поверх.
# public CanvasScaleMode scaleMode { get; set; }
scaleMode: Режим масштабирования: `ConstantPixelSize` или `ScaleWithScreenSize`.
# public float scaleFactor { get; set; }
scaleFactor: Множитель масштаба в режиме `ConstantPixelSize`: пикселей на единицу холста (по умолчанию 1; не меньше 0.01).
# public float2 referenceResolution { get; set; }
referenceResolution: Опорное разрешение в режиме `ScaleWithScreenSize` (по умолчанию 1920×1080).
# public float matchWidthOrHeight { get; set; }
matchWidthOrHeight: Баланс между шириной и высотой в режиме `ScaleWithScreenSize`: 0 — по ширине, 1 — по высоте (по умолчанию 0.5, интерполяция логарифмическая).

@@ ZEngine.UI.CanvasScaleMode
# enum CanvasScaleMode
summary: Способ перевода единиц холста в пиксели экрана.
members:
# ConstantPixelSize = 0
ConstantPixelSize: Постоянный масштаб `Canvas.scaleFactor`: размер элементов не зависит от разрешения экрана.
# ScaleWithScreenSize = 1
ScaleWithScreenSize: Масштаб подстраивается под размер экрана относительно `Canvas.referenceResolution` и `Canvas.matchWidthOrHeight`.

@@ ZEngine.UI.EventSystem
# static class EventSystem
summary: Доступ к состоянию ввода интерфейса: позволяет игре отличить щелчок по UI от щелчка по сцене.
example: Не стрелять, если щелчок попал в интерфейс
```csharp
using ZEngine;
using ZEngine.UI;

public class Shooter : MonoBehaviour
{
    void Update()
    {
        if (!Input.GetMouseButtonDown(0)) return;
        if (EventSystem.isPointerOverGameObject) return;   // клик достался интерфейсу
        Debug.Log("Выстрел");
    }
}
```
members:
# public static bool isPointerOverGameObject { get; }
isPointerOverGameObject: `true`, пока указатель находится над элементом интерфейса, принимающим нажатия (или кнопка нажата на таком элементе); значение актуально для текущего кадра.

@@ ZEngine.UI.Image
# sealed class Image : Behaviour
summary: Картинка интерфейса: текстура или цветная заливка; растягивается целиком, по 9 частям (Sliced) или плиткой (Tiled), с возможностью частичного заполнения по горизонтали.
remarks: Типы `Sliced` и `Tiled` берут рамку спрайта из настроек импорта текстуры (Inspector текстуры типа Sprite → Border, или `TextureImporter.spriteBorder`): углы рамки сохраняют размер, края растягиваются (`Sliced`) или повторяются (`Tiled`) вдоль своей оси, середина — в обе стороны. Если прямоугольник меньше рамки, рамка пропорционально ужимается. Без рамки `Sliced` рисует как `Simple`, а `Tiled` повторяет весь спрайт в его размере. Рамка и плитки измеряются в пикселях исходного изображения, делённых на `pixelsPerUnitMultiplier`.
example: Панель со скруглёнными углами любого размера
```csharp
using ZEngine;
using ZEngine.UI;

public class Panel : MonoBehaviour
{
    public string roundedSprite;   // текстура типа Sprite с Border 16 по всем сторонам

    void Start()
    {
        var img = GetComponent<Image>();
        img.sprite = roundedSprite;
        img.type = Image.Type.Sliced;   // углы 16x16 не растягиваются
        img.pixelsPerUnitMultiplier = 2f;   // рамка вдвое тоньше
    }
}
```
members:
# public Image()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<Image>()` или меню GameObject → UI.
# public Color color { get; set; }
color: Цвет-множитель изображения (включая прозрачность); без текстуры — цвет заливки.
# public string sprite { get; set; }
sprite: Ссылка на текстуру-ассет (GUID или `builtin:<Имя>`); пустая строка — сплошная заливка цветом.
# public bool raycastTarget { get; set; }
raycastTarget: Если `true` (по умолчанию), элемент принимает указатель: блокирует клики под собой и учитывается в `EventSystem.isPointerOverGameObject`.
# public Image.Type type { get; set; }
type: Как спрайт заполняет прямоугольник: `Simple` (по умолчанию, растягивается целиком), `Sliced` (9 частей по рамке спрайта), `Tiled` (края и середина повторяются в размере спрайта), `Filled` (как `Simple`, с `fillAmount`).
# public bool fillCenter { get; set; }
fillCenter: Для `Sliced` и `Tiled`: рисовать ли середину (по умолчанию `true`; `false` — только рамка).
# public float pixelsPerUnitMultiplier { get; set; }
pixelsPerUnitMultiplier: Для `Sliced` и `Tiled`: сколько пикселей спрайта приходится на единицу холста (по умолчанию 1; 2 — рамка и плитки вдвое меньше).
# public float fillAmount { get; set; }
fillAmount: Доля заполнения по горизонтали от 0 до 1 (по умолчанию 1): удобно для полосы здоровья. Действует для `Simple` и `Filled`.

@@ ZEngine.UI.Image.Type
# enum Image.Type
summary: Способ, которым `Image` заполняет свой прямоугольник спрайтом.
members:
Simple: Спрайт растягивается на весь прямоугольник; `fillAmount` обрезает его по горизонтали.
Sliced: 9 частей: углы рамки спрайта в своём размере, края растягиваются вдоль одной оси, середина — в обе.
Tiled: Как `Sliced`, но края и середина повторяются плиткой в размере спрайта; последняя плитка обрезается.
Filled: Как `Simple`: заполнение по горизонтали на долю `fillAmount`.

@@ ZEngine.UI.RectTransform
# sealed class RectTransform : Component
summary: Положение и размер элемента интерфейса относительно прямоугольника родителя: якоря, опорная точка, смещение, размер, поворот и масштаб.
remarks: В отличие от Unity, `RectTransform` — отдельный компонент, а не наследник `Transform`; компонент `Transform` лишь задаёт иерархию, и перемещение `transform.position` не двигает элемент интерфейса. Положение вычисляется так: якоря `anchorMin` и `anchorMax` (0..1) задают прямоугольник в родителе, `sizeDelta` прибавляется к его размеру, `pivot` — точка опоры внутри элемента, а `anchoredPosition` смещает опорную точку от точки якоря. Единицы — единицы холста (`Canvas`).
example: Растянуть панель по родителю и разместить значок в углу
```csharp
using ZEngine;
using ZEngine.UI;

public class Layout : MonoBehaviour
{
    public RectTransform panel;
    public RectTransform icon;

    void Start()
    {
        // Панель на всю область родителя с отступом 20 единиц.
        panel.anchorMin = float2.zero;
        panel.anchorMax = new float2(1f);
        panel.sizeDelta = new float2(-40f, -40f);   // size = размер родителя + sizeDelta
        panel.anchoredPosition = float2.zero;

        // Значок 64x64 в правом верхнем углу родителя.
        icon.anchorMin = icon.anchorMax = new float2(1f, 1f);
        icon.pivot = new float2(1f, 1f);
        icon.sizeDelta = new float2(64f, 64f);
        icon.anchoredPosition = new float2(-10f, -10f);
        icon.rotation = 15f;                         // градусов против часовой стрелки
    }
}
```
members:
# public RectTransform()
.ctor: Конструктор по умолчанию. Компонент создаётся вместе с элементом интерфейса (меню GameObject → UI).
# public float2 anchoredPosition { get; set; }
anchoredPosition: Смещение опорной точки (`pivot`) элемента от точки его якорей, в единицах холста. По умолчанию (0, 0).
# public float2 sizeDelta { get; set; }
sizeDelta: Размер элемента относительно прямоугольника якорей: при совпадающих якорях — абсолютный размер, при растянутых — добавка к размеру. По умолчанию (100, 100).
# public float2 anchorMin { get; set; }
anchorMin: Левый нижний якорь в долях прямоугольника родителя (0..1). По умолчанию (0.5, 0.5).
# public float2 anchorMax { get; set; }
anchorMax: Правый верхний якорь в долях прямоугольника родителя (0..1). По умолчанию (0.5, 0.5).
# public float2 pivot { get; set; }
pivot: Опорная точка внутри элемента в долях его размера (0..1); вокруг неё выполняются поворот и масштаб. По умолчанию (0.5, 0.5).
# public float2 localScale { get; set; }
localScale: Масштаб элемента по осям относительно опорной точки (двумерный, в отличие от `Transform.localScale`). По умолчанию (1, 1).
# public float rotation { get; set; }
rotation: Поворот элемента вокруг опорной точки, градусов против часовой стрелки. По умолчанию 0.

@@ ZEngine.UI.Slider
# sealed class Slider : Behaviour
summary: Ползунок интерфейса: значение в диапазоне `minValue`..`maxValue`, которое пользователь меняет перетаскиванием.
remarks: Событие `onValueChanged` вызывается при изменении значения пользователем; присваивание `value` из скрипта его не вызывает. При `wholeNumbers = true` значение округляется до целого при перетаскивании.
example: Громкость музыки по ползунку
```csharp
using ZEngine;
using ZEngine.UI;

public class VolumeSlider : MonoBehaviour
{
    public Slider slider;

    void Start()
    {
        slider.minValue = 0f;
        slider.maxValue = 1f;
        slider.value = AudioListener.volume;
        slider.onValueChanged += v => AudioListener.volume = v;
    }
}
```
members:
# public Slider()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<Slider>()` или меню GameObject → UI.
# public float value { get; set; }
value: Текущее значение (по умолчанию 0.5).
# public float minValue { get; set; }
minValue: Минимальное значение (по умолчанию 0).
# public float maxValue { get; set; }
maxValue: Максимальное значение (по умолчанию 1).
# public bool wholeNumbers { get; set; }
wholeNumbers: Если `true`, значение при перетаскивании округляется до целого.
# public bool interactable { get; set; }
interactable: Принимает ли ползунок ввод пользователя (по умолчанию `true`).
# public event Action<float> onValueChanged
onValueChanged: Событие: пользователь изменил значение; аргумент — новое значение.

@@ ZEngine.UI.Text
# sealed class Text : Behaviour
summary: Текстовая метка интерфейса: строка, размер шрифта, цвет, выравнивание и перенос по словам.
remarks: Текст рисуется встроенным шрифтом (латиница и кириллица) или шрифтом `.ttf` из проекта, который выбирается в Inspector. Размер шрифта задаётся в единицах холста и масштабируется вместе с `Canvas`.
example: Обновление счёта на экране
```csharp
using ZEngine;
using ZEngine.UI;

public class ScoreLabel : MonoBehaviour
{
    public Text label;
    int score;

    void Start()
    {
        label.fontSize = 32f;
        label.alignment = TextAnchor.UpperRight;
        label.color = Color.yellow;
        Refresh();
    }

    public void Add(int points)
    {
        score += points;
        Refresh();
    }

    void Refresh() => label.text = $"Счёт: {score}";
}
```
members:
# public Text()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<Text>()` или меню GameObject → UI.
# public string text { get; set; }
text: Отображаемая строка.
# public float fontSize { get; set; }
fontSize: Размер шрифта в единицах холста (по умолчанию 24).
# public Color color { get; set; }
color: Цвет текста.
# public TextAnchor alignment { get; set; }
alignment: Выравнивание текста внутри прямоугольника элемента.
# public bool wrap { get; set; }
wrap: Переносить ли текст по словам, если он не помещается в ширину (по умолчанию `true`).
# public bool raycastTarget { get; set; }
raycastTarget: Если `true`, текст принимает указатель и блокирует клики под собой; по умолчанию `false`.

@@ ZEngine.UI.TextAnchor
# enum TextAnchor
summary: Выравнивание текста внутри прямоугольника элемента (3 по вертикали × 3 по горизонтали).
members:
# UpperLeft = 0
UpperLeft: Сверху слева.
# UpperCenter = 1
UpperCenter: Сверху по центру.
# UpperRight = 2
UpperRight: Сверху справа.
# MiddleLeft = 3
MiddleLeft: По центру слева.
# MiddleCenter = 4
MiddleCenter: По центру.
# MiddleRight = 5
MiddleRight: По центру справа.
# LowerLeft = 6
LowerLeft: Снизу слева.
# LowerCenter = 7
LowerCenter: Снизу по центру.
# LowerRight = 8
LowerRight: Снизу справа.

@@ ZEngine.UI.Toggle
# sealed class Toggle : Behaviour
summary: Переключатель (флажок) интерфейса: хранит состояние «включён/выключен» и меняется по щелчку.
remarks: Событие `onValueChanged` вызывается при переключении пользователем; присваивание `isOn` из скрипта его не вызывает.
example: Флажок настройки
```csharp
using ZEngine;
using ZEngine.UI;

public class FullscreenToggle : MonoBehaviour
{
    public Toggle toggle;

    void Start()
    {
        toggle.isOn = PlayerPrefs.GetInt("fullscreen", 0) == 1;
        toggle.onValueChanged += on =>
        {
            PlayerPrefs.SetInt("fullscreen", on ? 1 : 0);
            Debug.Log("Полный экран: " + on);
        };
    }
}
```
members:
# public Toggle()
.ctor: Конструктор по умолчанию. Компонент создают через `GameObject.AddComponent<Toggle>()` или меню GameObject → UI.
# public bool isOn { get; set; }
isOn: `true`, если переключатель включён.
# public bool interactable { get; set; }
interactable: Принимает ли переключатель нажатия (по умолчанию `true`).
# public event Action<bool> onValueChanged
onValueChanged: Событие: пользователь переключил состояние; аргумент — новое значение `isOn`.
