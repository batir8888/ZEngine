# PrismEngine · C# Scripting API

> Справочник и руководства по скриптингу игр и расширению редактора **PrismEngine** на **C# 14 / .NET 10**.
> API намеренно близок к привычным Unity-подобным движкам: `MonoBehaviour`, `GameObject`, `Transform`, корутины, `[SerializeField]`.

```csharp
using PrismEngine;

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
| Основа | [[PrismEngine]] | [[GameObject]] · [[Component]] · [[MonoBehaviour]] · [[Transform]] · [[Object]] |
| Математика | [[PrismEngine]] | [[Vector3]] · [[Quaternion]] · [[Matrix4x4]] · [[Mathf]] · [[Color]] · [[Bounds]] · [[Ray]] |
| Физика | [[PrismEngine]] | [[Rigidbody]] · [[Collider]] · [[Physics]] · [[CharacterController]] · [[Rigidbody2D]] · [[Physics2D]] |
| Графика и звук | [[PrismEngine]] | [[Camera]] · [[Light]] · [[MeshRenderer]] · [[Material]] · [[AudioSource]] · [[Animator]] · [[ParticleSystem]] |
| Ввод | [[PrismEngine]] | [[Input]] · [[KeyCode]] · [[Gamepad]] · [[Touch]] |
| Canvas UI | [[PrismEngine.UI]] | [[UI-Canvas\|Canvas]] · [[UI-RectTransform\|RectTransform]] · [[UI-Button\|Button]] · [[UI-Text\|Text]] |
| UI Toolkit | [[PrismEngine.UIElements]] | [[UIElements-VisualElement\|VisualElement]] · [[UIElements-UIDocument\|UIDocument]] · [[UIElements-ListView\|ListView]] |
| Навигация | [[PrismEngine.AI]] | [[AI-NavMeshAgent\|NavMeshAgent]] · [[AI-NavMesh\|NavMesh]] · [[AI-NavMeshSurface\|NavMeshSurface]] |
| Тайлмапы | [[PrismEngine.Tilemaps]] | [[Tilemaps-Tilemap\|Tilemap]] · [[TileBase]] · [[Grid]] |
| Input System | [[PrismEngine.InputSystem]] | [[InputSystem-InputAction\|InputAction]] · [[InputSystem-InputActionAsset\|InputActionAsset]] |
| Timeline и Playables | [[PrismEngine.Timeline]] | [[Timeline-PlayableDirector\|PlayableDirector]] · [[Playables-PlayableGraph\|PlayableGraph]] |
| Сеть | [[PrismEngine.Networking]] | [[Networking-WebRequest\|WebRequest]] · [[Networking-WWWForm\|WWWForm]] |
| Тесты | [[PrismEngine.Testing]] | [[Testing-Assert\|Assert]] · [[Testing-TestAttribute\|TestAttribute]] |
| Редактор | [[PrismEditor]] | [[Editor-EditorWindow\|EditorWindow]] · [[Editor-Editor\|Editor]] · [[Editor-Handles\|Handles]] · [[Editor-Undo\|Undo]] · [[Editor-SerializedObject\|SerializedObject]] |

Полный перечень типов — в [[API-Index|алфавитном указателе]].

## Как читать справочник

* Страница типа начинается с **сигнатуры**, иерархии наследования и списка наследников.
* Члены разделены на **свойства**, **методы**, **статические** члены, **операторы** и **события**; перегрузки метода собраны под одним заголовком.
* Колонка «Доступ» у свойств: *чтение*, *запись* или *чтение / запись*.
* Знак `?` у типа (`Transform?`) — значение может быть `null`.
* Справочник строится автоматически из публичной сборки `PrismEngine.dll`, поэтому сигнатуры всегда соответствуют реальному API.

> **Namespace.** Игровой код использует `using PrismEngine;`, расширения редактора — `using PrismEditor;`.
> Совместимость на уровне имён с `UnityEngine` не заявляется — см. [[Guide-Unity-Differences|отличия от Unity]].
