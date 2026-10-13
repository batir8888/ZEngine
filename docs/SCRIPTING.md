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

## Сборки (`.asmdef`)

Папка с файлом `Имя.asmdef` (Project → Create → Assembly Definition) образует отдельную сборку: в неё попадают все
скрипты папки и подпапок, кроме подпапок со своим `.asmdef`. Файл `.asmref` (`{"reference": "Имя"}`) добавляет папку к
существующей сборке. Остальные скрипты компилируются в `Assembly-CSharp`, которая видит все сборки с `autoReferenced`.

```json
{
    "name": "Game.Play",
    "references": ["Game.Core"],
    "includePlatforms": [],              // ["Editor"] — только редактор, в игру не попадает
    "excludePlatforms": [],              // имена платформ: Editor, WindowsStandalone64
    "defineConstraints": ["FEATURE_X"],  // сборка компилируется, только если все символы определены ("!X", "A || B")
    "versionDefines": [{ "name": "PrismEngine", "expression": "[0.4,1.0)", "define": "PRISM_0_4" }],
    "allowUnsafeCode": false,
    "autoReferenced": true
}
```

Символы для всех скриптов задаются в Project Settings → *Scripting defines*. Всегда определены `PRISM`,
`PRISM_STANDALONE`, `PRISM_STANDALONE_WIN`, в редакторе — `PRISM_EDITOR` и `PRISM_INCLUDE_TESTS`. Пересобираются только
изменённые сборки и зависящие от них. Ошибки описаний сборок: `PRISM0005` — нет такой сборки, `PRISM0007` — цикл ссылок,
`PRISM0008` — сборка пропущена из‑за ошибок в зависимости.

## Изменения скриптов во время Play

Preferences → *Script changes while playing*: «Recompile and continue playing» (по умолчанию) переключает работающие
скрипты на новый код; сериализуемые поля сохраняются, вызываются `OnDisable` → `OnEnable`, `Awake`/`Start` не
повторяются, корутины и несериализуемое состояние теряются. Остальные варианты — остановить Play или перекомпилировать
после выхода. Project Settings → *Reset script statics on Play* перезагружает сборки при каждом входе в Play (статические
поля начинаются заново; в CoreCLR это ≈ 5 мс).

## Жизненный цикл кода

Статические методы без параметров с атрибутами из `PrismEngine.Scripting.LifecycleManagement` вызываются при загрузке и
перезагрузке кода (перекомпиляция, вход в Play с «Reset script statics on Play», горячая перезагрузка в Play):

| Атрибут | Когда |
|---|---|
| `[OnCodeDeinitializing]` | перед сохранением состояния объектов для перезагрузки |
| `[OnCodeUnloading]` | непосредственно перед выгрузкой старого кода |
| `[OnCodeLoaded]` | после загрузки кода (старт редактора/плеера, каждая перезагрузка) |
| `[OnCodeInitializing]` | после восстановления объектов — замена `[InitializeOnLoad]`/`[InitializeOnLoadMethod]` |
| `[OnExitingEditMode]`, `[OnEnteringEditMode]` | переходы редактора из Edit mode / обратно |
| `[OnEnteringPlayMode]`, `[OnExitingPlayMode]` (namespace `PrismEngine`) | вход в Play (после отключения Edit‑объектов) / выход |

Вход в Play: `OnExitingEditMode` → `OnCodeDeinitializing` → `OnCodeUnloading` → `OnCodeLoaded` → `OnCodeInitializing` →
`OnEnteringPlayMode` → `RuntimeInitializeOnLoadMethod` (SubsystemRegistration, AfterAssembliesLoaded, BeforeSplashScreen,
BeforeSceneLoad) → `Awake`/`OnEnable` → `RuntimeInitializeOnLoadMethod(AfterSceneLoad)` → `Start`. Выход:
`OnExitingPlayMode` → `OnDisable`/`OnDestroy` → `OnEnteringEditMode`. `[InitializeOnLoad]` и `[InitializeOnLoadMethod]`
работают, но помечены устаревшими (предупреждение компилятора).

Порядок выполнения скриптов: `[DefaultExecutionOrder(n)]` или Project Settings → *Script Execution Order* (меньше —
раньше). `[ExecuteAlways]` (`[ExecuteInEditMode]`) — скрипт работает и в Edit mode (`Application.isPlaying` = false).

## Шаблоны

Project → Create → Scripting: MonoBehaviour, пустой класс, интерфейс, тесты Edit/Play Mode, Assembly Definition, ссылка на
сборку, тестовая сборка. Свои шаблоны — файлы `Assets/ScriptTemplates/<порядок>-<Пункт меню>-<ИмяПоУмолчанию>.cs.txt` с
подстановками `#SCRIPTNAME#`, `#SCRIPTNAME_LOWER#`, `#ROOTNAMESPACE#`.

## Анимация: слои, деревья смешивания, события

* Контроллер содержит базовый слой и дополнительные: вес, маска (пути объектов), Override/Additive. Из C#:
  `animator.SetLayerWeight(1, 0.5f)`, `animator.Play("Wave", 1, 0)`, `animator.GetCurrentStateName(1)`.
* Состояние играет клип или дерево смешивания: 1D (параметр и пороги) или 2D Freeform (два параметра и точки).
* События клипа (окно Animation → «+ Event») вызывают метод с указанным именем у скриптов объекта аниматора; параметр
  метода — `AnimationEvent`, `string`, `float` или `int` (или без параметра). `GameObject.SendMessage(name, value)` —
  тот же механизм для своих вызовов.

## Звук

* Микшер проекта (Project → Create → Audio Mixer, Project Settings → Audio): группы, эффекты, снапшоты.
  `AudioMixer.TransitionToSnapshot("Paused", 0.5f)`, `AudioMixer.SetFloat("MusicCutoff", 800)` (экспортированный
  параметр) или ключ `"Music.volume"` / `"Music.0.cutoff"`.
* `AudioSource`: `rolloffMode` (Logarithmic/Linear/Custom), `dopplerLevel`, `priority` (0 — важнее; сверх лимита голосов
  источники звучат беззвучно), `mute`. `AudioReverbZone` добавляет реверберацию, пока слушатель внутри зоны.
* Настройки импорта клипа: режим загрузки и Force To Mono.

## Тесты

Тесты пишутся с атрибутами из `PrismEngine.Testing` и запускаются из окна *Window → Test Runner* или командой
`prism_editor --project <путь> --run-tests [--test-platform editmode|playmode|all] [--test-filter текст]
[--test-results файл.xml]` (код выхода 0 — всё прошло, 2 — есть падения, 3 — запуск невозможен; отчёт в формате NUnit 3).

* **Edit Mode** — тесты из editor‑only сборок (`"includePlatforms": ["Editor"]`), выполняются без входа в Play.
* **Play Mode** — тесты из остальных сборок; выполняются в Play‑режиме в пустой сцене, объекты, созданные тестом,
  уничтожаются после него. Открытая сцена после прогона восстанавливается.

Чтобы тестовые сборки не попадали в игру, добавьте им `"defineConstraints": ["PRISM_INCLUDE_TESTS"]`.

```csharp
using System.Collections;
using System.Threading.Tasks;
using PrismEngine;
using PrismEngine.Testing;

public class PlayerTests
{
    [SetUp] public void Before() { /* перед каждым тестом */ }

    [Test] public void Adds() => Assert.AreEqual(4, 2 + 2);
    [TestCase(2, 3, ExpectedResult = 5)] public int Sum(int a, int b) => a + b;
    [Test] public async Task Loads() { await Task.Delay(10); Assert.Pass(); }
    [Test] public void Logs() { LogAssert.Expect(LogType.Error, "boom"); Debug.LogError("boom"); }

    [PrismTest] public IEnumerator Moves()            // кадры игры: yield return null / WaitForSeconds
    {
        var go = new GameObject("Hero");
        yield return new WaitForSeconds(0.5f);
        Assert.IsNotNull(go);
    }

    [Test, Performance] public void Fast() => Measure.Method(() => Physics.Raycast(Vector3.zero, Vector3.down), 3, 20);
}
```

Ошибки и исключения, записанные в лог во время теста, проваливают его, если не ожидались через `LogAssert.Expect`.
`[Timeout(мс)]` ограничивает реальное время теста (по умолчанию 30 с).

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
