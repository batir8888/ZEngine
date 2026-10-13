# Скриптинг (C# 14 / .NET 10)

Скрипты — обычные `.cs`‑файлы в `Assets/`. Редактор следит за изменениями и пересобирает их автоматически;
ошибки компиляции показываются в Console (двойной клик по строке открывает файл), вход в Play блокируется,
пока они не исправлены.

## Открытие в IDE

При открытии проекта в его корне создаются `<Имя>.sln`, `<Имя>.slnx` и `Assembly-CSharp.csproj` (они перечислены
в `.gitignore` и пересоздаются автоматически; файлы переписываются только при изменении содержимого). Двойной клик
по скрипту в Project, **Open in editor** или двойной клик по ошибке компиляции в Console открывает файл **внутри
решения**, поэтому IntelliSense видит все скрипты и API `PrismEngine`; ошибка открывается на нужной строке.
**Assets → Open C# Project** открывает решение целиком.

* Формат решения — **Project Settings → Script solution**: `Auto` (`.slnx`, если установленная Visual Studio его
  поддерживает — 17.10 и новее, иначе `.sln`), `.sln` или `.slnx`.
* Visual Studio: файл открывается в уже запущенном экземпляре с этим решением, иначе запускается новый.
  Rider и VS Code запускаются из командной строки; без известной IDE файл открывается программой по умолчанию.
* Проект собирается и обычным `dotnet build <Имя>.sln` (вывод — `Library/ide/`), но игровая сборка скриптов
  делается самим редактором.

```csharp
using PrismEngine;

public class Mover : MonoBehaviour
{
    [Header("Движение")]
    [Range(0f, 20f)] public float speed = 5f;      // поле видно в Inspector
    public Vector3 direction = Vector3.forward;
    public GameObject target;                       // ссылка на объект сцены
    [SerializeField] int hits;                      // закрытое, но сериализуемое
    [HideInInspector] public float hidden;          // сериализуется, но не показывается

    public int Score { get; set => field = Mathf.Max(0, value); }   // C# 14: ключевое слово field

    void Start() => Debug.Log($"{name} стартовал");

    void Update()
    {
        transform.Translate(direction.normalized * (speed * Time.deltaTime), Space.World);
        if (Input.GetKeyDown(KeyCode.Space)) GetComponent<Rigidbody>()?.AddForce(Vector3.up * 5f, ForceMode.Impulse);
    }

    void OnCollisionEnter(Collision c) { hits++; Debug.Log($"столкновение с {c.gameObject.name}"); }
    void OnTriggerEnter(Collider other) => Destroy(other.gameObject);

    System.Collections.IEnumerator Blink()
    {
        while (true) { GetComponent<MeshRenderer>().color = Color.red; yield return new WaitForSeconds(0.2f);
                       GetComponent<MeshRenderer>().color = Color.white; yield return new WaitForSeconds(0.2f); }
    }
}
```

## Сообщения жизненного цикла

`Awake`, `OnEnable`, `Start` (может быть `IEnumerator`), `Update`, `LateUpdate`, `FixedUpdate`, `OnDisable`,
`OnDestroy`, `OnCollisionEnter(Collision)`, `OnCollisionExit(Collision)`, `OnTriggerEnter(Collider)`,
`OnTriggerExit(Collider)`. Методы могут быть `private`. Исключения перехватываются и пишутся в Console.

## Сериализуемые поля

Публичные поля (кроме `[NonSerialized]`) и закрытые с `[SerializeField]` следующих типов:

* целые (`int`, `long`, `short`, `byte`, беззнаковые), `float`/`double`, `bool`, `string`, `enum`;
* `Vector2`, `Vector3`, `Vector4`, `Color`;
* ссылки на объекты сцены: `GameObject`, `Transform` и любые наследники `Component` (включая ваши скрипты);
* массивы `T[]` и списки `List<T>` любых из перечисленных типов (вложенные коллекции не сериализуются);
* вложенные классы и структуры с атрибутом `[System.Serializable]` (до 7 уровней), в том числе в списках.

```csharp
[Serializable] public struct Item { public string name; public int count; public Rarity rarity; }

public class Inventory : MonoBehaviour
{
    [Space(12), Header("Предметы")] public Item[] items;
    public List<Transform> waypoints = new();
    [TextArea(2, 5)] public string notes = "";
    [Min(0)] public float health = 100f;
}
```

В Inspector список показывается свёрнутым деревом с полем размера, кнопками «+» / «−»; новый элемент копирует
последний. Атрибуты отображения: `[Header]`, `[Tooltip]`, `[Space]`, `[Range]` (int и float), `[Min]`,
`[Multiline]`, `[TextArea]`, `[HideInInspector]`. В сцене значения хранятся JSON‑объектами и массивами,
ссылки — как `{"$ref": id}`; ссылки на компоненты разрешаются после создания всех скриптов, перед первым `Awake`.

## Справочник API (namespace `PrismEngine`)

| Тип | Основное |
|---|---|
| `GameObject` | `name, tag, layer, activeSelf, activeInHierarchy, transform, SetActive, AddComponent<T>, GetComponent<T>, GetComponents/InChildren/InParent, Find, FindWithTag, CreatePrimitive` |
| `Object` | `Destroy(obj[, delay]), Instantiate(go[, parent] / (go, pos, rot[, parent])), FindFirstObjectByType<T>, FindObjectsByType<T>` |
| `Transform` | `position, rotation, localPosition/Rotation/Scale, eulerAngles, forward/right/up, parent, childCount, GetChild, Find, SetParent, Translate, Rotate, RotateAround, LookAt, TransformPoint/Direction` |
| `MonoBehaviour` | `enabled, StartCoroutine, StopCoroutine, StopAllCoroutines, Invoke` |
| `Camera` | `main, fieldOfView, nearClipPlane, farClipPlane, orthographic, orthographicSize, backgroundColor, depth` |
| `Light` | `type, color, intensity, range, spotAngle, shadows` |
| `MeshRenderer` | `color (tint), castShadows, receiveShadows, mesh, material` (ссылки на ассеты строкой) |
| `Rigidbody` | `mass, drag, angularDrag, useGravity, isKinematic, freezeRotation, constraints, continuous, velocity, angularVelocity, AddForce, AddTorque` |
| `BoxCollider / SphereCollider / CapsuleCollider / MeshCollider` | `isTrigger, friction, bounciness, size/radius/height, sharedMesh, convex` |
| `CharacterController` | `Move(Vector3), SimpleMove, isGrounded, velocity, height, radius, slopeLimit, stepOffset, skinWidth` |
| `FixedJoint / HingeJoint / SpringJoint` | `connectedBody, enableCollision`, шарнир: `useLimits, minAngle, maxAngle`, пружина: `frequency, damping, minDistance, maxDistance` |
| `Physics` | `gravity, Raycast(…, layerMask), Linecast, SphereCast, BoxCast, CapsuleCast, RaycastAll, SphereCastAll, BoxCastAll, CapsuleCastAll, RaycastNonAlloc, OverlapSphere(NonAlloc), OverlapBox, OverlapCapsule, CheckSphere/Box/Capsule, RaycastBatch(RaycastCommand[])` |
| `Animator` (`PrismEngine`) | `Play(state), SetFloat/SetBool/SetInteger/SetTrigger/ResetTrigger, Get*, currentStateName, normalizedTime, isInTransition, speed, controller` |
| `PrismEngine.UI.*` | `Canvas, RectTransform, Image, Text, Button (onClick), Toggle (onValueChanged), Slider (onValueChanged), EventSystem.isPointerOverGameObject` |
| `AudioSource` | `clip, volume, pitch, loop, playOnAwake, spatialBlend, Play, Stop, isPlaying` |
| `Input` | `GetKey/Down/Up, GetMouseButton/Down/Up, mousePosition, mouseScrollDelta, GetAxis/GetAxisRaw("Horizontal"/"Vertical"/"Mouse X"/"Mouse Y")` |
| `Time` | `time, deltaTime, fixedDeltaTime, frameCount, timeScale` |
| `SceneManager` | `LoadScene(nameOrPath)` |
| `Mathf, Vector2/3/4, Quaternion, Color, Random, Debug, Application, Screen` | как в привычных движках |

Ограничения первой вехи: нет `async` с возвратом в главный поток (используйте корутины), нет
`ExecuteInEditMode`, нет Burst/Jobs, `DontDestroyOnLoad` отсутствует, порядок выполнения скриптов не настраивается.

## Анимация

`.anim` — клип со свойствами, которые меняются во времени (позиция, Эйлер, масштаб, любое числовое свойство
компонента, `GameObject.active`); `.controller` — конечный автомат: состояния (клип + скорость), параметры
(Float/Int/Bool/Trigger) и переходы с условиями, временем выхода и длительностью перекрёстного затухания.
Окна **Animation** (dope sheet, кривые, предпросмотр и запись) и **Animator** (граф состояний) открываются из меню
Window. Компонент `Animator` принимает контроллер (или одиночный клип).

```csharp
using PrismEngine;

public class Hero : MonoBehaviour
{
    Animator anim;
    void Start() => anim = GetComponent<Animator>();
    void Update()
    {
        anim.SetFloat("speed", Mathf.Abs(Input.GetAxis("Vertical")));
        if (Input.GetKeyDown(KeyCode.Space)) anim.SetTrigger("jump");
    }
}
```

## Интерфейс (UI)

Элементы — обычные объекты с `RectTransform` под `Canvas`. Меню **GameObject → UI** создаёт Canvas, Panel, Text,
Image, Button, Toggle, Slider. Canvas масштабируется по размеру экрана (`ScaleWithScreenSize`), якоря и опорная
точка работают как в привычных системах. Текст рисуется встроенным шрифтом (Latin + кириллица) или любым `.ttf`
из проекта.

```csharp
using PrismEngine;
using PrismEngine.UI;

public class Menu : MonoBehaviour
{
    void Start()
    {
        var button = GetComponentInChildren<Button>();
        button.onClick += () => Debug.Log("Нажали");
        GetComponentInChildren<Slider>().onValueChanged += v => AudioListenerVolume = v;
    }
    float AudioListenerVolume;

    void Update()
    {
        if (Input.GetMouseButtonDown(0) && EventSystem.isPointerOverGameObject) return;   // клик достался интерфейсу
    }
}
```

## Префабы

Перетащите объект из Hierarchy в Project (или «Save as Prefab» в контекстном меню) — он становится экземпляром
префаба. Отличия экземпляра от ассета (переопределения) подсвечиваются в Inspector голубым и сохраняются в сцене;
остальные свойства следуют за ассетом. **Apply** записывает экземпляр в ассет, **Revert** возвращает значения
ассета, **Unpack Prefab** разрывает связь. Правки `.prefab` на диске подхватываются у всех экземпляров на лету.

## Слои и физика

Имена слоёв и матрица столкновений — в Project Settings → *Layers & Collision Matrix*; гравитация и шаг
физики — в *Physics & Time*. Запросы принимают маску слоёв (`1 << layer`) и флаг учёта триггеров.

Варианты `*All` возвращают все объекты на пути (ближайшее попадание на объект, по возрастанию расстояния, не более
256), `*NonAlloc` заполняют переданный массив. `RaycastBatch` выполняет набор лучей за один вызов и пишет
результат `i`‑й команды в `results[i]` (пустой `RaycastHit`, если попадания нет).

## Модели, частицы, спрайты, постобработка

* **Модели**: перетащите `.gltf`/`.glb` в Project — формат импортируется автоматически; двойной клик (или
  «Instantiate», перетаскивание в Scene/Hierarchy) создаёт иерархию объектов с мешами, материалами, костями
  (`SkinnedMeshRenderer`) и `Animator` с первой анимацией. Подресурсы доступны в пикерах (`Модель/Меш`).
* **Частицы**: GameObject → Particle System; свойства — в Inspector, из скрипта: `Play()`, `Stop()`, `Emit(n)`,
  `emissionRate`, `startColor` и др.
* **Спрайты**: GameObject → Sprite; `SpriteRenderer` поддерживает листы кадров (`columns/rows/frame`, свойство
  `frame` анимируется клипами), `sortingOrder`, `pointFilter`. В окне Scene включите «2D» для ортографического вида.
* **Постобработка**: компонент `PostProcess` на объекте камеры (экспозиция, тонмаппинг, bloom, виньетка, цвет).

```csharp
using PrismEngine;

public class Settings : MonoBehaviour
{
    void Start()
    {
        Application.targetFrameRate = 144;
        Cursor.lockState = CursorLockMode.Locked;
        Cursor.visible = false;
        int best = PlayerPrefs.GetInt("best", 0);
        Debug.DrawRay(transform.position, transform.forward * 5f, Color.green, 2f);
        if (Gamepad.isConnected) Debug.Log(Gamepad.leftStick);
    }
}
```
