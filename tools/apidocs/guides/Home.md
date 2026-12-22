# ZEngine · C# Scripting API

> Справочник и руководства по скриптингу игр и расширению редактора **ZEngine** на **C# 15 / .NET 11**.
> API намеренно близок к привычным Unity-подобным движкам: `MonoBehaviour`, `GameObject`, `Transform`, корутины, `[SerializeField]`.

```csharp
using ZEngine;

public class Spinner : MonoBehaviour
{
    [Range(0f, 360f)] public float degreesPerSecond = 90f;   // поле появится в Inspector

    void Update() => transform.Rotate(0f, degreesPerSecond * Time.deltaTime, 0f);

    void OnTriggerEnter(Collider other) => Debug.Log($"{name} задел {other.gameObject.name}");
}
```

## С чего начать

| | Раздел | О чём |
|---|---|---|
| 🚀 | [[Guide-Getting-Started\|Быстрый старт]] | Первый скрипт, поля в Inspector, работа с объектами сцены |
| 🔁 | [[Guide-Script-Lifecycle\|Жизненный цикл скрипта]] | Порядок вызова `Awake` … `OnDestroy`, порядок выполнения, режимы редактора |
| 🧩 | [[Guide-Serialization\|Поля и Inspector]] | Какие типы сериализуются, атрибуты отображения, списки и вложенные классы |
| ⏱ | [[Guide-Coroutines\|Корутины и Invoke]] | `StartCoroutine`, `WaitForSeconds`, `WaitUntil`, отложенные вызовы |
| 🔀 | [[Guide-Unity-Differences\|Отличия от Unity]] | Что называется иначе и чего пока нет |

## Руководства

| Руководство | Тема |
|---|---|
| [[Guide-Physics\|Физика и запросы]] | Rigidbody, коллайдеры, столкновения, `Raycast`, 2D-физика |
| [[Guide-Input\|Ввод]] | Классический `Input`, геймпад, касания, Input System с картами действий |
| [[Guide-UI\|Интерфейс]] | Canvas-UI и UI Toolkit (`UXML` / `USS`) |
| [[Guide-Graphics\|Графика, шейдеры, звук, анимация]] | Материалы, шейдеры, `ComputeShader`, `Animator`, `AudioSource` |
| [[Guide-Assemblies\|Сборки и горячая перезагрузка]] | `.asmdef`, символы компиляции, изменения скриптов в Play |
| [[Guide-Editor-Extensions\|Расширение редактора]] | Меню, окна, инспекторы, гизмо, инструменты, импортёры |
| [[Guide-Testing\|Тестирование]] | Edit Mode и Play Mode тесты, `Assert`, `--run-tests` |
| [[Guide-Build\|Сборка игры]] | Build Settings, хуки сборки, командная строка |

## Справочник API

| Область | Пространство имён | Ключевые типы |
|---|---|---|
| Основа | [[ZEngine]] | [[GameObject]] · [[Component]] · [[MonoBehaviour]] · [[Transform]] · [[Object]] |
| Математика | [[ZEngine]] | [[float3]] · [[quaternion]] · [[float4x4]] · [[math]] · [[Color]] · [[Bounds]] · [[Ray]] |
| Физика и ткань | [[ZEngine]] | [[Rigidbody]] · [[Collider]] · [[Physics]] · [[CharacterController]] · [[Cloth]] · [[Rigidbody2D]] · [[Physics2D]] |
| Графика и звук | [[ZEngine]] | [[Camera]] · [[Light]] · [[MeshRenderer]] · [[SkinnedMeshRenderer]] · [[Material]] · [[AudioSource]] · [[Animator]] |
| Рендер и VFX | [[ZEngine.Rendering]] | [[Rendering-CommandBuffer\|CommandBuffer]] · [[Rendering-Volume\|Volume]] · [[Rendering-AsyncGPUReadback\|AsyncGPUReadback]] · [[VFX-VisualEffect\|VisualEffect]] |
| Ввод | [[ZEngine]] | [[Input]] · [[KeyCode]] · [[Gamepad]] · [[Touch]] |
| Canvas UI | [[ZEngine.UI]] | [[UI-Canvas\|Canvas]] · [[UI-RectTransform\|RectTransform]] · [[UI-Button\|Button]] · [[UI-ScrollRect\|ScrollRect]] · [[UI-Text\|Text]] |
| UI Toolkit | [[ZEngine.UIElements]] | [[UIElements-VisualElement\|VisualElement]] · [[UIElements-UIDocument\|UIDocument]] · [[UIElements-ListView\|ListView]] |
| ECS и трансформации | [[ZEngine.Entities]] | [[Entities-World\|World]] · [[Entities-EntityManager\|EntityManager]] · [[Entities-SystemBase\|SystemBase]] · [[Transforms-LocalTransform\|LocalTransform]] |
| Jobs, Burst, коллекции | [[ZEngine.Jobs]] | [[Jobs-IJob\|IJob]] · [[Jobs-IJobParallelFor\|IJobParallelFor]] · [[Collections-NativeArray-T\|NativeArray&lt;T&gt;]] · [[Burst-BurstCompileAttribute\|BurstCompile]] |
| Моделирование | [[ZEngine.Modeling]] | [[Modeling-ModelSession\|ModelSession]] · [[Modeling-ModelTools\|ModelTools]] |
| Профилирование | [[ZEngine.Profiling]] | [[Profiling-Profiler\|Profiler]] · [[Profiling-ProfilerMarker\|ProfilerMarker]] · [[Profiling-ProfilerRecorder\|ProfilerRecorder]] · [[Profiling-CustomSampler\|CustomSampler]] |
| Навигация | [[ZEngine.AI]] | [[AI-NavMeshAgent\|NavMeshAgent]] · [[AI-NavMesh\|NavMesh]] · [[AI-NavMeshSurface\|NavMeshSurface]] |
| Тайлмапы | [[ZEngine.Tilemaps]] | [[Tilemaps-Tilemap\|Tilemap]] · [[TileBase]] · [[Grid]] |
| Input System | [[ZEngine.InputSystem]] | [[InputSystem-InputAction\|InputAction]] · [[InputSystem-InputActionAsset\|InputActionAsset]] |
| Timeline и Playables | [[ZEngine.Timeline]] | [[Timeline-PlayableDirector\|PlayableDirector]] · [[Playables-PlayableGraph\|PlayableGraph]] |
| Сеть | [[ZEngine.Networking]] | [[Networking-WebRequest\|WebRequest]] · [[Networking-WWWForm\|WWWForm]] |
| Тесты | [[ZEngine.Testing]] | [[Testing-Assert\|Assert]] · [[Testing-TestAttribute\|TestAttribute]] |
| Редактор | [[ZEngineEditor]] | [[Editor-EditorWindow\|EditorWindow]] · [[Editor-Editor\|Editor]] · [[Editor-Handles\|Handles]] · [[Editor-Undo\|Undo]] · [[Editor-SerializedObject\|SerializedObject]] |

Полный перечень типов — в [[API-Index|алфавитном указателе]].

## Как читать справочник

* Страница типа начинается с **сигнатуры**, иерархии наследования и списка наследников.
* Члены разделены на **свойства**, **методы**, **статические** члены, **операторы** и **события**; перегрузки метода собраны под одним заголовком.
* Колонка «Доступ» у свойств: *чтение*, *запись* или *чтение / запись*.
* Знак `?` у типа (`Transform?`) — значение может быть `null`.
* Справочник строится автоматически из публичной сборки `ZEngine.dll`, поэтому сигнатуры всегда соответствуют реальному API.

> **Namespace.** Игровой код использует `using ZEngine;`, расширения редактора — `using ZEngineEditor;`.
> Совместимость на уровне имён с `UnityEngine` не заявляется — см. [[Guide-Unity-Differences|отличия от Unity]].
