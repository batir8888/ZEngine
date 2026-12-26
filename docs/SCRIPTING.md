# Скриптинг (C# 15 / .NET 11)

Скрипты — обычные `.cs`‑файлы в `Assets/`. Редактор следит за изменениями и пересобирает их автоматически;
ошибки компиляции показываются в Console (двойной клик по строке открывает файл), вход в Play блокируется,
пока они не исправлены.

## Открытие в IDE

При открытии проекта в его корне создаются `<Имя>.sln`, `<Имя>.slnx` и `Assembly-CSharp.csproj` (они перечислены
в `.gitignore` и пересоздаются автоматически; файлы переписываются только при изменении содержимого). Двойной клик
по скрипту в Project, **Open in editor** или двойной клик по ошибке компиляции в Console открывает файл **внутри
решения**, поэтому IntelliSense видит все скрипты и API `ZEngine`; ошибка открывается на нужной строке.
**Assets → Open C# Project** открывает решение целиком.

* Формат решения — **Project Settings → Script solution**: `Auto` (`.slnx`, если установленная Visual Studio его
  поддерживает — 17.10 и новее, иначе `.sln`), `.sln` или `.slnx`.
* Visual Studio: файл открывается в уже запущенном экземпляре с этим решением, иначе запускается новый.
  Rider и VS Code запускаются из командной строки; без известной IDE файл открывается программой по умолчанию.
* Проект собирается и обычным `dotnet build <Имя>.sln` (вывод — `Library/ide/`), но игровая сборка скриптов
  делается самим редактором.

```csharp
using ZEngine;

public class Mover : MonoBehaviour
{
    [Header("Движение")]
    [Range(0f, 20f)] public float speed = 5f;      // поле видно в Inspector
    public float3 direction = math.forward();
    public GameObject target;                       // ссылка на объект сцены
    [SerializeField] int hits;                      // закрытое, но сериализуемое
    [HideInInspector] public float hidden;          // сериализуется, но не показывается

    public int Score { get; set => field = math.max(0, value); }   // C# 14: ключевое слово field

    void Start() => Debug.Log($"{name} стартовал");

    void Update()
    {
        transform.Translate(math.normalizesafe(direction) * (speed * Time.deltaTime), Space.World);
        if (Input.GetKeyDown(KeyCode.Space)) GetComponent<Rigidbody>()?.AddForce(math.up() * 5f, ForceMode.Impulse);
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

Как в Unity, экземпляр скрипта есть у каждого компонента сцены, в том числе на неактивном объекте и в выключенном
компоненте: `GetComponent<T>()`, ссылки в полях и `AddComponent<T>()` работают сразу. `Awake` вызывается, когда объект
активен (даже если скрипт выключен), `OnEnable` и `Start` — когда активны и объект, и скрипт. `SetActive` и `enabled`
вызывают `Awake`/`OnEnable`/`OnDisable` сразу, `Start` — перед ближайшим `Update`. Типичный пул: копия неактивного
шаблона через `Instantiate`, настройка полей, затем `SetActive(true)`. `SendMessage` не доходит до неактивных объектов, а
выключенным скриптам доставляется.

## Сериализуемые поля

Публичные поля (кроме `[NonSerialized]`) и закрытые с `[SerializeField]` следующих типов:

* целые (`int`, `long`, `short`, `byte`, беззнаковые), `float`/`double`, `bool`, `string`, `enum`;
* `float2`, `float3`, `float4`, `Color`;
* ссылки на объекты сцены: `GameObject`, `Transform` и любые наследники `Component` (включая ваши скрипты);
* ссылки на ассеты проекта: `TileBase`/`Tile` (`.tile`), `AnimationClip` и наследники `ScriptableObject` (`.asset`, см.
  ниже) — назначаются в Inspector списком или перетаскиванием из окна Project;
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

В Inspector список — сворачиваемый заголовок с числом элементов и рамка с элементами: у каждого индекс и меню
(«Move Up», «Move Down», «Duplicate», «Remove»), внизу кнопки «+» / «−»; новый элемент копирует последний, элементы
структур подписаны первым строковым полем. Длинные списки листаются страницами по 50. Ссылки на объекты сцены
предлагают только объекты с нужным компонентом (поиск, перетаскивание из Hierarchy, щелчок показывает объект), ссылки
на ассеты — ассеты нужного типа. Атрибуты Unity: `[Header]`, `[Tooltip]`, `[Space]`, `[Range]` (int и float),
`[Min]`, `[Multiline]`, `[TextArea]`, `[HideInInspector]`, `[ColorUsage]`; перечисления с `[Flags]` редактируются
маской. В сцене значения хранятся JSON‑объектами и массивами, ссылки — как `{"$ref": id}`, ссылки на ассеты — как
`{"$asset": guid}`; ссылки на компоненты разрешаются после создания всех скриптов, перед первым `Awake`.

### Атрибуты Inspector

Атрибуты в духе Odin Inspector (namespace `ZEngine`) меняют только вид поля в Inspector, но не то, что сохраняется.
Работают для скриптов и `ScriptableObject`; `[CustomEditor]` и рисовальщики свойств (`DrawDefaultInspector`,
`EditorGUILayout.PropertyField`) понимают условия, `[LabelText]`, `[ReadOnly]`, `[Title]`, `[InfoBox]` и кнопки.

```csharp
public class Enemy : MonoBehaviour
{
    [Title("Враг", "Поведение и параметры")]
    [Required] public Transform target;
    [EnumToggleButtons] public Mode mode;
    [ShowIf("mode", Mode.Chase), SuffixLabel("м/с")] public float chaseSpeed = 6;

    [FoldoutGroup("Stats"), ProgressBar(0, 100)] public float health = 70;
    [FoldoutGroup("Stats"), MinMaxSlider(0, 20, true)] public float2 damage = new(3, 8);
    [TabGroup("Tabs", "Loot"), ValueDropdown(nameof(LootNames))] public string drop = "Gem";
    [BoxGroup("Spawn"), TableList] public List<Wave> waves = new();
    [OnValueChanged(nameof(Recalc))] public int level = 1;
    [ReadOnly] public int power;

    [ShowInInspector] bool IsBoss => level >= 5;
    static IEnumerable<string> LootNames() => new[] { "Gem", "Coin" };
    void Recalc() => power = level * 10;
    [Button("Heal", ButtonSizes.Medium)] void Heal() => health = 100;
}
```

| Назначение | Атрибуты |
|---|---|
| Подписи и раскладка | `[LabelText("Имя")]` (`"$member"` — текст из члена), `[HideLabel]`, `[LabelWidth(px)]`, `[Title(title, subtitle)]`, `[PropertySpace(до, после)]`, `[Indent(n)]`, `[PropertyOrder(n)]`, `[GUIColor(r, g, b)]` |
| Группы | `[FoldoutGroup("Имя", expanded)]`, `[BoxGroup("Имя")]`, `[TabGroup("Группа", "Вкладка")]`, `[HorizontalGroup("Имя", width)]`; пути `"A/B"` вкладывают группы друг в друга, группа без видимых полей скрыта |
| Условия | `[ShowIf]`, `[HideIf]`, `[EnableIf]`, `[DisableIf]` (`"member"`, `"!member"` или `("member", значение)`; для `[Flags]` — наличие флага), `[ReadOnly]`, `[HideInPlayMode]`, `[HideInEditorMode]`, `[DisableInPlayMode]`, `[DisableInEditorMode]` |
| Сообщения и проверки | `[InfoBox("текст", InfoMessageType, "visibleIf")]`, `[Required]`, `[ValidateInput("Метод", "сообщение")]` (`bool Метод(T value)`, можно с `ref string message`), `[MinValue]`, `[MaxValue]`, `[PropertyRange(min, max)]` |
| Вид значения | `[SuffixLabel("м/с")]`, `[ProgressBar(min, max, r, g, b)]` (тянется мышью), `[EnumToggleButtons]`, `[MinMaxSlider(min, max, showFields)]` для `float2`, `[DisplayAsString]`, `[ValueDropdown("Член")]` (значения или `ValueDropdownList<T>`), `[InlineButton("Метод", "Подпись")]` |
| Списки | `[ListDrawerSettings(ShowIndexLabels, HideAddButton, HideRemoveButton, IsReadOnly, DefaultExpandedState, NumberOfItemsPerPage, ListElementLabelName)]`, `[TableList]` — список структур таблицей |
| Члены класса | `[Button("Подпись", ButtonSizes.Medium)]` на методе без параметров (или с параметрами по умолчанию), `[OnValueChanged("Метод")]`, `[ShowInInspector]` — свойство или несериализуемое поле только для чтения |

Условие сначала ищет сериализуемое поле того же объекта (вложенной структуры), затем поле компонента, затем поле,
свойство или метод без параметров у экземпляра скрипта: во время Play — у работающего, в режиме редактирования — у
экземпляра редактора с сохранёнными значениями (его читают 10 раз в секунду). Кнопки, `[InlineButton]` и
`[OnValueChanged]` вызывают метод у того же экземпляра; изменения полей, сделанные методом в режиме редактирования,
записываются в компонент с отменой (Undo). У `ScriptableObject` нет экземпляра в редакторе: для них работают условия по
полям, а кнопки и `[ShowInInspector]` не показываются. Атрибуты, применимые к значению (`[Range]`, `[MinValue]`,
`[SuffixLabel]`, `[ValueDropdown]`...), на массиве или списке действуют на его элементы. Состояние сворачивания групп и
списков и выбранная вкладка запоминаются до перезапуска редактора.

## Игровые конфигурации: `ScriptableObject`

Данные игры — баланс, описания предметов и врагов, настройки уровней — выносятся из кода в ассеты. Класс-наследник
`ScriptableObject` описывает поля (те же правила, что у полей скриптов выше), каждый файл `.asset` хранит один набор
значений:

```csharp
using System.Collections.Generic;
using ZEngine;

[CreateAssetMenu(menuName = "Game/Balance", fileName = "Balance", order = 10)]
public class Balance : ScriptableObject
{
    [Header("Экономика")] public int startCoins = 50;
    [Range(1, 10)] public float priceGrowth = 1.15f;
    public List<EnemyDef> enemies = new();   // ссылки на другие ассеты-конфиги
}

public class EnemyDef : ScriptableObject { public int hp = 10; public float speed = 2f; }

public class GameManager : MonoBehaviour
{
    public Balance balance;                  // назначается в Inspector
    void Start() => coins = balance.startCoins;
    int coins;
}
```

* **Создание.** `[CreateAssetMenu]` добавляет пункт в Project → Create (`/` в `menuName` даёт подменю, `order` —
  порядок, `fileName` — имя нового файла). Новый ассет получает значения по умолчанию из инициализаторов класса.
  Шаблон класса — Create → Scripting → ScriptableObject Script. Из кода редактора:
  `AssetDatabase.CreateAsset(ScriptableObject.CreateInstance<Balance>(), "Assets/Configs/Balance.asset")`; из
  командной строки: `zengine asset create scriptable-object Assets/Configs/Balance --class Balance --props "{...}"`.
* **Редактирование.** Inspector выбранного `.asset` показывает поля класса; каждое изменение сразу записывается в
  файл. Поле-ассет предлагает только ассеты подходящего класса (класс поля или его наследники). Ссылки на объекты
  сцены в ассете не хранятся.
* **Загрузка.** Поля скриптов типа `Balance` (или базового класса) получают ассет при создании скрипта; в коде —
  `ScriptableObject.Load<Balance>("Assets/Configs/Balance.asset")` (путь или GUID), в редакторе также
  `AssetDatabase.LoadAssetAtPath<Balance>(path)`. Все загрузки одного ассета возвращают **один и тот же экземпляр**;
  ассеты могут ссылаться друг на друга, в том числе по кругу. Ключей, которых нет в файле, — значения по умолчанию
  класса (добавленное в класс поле не ломает старые ассеты). Неизвестный класс («missing script») — ошибка в
  консоли и `null`; Inspector такого ассета данные не трогает.
* **Play Mode.** Каждая игровая сессия загружает ассеты заново: изменения, сделанные скриптами во время игры, не
  сохраняются. Правки в Inspector во время игры пишутся в файл и сразу видны игре — так удобно подбирать баланс.
* **Методы.** Необязательные `Awake` и `OnEnable` вызываются после загрузки (и в `CreateInstance`), `OnValidate` —
  когда файл изменён в Inspector, `OnDisable` — при выгрузке (конец сессии, перекомпиляция).
* **Сохранение из кода редактора.** Изменили поля загруженного ассета → `EditorUtility.SetDirty(asset)` и
  `AssetDatabase.SaveAssets()`. Вне Edit Mode ассеты не записываются.
* **Формат файла** — JSON: `{"scriptType": "Balance", "fields": {"startCoins": 50, "enemies": [{"$asset": "<guid>"}]}}`.
  В сборку игры `.asset` попадают вместе с остальными ассетами.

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
    "versionDefines": [{ "name": "ZEngine", "expression": "[0.4,1.0)", "define": "ZENGINE_0_4" }],
    "allowUnsafeCode": false,
    "autoReferenced": true
}
```

Символы для всех скриптов задаются в Project Settings → *Scripting defines*. Всегда определены `ZENGINE`,
`ZENGINE_STANDALONE`, `ZENGINE_STANDALONE_WIN`, в редакторе — `ZENGINE_EDITOR` и `ZENGINE_INCLUDE_TESTS`. Пересобираются только
изменённые сборки и зависящие от них. Ошибки описаний сборок: `ZENGINE0005` — нет такой сборки, `ZENGINE0007` — цикл ссылок,
`ZENGINE0008` — сборка пропущена из‑за ошибок в зависимости.

## Изменения скриптов во время Play

Preferences → *Script changes while playing*: «Recompile and continue playing» (по умолчанию) переключает работающие
скрипты на новый код; сериализуемые поля сохраняются, вызываются `OnDisable` → `OnEnable`, `Awake`/`Start` не
повторяются, корутины и несериализуемое состояние теряются. Остальные варианты — остановить Play или перекомпилировать
после выхода. Project Settings → *Reset script statics on Play* перезагружает сборки при каждом входе в Play (статические
поля начинаются заново; в CoreCLR это ≈ 5 мс).

**Оптимизация кода.** Preferences → *Code optimization* (и кнопка `Debug`/`Release` справа в строке состояния, как в
эталонном редакторе): в режиме Debug (по умолчанию) сборки скриптов в редакторе собираются для отладки и JIT их не
оптимизирует, в режиме Release — оптимизирует, как в сборке игры (она всегда Release). Переключение перекомпилирует
скрипты; в Play — так, как велит *Script changes while playing*. Горячие циклы (системы ECS, `foreach` по тысячам
объектов) в Debug медленнее в 3–5 раз.

## Жизненный цикл кода

Статические методы без параметров с атрибутами из `ZEngine.Scripting.LifecycleManagement` вызываются при загрузке и
перезагрузке кода (перекомпиляция, вход в Play с «Reset script statics on Play», горячая перезагрузка в Play):

| Атрибут | Когда |
|---|---|
| `[OnCodeDeinitializing]` | перед сохранением состояния объектов для перезагрузки |
| `[OnCodeUnloading]` | непосредственно перед выгрузкой старого кода |
| `[OnCodeLoaded]` | после загрузки кода (старт редактора/плеера, каждая перезагрузка) |
| `[OnCodeInitializing]` | после восстановления объектов — замена `[InitializeOnLoad]`/`[InitializeOnLoadMethod]` |
| `[OnExitingEditMode]`, `[OnEnteringEditMode]` | переходы редактора из Edit mode / обратно |
| `[OnEnteringPlayMode]`, `[OnExitingPlayMode]` (namespace `ZEngine`) | вход в Play (после отключения Edit‑объектов) / выход |

Вход в Play: `OnExitingEditMode` → `OnCodeDeinitializing` → `OnCodeUnloading` → `OnCodeLoaded` → `OnCodeInitializing` →
`OnEnteringPlayMode` → `RuntimeInitializeOnLoadMethod` (SubsystemRegistration, AfterAssembliesLoaded, BeforeSplashScreen,
BeforeSceneLoad) → `Awake`/`OnEnable` → `RuntimeInitializeOnLoadMethod(AfterSceneLoad)` → `Start`. Выход:
`OnExitingPlayMode` → `OnDisable`/`OnDestroy` → `OnEnteringEditMode`. `[InitializeOnLoad]` и `[InitializeOnLoadMethod]`
работают, но помечены устаревшими (предупреждение компилятора).

Порядок выполнения скриптов: `[DefaultExecutionOrder(n)]` или Project Settings → *Script Execution Order* (меньше —
раньше). `[ExecuteAlways]` (`[ExecuteInEditMode]`) — скрипт работает и в Edit mode (`Application.isPlaying` = false).

## Шаблоны

Project → Create → Scripting: MonoBehaviour, пустой класс, интерфейс, тесты Edit/Play Mode, ScriptableObject, Assembly
Definition, ссылка на сборку, тестовая сборка. Свои шаблоны — файлы `Assets/ScriptTemplates/<порядок>-<Пункт меню>-<ИмяПоУмолчанию>.cs.txt` с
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

Тесты пишутся с атрибутами из `ZEngine.Testing` и запускаются из окна *Window → Test Runner* или командой
`zengine-editor --project <путь> --run-tests [--test-platform editmode|playmode|all] [--test-filter текст]
[--test-results файл.xml]` (код выхода 0 — всё прошло, 2 — есть падения, 3 — запуск невозможен; отчёт в формате NUnit 3).

* **Edit Mode** — тесты из editor‑only сборок (`"includePlatforms": ["Editor"]`), выполняются без входа в Play.
* **Play Mode** — тесты из остальных сборок; выполняются в Play‑режиме в пустой сцене, объекты, созданные тестом,
  уничтожаются после него. Открытая сцена после прогона восстанавливается.

Чтобы тестовые сборки не попадали в игру, добавьте им `"defineConstraints": ["ZENGINE_INCLUDE_TESTS"]`.

```csharp
using System.Collections;
using System.Threading.Tasks;
using ZEngine;
using ZEngine.Testing;

public class PlayerTests
{
    [SetUp] public void Before() { /* перед каждым тестом */ }

    [Test] public void Adds() => Assert.AreEqual(4, 2 + 2);
    [TestCase(2, 3, ExpectedResult = 5)] public int Sum(int a, int b) => a + b;
    [Test] public async Task Loads() { await Task.Delay(10); Assert.Pass(); }
    [Test] public void Logs() { LogAssert.Expect(LogType.Error, "boom"); Debug.LogError("boom"); }

    [ZEngineTest] public IEnumerator Moves()            // кадры игры: yield return null / WaitForSeconds
    {
        var go = new GameObject("Hero");
        yield return new WaitForSeconds(0.5f);
        Assert.IsNotNull(go);
    }

    [Test, Performance] public void Fast() => Measure.Method(() => Physics.Raycast(float3.zero, math.down()), 3, 20);
}
```

Ошибки и исключения, записанные в лог во время теста, проваливают его, если не ожидались через `LogAssert.Expect`.
`[Timeout(мс)]` ограничивает реальное время теста (по умолчанию 30 с).

## Камеры и рендер в текстуру

Кадр рисуют все включённые камеры сцены. Сначала камеры с `targetTexture` (рендер в текстуру), затем камеры
дисплея (`targetDisplay`) по возрастанию `depth`. Каждая камера рисует в свою область `rect` (нормализованная, от
левого нижнего угла). Камеры складываются в стек флагами очистки `clearFlags`:

* `Skybox` и `SolidColor` очищают цвет и глубину;
* `Depth` сохраняет картинку камер до неё (оверлей, оружие поверх мира);
* `Nothing` сохраняет и цвет, и глубину.

Постобработка камеры с флагом `Depth` или `Nothing` применяется ко всему изображению под ней.

`RenderTexture` — ассет `.renderTexture` (Create → Render Texture, поля `width`, `height`, `filterMode`, `wrapMode`)
или текстура, созданная скриптом. Её можно указать везде, где принимается ссылка на текстуру: в материале, в
`Image.sprite`, в `MaterialPropertyBlock.SetTexture`. Пока камера рисует в текстуру, материалы, которые её читают,
видят чёрное изображение (обратной связи нет). `Camera.Render()` рисует камеру в её цель со следующим кадром, даже
выключенную. Текстуры, созданные скриптами, освобождаются `Release()` и при выходе из Play.

```csharp
public class Minimap : MonoBehaviour
{
    public Image screen;   // ZEngine.UI.Image
    void Start()
    {
        var cam = new GameObject("Minimap Camera").AddComponent<Camera>();
        cam.transform.position = new float3(0f, 40f, 0f);
        cam.transform.rotation = quaternion.Euler(90f, 0f, 0f);
        cam.orthographic = true;
        cam.orthographicSize = 30f;
        cam.targetTexture = new RenderTexture(256, 256, 24);
        screen.sprite = cam.targetTexture;   // the UI image shows what the camera sees
    }
}
```

Физическая камера (`usePhysicalProperties`) берёт угол обзора из фокусного расстояния `focalLength` (мм) и размера
сенсора `sensorSize`. Как сенсор вписывается в экран, задаёт `gateFit`: `Vertical`, `Horizontal`, `Fill`, `Overscan`
или `None` — растянуть. `lensShift` сдвигает центр изображения. Если у камеры включена глубина резкости (компонент
PostProcess или Volume), то фокус на `focusDistance`, а глубину резко изображаемого пространства задают диафрагма
`aperture` и фокусное расстояние. Окно Game показывает выбранный в его панели дисплей (Display 1…8).

Зонд отражений (`ReflectionProbe`) снимает кубическую карту сцены вокруг себя. Поверхности внутри его коробки
(`size`, `center` — по осям мира) отражают эту карту вместо неба. `blendDistance` плавно вводит зонд от граней
коробки. Где коробки перекрываются, побеждает больший `importance`, при равном — меньшая коробка. С `boxProjection`
отражения совпадают со стенами комнаты.

Когда рисуется карта, задаёт `refreshMode`:

* `Baked` — один раз и только объекты с флагом Reflection Probe Static; после их изменения — Lighting → Bake
  Reflection Probes;
* `OnAwake` — один раз со всеми объектами;
* `EveryFrame` — каждый кадр;
* `ViaScripting` — по `RenderProbe()`.

Отражения зондов получают встроенный материал и шейдеры, которые считают свет через `ZEnginePBR`.

**Автоматическое освещение.** Перспективная камера получает готовую картинку без настройки, если настройка проекта
`autoLighting` (Project Settings → Quality → Lighting → Automatic lighting) включена, а она включена по умолчанию.
Ортографические камеры и камеры, рисующие поверх чужого кадра (`clearFlags` без очистки цвета), этого не получают.

* **Эффекты.** Камера без своего `PostProcess` получает ACES, bloom, SSRTGI Low с окклюзией, отражения по экрану, SMAA и
  автоэкспозицию, `Volume` действует поверх этого набора. Свой `PostProcess` заменяет набор целиком, а выключенный означает, что
  эффектов нет, сглаживания тоже (см. «Сглаживание»). SMAA от набора не зависит: её даёт настройка сглаживания.
  Автоэкспозицию включает и флаг `autoExposure` у `PostProcess` или `Volume`.
* **Небо.** Над направленным светом сцены считается атмосфера: цвет неба и окружающего света зависит от высоты солнца,
  низкое солнце краснеет, солнце видно на небе. Панорама сцены (`skyTexture`) рисуется вместо атмосферы и даёт окружающий
  свет сама. Параметр сцены `environment` (окно Lighting, Environment): 0 — атмосфера или панорама, 1 — цвета из настроек
  сцены. Старые сцены, где цвета неба или `ambient` меняли, загружаются с 1, поэтому их цвета сохраняются.
* **Сколько ламп.** Предела числа Point и Spot нет: на Windows и Linux каждый пиксель считает только лампы вокруг себя
  (сетка 16 × 9 × 24 ячейки по экрану и глубине, в ячейке не больше 255 самых значимых). Лампа вне поля зрения не стоит
  кадру ничего, но её отражённый свет зонды учитывают. На вебе в кадре 8 самых значимых ламп вида (ярче и ближе к камере).
  Тени Point и Spot получают самые значимые лампы, пока хватает 64 слоёв: Point занимает 6 слоёв, Spot один. Лампа без
  слоёв светит без тени. Память растёт с числом слоёв: 16, 32 или 64 слоя по 4 МБ.
* **Спад света.** Параметр сцены `lightFalloff` (окно Lighting): 1 — обратный квадрат расстояния с окном у конца дальности,
  `(1 - (d/r)^4)^2 / d^2`, как в URP; 0 — прежняя кривая `(1 - d/r)^2`. Новые сцены получают 1, сцены без этого параметра
  загружаются с 0 и выглядят как раньше. Запечённый свет после смены параметра нужно запечь заново. Край конуса Spot идёт
  от `Light.innerSpotAngle` (полный угол на полной силе, по умолчанию 70 % `spotAngle`) до `spotAngle`.
* **Зонды в реальном времени.** Вокруг камеры стоят три вложенные сетки по 32 × 16 × 32 зонда с шагом 1, 3 и 9 м.
  Фоновый поток трассирует их на CPU, кадр только читает результат, поэтому стоимость кадра не зависит от сцены. Свет
  неба не проходит через стены, а цветной свет отражается от поверхностей с цветом текстуры в точке попадания. Большую
  работу (первый свет в новой сцене, смена солнца) поток делает рывком на 2–3 ядрах с пониженным приоритетом, в покое он
  спит.
* **Что обновляет зонды.** Движущийся объект обновляет зонды вокруг себя сразу. Крупный объект, например открывшаяся
  дверь, ещё запускает проход по области вокруг себя: зонды, у которых свет изменился, передают обновление соседям, и
  свет доходит до дальней части комнаты. Мелкие предметы далёкие зонды не трогают. Лампа обновляет зонды в своём радиусе,
  смена солнца подмешивается ко всем зондам, на которые оно светит. Изменения, не влияющие на свет, работы не создают.
  Запечённые зонды сцены имеют приоритет.
* **Отражения.** Отражение неба гаснет там, куда небо не доходит: металл в комнате не отражает небо. Гладкие поверхности
  (шероховатость меньше 0,45, полностью от 0,2) отражают то, что видно на экране: половинное разрешение, 0,03–0,21 мс на
  1080p и RTX 4050. Что находится за экраном, в них не отражается. В OpenGL их нет. Override отражений в `Volume` включает
  их в полном качестве. Зонды отражений работают как раньше.

В лучи зондов не попадают скинированные меши и прозрачные поверхности, на них самих свет зондов ложится. Пакеты
`Scene.instances` попадают, но не больше 20 000 самых крупных экземпляров, а меши — до 4 млн треугольников; об остальном
пишет лог. У поверхностей с alpha-тестом лучи проходят через дырки, а стен для сетки они не образуют. В веб-плеере нет
потоков, поэтому там нет и зондов: окружающий свет идёт от неба без затенения.

**Запечённое освещение.** Lighting → Generate Lighting запекает:

* lightmap-ы статических объектов (флаг Contribute GI) — развёртка UV строится сама, плотность задают Lightmap texels
  per unit окна и `MeshRenderer.scaleInLightmap` (0 — без lightmap);
* зонды освещения в объёмах `ProbeVolume` — сетка зондов с шагом `spacing` в коробке `size`.

Запекание идёт в фоне по проходам, каждый проход сразу виден в окнах; его можно отменить и продолжить. Результат —
файл `<папка сцены>/<имя сцены>/LightingData.lighting`, сцена ссылается на него (Clear Baked Data — отвязать).

Lightmapper в том же окне выбирает, где трассировать лучи: GPU (по умолчанию) или CPU. Результат у них одинаковый с
точностью до шума. GPU работает на DX12 и Vulkan и не требует аппаратной трассировки и настройки Ray Tracing. Если
подходящего GPU нет или устройство потеряно во время запекания, оно продолжается на CPU, об этом предупреждает консоль.

Трассируются статические объекты с флагом Contribute GI. В зонды попадает:

* отражённый свет источников Mixed и Baked;
* светящиеся поверхности (emission и Unlit);
* окружающий свет с затенением;
* прямой свет источников Baked.

Объекты с lightmap берут окружающий свет из него. Остальные (динамические и без lightmap) внутри объёма берут его
из зондов (с плавным переходом на один шаг сетки за краем объёма), снаружи — из настроек сцены. Сетка выбирается для
каждого пикселя, а не для всего кадра, поэтому у каждой комнаты может быть свой объём. Внутрь большого объёма можно
поместить маленький с меньшим `spacing`: там, где они пересекаются, побеждает сетка с более плотными зондами. Кадр
использует до 8 сеток, ближайших к камере.

`normalBias` (от 0 до 1, доли шага сетки, по умолчанию 0.5) отодвигает точку выборки от поверхности вдоль нормали и не
требует повторного запекания: так через тонкую стену меньше протекает свет зондов с другой её стороны. Значение 0
даёт более точное положение света, но возвращает протечки.

Lightmap получают встроенный материал и пользовательские шейдеры с макросами lightmap (раздел «Шейдеры»); остальные
пользовательские шейдеры берут свет из зондов. Режим источника задаёт `Light.lightmapBakeType`:

* Realtime — только в реальном времени, в запекание не входит;
* Mixed — прямой свет в реальном времени, отражённый запекается;
* Baked — только запечённый, в реальном времени не светит.

Точечный и прожекторный источник с `range` меньше шага самой плотной сетки зондов (например, лампа подсветки таблички
«Выход» в нескольких сантиметрах от неё) не входит в отражённый свет: его пятно на стене меньше шага сетки, лучи
зондов попадают в него редко и превращают его в цветные пятна размером с шаг. Прямой свет Baked такой источник
по-прежнему запекает, Mixed светит в реальном времени; лог запекания пишет, сколько источников так пропущено.

Max bounced light в настройках запекания ограничивает отражённый свет, который луч зонда приносит с первой
поверхности (по самому яркому каналу, оттенок сохраняется): это убирает редкие яркие точки, но вместе с ними и часть
настоящего света, например от потолка прямо над лампой. 0 (по умолчанию) — без ограничения.

Без редактора то же запекание делает `zengine lighting bake <сцена> [--samples N]` (см. [CLI.md](CLI.md)).

**Глобальное освещение в реальном времени (SSRTGI).** Включается флагом `globalIllumination` у `PostProcess` или
`Volume` и не требует запекания: двигать можно и объекты, и источники. Из каждого пикселя по буферу глубины идут лучи,
и из них получаются:

* отражённый свет от того, во что лучи попали, включая светящиеся поверхности;
* окклюзия: затемняет только окружающий свет и отражения окружения, прямой свет не трогает;
* изогнутая нормаль (`giBentNormals`): окружающий свет берётся по направлению, которое осталось открытым. На объекты с
  lightmap она не действует.

Пока флаг включён, эффект заменяет обычный `ambientOcclusion`. Результат накапливается от кадра к кадру и сглаживается
вдоль поверхностей (`giDenoise`).

| `giPreset` | Разрешение | Лучей на пиксель | Шагов на луч |
|---|---|---|---|
| Low | 1/4 | 1 | 8 |
| Medium (по умолчанию) | 1/2 | 2 | 12 |
| High | 1/2 | 4 | 16 |
| Ultra | полное | 4 | 24 |
| Extreme | полное | 8 | 32 |
| Custom | `giResolution` | `giRays` | `giSteps` |

`giRadius` задаёт длину лучей в мировых единицах, `giThickness` — насколько глубоко за поверхностью луч ещё считается
попавшим в неё. `giBounceIntensity` и `giOcclusionIntensity` усиливают отражённый свет и окклюзию.

Ограничения:

* свет приходит только от того, что видно на экране: объект за кадром или за другим объектом не даёт отсвета;
* получают освещение поверхности встроенного материала и пользовательских шейдеров, которые считают свет через
  `ZEnginePBR` (условия — в разделе о пользовательских шейдерах); остальные пользовательские шейдеры его не получают, но
  загораживают лучи и отражают свет;
* прозрачные объекты, частицы и другие объекты, не пишущие глубину, в расчёте не участвуют и получают поправку
  поверхности за ними;
* в веб-сборках (WebGL 2) эффект выключен.

**Окклюзия.** Камеры с `useOcclusionCulling` (включено по умолчанию) не рисуют то, что закрыто другими объектами. Запекать
и размечать ничего не нужно, движущиеся объекты отсекаются так же, как статические. Всё решает GPU в каждом кадре:

1. Рисуется то, что было видно недавно.
2. Из получившейся глубины строится пирамида, вычислительный проход проверяет по ней рамки всех объектов.
3. То, что видно сейчас, но ещё не нарисовано, дорисовывается в этом же кадре, поэтому открывшийся объект не появляется с
   опозданием. Ошибка в истории стоит лишней работы, но не ошибки в картинке.

Отдельные объекты проверяются целиком, пакеты экземпляров — по одному экземпляру. Правила:

* не отсекаются объекты с шейдерами, у которых `ZTest` не `LEqual`, есть `Offset` или `Stencil`, а у непрозрачных ещё и
  `ZWrite Off`; такой непрозрачный объект и всё после него в непрозрачных очередях рисуются без отсечения, как и объекты с
  `GrabPass` и всё после них, чтобы не менялся порядок вывода;
* закрывает только записанная глубина: прозрачное ничего не закрывает, вырезанное по alpha закрывает только там, где оно
  нарисовано;
* нужна функция GPU `INDIRECT_FIRST_INSTANCE`, без неё и в веб-сборках (WebGL 2, нет вычислительных шейдеров) отсечения
  нет;
* камера окна Scene не отсекает;
* отсечение включается, когда после отсечения по пирамиде камеры в кадре остаётся от миллиона треугольников: оно стоит
  0,2–0,4 мс CPU на кадр в любой сцене, а скрытые треугольники экономят около 0,16 мс на миллион (RTX 4050), и более лёгкий
  кадр только проиграл бы.

Источники-области `Rectangle` (`areaSize` — ширина и высота) и `Disc` (радиус в `areaSize.x`) светят вдоль своей оси
вперёд и только в запечённом освещении, как во встроенном пайплайне Unity. Мягкие тени задаёт размер источника:
`shadowRadius` у точечного и прожектора, `shadowAngle` (угловой диаметр в градусах) у направленного. Тени в
реальном времени размываются тем сильнее, чем дальше они от того, кто их отбрасывает (PCSS); запечённые тени тоже
становятся мягкими. 0 оставляет тени резкими.

## Шейдеры

**Create → Shader → Unlit / Lit / Compute Shader** создаёт шаблон. Формат `.shader`:

```hlsl
Shader "Custom/Glow"
Properties {
    _Color ("Color", Color) = (1, 1, 1, 1)
    _MainTex ("Texture", 2D) = "white" {}
    _Power ("Power", Range(0, 4)) = 1
}
Cull Back        // Off | Front | Back;  ZWrite On|Off;  ZTest LEqual|Less|Greater|GEqual|Equal|NotEqual|Always|Never;
                 // Blend Off|Alpha|Additive|Premultiplied;  ColorMask 0|RGBA;  Offset factor, units;  Queue Geometry+1
                 // Stencil { Ref 1 ReadMask 255 WriteMask 255 Comp Equal Pass Replace Fail Keep ZFail Keep }
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ GLOW_ON
#include "ZEngine.hlsl"            // ZEngineObjectToClip, ZEngineLit, ZEnginePBR, ZEngineApplyFog, _Time, tint, ...
struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); o.uv = TRANSFORM_TEX(v.uv, _MainTex); return o; }
float4 frag(V2F i) : SV_Target {
    float4 c = _MainTex.Sample(sampler_MainTex, i.uv) * _Color;
#ifdef GLOW_ON
    c.rgb *= _Power;
#endif
    return float4(ToLinear(c.rgb), c.a);
}
ENDHLSL
```

Освещение в `ZEngine.hlsl`: `ZEnginePBR(albedo, metallic, roughness, ao, specularScale, N, wpos)` — физически основанная модель
(как у материала Standard, с тенями направленного, spot и point света, отражениями неба и туманом отдельно через
`ZEngineApplyFog`); `ZEngineLit(albedo, N, wpos, specular, shininess)` — прежняя сигнатура, `shininess` пересчитывается в
шероховатость; `ZEngineLights` остаётся моделью Блинна–Фонга (диффузная и зеркальная части раздельно) для старых шейдеров.

Шейдеры, которые считают свет через `ZEnginePBR` (или `ZEngineLit`, `ZEnginePBRAmbient`), получают отражения по экрану
и SSRTGI так же, как материал Standard. Для непрозрачного прохода (без смешивания, с записью глубины) движок сам собирает
вариант фрагментного шейдера, который пишет в g-buffer нормаль, гладкость и непрямой свет поверхности. Условия:

* функция фрагмента возвращает `float4` с семантикой `SV_Target` и не имеет `out`-параметров;
* `ZEnginePBR` вызывается на пиксель один раз: смесь двух вызовов в g-buffer не попадает;
* цвет на выходе — результат `ZEnginePBR`, к которому можно прибавить свечение и применить `ZEngineApplyFog`, но не
  умножать его: эффект вычитает из цвета тот непрямой свет, который посчитал `ZEnginePBR`.

**Lightmap.** Статический объект с запечённым lightmap рисуется вариантом `ZENGINE_LIGHTMAP` тех проходов, в чьём
коде есть `ZENGINE_TRANSFER_LIGHTMAP`: тогда `ZEngineAmbientAt` (а с ним `ZEnginePBR`) берёт окружающий свет из
lightmap, а не из зондов. Нужны четыре строки: вход с UV lightmap (`ZEngineAttributes` уже содержит его, в своей
структуре вершины добавьте `ZENGINE_LIGHTMAP_INPUT`), поле в `V2F` со свободным номером `TEXCOORDn`, перенос UV в
вершинной функции и настройка в начале фрагментной:

```hlsl
struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; ZENGINE_LIGHTMAP_COORDS(2) };
V2F vert(ZEngineAttributes v) {
    V2F o;
    o.wpos = ZEngineObjectToWorld(v.positionOS);
    o.pos = ZEngineWorldToClip(o.wpos);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    ZENGINE_TRANSFER_LIGHTMAP(v, o);
    return o;
}
float4 frag(V2F i) : SV_Target {
    ZENGINE_SETUP_LIGHTMAP(i);
    return float4(ZEnginePBR(albedo, metallic, roughness, ao, 0.25, normalize(i.nrm), i.wpos), 1);
}
```

`ZENGINE_TRANSFER_LIGHTMAP` должен стоять в самом файле шейдера (в программе прохода или в `HLSLINCLUDE`), а не во
включаемом `.hlsl`: по нему движок решает, собирать ли вариант с lightmap. Без lightmap (динамический объект, другой
режим отображения) и в других вариантах макросы пустые. Проходы без этих строк берут свет из зондов, хотя lightmap
объекту запекается. Шаблон Lit Shader и графы Shader Graph с целью Lit уже содержат эти строки.

**Проходы.** Форма ShaderLab задаёт несколько проходов, у каждого свои состояния и программа; состояния вне
проходов действуют на все, код из `HLSLINCLUDE` ставится перед программой каждого прохода:

```hlsl
Shader "Custom/Outlined" {
    Properties { _Width ("Width", Float) = 0.05 }
    SubShader {
        Tags { "Queue" = "Geometry" }
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        struct V2F { float4 pos : SV_POSITION; };
        ENDHLSL
        Pass {
            Name "Outline"
            Cull Front
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS + v.normalOS * _Width); return o; }
            float4 frag(V2F i) : SV_Target { return float4(0, 0, 0, 1); }
            ENDHLSL
        }
        Pass { /* сам объект */ }
        Pass {
            Tags { "LightMode" = "ShadowCaster" }
            HLSLPROGRAM /* те же смещения вершин, clip() для вырезов */ ENDHLSL
        }
    }
}
```

Проходы без `LightMode` (и с `Always`, `ForwardBase`, `UniversalForward`, `SRPDefaultUnlit`) рисуются по порядку.
Проход `ShadowCaster` рисует объект в карты теней: вершинный шейдер получает матрицу источника через
`ZEngineWorldToClip`, `_Time` и свойства материала, `clip()` вырезает тень. Как в Unity, шейдер без такого прохода
теней не отбрасывает, если не указан `Fallback "Standard"` (или любой другой): тогда тень рисует встроенный проход
по исходной форме меша. Шаблон Lit Shader содержит `Fallback`, графы Shader Graph — свой проход ShadowCaster. Проходы с другими `LightMode` не рисуются; из нескольких `SubShader`
берётся первый. Одиночный `#pragma shader_feature KEYWORD` означает «выключено или KEYWORD», как в Unity.

Объекты рисуются по очередям (`Queue`): сначала меньшие, внутри очереди непрозрачные — группами по шейдеру и
материалу от ближних к дальним, прозрачные — от дальних к ближним. Блок `Stencil` (в проходе или для всех проходов)
задаёт тест и запись трафарета; любое значение можно взять из свойства материала: `Ref [_StencilRef]`,
`Comp [_StencilComp]` (числа `CompareFunction` / `StencilOp`, как в Unity). Так делаются маски, порталы и
«окна» — маска с `ColorMask 0` и `Pass Replace` в ранней очереди, объекты за ней с `Comp Equal`.

**Инстансинг.** Шейдер с `#pragma multi_compile_instancing` рисует объекты с одним мешем и материалом одним вызовом, и
в основном проходе, и в картах теней. В шейдере нужны две строки: вход экземпляра и настройка в начале вершинной функции
(`ZEngineAttributes` уже содержит вход, в своей структуре вершины добавьте `ZENGINE_INSTANCE_INPUT`):

```hlsl
#pragma multi_compile_instancing
#include "ZEngine.hlsl"
V2F vert(ZEngineAttributes v) {
    ZENGINE_SETUP_INSTANCE(v);
    V2F o;
    o.pos = ZEngineObjectToClip(v.positionOS);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    return o;
}
```

После `ZENGINE_SETUP_INSTANCE` матрицы `world` и `worldInvT` и функции `ZEngineObjectTo...` дают данные экземпляра.
В пиксельном шейдере этих матриц нет: нужные значения передавайте из вершинного. Графы Shader Graph объявляют инстансинг
сами, если их пиксельная часть не читает матрицу объекта. Объекты со своим `MaterialPropertyBlock`, разными ключевыми
словами рендерера или цветом `Renderer.color` и скиннинговые рисуются отдельно. Прозрачные объекты тоже рисуются по одному:
их порядок важнее.

**Материал с другим шейдером.** Ссылка `<материал>?shader=<шейдер>` (шейдер — путь `Assets/...` или GUID) даёт тот же
материал, нарисованный своим шейдером: `r.material = original + "?shader=Assets/Shaders/Toon.shader";`, а
`r.material = original;` возвращает прежний. Настройки материала становятся свойствами шейдера: `_MainTex`, `_BumpMap`,
`_MetallicGlossMap`, `_OcclusionMap`, `_EmissionMap`, `_DetailAlbedoMap`, `_DetailNormalMap` (только заданные карты),
`_Color`, `_EmissionColor`, `_Cutoff` (0, если материал не Cutout), `_BumpScale`, `_Metallic`, `_Roughness`, `_Specular`,
`_OcclusionStrength`, `_DetailNormalMapScale`, `_Uv1Maps` (биты карт на втором UV: 1 цвет, 2 нормаль, 4 металл и
шероховатость, 8 затенение, 16 свечение, 32 детали), `_MainTex_ST`, `_DetailAlbedoMap_ST`; собственные свойства
материала остаются поверх. Смешивание, отсечение граней и очередь задаёт шейдер. Все `.shader` проекта попадают в
сборку.

**Скиннинг.** `SkinnedMeshRenderer` рисуется своим шейдером, если каждый forward-проход скиннит вершины сам; иначе его
рисует встроенный материал. Как у инстансинга, нужны две строки: вход (`ZEngineAttributes` уже содержит его, в своей
структуре вершины добавьте `ZENGINE_SKIN_INPUT`) и настройка в начале вершинной функции. Они должны стоять в самом файле
шейдера (в программе прохода или в `HLSLINCLUDE`), а не во включаемом `.hlsl`:

```hlsl
V2F vert(ZEngineAttributes v) {
    ZENGINE_SETUP_SKIN(v);
    V2F o;
    o.pos = ZEngineObjectToClip(v.positionOS);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    o.uv1 = ZENGINE_SKIN_UV1(v);   // второй UV меша; без него и у прочих рендереров — v.uv
    return o;
}
```

В `positionOS` и `normalOS` ключи формы и деформер вершин уже применены. После `ZENGINE_SETUP_SKIN` матрицы `world` и
`worldInvT` — смесь костей этой вершины, поэтому смещения в пространстве объекта (например обводка вывернутой оболочкой)
скиннятся вместе с мешем; в пиксельном шейдере этих матриц нет. Позицию экрана считайте `ZEngineObjectToClip`: проход
векторов движения (TAA, motion blur) сравнивает глубину с встроенным скиннингом. Тени скиннингового меша рисует
встроенный проход по его материалу — для этого нужен `Fallback` (свой проход `ShadowCaster` на нём не используется).

`UsePass "Custom/Other/OUTLINE"` внутри `SubShader` берёт проход с именем `OUTLINE` (регистр не важен) у шейдера
`Custom/Other` — с его состояниями и блоками HLSLINCLUDE; программа прохода видит свойства текущего шейдера.
Правка исходного шейдера пересобирает и тот, что взял его проход.

`GrabPass { }` перед проходом копирует то, что уже нарисовано, в текстуру `_GrabTexture` (для каждого объекта
заново); `GrabPass { "_Background" }` — в текстуру с этим именем один раз за кадр, для первого объекта. Проходы
после него читают её как обычную текстуру: `_GrabTexture.Sample(sampler_GrabTexture, i.grab.xy / i.grab.w)`, где
`i.grab = ComputeGrabScreenPos(o.pos)` (так делаются стекло, искажение, инверсия фона).

Виртуальные текстуры: свойство `[VirtualTexture] _Terrain ("Terrain", 2D) = "white" {}` читается в пиксельном
шейдере как `ZE_SAMPLE_VT(_Terrain, uv)`. Текстура режется на плитки 128 × 128 по уровням мипов, и на GPU есть только
плитки, которые видны: шейдер отмечает нужные страницы, движок подгружает их в общий кэш (256 плиток) за несколько
кадров, а пока плитки нет — берёт более грубый уровень. Так можно рисовать текстуры больше бюджета видеопамяти
(до 16384 пикселей). На OpenGL свойство работает как обычная текстура.

Материал с таким шейдером показывает его свойства и ключевые слова в Inspector. Из скриптов:
`meshRenderer.SetPropertyBlock(block)` (значения для одного объекта), `meshRenderer.EnableKeyword`,
`Shader.EnableKeyword("GLOW_ON")`, `Shader.SetGlobalFloat("_Wind", 1)`.

Вычислительные шейдеры (`.compute`, `#pragma kernel CSMain`):

```csharp
var cs = ComputeShader.Find("Assets/Shaders/Particles.compute");
int k = cs.FindKernel("CSMain");
var buffer = new ComputeBuffer(1024, sizeof(float) * 4);
cs.SetBuffer(k, "Result", buffer);
cs.SetFloat("time", Time.time);
cs.Dispatch(k, 1024 / 64, 1, 1);
buffer.GetData(results);
```

`GetData` ждёт GPU. В браузере ждать нельзя, и там он бросает `InvalidOperationException`; буфер читают
`AsyncGPUReadback` из `ZEngine.Rendering` — он не останавливает кадр ни на какой платформе. Копия уходит на GPU сразу,
байты приходят через кадр или позже, обратный вызов — перед `Update`:

```csharp
AsyncGPUReadback.Request(buffer, r =>
{
    if (!r.hasError) Use(r.GetData<float4>());  // NativeArray на этот кадр (Allocator.Temp)
});
var req = AsyncGPUReadback.Request(buffer, 64, 0);  // 64 байта с начала буфера
if (req.done) ...                                   // или req.WaitForCompletion() — в браузере только когда done
```

Ядра пишутся только на HLSL. WGSL-ядра (`#pragma language wgsl`) с 2026-11-07 не поддерживаются: такой файл
даёт ошибку шейдера с просьбой переписать ядро на HLSL.

**Трассировка лучей** (inline, лучевые запросы в вычислительных ядрах): включается в Project Settings → Ray Tracing и
действует после перезапуска редактора; нужна видеокарта с аппаратной трассировкой на DX12 или Vulkan
(`SystemInfo.supportsInlineRayTracing`). На DX12 для неё нужна библиотека DXC, которая входит в Windows-сборки
(см. «Сборка игры»). Сцена для лучей — `RayTracingAccelerationStructure` из
`ZEngine.Rendering`: в режиме Automatic в неё попадают все включённые MeshRenderer, SkinnedMeshRenderer и Terrain на слоях маски (заново при каждом
`Build()`), в Manual — добавленные `AddInstance(renderer, mask, id)` (положение запоминается при добавлении и
`UpdateInstanceTransform`). Ядро — на HLSL, как в Unity (`RaytracingAccelerationStructure`, `RayQuery<>`,
`TraceRayInline`, `Proceed`, `CommittedRayT`, `CommittedInstanceID`...):

```hlsl
#pragma kernel Trace
RaytracingAccelerationStructure scene;
RWStructuredBuffer<float> hits;

[numthreads(64, 1, 1)]
void Trace(uint3 id : SV_DispatchThreadID) {
    RayDesc ray;
    ray.Origin = float3(id.x * 0.1, 1.0, -10.0);
    ray.Direction = float3(0, 0, 1);
    ray.TMin = 0.0;
    ray.TMax = 100.0;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(scene, RAY_FLAG_NONE, 0xFF, ray);
    q.Proceed();
    hits[id.x] = q.CommittedStatus() == COMMITTED_TRIANGLE_HIT ? q.CommittedRayT() : -1.0;
}
```

```csharp
using ZEngine.Rendering;

var rtas = new RayTracingAccelerationStructure(new RayTracingAccelerationStructure.Settings(
    RayTracingAccelerationStructure.ManagementMode.Automatic, RayTracingAccelerationStructure.RayTracingModeMask.Everything, -1));
rtas.Build();                    // после изменений сцены — снова
cs.SetRayTracingAccelerationStructure(k, "scene", rtas);
cs.Dispatch(k, 1024 / 64, 1, 1);
```

В попадании есть расстояние `t`, `instance_custom_data` (параметр `id` у `AddInstance`, по умолчанию — номер
экземпляра), `instance_index`, `primitive_index`, `barycentrics`, `front_face` и матрицы экземпляра. Скиннинговые меши
попадают в структуру в текущей позе (Automatic — при каждом `Build()`, Manual — при `UpdateInstanceTransform`),
террейны — своей сеткой высот. HLSL-ядра с лучевыми запросами уходят на устройство как их собрал DXC (SPIR-V на
Vulkan, DXIL на DX12); ресурсы — буферы и структура ускорения в пространстве регистров 0.

**Шейдеры трассировки** `.raytrace` (Create → Shader → Ray Tracing Shader, `ZEngine.Rendering.RayTracingShader`):
функции `[shader("raygeneration")]`, `[shader("miss")]` и `[shader("closesthit")]` в одном файле; `TraceRay` вызывает
closest hit (индекс группы попаданий — номер closest hit в файле) или miss (по индексу), работают `DispatchRaysIndex`,
`WorldRayOrigin`, `RayTCurrent`, `InstanceID`, `PrimitiveIndex`, `ObjectToWorld3x4` и др. Из C#:
`rts.SetAccelerationStructure("_Scene", rtas)`, `SetBuffer`, `SetFloat`..., `Dispatch("RayGen", width, height, 1)`.
Лучи пускаются только из raygeneration (глубина рекурсии 1), геометрия непрозрачная (без any hit и intersection).
Вычислительные шейдеры
и трассировка работают в коде кадра (Awake, Start, Update, `[ExecuteAlways]`) и в редакторном коде (EditorWindow,
MenuItem, инспекторы, оверлеи), но не в колбэках отрисовки.

### Shader Graph

**Create → Shader → Lit Shader Graph** (или Unlit, Sub Graph) открывает редактор графа: правый клик — добавить узел
(с поиском), перетаскивание выхода на вход — соединение, рамка по пустому месту или Ctrl/Shift+щелчок — выделение
нескольких узлов (перетаскиваются вместе), Del — удалить выделенное, Ctrl+G — сгруппировать (рамка с заголовком
двигает свои узлы; заголовок и «Ungroup» — в инспекторе), колесо — масштаб, средняя/правая кнопка — панорама, F / A —
показать выделенное / весь граф, мини-карта в углу холста (щелчок переносит вид), Ctrl+Z/Ctrl+Y — отмена/повтор,
Ctrl+S — сохранить. Слева — свойства (их можно перетащить на холст) и ключевые слова,
справа — настройки выбранного узла и превью. **Custom Function** принимает HLSL (`Out = In * 2;`) или функцию из
файла; **Sub Graph** вызывает `.shadersubgraph`. Материалы выбирают граф в списке шейдеров, как обычный `.shader`.

## Timeline и Playables

**Window → Timeline**: выделите объект, нажмите «Create Director and Timeline». «+ Track» добавляет дорожки
(Animation, Audio, Activation, Control, Signal и ваши), привязка — список справа от имени или перетаскивание объекта
из Hierarchy. Правый клик по дорожке — добавить клип (или перетащите .anim / звук из Project); клипы двигаются и
обрезаются мышью, ease и скорость — в инспекторе снизу. Линейка — прокрутка с предпросмотром (сцена восстанавливается,
когда предпросмотр выключен).

```csharp
using ZEngine.Timeline;

var director = GetComponent<PlayableDirector>();
director.stopped += d => Debug.Log("cutscene finished");
director.Play();

// Своя дорожка: клип с полями, поведение получает привязанный объект.
public class FlashClip : PlayableAsset {
    public Color color = Color.white;
    public override Playable CreatePlayable(PlayableGraph g, GameObject owner) {
        var p = ScriptPlayable<FlashBehaviour>.Create(g);
        p.GetBehaviour().color = color;
        return p;
    }
}
[TrackClipType(typeof(FlashClip))] [TrackBindingType(typeof(Light))]
public class FlashTrack : TrackAsset { }
```

Без Timeline: `PlayableGraph` (`AnimationClipPlayable`, `AnimationMixerPlayable`, `AnimationLayerMixerPlayable`,
`ScriptPlayable<T>`, `AnimationPlayableOutput`) — см. `ZEngine.Playables` / `ZEngine.Animations`.

## Навигация (`ZEngine.AI`)

Добавьте **NavMeshSurface** (на пол или пустой объект) и нажмите **Bake** в Inspector или в **Window → Navigation**:
данные сохраняются в `Assets/Scenes/<сцена>/NavMesh-<объект>.navmesh`. Геометрия: рендер-меши или коллайдеры всей
сцены, объёма или иерархии объекта; NavMeshModifier меняет область объекта или исключает его, NavMeshModifierVolume
красит объём (Not Walkable вырезает). Области и их стоимости — вкладка Areas.

```csharp
using ZEngine.AI;

public class Chaser : MonoBehaviour
{
    public Transform target;
    NavMeshAgent agent;
    void Start() { agent = GetComponent<NavMeshAgent>(); }
    void Update()
    {
        agent.SetDestination(target.position);
        if (!agent.hasPath || agent.remainingDistance < 1f) agent.isStopped = true;
    }
}
```

`NavMesh.CalculatePath(from, to, NavMesh.AllAreas, path)`, `NavMesh.SamplePosition`, `NavMesh.Raycast`,
`NavMesh.SetAreaCost`. **NavMeshObstacle** с `carving` вырезает проход во время игры (агенты перестраивают пути),
**OffMeshLink** соединяет точки (прыжки, лестницы), `NavMeshSurface.BuildNavMesh()` перестраивает сетку во время игры.

## HTTP-запросы

```csharp
using ZEngine.Networking;

IEnumerator Load()
{
    var req = WebRequest.Get("https://example.com/data.json");
    req.timeout = 10;
    yield return req.SendWebRequest();          // или: await req.SendWebRequest();
    if (req.result == WebRequestResult.Success) Debug.Log(req.downloadHandler.text);
    else Debug.LogError(req.responseCode + " " + req.error);

    var tex = WebRequestTexture.GetTexture("https://example.com/icon.png");
    yield return tex.SendWebRequest();
    Texture2D icon = DownloadHandlerTexture.GetContent(tex);
}
```

`WebRequest.Post(url, json, "application/json")`, `WebRequest.Post(url, new WWWForm())`, `Put`, `Delete`, `Head`,
`SetRequestHeader`, `GetResponseHeader`, `downloadProgress`, `Abort()`. Поддерживаются http, https и file://.

## Касания и перо

`Input.touchCount`, `Input.GetTouch(i)` / `Input.touches` — пальцы на сенсорном экране (`fingerId`, `position` и
`deltaPosition` в пикселях от левого нижнего угла, `phase`: Began/Moved/Stationary/Ended/Canceled, `pressure`,
`radius`, `tapCount`). `Pen.current` (null, если перо не рядом с экраном): `tip`, `pressure`, `tilt`, `twist`,
`eraser`, `barrelButton`, `tipPressedThisFrame`. Касания и перо также приходят как мышь. В Input System: пути
`<Touchscreen>/primaryTouch/position`, `<Touchscreen>/press`, `<Pen>/tip`, `<Pen>/pressure` и др.

## Ввод: действия и карты (`ZEngine.InputSystem`)

Ассет `.inputactions` (Project → Create → Input Actions) редактируется в Inspector: карты, действия, привязки, композиты,
схемы управления. Классический `Input` продолжает работать.

```csharp
using ZEngine;
using ZEngine.InputSystem;

public class Hero : MonoBehaviour
{
    InputActionAsset input;
    InputAction move, jump;

    void Awake()
    {
        input = InputActionAsset.Load("Assets/Input/Player.inputactions");
        move = input.FindAction("Player/Move");          // "Карта/Действие" или просто имя
        jump = input["Jump"];
        jump.performed += ctx => Debug.Log("jump");
        input.Enable();
    }

    void Update()
    {
        float2 m = move.ReadValue<float2>();
        if (jump.WasPressedThisFrame()) { /* ... */ }
    }

    // Перепривязка в игре; переопределения сохраняются в JSON.
    void Rebind() => jump.PerformInteractiveRebinding(0)
        .OnComplete(_ => PlayerPrefs.SetString("binds", input.SaveBindingOverridesAsJson())).Start();
}
```

* Пути контролов: `<Keyboard>/space`, `<Mouse>/leftButton`, `<Mouse>/delta`, `<Gamepad>/leftStick`, `<Gamepad>/buttonSouth` …
* Композиты: `2DVector` (up/down/left/right), `1DAxis` (negative/positive), `ButtonWithOneModifier`.
* Процессоры: `invert`, `scale(factor=2)`, `normalize`, `clamp(min,max)`, `axisDeadzone`, `stickDeadzone`;
  взаимодействия: `hold(duration=0.5)`, `press`, `tap`.
* `input.bindingMask = "Gamepad"` оставляет привязки одной схемы управления.

## Сборка игры

*File → Build Settings* (Ctrl+Shift+B): сцены сборки (порядок = индекс для `SceneManager.LoadScene(int)`), Development
Build (символ `DEVELOPMENT_BUILD`), папка вывода. Повторная сборка копирует только изменённые файлы. Отчёт показывает
размер по категориям и файлам и время этапов; *Build And Run* (Ctrl+B) запускает плеер.

Шейдеры компилируются при сборке (`Library/ShaderCache` в папке игры): встроенные программы, ядра `.compute` и варианты
шейдеров, которые используют материалы проекта, — по всем ключевым словам `multi_compile` и только тем ключевым словам
`shader_feature`, которые включены хотя бы в одном материале; шейдеры без материалов — как для материала без
ключевых слов (для `Shader.Find`). Остальные варианты отсекаются (в отчёте — число скомпилированных и отсечённых).
Если игра включит отсечённое слово сама (`Shader.EnableKeyword`), она рисует ближайшим скомпилированным вариантом
(больше общих ключевых слов, меньше лишних) и пишет предупреждение в журнал. Компилятор шейдеров `dxc` кладётся
только в Development-сборки; `ZENGINE_DXC=off` выключает его и в редакторе или плеере из рабочей копии, чтобы
проверить игру так, как её запустит игрок.

В обычные Windows-сборки DXC не входит: свой бэкенд Direct3D 12 берёт готовый DXIL из сборки. Без DXIL и без DXC, а
также на видеокарте без Shader Model 6 игра не запускается и пишет в журнал, чего не хватает.

```csharp
using ZEngine.Build;

class StampVersion : IPreprocessBuildWithReport, IPostprocessBuildWithReport
{
    public int callbackOrder => 0;
    public void OnPreprocessBuild(BuildReport report)
    {
        if (report.summary.scenes.Length == 0) throw new BuildFailedException("no scenes");   // остановить сборку
    }
    public void OnPostprocessBuild(BuildReport report) => report.messages.Add($"{report.summary.totalSize} bytes");
}
```

## Расширение редактора (`ZEngineEditor`)

Код, использующий `ZEngineEditor`, кладите в папку `Editor` (любого уровня; сборка `Assembly-CSharp-Editor`) или в сборку
`.asmdef` с `"includePlatforms": ["Editor"]` — в игру он не попадёт.

### Меню и команды

```csharp
using ZEngine;
using ZEngineEditor;

static class Tools
{
    // % Ctrl, # Shift, & Alt, _ без модификатора: "%#t" = Ctrl+Shift+T. Приоритет: разница > 10 рисует разделитель.
    [MenuItem("Tools/Create Pillar %#t", false, 10)]
    static void Pillar()
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cylinder);
        Undo.RegisterCreatedObjectUndo(go, "Create Pillar");
        Selection.activeGameObject = go;
    }

    [MenuItem("Tools/Clear Selection", true)] static bool CanClear() => Selection.activeGameObject != null;   // проверка
    [MenuItem("Tools/Clear Selection")] static void Clear() => Selection.activeGameObject = null;

    [MenuItem("CONTEXT/Light/Make Warm")]                       // меню «...» компонента
    static void Warm(MenuCommand cmd) => Debug.Log(cmd.context);

    public static void Ci() { /* ... */ EditorApplication.Exit(0); }   // zengine-editor --project P --execute-method Tools.Ci
}
```

Пункты `File/`, `Edit/`, `Assets/`, `GameObject/`, `Window/` добавляются в существующие меню (`Assets/` и `GameObject/`
также в контекстные меню Project и Hierarchy), прочие корни — новые меню.

### Команды для CLI и ИИ-агентов

Статический метод с `[CliCommand]` вызывается из командной строки: `zengine cmd run level.spawn --arg count=3`
(в открытом редакторе, а без него — в скрытом). Аргументы приходят из JSON, возвращаемое значение уходит в JSON;
`zengine cmd list` перечисляет команды с типами аргументов ([CLI.md](CLI.md#c-код-проекта)).

```csharp
[CliCommand("level.spawn", "Creates N cubes and returns their names")]
static List<string> Spawn([CliArg("How many")] int count, float3 start = default, bool selectThem = false) { ... }
```

Разовый код без команды — `zengine scripts eval "Object.FindObjectsByType<Light>(FindObjectsSortMode.None).Length"`.

### Окна

```csharp
public class StatsWindow : EditorWindow
{
    public float scale = 1;                       // сериализуемые поля переживают перезагрузку кода и перезапуск
    [MenuItem("Window/Stats")] static void Open() => GetWindow<StatsWindow>("Stats");

    void OnGUI()
    {
        EditorGUILayout.LabelField("Objects", GameObject.FindObjectsByType<Transform>().Length.ToString());
        scale = EditorGUILayout.Slider("Scale", scale, 0.1f, 4);
        using (new EditorGUILayout.HorizontalScope())
            if (GUILayout.Button("Ping")) Debug.Log("ping");
    }
}
```

Сообщения окна: `OnEnable`, `OnDisable`, `OnGUI`, `Update`, `OnFocus`, `OnLostFocus`, `OnSelectionChange`,
`OnHierarchyChange`, `OnProjectChange`, `OnInspectorUpdate`, `OnDestroy`. Элементы `GUILayout`/`EditorGUILayout`:
метки, кнопки, поля чисел/текста/векторов/цвета, слайдеры, переключатели, выпадающие списки и перечисления, `ObjectField`
(объекты сцены, можно перетащить строку Hierarchy), foldout, HelpBox, прокрутка, горизонтальные/вертикальные группы,
`EditorGUI.indentLevel`, `BeginChangeCheck`/`EndChangeCheck`, `DisabledScope`.

Окно можно построить и на UI Toolkit, как в Unity: `CreateGUI()` вызывается один раз перед первым `OnGUI`, элементы
добавляются в `rootVisualElement` (API `ZEngine.UIElements`, см. раздел UI Toolkit). Если у окна есть и `OnGUI`, его
содержимое выводится над элементами `CreateGUI`.

Вызовы `GUILayout`/`EditorGUILayout` в `OnGUI`, `OnInspectorGUI`, `Handles.BeginGUI`, оверлеях и страницах настроек
редактор показывает элементами UI Toolkit (поля, кнопки, списки, фолдауты, прокрутка): каждый кадр элементы
сопоставляются с вызовами по порядку, а изменения пользователя возвращаются скрипту как результат соответствующего
вызова — код в стиле IMGUI менять не нужно.

```csharp
using ZEngine.UIElements;

public class ToolkitWindow : EditorWindow
{
    int clicks;
    [MenuItem("Tools/Toolkit Window")] static void Open() => GetWindow<ToolkitWindow>("Toolkit");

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

### Инспекторы, `SerializedObject`, рисовальщики

```csharp
[CustomEditor(typeof(Turret)), CanEditMultipleObjects]
public class TurretEditor : Editor
{
    SerializedProperty range;
    void OnEnable() => range = serializedObject.FindProperty("range");

    public override void OnInspectorGUI()
    {
        serializedObject.Update();
        DrawDefaultInspector();
        if (GUILayout.Button("Long range")) range.floatValue = 60;
        serializedObject.ApplyModifiedProperties();             // undo, все выделенные объекты, префабы
    }

    void OnSceneGUI()                                           // Handles в окне Scene для выделенного объекта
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
        using (new EditorGUI.DisabledScope(true)) EditorGUI.TextField(position, label.text, property.stringValue);
    }
}
```

`SerializedProperty`: `propertyPath` (`items.Array.data[2].name`), `Next`/`NextVisible`, `FindPropertyRelative`,
значения `intValue`, `floatValue`, `boolValue`, `stringValue`, `vector2/3/4Value`, `colorValue`, `enumValueIndex`,
`objectReferenceValue`, массивы `arraySize`, `GetArrayElementAtIndex`, `InsertArrayElementAtIndex`,
`DeleteArrayElementAtIndex`, `MoveArrayElement`. Редакторы получают `target` — работающий экземпляр в Play‑режиме и
экземпляр с сохранёнными значениями в режиме редактирования; изменения полей возвращаются в сцену.

В режиме редактирования `GetComponent<MyScript>()` и `AddComponent<MyScript>()` тоже возвращают такой экземпляр
(сообщения `Awake`/`Update` ему не посылаются); изменения его полей записываются в компонент с поддержкой undo.

### Гизмо и Handles

```csharp
public class Beacon : MonoBehaviour
{
    public float radius = 2;
    void OnDrawGizmos() { Gizmos.color = Color.red; Gizmos.DrawWireSphere(transform.position, radius); }
    void OnDrawGizmosSelected() { Gizmos.matrix = float4x4.TRS(transform.position, transform.rotation, new float3(1f)); Gizmos.DrawFrustum(float3.zero, 60, 5, 0.3f, 1.7f); }
}

static class BeaconGizmos
{
    [DrawGizmo(GizmoType.Selected | GizmoType.NonSelected)]
    static void Draw(Beacon b, GizmoType type) => Gizmos.DrawRay(b.transform.position, math.up());
}
```

`Gizmos`: `DrawLine`, `DrawRay`, `DrawWireCube`/`DrawCube`, `DrawWireSphere`/`DrawSphere`, `DrawWireDisc`, `DrawFrustum`,
`DrawLineList`, `DrawLineStrip`, `DrawIcon`; `color`, `matrix`. Видимость гизмо по категориям и классам — меню ▾ рядом с
переключателем Gizmos в окне Scene.

`Handles`: `DrawLine`, `DrawLines`, `DrawPolyLine`/`DrawAAPolyLine`, `DrawDottedLine`, `DrawWireDisc`, `DrawSolidDisc`,
`DrawWireArc`, `DrawSolidArc`, `DrawWireCube`, `Label`; манипуляторы `PositionHandle`, `RotationHandle`, `RadiusHandle`,
`Slider`, `FreeMoveHandle`, `Button` (капы `DotHandleCap`, `SphereHandleCap`, `CubeHandleCap`, `CircleHandleCap`,
`RectangleHandleCap`, `ArrowHandleCap`); `color`, `matrix`, `DrawingScope`; `HandleUtility.GetHandleSize`,
`WorldToGUIPoint`; `Handles.BeginGUI()/EndGUI()` — панель с `GUILayout` поверх сцены; `Event.current` — событие мыши.

### Инструменты сцены

```csharp
using ZEngineEditor.EditorTools;

[EditorTool("Spin", typeof(Turret))]          // кнопка в панели, когда у выделения есть Turret (без типа — всегда)
class SpinTool : EditorTool
{
    public override void OnToolGUI(EditorWindow window)
    {
        foreach (var t in targets)
        {
            var tr = ((Component)t).transform;
            quaternion r = Handles.RotationHandle(tr.rotation, tr.position);
            if (r != tr.rotation) { Undo.RecordObject(tr, "Spin"); tr.rotation = r; }
        }
    }
}
// ToolManager.SetActiveTool<SpinTool>(); ToolManager.activeToolType; ToolManager.activeToolChanged
```

### Импорт ассетов

`ScriptedImporter` превращает файл своего формата в меши, текстуры, материалы и текст; объекты доступны как
`<guid>#<идентификатор>` (выбор в полях Mesh/Material/Texture, «Instantiate» ставит главный меш на сцену).

```csharp
using ZEngineEditor.AssetImporters;

[ScriptedImporter(1, "cubedesc")]               // версия: при изменении всё переимпортируется
public class CubeDescImporter : ScriptedImporter
{
    public override void OnImportAsset(AssetImportContext ctx)
    {
        float size = float.Parse(File.ReadAllText(ctx.fullPath));
        var mesh = new Mesh { vertices = ..., triangles = ..., uv = ... };
        mesh.RecalculateNormals();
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
        if (assetPath.Contains("_nrm")) ((TextureImporter)assetImporter).textureType = TextureImporterType.NormalMap;
    }
    static void OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved, string[] movedFrom) { }
}
```

Настройки импорта из кода: `AssetImporter.GetAtPath(path)` → `TextureImporter`, `ModelImporter` (`globalScale`,
`importNormals`, `addCollider`, `animationType`, `materialImportMode` …), `AudioImporter`; затем `SaveAndReimport()`.

### Фоновые задачи

```csharp
int id = Progress.Start("Importing data");
Progress.RegisterCancelCallback(id, () => { cancel = true; return true; });
Task.Run(async () => { for (int i = 0; i <= 100 && !cancel; i++) { Progress.Report(id, i, 100); await Task.Delay(40); } Progress.Finish(id); });
```

Задачи видны в строке состояния и в *Window → Background Tasks* (с отменой). Компиляция скриптов в режиме
редактирования тоже идёт в фоне.

### Прочее

* `Selection.activeGameObject`, `gameObjects`, `objects`, `activeAssetPath`, событие `selectionChanged`.
* `Undo.RecordObject`, `RegisterCreatedObjectUndo`, `DestroyObjectImmediate`, `PerformUndo/Redo` (снимки сцены).
* `EditorApplication.update`, `delayCall`, `hierarchyChanged`, `projectChanged`, `playModeStateChanged`, `isPlaying`
  (запись входит/выходит из Play), `isPaused`, `ExecuteMenuItem`, `Exit`.
* `EditorUtility.DisplayDialog` / `DisplayDialogComplex` (в пакетном режиме — ответ «OK»), `DisplayProgressBar`,
  `ClearProgressBar`, `SetDirty`, `RevealInFinder`, `OpenFolderPanel`.
* `AssetDatabase.Refresh`, `FindAssets("t:Scene name")` (GUID), `GUIDToAssetPath`, `AssetPathToGUID`, `CreateFolder`,
  `IsValidFolder`, `GetAllAssetPaths`.

## Справочник API (namespace `ZEngine`)

| Тип | Основное |
|---|---|
| `GameObject` | `name, tag, layer, activeSelf, activeInHierarchy, transform, SetActive, AddComponent<T>, GetComponent<T>, GetComponents/InChildren/InParent (includeInactive, в т. ч. по `Type`), SendMessage/BroadcastMessage/SendMessageUpwards, Find, FindWithTag, FindGameObjectsWithTag, CreatePrimitive` |
| `Object` | `Destroy(obj[, delay]), Instantiate(go или компонент[, parent] / (…, pos, rot[, parent])), FindFirstObjectByType<T>, FindAnyObjectByType<T>, FindObjectsByType<T>(FindObjectsInactive, FindObjectsSortMode), FindObjectOfType<T>, FindObjectsOfType<T>, GetEntityId()` (неактивные объекты — только по запросу) |
| `EntityId` | идентификатор объекта на 8 байт вместо `GetInstanceID()` (он устарел): `GetEntityId()`, `Resources.EntityIdToObject(id)` (и `<T>`), `Resources.EntityIdIsValid`, `EditorUtility.EntityIdToObject`, `ToULong`/`FromULong`, `EntityId.None`. В старшей половине — вид объекта (GameObject, компонент, ScriptableObject или ассет), в младшей — его номер: храните и сериализуйте значение целиком |
| `Transform` | `position, rotation, localPosition/Rotation/Scale, eulerAngles, forward/right/up, parent, childCount, GetChild, Find (в т. ч. путь `"a/b"`), IsChildOf, SetSiblingIndex/SetAsFirstSibling/SetAsLastSibling, DetachChildren, SetParent, Translate, Rotate, RotateAround, LookAt, TransformPoint/Direction/Vector (+Inverse), Set/GetPositionAndRotation, localToWorldMatrix/worldToLocalMatrix, пакетные TransformPoints/Vectors/Directions (SIMD, Span)` |
| `MonoBehaviour` | `enabled, StartCoroutine, StopCoroutine, StopAllCoroutines, Invoke, InvokeRepeating, CancelInvoke, IsInvoking` |
| `Camera` | `main, current, allCameras, fieldOfView, nearClipPlane, farClipPlane, orthographic, orthographicSize, aspect, pixelWidth/Height, pixelRect, cullingMask, backgroundColor, depth, clearFlags, rect, targetTexture, targetDisplay, useOcclusionCulling, Render()`; физическая камера: `usePhysicalProperties, focalLength, sensorSize, lensShift, gateFit, aperture, focusDistance, iso, shutterSpeed, FocalLengthToFieldOfView, FieldOfViewToFocalLength`; **`ScreenPointToRay`, `ViewportPointToRay`, `ScreenToWorldPoint`, `ViewportToWorldPoint`, `WorldToScreenPoint`, `WorldToViewportPoint`, `ScreenToViewportPoint`, `ViewportToScreenPoint`, `worldToCameraMatrix`, `projectionMatrix`, `cameraToWorldMatrix`** |
| `RenderTexture` | `new RenderTexture(w, h, depth), width, height, filterMode, wrapMode, Create, IsCreated, Release, GetTemporary/ReleaseTemporary`; приводится к строке-ссылке на текстуру (`image.sprite = rt`, `MaterialPropertyBlock.SetTexture`) |
| `Light` | `type (Directional, Point, Spot, Rectangle, Disc), color, intensity, range, spotAngle, innerSpotAngle, shadows, shadowStrength, shadowBias, shadowRadius, shadowAngle, areaSize, lightmapBakeType (Realtime, Mixed, Baked)` |
| `ReflectionProbe` | `refreshMode (Baked, OnAwake, EveryFrame, ViaScripting), size, center, bounds, boxProjection, blendDistance, importance, intensity, resolution, nearClipPlane, farClipPlane, cullingMask, backgroundColor, solidBackground, RenderProbe()` |
| `MeshRenderer` | `color (tint), castShadows, receiveShadows, scaleInLightmap, mesh, material` (ссылки на ассеты строкой) |
| `Rigidbody` | `mass, drag, angularDrag, useGravity, isKinematic, freezeRotation, constraints, continuous, velocity, angularVelocity, position, rotation, MovePosition, MoveRotation, AddForce, AddTorque, AddRelativeForce/Torque, AddForceAtPosition, AddExplosionForce, GetPointVelocity` |
| `BoxCollider / SphereCollider / CapsuleCollider / MeshCollider` | `isTrigger, friction, bounciness, size/radius/height, sharedMesh, convex` |
| `CharacterController` | `Move(float3), SimpleMove, isGrounded, velocity, height, radius, slopeLimit, stepOffset, skinWidth` |
| `FixedJoint / HingeJoint / SpringJoint` | `connectedBody, enableCollision`, шарнир: `useLimits, minAngle, maxAngle`, пружина: `frequency, damping, minDistance, maxDistance` |
| `Physics` | `gravity, Raycast(…, layerMask), Linecast, SphereCast, BoxCast, CapsuleCast, RaycastAll, SphereCastAll, BoxCastAll, CapsuleCastAll, RaycastNonAlloc, OverlapSphere(NonAlloc), OverlapBox, OverlapCapsule, CheckSphere/Box/Capsule, RaycastBatch(RaycastCommand[])` |
| `Animator` (`ZEngine`) | `Play(state), SetFloat/SetBool/SetInteger/SetTrigger/ResetTrigger, Get*, currentStateName, normalizedTime, isInTransition, speed, controller` |
| `ZEngine.UI.*` | `Canvas, RectTransform, Image, Text, Button (onClick), Toggle (onValueChanged), Slider (onValueChanged), EventSystem.isPointerOverGameObject` |
| `AudioSource` | `clip, volume, pitch, loop, playOnAwake, spatialBlend, Play, Stop, isPlaying` |
| `Input` | `GetKey/Down/Up, GetMouseButton/Down/Up, mousePosition, mouseScrollDelta, GetAxis/GetAxisRaw("Horizontal"/"Vertical"/"Mouse X"/"Mouse Y")` |
| `Time` | `time, deltaTime, fixedDeltaTime, fixedTime, unscaledTime, unscaledDeltaTime, realtimeSinceStartup, frameCount, timeScale` |
| `SceneManager` | `LoadScene(nameOrPath)` |
| `float2/3/4, int2/3/4, bool*, double*, quaternion, float4x4…, math, noise` | математика в стиле `Unity.Mathematics`, см. раздел «Математика» |
| `Color, Plane, Bounds, Rect, Ray, LayerMask, Pose, Random, Debug, Application, Screen` | как в привычных движках |
| `ZEngine.Jobs`, `ZEngine.Collections`, `ZEngine.Burst` | задания, нативные контейнеры и Burst; см. раздел «Задания, Burst и нативные коллекции» |

## Математика (`float3`, `quaternion`, `math`)

В эталоне две математики: `UnityEngine.Mathf` + `Vector3`/`Quaternion`/`Matrix4x4` для обычного кода и
`Unity.Mathematics` (`math`, `float3`, `quaternion`, `float4x4`) для заданий и Burst. В ZEngine она одна — в стиле
`Unity.Mathematics`, в пространстве имён `ZEngine`. Ею пользуется весь API движка (`transform.position` — `float3`,
`transform.rotation` — `quaternion`, `Camera.projectionMatrix` — `float4x4`, `RectTransform.anchoredPosition` —
`float2`), обычные скрипты, задания и Burst-код. Типов `Vector2/3/4`, `Vector2Int/3Int`, `Quaternion`, `Matrix4x4` и
класса `Mathf` нет.

**Типы** — те же, что в `Unity.Mathematics`: `bool2…4`, `int2…4`, `uint2…4`, `float2…4`, `double2…4`, `half` и
`half2…4`, матрицы всех размеров от 2x2 до 4x4 из `bool`/`int`/`uint`/`float`/`double` (поля `c0…c3` — столбцы),
`quaternion` (поле `float4 value`), `RigidTransform`. Векторы: поля `x y z w`, свизлы (`v.xy`, `v.zyx`, `v.xxyy`;
присваивание — для неповторяющихся компонент), покомпонентные операторы `+ - * / % ++ --`, у целых — битовые и сдвиги.
Сравнения, в том числе `==` и `!=`, работают покомпонентно и возвращают логический вектор: условие пишется как
`math.all(a == b)` или `math.any(a < b)`. Скаляр неявно превращается в вектор (`float3 v = 1f;`), целые векторы — в
вещественные; обратные преобразования и `double` → `float` явные; обрезки `float3` → `float2` нет (`v.xy`). Функции-
конструкторы `math.float3(1, 2, 3)` после `using static ZEngine.math;` пишутся как `float3(1, 2, 3)`.

**`math`** — весь набор функций `Unity.Mathematics.math` с теми же именами и смыслом: тригонометрия, `sqrt`, `rsqrt`,
`pow`, `exp/exp2/exp10`, `log/log2/log10`, округления, `min/max/clamp/saturate`, `lerp` (без ограничения `t`),
`unlerp`, `remap`, `step`, `smoothstep(edge0, edge1, x)`, `sign` (0 для 0), `select`, `any/all`, `dot`, `cross`,
`length/lengthsq`, `distance/distancesq`, `normalize/normalizesafe`, `reflect`, `refract`, `project/projectsafe`,
`csum/cmin/cmax`, битовые функции, `as*`, `hash`, `f32tof16/f16tof32`, `mul` для всех сочетаний матриц и векторов,
`transpose`, `inverse`, `fastinverse`, `determinant`, `transform`/`rotate`, кватернионные `mul`, `rotate`, `inverse`,
`conjugate`, `slerp`, `nlerp`, `angle`, `forward/up/right(q)`, `EulerXYZ…EulerZYX(q)`, константы `PI`, `TAU`, `E`,
`EPSILON`, `INFINITY`, `TODEGREES`, `TORADIANS`… Все углы — в радианах. **`noise`** — `cnoise`, `pnoise`, `snoise`,
`srnoise`, `srdnoise`, `psrnoise`, `psrdnoise`, `cellular`, `cellular2x2`, `cellular2x2x2` и `perlin` (прежний
`Mathf.PerlinNoise`, значения 0..1).

Чего нет в `Unity.Mathematics`, но было в `Mathf`/`Vector3`, добавлено в `math` в том же стиле (строчные имена,
радианы): `movetowards`, `movetowardsangle`, `deltaangle`, `lerpangle`, `repeat`, `pingpong`, `smoothdamp`,
`smoothdampangle` (время кадра передаётся параметром), `approximately`, `angle`/`signedangle` векторов, `slerp` и
`rotatetowards` векторов, `clamplength`, `projectonplane`, `orthonormalize`, `perpendicular`, `closestpow2`,
`gammatolinear`/`lineartogamma`, `transformpoint` (с делением на `w`), `lossyscale(float4x4)`, пакетные
`transform`/`rotate` на `Span<float3>`; у `quaternion` — ещё `FromToRotation`.

| Unity (`Mathf`, `Vector3`, `Quaternion`, `Matrix4x4`) | ZEngine |
|---|---|
| `Vector3.up`, `Vector3.one` | `math.up()`, `new float3(1f)` |
| `v.normalized`, `v.magnitude`, `v.sqrMagnitude` | `math.normalizesafe(v)`, `math.length(v)`, `math.lengthsq(v)` |
| `Vector3.Dot`, `Cross`, `Distance` | `math.dot`, `math.cross`, `math.distance` |
| `Vector3.Lerp(a, b, t)`, `Mathf.Lerp` (с ограничением) | `math.lerp(a, b, math.saturate(t))` |
| `Mathf.Clamp01`, `Mathf.InverseLerp` | `math.saturate`, `math.saturate(math.unlerp(a, b, v))` |
| `Mathf.Sign(x)` (1 для 0) | `math.sign(x)` (0 для 0) |
| `Mathf.SmoothStep(from, to, t)` | `math.lerp(from, to, math.smoothstep(0f, 1f, t))` |
| `Mathf.RoundToInt(x)`, `Mathf.Deg2Rad` | `(int)math.round(x)`, `math.TORADIANS` |
| `Vector3.Angle(a, b)` (градусы) | `math.degrees(math.angle(a, b))` |
| `Quaternion.Euler(x, y, z)` (градусы) | `quaternion.Euler(math.radians(new float3(x, y, z)))` |
| `Quaternion.AngleAxis(deg, axis)` | `quaternion.AxisAngle(axis, math.radians(deg))` |
| `Quaternion.LookRotation(f, up)` | `quaternion.LookRotationSafe(f, up)` |
| `q * v`, `q1 * q2` | `math.mul(q, v)`, `math.mul(q1, q2)` |
| `q.eulerAngles` | `math.degrees(math.EulerZXY(q))` (−180…180; `transform.eulerAngles` даёт 0…360) |
| `Matrix4x4.TRS`, `m.MultiplyPoint3x4(p)`, `m.inverse` | `float4x4.TRS`, `math.transform(m, p)`, `math.inverse(m)` |
| `Matrix4x4.Perspective(fovDeg, …)`, `Ortho(l, r, b, t, n, f)` | `float4x4.PerspectiveFov(math.radians(fov), …)`, `float4x4.OrthoOffCenter(…)` |
| `if (a == b)` для векторов | `if (math.all(a == b))` |

API движка, унаследованный от эталона, говорит в градусах, как и раньше: `transform.eulerAngles`,
`transform.Rotate(x, y, z)`, `Camera.fieldOfView`, `Rigidbody2D.rotation`.

**`Random`** — один тип. Статические члены — общий генератор главного потока, как в `UnityEngine.Random`:
`Random.value`, `Range`, `InitState`, `insideUnitSphere` (`float3`), `insideUnitCircle` (`float2`), `rotation`
(`quaternion`), `ColorHSV`. Экземпляр — генератор `Unity.Mathematics.Random` (xorshift32, одно поле `state`, без
выделений памяти) для заданий: `new Random(seed)` (seed ≠ 0), `Random.CreateFromIndex(i)`, `NextBool`, `NextInt2`,
`NextFloat3(min, max)`, `NextFloat3Direction`, `NextQuaternionRotation`… Одинаковое зерно даёт одинаковую
последовательность на всех платформах. В Burst-коде статические члены запрещены (BC1007).

`Color`, `Color32`, `Rect`, `Bounds`, `BoundsInt`, `Plane`, `Ray`, `Pose`, `LayerMask` остались типами движка, их поля
— `float2`/`float3`/`quaternion`/`int3`; `Color` неявно превращается в `float4` и обратно. `float4` занимает один SIMD-регистр
(`Vector128<float>`): на нём считаются арифметика `float4`, дешёвые покомпонентные функции (`abs`, `min`/`max`,
`clamp`, `lerp`, `floor`, `sqrt`…), `dot`, `math.mul` кватернионов и `float4x4`. Результат совпадает со скалярной
формулой до бита (без FMA и приближённых `rcp`/`rsqrt`). Арифметика `float4` в 2–4 раза быстрее скалярной, но чтение
полей сразу после сборки `float4` из отдельных чисел стоит дороже; `float2`/`float3` остаются скалярными. Повторяющийся код библиотеки (типы, свизлы,
операторы, покомпонентные перегрузки `math`) генерирует `tools/mathgen/gen.py` в `managed/ZEngine/Math/Generated`;
править нужно генератор.

### Экранные координаты и выбор объектов мышью

Экранные координаты — пиксели игрового экрана с началом в левом нижнем углу (как `Input.mousePosition`), `z` — расстояние
от плоскости камеры вдоль её оси; координаты вьюпорта — 0..1. Луч `ScreenPointToRay` начинается на ближней плоскости.
Матрицы камеры следуют соглашениям OpenGL (камера смотрит в −Z, глубина клипа −1..1), как `float4x4.PerspectiveFov`.

```csharp
void Update()
{
    if (!Input.GetMouseButtonDown(0)) return;
    Ray ray = Camera.main.ScreenPointToRay(Input.mousePosition);
    if (Physics.Raycast(ray, out RaycastHit hit, 100f, LayerMask.GetMask("Default")))
        Debug.Log($"{hit.gameObject.name} at {hit.point}");

    // Точка на плоскости земли под курсором:
    var ground = new Plane(math.up(), float3.zero);
    if (ground.Raycast(ray, out float t)) transform.position = ray.GetPoint(t);
}
```

Ограничения первой вехи: нет `async` с возвратом в главный поток (используйте корутины), нет
`ExecuteInEditMode`, `DontDestroyOnLoad` отсутствует, порядок выполнения скриптов не настраивается.

## Задания, Burst и нативные коллекции

Пространства имён `ZEngine.Jobs`, `ZEngine.Collections` и `ZEngine.Burst` повторяют `Unity.Jobs`, `Unity.Collections` и
`Unity.Burst`. Математика в заданиях та же, что везде (`float3`, `quaternion`, `math`, `noise`, экземплярный `Random`;
см. «Математика»).

```csharp
using ZEngine;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Jobs;

[BurstCompile]
struct MoveJob : IJobParallelFor
{
    [ReadOnly] public NativeArray<float3> Velocity;
    public NativeArray<float3> Position;
    public float Dt;
    public void Execute(int i) => Position[i] += Velocity[i] * Dt;
}

public class Swarm : MonoBehaviour
{
    NativeArray<float3> pos, vel;
    JobHandle handle;

    void Awake()
    {
        pos = new NativeArray<float3>(10000, Allocator.Persistent);
        vel = new NativeArray<float3>(10000, Allocator.Persistent);
    }

    void Update()
    {
        handle = new MoveJob { Velocity = vel, Position = pos, Dt = Time.deltaTime }.Schedule(pos.Length, 256);
        JobHandle.ScheduleBatchedJobs();
    }

    void LateUpdate() => handle.Complete();   // теперь pos снова можно читать в главном потоке

    void OnDestroy()
    {
        handle.Complete();
        pos.Dispose();
        vel.Dispose();
    }
}
```

**Задания.** `IJob`, `IJobParallelFor`, `IJobFor` (`Schedule` — все индексы по порядку в одном потоке,
`ScheduleParallel`, `Run`), `IJobParallelForBatch` (`ScheduleBatch`), `IJobParallelForDefer` (длина берётся из
`NativeList` в момент старта, после зависимостей); у всех есть варианты `…ByRef`. `JobHandle`: `Complete`,
`IsCompleted`, `CombineDependencies`, `CompleteAll`, `ScheduleBatchedJobs`. Задания выполняют фоновые потоки (ядра − 1,
`JobsUtility.JobWorkerCount`), главный поток помогает им, пока ждёт в `Complete()`. Пакеты индексов потоки разбирают
динамически (work stealing); цикл `Execute` JIT специализирует под структуру задания и встраивает в него её `Execute`.
Задание запускается сразу при `Schedule`. Исключение в задании выводится в консоль при `Complete()` или на следующем
кадре. Перед перезагрузкой кода и при выходе из Play все задания завершаются. Из заданий нельзя вызывать API движка
(объекты сцены, `Time`, `Input`…): оно работает только в главном потоке.

**Контейнеры.** `NativeArray<T>` (`ReadOnly`, `GetSubArray`, `Reinterpret`, `AsSpan`, копирование, сортировка и поиск),
`NativeSlice<T>`, `NativeList<T>` (`ParallelWriter`, `AsArray`, `AsDeferredJobArray`), `NativeQueue<T>`,
`NativeHashMap<K,V>`, `NativeHashSet<T>`, `NativeParallelMultiHashMap<K,V>`, `NativeReference<T>`,
`FixedString32Bytes…FixedString4096Bytes`, низкоуровневые `UnsafeList<T>`, `UnsafeUtility`,
`NativeArrayUnsafeUtility`. Элементы — неуправляемые структуры (`unmanaged`). `ParallelWriter` есть и у
`NativeHashMap` (в эталоне он только у `NativeParallelHashMap`, которого здесь нет). Ключи хеш-таблиц хешируются через
`GetHashCode`: в своих структурах-ключах переопределите его. Копии контейнера делят одну память, освобождает её одна из
них (`Dispose()` или `Dispose(JobHandle)` после заданий). Время жизни памяти:

| Аллокатор | Время жизни |
|---|---|
| `Temp` | кадр; внутри задания — до конца задания. Освобождается сама |
| `TempJob` | до 4 кадров, для передачи данных заданиям; более старые выделения — предупреждение |
| `Persistent` | до `Dispose()` |

Неосвобождённая память `TempJob`/`Persistent`, выделенная в Play, выводится предупреждением при выходе из Play, вся
остальная — при перезагрузке кода, и после этого освобождается. `NativeLeakDetection.Mode = EnabledWithStackTrace`
добавляет к отчёту стек выделения.

**Проверки безопасности** включены в редакторе и выключены в собранной игре (`JobsUtility.JobDebuggerEnabled`,
переменная окружения `ZENGINE_JOBS_SAFETY=0|1`). Каждое обращение к контейнеру проверяет индекс и то, что контейнер не
освобождён. `Schedule` проверяет поля задания (их состав определяется один раз на тип задания) и бросает
`InvalidOperationException`, если:

- два задания пишут в один контейнер или одно пишет, а другое читает, и между ними нет зависимости;
- контейнер не создан или уже освобождён;
- параллельное задание пишет в контейнер без поддержки параллельной записи (в `NativeList` пишите через
  `AsParallelWriter()`) или один и тот же контейнер стоит в двух полях задания (aliasing);
- в задании есть поле ссылочного типа.

Пока задание выполняется, главный поток не может писать в его контейнеры, а читать — те, в которые оно пишет (до
`Complete()` бросается исключение). Внутри задания запись в поле `[ReadOnly]` и чтение из `[WriteOnly]` бросают
исключение; параллельное задание пишет в `NativeArray` только в индексах своего пакета
(`[NativeDisableParallelForRestriction]` снимает ограничение). `[ReadOnly]` — тот же атрибут `ZEngine.ReadOnlyAttribute`,
что и в инспекторе, поэтому `using ZEngine;` и `using ZEngine.Collections;` не конфликтуют. Поддерживаются также
`[DeallocateOnJobCompletion]`, `[NativeSetThreadIndex]` и `[NativeDisableContainerSafetyRestriction]`.

**Burst.** Скрипты исполняет CoreCLR, поэтому машинный код Burst-заданий даёт RyuJIT (SIMD через
`System.Runtime.Intrinsics`), а не LLVM. Компиляция Burst в ZEngine состоит из трёх частей.

1. При сборке скриптов код, достижимый из точек входа (`Execute` заданий `[BurstCompile]`, статические методы
   `[BurstCompile]` и вызываемые ими методы проекта), проверяется на соответствие подмножеству HPC#. Нарушения — ошибки
   сборки:

   | Код | Нарушение |
   |---|---|
   | BC1001 | создание управляемого объекта, массива или строки (конкатенация, интерполяция) |
   | BC1002 | статическое поле без `readonly` (используйте `SharedStatic<T>`) |
   | BC1003 | управляемый тип у локальной переменной, параметра или поля; вызов метода у объекта класса |
   | BC1004 | упаковка (boxing) |
   | BC1005 | `try/catch` (`try/finally` и `using` можно) |
   | BC1006 | лямбды и делегаты (используйте `FunctionPointer<T>`) |
   | BC1007 | API движка (работает только в главном потоке), статический `Random`, управляемые методы BCL |
   | BC1008 | метод `[BurstDiscard]` возвращает значение или имеет `out`-параметры |

   Аргументы `Debug.Log*` и выражение `throw new X("…")` проверке не подлежат. Правила свои и проще правил эталонного
   Burst; коды с ним не совпадают.
2. Исходники переписываются без добавления строк (номера строк в отладчике и сообщениях не сдвигаются): методы
   Burst-типов получают `MethodImpl(AggressiveOptimization)` — полную оптимизацию JIT сразу, без кода нулевого уровня;
   `Execute` параллельных заданий — `AggressiveInlining`, чтобы цикл задания встроил его; методы `[BurstDiscard]` сразу
   возвращаются, пока выполняется Burst-код (`BurstRuntime.IsBurstExecuting`).
3. При загрузке скриптов Burst-задания и функции компилируются заранее: синхронно для `CompileSynchronously` (или при
   `BurstCompiler.Options.EnableBurstCompileSynchronously`), остальные — в фоновом потоке.

Burst-задания с `[BurstCompile(DisableSafetyChecks = true)]` или при `BurstCompiler.Options.EnableBurstSafetyChecks =
false` выполняются без проверок контейнеров. `BurstCompiler.Options.EnableBurstCompilation = false` превращает
Burst-код в обычный управляемый. Замер (1 000 000 `float`, 15 потоков, `out[i] = in[i]² + 1`): Burst — 0,7 мс, Burst
выключен — 1,2 мс, Burst без проверок — 0,23 мс, тот же цикл в главном потоке — 4,6 мс.

`BurstCompiler.CompileFunctionPointer<T>(метод)` возвращает `FunctionPointer<T>` (вызов — `Invoke`). Сборки скриптов
выгружаемые, а делегаты их типов в настоящие нативные указатели не превращаются, поэтому `Value` — описатель, который
`Invoke` превращает обратно в делегат; при перезагрузке кода указатели освобождаются.
`SharedStatic<T>.GetOrCreate<TContext>()` — статическая память, общая для заданий и главного потока.

## ECS (`ZEngine.Entities`)

ECS в духе Unity Entities 1.x поверх нативного Rust-ядра `zengine-ecs`: сущности (`Entity`), компоненты-данные
(`IComponentData`, буферы `IBufferElementData`, теги — пустые структуры), архетипы и чанки по 16 КБ с `#[repr(C)]`
раскладкой в нативной памяти (компоненты лежат столбцами, доступ без копирования), кэшированные запросы, нативный
`EntityCommandBuffer`, шина событий, батчинг рендера, системы (`ISystem`, `SystemBase`) и группы. Отличие от эталона —
«ECS для всех»: GameObject двусторонне связан с сущностью мира по умолчанию без запекания и подсцен, а MonoBehaviour — её компонентом.

```csharp
using ZEngine;
using ZEngine.Burst;
using ZEngine.Entities;
using ZEngine.Transforms;

public struct Velocity : IComponentData { public float3 Value; }

[BurstCompile]
public struct VelocityJob : IJobEntity<RefRW<LocalTransform>, RefRO<Velocity>>
{
    public float Dt;
    public void Execute(RefRW<LocalTransform> t, RefRO<Velocity> v) => t.ValueRW.Position += v.ValueRO.Value * Dt;
}

public struct VelocitySystem : ISystem
{
    public void OnUpdate(ref SystemState state)
    {
        // Параллельно по чанкам; зависимости по типам компонентов собираются сами.
        state.Dependency = SystemAPI.Query<RefRW<LocalTransform>, RefRO<Velocity>>()
            .ScheduleParallel(new VelocityJob { Dt = SystemAPI.Time.DeltaTime }, state.Dependency);
    }
}

public class Spawner : MonoBehaviour
{
    void Start()
    {
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        Entity e = em.CreateEntity(typeof(LocalTransform), typeof(LocalToWorld), typeof(Velocity));
        em.SetComponentData(e, LocalTransform.FromPosition(0, 1, 0));
        em.SetComponentData(e, new Velocity { Value = new float3(1, 0, 0) });

        // Этот объект — тоже сущность: система выше двигает и его, Transform обновится сам.
        gameObject.AddComponentData(new Velocity { Value = new float3(0, 1, 0) });
    }
}
```

`IJobEntity` здесь — обобщённый интерфейс с типами элементов запроса: генераторов исходного кода нет, поэтому
`partial` и выведение параметров из `Execute`, как в эталоне, не нужны. `[BurstCompile]` на `IJobEntity` и `IJobChunk`
проверяет код `Execute` так же, как у других заданий (ошибки BC, см. «Задания, Burst и нативные коллекции»).

**Мир и кадр.** `World.DefaultGameObjectInjectionWorld` создаётся в Play: на первом кадре, если в скриптах есть системы,
иначе при первом обращении. В проекте без ECS он не создаётся и кадр ничего не стоит. Системы находит
`DefaultWorldInitialization` (свои миры — через `ICustomBootstrap`, исключить систему — `[DisableAutoCreation]`). Группы
выполняются так:

| Группа | Когда |
|---|---|
| `InitializationSystemGroup` | в начале кадра, до `Update` |
| `FixedStepSimulationSystemGroup` | на каждом шаге физики, после `FixedUpdate` |
| `SimulationSystemGroup` | после `Update`; в конце — `TransformSystemGroup` (`LocalToWorld`) |
| `PresentationSystemGroup` | перед `LateUpdate` |

Порядок систем задают `[UpdateInGroup(typeof(...), OrderFirst/OrderLast)]`, `[UpdateBefore]`, `[UpdateAfter]`. Система
выполняется каждый кадр; `[RequireMatchingQueriesForUpdate]` пропускает её, пока её запросы пусты, а
`state.RequireForUpdate<T>()` — пока нет сущностей с `T`. В конце Play и перед перезагрузкой кода миры удаляются.

**Запросы.** `SystemAPI.Query<T1…T4>()` — элементы `RefRW<T>`, `RefRO<T>`, `DynamicBuffer<T>`, классы управляемых
компонентов (в том числе MonoBehaviour); `.WithAll/WithAny/WithNone/WithAbsent<T>()`, `.WithChangeFilter<T>()` (чанки,
которые писали после прошлого запуска системы), `.WithOptions(...)` (`IncludePrefab`, `IncludeDisabledEntities`),
`.WithEntityAccess()` (последний элемент кортежа — `Entity`). Запрос не выделяет память, его описание кэшируется
миром. Структурное изменение во время `foreach` бросает `InvalidOperationException`: такие изменения пишут в
`EntityCommandBuffer`. Готовый `EntityQuery` даёт `SystemAPI.QueryBuilder().WithAll<A>().Build()` или
`state.GetEntityQuery(...)` (`CalculateEntityCount`, `ToEntityArray`, `ToComponentDataArray`, синглтоны).

**Разделяемые компоненты.** `ISharedComponentData` — структура (может хранить ссылки, например `Mesh` и `Material`),
одно значение на группу сущностей: сущности с равными значениями лежат в одних чанках, значение хранится не у каждой
сущности, а у чанка (точнее, у архетипа: архетипы, различающиеся только значениями, — «братья» с одним
`EntityArchetype`). `em.AddSharedComponent(e, v)`, `SetSharedComponent` (переносит сущность в чанки нового значения),
`GetSharedComponent<T>(e)`, `GetAllUniqueSharedComponents(list)`; варианты с суффиксом `Managed` — те же вызовы.
Фильтр по значению: `query.SetSharedComponentFilter(v)` / `AddSharedComponentFilter` и
`SystemAPI.Query<...>().WithSharedComponentFilter(v)`; в чанке — `chunk.GetSharedComponent(handle)` и
`GetSharedComponentIndex(handle)` (равные значения — равные индексы), `handle = SystemAPI.GetSharedComponentTypeHandle<T>()`.
Буфер команд: `ecb.AddSharedComponent` / `SetSharedComponent` (главный поток). Значения сравниваются через
`EqualityComparer<T>.Default` (реализуйте `IEquatable<T>`) и хранятся, пока жив мир. Типичное применение — группировка
по мешу и материалу для отрисовки, по команде, по уровню детализации.

**Включаемые компоненты.** Компонент-данные, тег или элемент буфера с интерфейсом `IEnableableComponent` можно
выключить у отдельной сущности без структурного изменения: компонент остаётся на сущности со своим значением, сущность
не переезжает в другой чанк, а запросы видят её так, будто компонента нет. Новые компоненты включены. Удобно для
состояний, которые часто переключаются: оглушение, выделение, «нужен пересчёт».

```csharp
public struct Stunned : IComponentData, IEnableableComponent { public float Time; }

em.SetComponentEnabled<Stunned>(e, true);                              // а также ecb, ComponentLookup, ArchetypeChunk
foreach (var (t, s) in SystemAPI.Query<RefRW<LocalTransform>, RefRO<Stunned>>()) { }   // только оглушённые
foreach (var (t, s) in SystemAPI.Query<RefRO<LocalTransform>, EnabledRefRW<Stunned>>())
    s.ValueRW = false;                                                 // все, у кого компонент есть
```

`WithAll<T>`, `RefRW<T>`/`RefRO<T>` и `IJobEntity` берут сущности с включённым компонентом, `WithNone<T>` — без
компонента или с выключенным, `WithDisabled<T>` — только с выключенным, `WithPresent<T>` и `EnabledRefRW<T>` /
`EnabledRefRO<T>` — с компонентом в любом состоянии, `WithAbsent<T>` — совсем без компонента, `WithAny` учитывает
включённость. Те же правила у `CalculateEntityCount`, `ToEntityArray`, `ToComponentDataArray`, синглтонов и
`Matches`. `IJobChunk` получает чанки, где подходит хоть одна сущность; подходящие строки перебирает
`ChunkEntityEnumerator` (`while (e.NextEntityIndex(out int i))`), а `unfilteredChunkIndex` лежит в пределах
`CalculateChunkCountWithoutFiltering()`. Флаг переключают `EntityManager.SetComponentEnabled`,
`ComponentLookup.SetComponentEnabled` и `ArchetypeChunk.SetComponentEnabled` (из параллельных заданий безопасно),
`ecb.SetComponentEnabled`; переключение отмечает компонент изменённым. Задания проверяют флаги, когда выполняются, так
что видят переключения из заданий, от которых зависят; запросы в главном потоке сначала дожидаются таких заданий.

**Отрисовка сущностей.** Сущность без GameObject рисуется, если у неё есть разделяемый компонент
`ZEngine.Rendering.RenderMesh` (`mesh`, `material` — ссылки на ассеты, как у `MeshRenderer`: `"builtin:Cube"` или GUID;
`layer`, `castShadows`, `receiveShadows`) и `LocalToWorld`:

```csharp
var e = em.CreateEntity(typeof(LocalTransform));
em.SetComponentData(e, LocalTransform.FromPosition(new float3(0f, 1f, 0f)));
RenderMeshUtility.AddComponents(e, em, new RenderMesh("builtin:Cube", "builtin:Red"));
```

`EntitiesGraphicsSystem` (группа представления) в конце кадра передаёт рендеру пакеты: по одному на значение
`RenderMesh`, с мировыми матрицами экземпляров; если с прошлого кадра ни один чанк не менялся, рендер рисует прежние
пакеты. Рендер отсекает экземпляры по пирамиде видимости и слоям камеры и рисует непрозрачные экземпляры одного меша и
материала одним вызовом с инстансингом, тени — тоже. `gameObject.ConvertToEntity()` даёт `RenderMesh` объектам с
включённым `MeshRenderer`. Сущности с `Disabled` и префабы не рисуются; цвет `Renderer.color`, свойства материала на
экземпляр, LOD и выбор мышью в редакторе для сущностей не поддерживаются. Замер: 100 000 движущихся сущностей (два
значения `RenderMesh`) — 2,3 мс на кадр в скриптах (`entities.render100k`, вместе с заданием, которое их двигает) и
16–24 мс в рендере (256×256, тени; каждый экземпляр рендер пока обрабатывает как отдельную запись — отсечение,
сортировка, данные экземпляра; рисуются они двумя вызовами).

Пакеты от 4096 экземпляров (непрозрачные, со встроенными материалами) отсекаются по одному на GPU: вычислительный проход
копирует видимые экземпляры в отдельный буфер, и рисует их один косвенный вызов. Так работают основной проход и карты
теней (и Cutout-материалы в них), где видно от 4096 экземпляров пакета. Остальные карты и меньшие пакеты отсекаются
чанками на CPU; в веб-сборках вычислительных шейдеров нет, там тоже чанки. Замер в тенях (`cull_lab`): 200 000 сфер,
1280×720, RTX 4050, направленный свет — 66,4 → 25,8 мс на кадр (вперемешку 81,7 → 25,7 мс), Cutout 90,5 → 37,4 мс, с 8
точечными лампами 99,7 → 31,3 мс, с дальнобойными лампами 191,1 → 54,7 мс. 20 000 сфер: 12,4 → 10,1 мс; на 5000 разницы нет.
У камер с `useOcclusionCulling` тот же проход основного вида проверяет экземпляры ещё и по пирамиде глубины (см. «Окклюзия»).

**Задания.** `IJobEntity<T1…T4>` планируется через запрос: `Query<...>().ScheduleParallel(job)` / `.Schedule(job)` /
`.Run(job)`. `IJobChunk` — `job.ScheduleParallel(query)`, данные чанка через `ComponentTypeHandle<T>` /
`BufferTypeHandle<T>`, доступ к другим сущностям — `ComponentLookup<T>` / `BufferLookup<T>`. Зависимости заданий
отслеживаются по типам компонентов: чтение в главном потоке (`GetComponentData`, `foreach`) дожидается заданий, которые
пишут этот тип. В заданиях доступны только неуправляемые компоненты.

**Буферы команд.** `EntityCommandBuffer` (и `AsParallelWriter()` для заданий: команды применяются в порядке `sortKey`)
создаёт, копирует и удаляет сущности, добавляет и меняет компоненты. Буфер принадлежит миру — миру системы, которая его
создала, иначе миру по умолчанию, — и `CreateEntity`/`Instantiate` сразу резервируют в нём настоящие сущности: их
можно класть куда угодно, в том числе в поля компонентов других сущностей, а `Exists` для них становится `true` после
применения. Буфер, удалённый без применения, возвращает зарезервированные сущности. Если мира нет или буфер применяют к
другому миру, он выдаёт временные сущности: команды буфера их подменяют, поля компонентов — нет. Применить буфер можно
один раз. Системы `Begin/EndInitialization`, `Begin/EndFixedStepSimulation`, `Begin/EndSimulation` и
`BeginPresentation` `EntityCommandBufferSystem` применяют буферы в своих точках кадра:

```csharp
var ecb = SystemAPI.GetSingleton<EndSimulationEntityCommandBufferSystem.Singleton>().CreateCommandBuffer(state.WorldUnmanaged);
foreach (var (life, e) in SystemAPI.Query<RefRW<Lifetime>>().WithEntityAccess())
    if (--life.ValueRW.Frames <= 0) ecb.DestroyEntity(e);
```

**GameObject как сущность.** `gameObject.entity` (и `component.entity`) создаёт сущность объекта при первом обращении;
`AddComponentData`, `GetComponentData`, `SetComponentData`, `GetComponentDataRW`, `RemoveComponentData`, `AddBuffer` и
`GetBuffer` у `GameObject` работают с ней же. Объект становится сущностью и сам, если на нём есть MonoBehaviour,
который реализует `IComponentData`, имеет `Baker<T>` или помечен `[ConvertToEntity]`. У такой сущности:

- `LocalTransform` и `LocalToWorld` синхронизированы с Transform в обе стороны: изменения объекта попадают в сущность в
  начале `SimulationSystemGroup`, изменения сущности — в объект в её конце. Позиция и поворот мировые, `Scale` — мировой
  масштаб по X; при записи локальный масштаб умножается на отношение, так что неравномерный масштаб сохраняется.
  Изменения из систем других групп доходят до объекта в конце ближайшей `SimulationSystemGroup` (из
  `FixedStepSimulationSystemGroup` — до физики на кадр позже); если с прошлой синхронизации изменились обе стороны,
  остаётся значение объекта;
- компоненты-объекты: сам `GameObject` и его MonoBehaviour, реализующие `IComponentData`. Их можно запрашивать
  (`foreach (Health h in SystemAPI.Query<Health>())`), но только в главном потоке;
- тег `Disabled`, пока объект неактивен в иерархии (такие сущности запросы пропускают);
- компаньоны: на каждый компонент движка (`Light`, `Camera`, `MeshRenderer`, коллайдеры…, кроме `Transform`) —
  неуправляемый `CompanionComponent<T>` со ссылкой на него. Их видят запросы (`WithAll<CompanionComponent<Light>>()`) и
  задания; сам компонент берут в главном потоке: `.Value` или `em.GetCompanion<T>(e)` (`TryGetCompanion`; у сущности
  GameObject так находится любой его компонент, MonoBehaviour тоже). Компоненты, добавленные и удалённые скриптом
  после связывания, обновляют компаньонов; копии `Instantiate` их не получают;
- общая судьба: удаление сущности удаляет объект, и наоборот.

**Ссылки на объекты.** `ObjectRef<T>` (`T` — ассет, GameObject, компонент, ScriptableObject) — неуправляемая ссылка на
объект: её можно хранить в компонентах-структурах, заданиях и нативных коллекциях. Внутри — `EntityId`; объект дают
`.Value` и неявное приведение (главный поток), `IsValid()` — жив ли он. Ассеты и ScriptableObject, на которые
ссылается `ObjectRef`, живут до конца Play. Управляемые компоненты (классы) остаются: в отличие от Entities 6.6 они не
устарели, на них держится «ECS для всех»; `ObjectRef` и компаньоны — неуправляемая альтернатива для данных, которые
нужны в заданиях.

**Отладочные колбэки.** Компонент-структура или тег с `IDebugOnAdded` и/или `IDebugOnRemoved` объявляет
`public static void OnAdded(Entity entity, in T component)` / `OnRemoved(...)`: первый вызывается после добавления
компонента (и при создании или копировании сущности с ним) с его значением, второй — перед удалением (и при удалении
сущности). Работают там, где включены проверки безопасности коллекций (в редакторе; в плеере — `ZENGINE_JOBS_SAFETY=1`).
Неверная сигнатура — ошибка при первом использовании типа. Это инструмент отладки, не игровой логики.

`Baker<TAuthoring>` выполняется один раз, когда объект становится сущностью (или когда на него позже добавили
компонент): `GetEntity()`, `AddComponent`, `AddBuffer`, `CreateAdditionalEntity`. `gameObject.ConvertToEntity()`
превращает объект с детьми в обычные сущности (дети получают `Parent`, мировой `LocalToWorld` считает
`LocalToWorldSystem`), а объект удаляет.

**Сущности в редакторе.** В Play Hierarchy показывает миры ECS («World: Default World (N entities)») и их сущности
без GameObject: имя из `SetName` или `Entity(index:version)`; сущности GameObject остаются строками объектов. В списке
не больше 1000 сущностей на мир, остальные — строкой «… N more». Поиск `t:Тип` находит и объекты, и сущности с
компонентом этого типа. Выбранная сущность показывает в Inspector свои компоненты только для чтения: поля
структур, длину буфера, разделяемые и управляемые компоненты, выключенные включаемые помечены «(disabled)».
Окно **Window → Entities → Systems** — дерево групп и систем мира в порядке обновления: флажок включения
(`Enabled`), число сущностей в запросах системы, время последнего обновления (с вложенными системами) и
`UpdateBefore`/`UpdateAfter`; у выбранной системы видны её запросы с числом сущностей. Данные редактор берёт у
управляемого слоя раз в полсекунды.

Замер (`bench_micro`, без графики, скрипты с оптимизацией Release, медиана трёх прогонов, время кадра сверх пустой
сцены): 100 000 сущностей, которые двигает `IJobEntity` с `LocalToWorld`, — 0,42 мс; то же через `foreach` в главном
потоке — 0,95 мс; 10 000 GameObject с `Update`, двигающим `transform.position`, — 5,8 мс; те же 10 000 объектов как
сущности, которые двигает задание, с синхронизацией Transform в обе стороны — 1,6 мс; синхронизация 10 000 неподвижных
объектов — 0,3 мс (30 нс на объект). С оптимизацией Debug (по умолчанию в редакторе) код систем медленнее в 3–5 раз.

**Ограничения.** Нет подсцен и запекания в редакторе: бейкеры работают в Play. Перезагрузка кода в
Play пересоздаёт миры: сущности без GameObject и данные, добавленные объектам через `AddComponentData`, теряются, а
объекты с MonoBehaviour-компонентами и бейкерами связываются заново. С NativeAOT ECS не проверялся.

## Анимация

`.anim` — клип со свойствами, которые меняются во времени (позиция, Эйлер, масштаб, любое числовое свойство
компонента, `GameObject.active`); `.controller` — конечный автомат: состояния (клип + скорость), параметры
(Float/Int/Bool/Trigger) и переходы с условиями, временем выхода и длительностью перекрёстного затухания.
Окна **Animation** (dope sheet, кривые, предпросмотр и запись) и **Animator** (граф состояний) открываются из меню
Window. Компонент `Animator` принимает контроллер (или одиночный клип).

```csharp
using ZEngine;

public class Hero : MonoBehaviour
{
    Animator anim;
    void Start() => anim = GetComponent<Animator>();
    void Update()
    {
        anim.SetFloat("speed", math.abs(Input.GetAxis("Vertical")));
        if (Input.GetKeyDown(KeyCode.Space)) anim.SetTrigger("jump");
    }
}
```

## Ткань, мягкие тела и пружинные кости (`Cloth`)

Компонент **Cloth** симулирует волосы, хвосты, юбки и колышущиеся мягкие части поверх анимированной позы, в духе
Magica Cloth 2. Режим задаёт `clothType`:

| Режим | Что симулируется |
|---|---|
| Bone Cloth | цепочки костей под корневыми (`rootBones`); корни держатся за анимацию, остальные кости свисают и поворачиваются |
| Bone Spring | корневая кость на пружине смещается и поворачивается вокруг своего места (jiggle мягких частей); гравитация не действует — поза покоя уже её учитывает |
| Mesh Cloth | вершины меша, включая скиннед-меши одежды и замкнутые оболочки мягких тел |

**Настройка.**

1. Добавьте **Cloth** на объект персонажа: его движение даёт ткани инерцию, а скачок считается телепортом.
2. В **Root Bones** перечислите первую кость каждой цепочки; для юбки — по кругу и с `Connection` = **Loop**
   (**Sequence** — соседние цепочки без замыкания, **Lines** — каждая сама по себе).
3. На кости головы, туловища и ног добавьте **ClothSphereCollider**, **ClothCapsuleCollider** или
   **ClothPlaneCollider** и укажите эти объекты в **Colliders**. Объект без своих коллайдеров означает все коллайдеры
   под ним, так что можно указать самого персонажа. С коллайдерами физики они не связаны.
4. Выберите пресет (**Apply Preset**: Hair, Long Hair, Tail, Skirt, Cape, Accessory, Soft Body) и подстройте.
5. Играйте. В окне Scene у выделенного объекта видны частицы (красные — закреплённые, зелёные — подвижные, жёлтые —
   пружинные), связи и коллайдеры.

**Mesh Cloth.** Компонент ставится на объект с `MeshRenderer` или `SkinnedMeshRenderer` (или укажите его в **Renderer**). Остальные части
той же вещи — воротник, манжеты, планку, пуговицы — перечислите в **Additional Renderers** (`additionalRenderers`):
вместе они одна сваренная прокси-сетка и двигаются как целое.

* Основной рендерер — `targetRenderer`; без него — рендерер самого объекта, а если его там нет, первый из списка.
  Склеенные вершины берут место и позу вершины основного, поэтому основным ставьте полотно.
* У скиннованных частей должна быть хотя бы одна общая кость с основной скиннованной частью. Расстояния сварки
  (**Reduction**) — в пространстве меша основной.
* Склеиваются вершины ближе **Reduction** (без него — только совпадающие). Куски, которые так и не доходят до
  закреплённых вершин (пуговица, нить, накладка), едут на ближайших частицах — до четырёх, без ограничения расстояния —
  и повторяют смещение и поворот поверхности. С одним рендерером такие куски, как и раньше, остаются на костях.
* Вершине другой части, скиннованной заметно иначе, чем частицы под ней, смещение пересчитывается через её собственные
  кости.
* Закрепление общее: paint map читается по UV каждой части, **Pin Height** берёт верх всех частей вместе; склеенные
  вершины получают самое сильное (закреплено, затем симулируется, затем на костях).
* Рендерер должен принадлежать только одной `Cloth`.

Какие вершины закреплены, определяет первое, что задано:

1. **Paint Map** — текстура по UV меша: красный закрепляет, зелёный симулирует, всё остальное остаётся на костях.
   Нужны пиксели на CPU: сжатие None или BC;
2. **Fixed Bones** — вершины, вес которых на этих костях не меньше половины;
3. **Pin Height** — верхняя доля высоты меша в позе первого кадра (по умолчанию 0,1).

Совпадающие вершины (швы UV и жёсткие рёбра) — одна частица; **Reduction** объединяет и соседние (расстояние в
пространстве меша), каждая вершина тогда следует за несколькими частицами — на плотных мешах она нужна: 30 тыс. частиц
стоят около 15 мс на кадр, 1,5 тыс. — меньше 1 мс. У обычной ткани куски единственного меша без закреплённых вершин не симулируются. Нормали
поворачиваются вместе с поверхностью. Деформер вершин скрипта (`SetDeformer`) на том же рендерере работает вместе с
тканью: он входит в анимированную позу, смещения ткани прибавляются к нему, а `deformerNodeCount`,
`SetDeformerOffsets` и `ClearDeformer` относятся только к деформеру скрипта. Чтобы полотно не уходило в тело, кроме коллайдеров есть **Backstop**:
шар за вершиной (против её нормали) радиуса `backstopRadius` на расстоянии `backstopDistance`. Прокси-сетка видна в
окне Scene у выделенного объекта. Если нечего симулировать, причина пишется в консоль.

**Мягкие тела.** Для частей персонажа на костях выберите **Bone Spring** и пресет **Soft Body**.
Пружина рассчитывает смещение и скорость с учётом затухания. Для подушки или мяча с замкнутой поверхностью
сначала выберите **Mesh Cloth**, затем **Soft Body**. Пресет задаёт `volumeStiffness = 0.9`, `stiffness = 0.55`
и столкновения **Edge**. Под нагрузкой оболочка расширяется в стороны. Каждая связная оболочка стремится
сохранить свой объём в текущей анимированной позе. Включение и выключение ограничения пересоздаёт симуляцию.

Для свободного падения задайте `pinHeight = 0` и снимите остальные закрепления. При этом у каждого ребра
прокси-сетки должны быть две грани с противоположным направлением обхода ребра. Если после сварки, **Reduction**
или исключения вершин остаются отверстия, свободная симуляция не запустится. В закреплённой ткани открытые
участки продолжают работать без сохранения объёма. Движок деформирует вершины, трансформ объекта остаётся на месте.

```csharp
var cushion = gameObject.AddComponent<Cloth>();
cushion.clothType = ClothType.MeshCloth;
cushion.ApplyPreset(ClothPreset.SoftBody);
cushion.pinHeight = 0f;
cushion.colliders = new[] { floor };  // GameObject with a ClothPlaneCollider
```

**Коллайдеры ткани.** В режиме **Point** сферы и капсулы проверяются по частицам. При быстром движении
решатель учитывает путь за подшаг и со стороны коллайдера, и со стороны частицы. Для редких сеток и тонких
препятствий выбирайте **Edge**. Он дополнительно проверяет рёбра, попадания сфер и концов капсул
внутрь треугольников и пересечения граней с осью капсулы. Закреплённые вершины остаются на месте,
поэтому размещайте их снаружи коллайдеров.

**Самопересечение и ткань о ткань.** Включите `selfCollision` для складок и пересечений прядей.
Чтобы плащ уступал юбке, добавьте объект юбки в **Colliders** плаща. При взаимном перечислении обе вещи
смещаются в зависимости от массы частиц. Учитываются все компоненты `Cloth` на указанном объекте,
даже если он добавлен ради коллайдеров под ним. Держите независимые ткани на отдельных объектах.
Расстояние между слоями задаёт `thickness` (по умолчанию 0,01). На взаимном контакте берётся большее из двух
значений. Поверхность образуют треугольники меша или полосы между связанными цепочками (Sequence, Loop).
У несвязанных цепочек (Lines) проверяются отрезки и попадания частиц внутрь треугольников другой ткани.
Разведите слои в позе покоя хотя бы на толщину ткани. При включённом `resolveRestPenetration` решатель
также раздвигает начальные наложения внутри граней и пересечения рёбер. Слишком большая толщина мешает
крутым складкам. Самоколлизии дороги, включайте их там, где виден результат. Режим **None** отключает
столкновения с перечисленными коллайдерами и тканями. Самоколлизии управляются отдельно.

**Кости.** Частица ставится в каждую кость цепочки и ещё одна — за последней (её направление и длину задают
`tipAxis` и `tipLength`; по умолчанию — продолжение предыдущего отрезка), поэтому поворачиваться может и одиночная
кость. Дочерние объекты кости тоже становятся костями; кроме выключенных, объектов с коллайдерами ткани и
«навесных» — с рендерером или частицами и без своих детей: они едут вместе с костью.

**Порядок кадра.** Ткань считается после `LateUpdate`, а в начале следующего кадра возвращает костям их собственную
позу. Скрипты в `Update` и `LateUpdate` поэтому видят и меняют анимированную позу, а не симулированную; всё, что
должно следовать за симуляцией, делайте дочерним объектом кости. Симуляция идёт только в Play с постоянным шагом
(`frequency`, 90 Гц, не больше 4 шагов за кадр — в более длинном кадре ткань замедляется).

**Пауза.** `paused` останавливает одну ткань, не трогая время игры: шагов нет, форма держится поверх анимированной
позы, а движение и поворот объекта переносят её жёстко, как бы далеко он ни ушёл (`teleportMode` на паузе не
действует), поэтому застывшую ткань можно вращать вместе с моделью. Пока ничего не движется, кадры совпадают бит в
бит. `ResetCloth` на паузе сразу показывает анимированную позу, `AddVelocity` применится первым шагом после паузы.
После паузы движение продолжается с прежними скоростями.

**Частицы из скрипта.** `GetParticlePositions(span, start)` записывает положения частиц в мире так, как их показало
последнее обновление ткани (с учётом `blendWeight`), `GetPosePositions(span, start)` — где те же частицы ставила
анимированная поза в том же обновлении; обе возвращают число записанных (0, пока симуляция не идёт). Разница — то,
что сделала ткань; у закреплённых частиц она нулевая. Ткань считается после `LateUpdate`, поэтому `Update` и
`LateUpdate` читают прошлый кадр. Порядок частиц не меняется, пока симуляция не построена заново.

```csharp
var shown = new float3[cloth.particleCount];
var posed = new float3[cloth.particleCount];
cloth.GetParticlePositions(shown);
cloth.GetPosePositions(posed);
float travel = 0;
for (int i = 0; i < shown.Length; i++) travel = math.max(travel, math.distance(shown[i], posed[i]));
```

**Параметры.** Силы — от 0 до 1 (для шага 90 Гц; другие частоты пересчитываются), расстояния — в единицах мира.

| Параметр | Смысл |
|---|---|
| `blendWeight` | 0 — анимация, 1 — симуляция |
| `paused` | не считать эту ткань (см. выше) |
| `gravity` | множитель `Physics.gravity` |
| `damping` | затухание скорости |
| `stiffness`, `lateralStiffness` | сохранение длины отрезков (рёбер меша) и связей между цепочками |
| `bendStiffness` | Mesh Cloth: сохранение угла между соседними треугольниками |
| `volumeStiffness` | Сохранение объёма замкнутых оболочек Mesh Cloth от 0 (выключено по умолчанию) до 1 |
| `backstopRadius`, `backstopDistance` | Mesh Cloth: шар за вершиной, в который она не заходит (0 — выключен) |
| `restoration`, `restorationTip` | возврат к анимированному углу и доля этой силы на кончиках |
| `restorationDamping` | какая часть возврата не превращается в скорость (меньше — пружинистее) |
| `angleLimit` | наибольший угол от анимированного направления, градусы (180 — без предела) |
| `tetherStretch`, `tetherCompression` | насколько цепочка может растянуться и сжаться относительно корня |
| `maxDistance` | наибольшее удаление от анимированной позиции, растёт к кончикам (0 — без предела) |
| `springStiffness`, `springLimit` | Bone Spring: сила пружины и наибольшее смещение |
| `springNormalRatio`, `springAxis` | доля предела вдоль оси кости (0 — вдоль оси не смещается) |
| `collisionMode` | None, Point (частицы) или Edge (также рёбра и внутренность граней) |
| `selfCollision` | не проходить сквозь себя |
| `thickness` | расстояние между поверхностями ткани (своей и перечисленных в Colliders) |
| `contactIterations`, `contactRelaxation` | Число проходов (1–12, обычно 3) и доля коррекции за проход (0,1–1, обычно 0,8) для самоколлизий и контактов тканей. При взаимном контакте используются максимум проходов и минимум доли для всей группы |
| `radius`, `radiusTip`, `friction` | радиус частиц у корней, его множитель на кончиках, трение о коллайдеры |
| `inertia`, `depthInertia` | какую часть движения объекта чувствует ткань; ослабление у корней |
| `movementSpeedLimit`, `rotationSpeedLimit` | движение объекта быстрее этого переносит ткань жёстко (м/с, °/с) |
| `particleSpeedLimit` | наибольшая скорость частицы |
| `teleportDistance`, `teleportAngle`, `teleportMode` | скачок объекта за кадр: Reset — заново из позы, Keep — перенести вместе с движением |
| `wind` | Сила ветра `WindZone`. На полотно ветер давит с обеих сторон по нормали к текущей поверхности, вдоль неё действует слабее |

```csharp
var cloth = gameObject.AddComponent<Cloth>();
cloth.rootBones = new[] { transform.Find("Hips/Spine/Head/Hair1")! };
cloth.colliders = new[] { gameObject };      // все коллайдеры ткани под персонажем
cloth.ApplyPreset(ClothPreset.Hair);
cloth.restoration = 0.2f;

cloth.AddVelocity(new float3(0, 0, -3f));    // толчок; ClothVelocityMode.Change заменяет скорость
cloth.ResetCloth();                          // заново из анимированной позы
cloth.blendWeight = 0.5f;

var cape = transform.Find("Rig/Cape")!.gameObject.AddComponent<Cloth>();
cape.clothType = ClothType.MeshCloth;
cape.pinHeight = 0.05f;
cape.colliders = new[] { gameObject, transform.Find("Rig/Skirt")!.gameObject };   // плащ не уходит в юбку
cape.selfCollision = true;

// Все части рубашки — одна ткань, самая большая сетка (полотно) основная.
var shirt = transform.Find("Rig/Shirt")!.gameObject;
var parts = shirt.GetComponentsInChildren<SkinnedMeshRenderer>().OrderByDescending(r => r.vertexCount).ToArray();
var top = shirt.AddComponent<Cloth>();
top.clothType = ClothType.MeshCloth;
top.targetRenderer = parts[0];
top.additionalRenderers = parts[1..];
```

Изменение режима, костей, связей, рендереров или закрепления начинает симуляцию заново; остальные параметры действуют
сразу. Инерцию и телепорт даёт движение объекта с компонентом, а не костей.

## UI Toolkit (`ZEngine.UIElements`)

Интерфейс описывается разметкой `.uxml` и стилями `.uss` (как в Unity UI Toolkit) и показывается компонентом
**UIDocument** (Source Asset — `.uxml`, Style Sheet — дополнительный `.uss`, Sorting Order, масштаб под экран).
Вёрстка — flexbox, стили — CSS-подобные селекторы (`Button`, `.class`, `#name`, `:hover`, `:active`, `:focus`,
`:checked`, `:disabled`), переменные `--name`/`var()` и переходы `transition`.

```xml
<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <ui:Style src="Menu.uss" />
    <ui:VisualElement class="menu">
        <ui:Label name="title" text="Main menu" />
        <ui:Button name="play" text="Play" />
        <ui:TextField name="player" label="Player" />
    </ui:VisualElement>
</ui:UXML>
```

```csharp
using ZEngine.UIElements;

public class Menu : MonoBehaviour
{
    public UIDocument document;          // или GetComponent<UIDocument>()
    public VisualTreeAsset rowTemplate;  // .uxml можно назначить в Inspector

    void Start()
    {
        VisualElement root = document.rootVisualElement;
        root.Q<Button>("play").clicked += () => Debug.Log("Play");
        root.Q<TextField>("player").RegisterValueChangedCallback(e => Debug.Log(e.newValue));
        root.RegisterCallback<KeyDownEvent>(e => { if (e.keyCode == KeyCode.Escape) e.StopPropagation(); });

        var box = new VisualElement();
        box.AddToClassList("card");
        box.style.width = 200;
        box.style.backgroundColor = Color.gray;
        root.Add(box);

        var items = new List<string> { "a", "b", "c" };
        var list = new ListView(items, 20, () => new Label(), (e, i) => ((Label)e).text = items[i]);
        list.selectionChanged += sel => Debug.Log(string.Join(",", sel));
        root.Add(list);
        root.schedule.Execute(() => box.ToggleInClassList("blink")).Every(500);
    }
}
```

События вызываются синхронно: `StopPropagation()` и `PreventDefault()` действуют, обработчики с
`TrickleDown.TrickleDown` получают событие на пути вниз. Доступны `PointerDown/Up/Move/Enter/Leave`, `Click`,
`Wheel`, `KeyDown/KeyUp`, `FocusIn/Out`, `ChangeEvent<T>`, `GeometryChanged`, `AttachToPanel`.

## Интерфейс (UI)

Элементы — обычные объекты с `RectTransform` под `Canvas`. Меню **GameObject → UI** создаёт Canvas, Panel, Text,
Image, Button, Toggle, Slider. Canvas масштабируется по размеру экрана (`ScaleWithScreenSize`), якоря и опорная
точка работают как в привычных системах. Текст рисуется встроенным шрифтом (Latin + кириллица) или любым `.ttf`
из проекта.

```csharp
using ZEngine;
using ZEngine.UI;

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

**Prefab Mode.** Двойной клик по префабу в Project (или «Open» в заголовке экземпляра) открывает его отдельно от
сцены: сцена откладывается, сверху Hierarchy и Scene появляется полоса «< Back | Сцена > Префаб» с кнопкой Save и
флажком Auto Save. При выходе сцена восстанавливается, экземпляры получают сохранённые правки. Play Mode в Prefab
Mode недоступен. Inspector ассетов (меш, материал, модель, префаб) показывает предпросмотр, который можно вращать мышью.

**Вложенные префабы и варианты.** Экземпляры других префабов внутри префаба остаются связанными со своими ассетами:
правка вложенного префаба доходит до всех экземпляров внешнего, а его локальные отличия хранятся как переопределения.
**Вариант** (Project → «Create Prefab Variant» или Hierarchy → «Save as Prefab Variant» на экземпляре) наследует
базовый префаб и хранит только отличия от него; изменения базы подхватываются вариантами и их экземплярами.

## Пакеты

`Packages/manifest.json` перечисляет зависимости проекта: `"com.zengine.motion": "1.1.0"` (из реестра),
`"file:../Shared/com.my.pkg"` (папка, используется на месте), `"file:../pkg.zip"` (архив),
`"https://host/repo.git#v1.0"` (Git; `?path=sub/folder` — пакет в подпапке репозитория). Папка
`Packages/<name>/` с `package.json` — встроенный (embedded) пакет. Реестры: офлайн-кэш редактора, `"registry"` и
`"scopedRegistries": [{"name", "url", "scopes": ["com.company"]}]` (папка или HTTP-адрес с `index.json`).

Пакет — папка с `package.json` (`name`, `version`, `displayName`, `description`, `author`, `license`, `zengine` —
минимальная версия редактора, `dependencies`, `samples`, `documentationUrl`), `Runtime/`, `Editor/`, `CHANGELOG.md`,
`Samples~/`. Скрипты пакетов компилируются вместе с проектом (папки `Editor` и `.asmdef` работают как в Assets).
**Window → Package Manager** показывает установленные и доступные пакеты, обновления, детали и образцы, ставит,
обновляет и удаляет пакеты и откатывает последнее изменение манифеста. Результат разрешения — `packages-lock.json`.

## Контроль версий

**Window → Version Control.** Выберите провайдер (Mode: Git) — настройка хранится в
`ProjectSettings/VersionControl.json`; проект внутри рабочей копии Git подключается автоматически. Окно показывает
ветку, изменённые файлы с diff, коммит выбранных (вместе с их `.meta`), откат (с подтверждением; добавленные файлы
только исключаются из Git), Pull/Push и историю. В Project у изменённых ассетов и папок значки (M — изменён,
+ — добавлен, ? — не в VCS, − — удалён, ! — конфликт, L — заблокирован), в Inspector — состояние, Revert, History и
Lock/Unlock (Git LFS). «Create Repository Here» создаёт репозиторий с правилами игнорирования Library/Temp/Logs.
Другие системы подключаются реализацией `zengine::VcsProvider` и `Vcs::Register`.

## Слои и физика

Имена слоёв — в Project Settings → *Tags & Layers*, гравитация и матрица столкновений — в *Physics*, шаг
физики — в *Time*. Запросы принимают маску слоёв (`1 << layer`) и флаг учёта триггеров.

Варианты `*All` возвращают все объекты на пути (ближайшее попадание на объект, по возрастанию расстояния, не более
256), `*NonAlloc` заполняют переданный массив. `RaycastBatch` выполняет набор лучей за один вызов и пишет
результат `i`‑й команды в `results[i]` (пустой `RaycastHit`, если попадания нет).

## Тайлмапы (`ZEngine.Tilemaps`)

**GameObject → 2D Object → Tilemap** создаёт Grid (прямоугольная, гексагональная или изометрическая сетка) и слой
Tilemap. Тайлы рисуются в окне **Window → Tile Palette**: выберите палитру (или создайте; перетащите в неё лист
спрайтов — он нарежется на тайлы), выделите тайл или блок тайлов и рисуйте в окне Scene. Инструменты: кисть `B`,
прямоугольник `U` (с Shift — стирает), заливка `G`, ластик `D`, пипетка `I`; `[` и `]` поворачивают кисть.
Тайл-ассеты (`.tile`, Project → Create → 2D) бывают простыми, с правилами (Rule Tile) и анимированными; правила
и кадры настраиваются в Inspector. Ячейки слоя хранятся в пространстве его объекта: смещение слоя смещает тайлы.

```csharp
using ZEngine.Tilemaps;

public class Digger : MonoBehaviour
{
    public Tilemap map;
    public TileBase rock;      // ассет .tile, назначается в Inspector

    void Start() => map.BoxFill(int3.zero, rock, -10, -5, 10, -1);
    void Update()
    {
        int3 cell = map.WorldToCell(transform.position + math.down());
        if (Input.GetKeyDown(KeyCode.Space) && map.GetTile(cell) == rock) map.SetTile(cell, null);
    }
}
```

`GetTile`, `HasTile`, `SetTiles`, `FloodFill`, `SwapTile`, `ClearAllTiles`, `cellBounds`, `GetUsedTilesCount`,
`SetColor`/`GetColor`, `SetTileOrientation`/`SetTransformMatrix` (поворот на 90° и отражения), `GetCellCenterWorld`,
`CellToWorld`. `Tile.Load("Assets/Tiles/Rock.tile")` загружает тайл, `Tile.Create(лист, столбцы, строки, кадр)` создаёт
тайл во время игры. С TilemapCollider2D ячейки становятся статическими 2D-коллайдерами (тип коллайдера задаёт тайл).

## 2D-физика

Отдельный мир Box2D в плоскости XY (ось Z — поворот): **Rigidbody2D**, коллайдеры **Box/Circle/Capsule/Polygon/Edge
Collider2D**, суставы `*Joint2D` и эффекторы `*Effector2D`. Коллайдеры без Rigidbody2D — статические; коллайдеры
дочерних объектов без собственного тела входят в тело родителя. Эффектор работает с коллайдером своего объекта,
отмеченным *Used By Effector* (Area/Point/Buoyancy — триггер, Surface/Platform — обычный коллайдер). Гравитация 2D —
Project Settings → *Physics*, матрица слоёв общая с 3D.

```csharp
public class Jumper : MonoBehaviour
{
    Rigidbody2D rb;
    void Start() => rb = GetComponent<Rigidbody2D>();
    void FixedUpdate()
    {
        bool grounded = Physics2D.Raycast(rb.position, new float2(0f, -1f), 0.6f, ~(1 << gameObject.layer));
        if (grounded && Input.GetKeyDown(KeyCode.Space)) rb.AddForce(new float2(0f, 1f) * 6f, ForceMode2D.Impulse);
    }
    void OnCollisionEnter2D(Collision2D c) => Debug.Log($"{c.gameObject.name}, нормаль {c.GetContact(0).normal}");
    void OnTriggerEnter2D(Collider2D other) => Destroy(other.gameObject);
}
```

Нормаль контакта направлена от другого объекта к получателю. Запросы (`Raycast`, `RaycastAll`, `Linecast`,
`OverlapCircle/Box/Point` и `*All`, `CircleCast`, `BoxCast`) по умолчанию не видят триггеры — `Physics2D.queriesHitTriggers`.

## Модели, частицы, спрайты, постобработка

* **Модели**: перетащите `.gltf`/`.glb`/`.fbx` в Project (или Assets → Import New Asset...) — формат импортируется
  автоматически; двойной клик (или
  «Instantiate», перетаскивание в Scene/Hierarchy) создаёт иерархию объектов с мешами, материалами, костями
  (`SkinnedMeshRenderer`) и `Animator` с первой анимацией. Подресурсы доступны в пикерах (`Модель/Меш`).
* **Подмеши и материалы.** У узла glTF с несколькими примитивами одной скелетной сетки один
  `SkinnedMeshRenderer`. Слоты идут в порядке импортированных примитивов, от нуля до `subMeshCount - 1`.
  `GetSubMeshVisible(i)` и `SetSubMeshVisible(i, visible)` управляют видимостью, включая тени.
  `GetSubMeshMaterial(i)` и `SetSubMeshMaterial(i, material)` читают и меняют ссылку на материал.
  Слот 0 использует `renderer.material`. Цвет слота (`GetSubMeshColor`, `SetSubMeshColor`) умножается
  на `renderer.color` и цвет материала. Исходный цвет слота белый. Индекс вне диапазона вызывает
  `ArgumentOutOfRangeException`.

  ```csharp
  // The clothing data supplies the covered skin slots and the fabric slot.
  foreach (int i in coveredSkinSlots)
      body.SetSubMeshVisible(i, !shirt.enabled);
  shirt.SetSubMeshColor(fabricSlot, new Color(0.12f, 0.35f, 0.85f));
  ```

  Кости, веса морфов и деформер общие для всех слотов. Скрытие сохраняет нумерацию вершин и треугольников.
  Ссылка на общую сетку имеет вид `<guid>#m0`. Ссылки на отдельные примитивы вида `<guid>#m0.1` продолжают
  работать. Сохранённые экземпляры остаются с прежней иерархией. Чтобы перейти на слоты, добавьте модель
  в сцену заново и перенесите обращения к дочерним рендерам на соответствующие индексы.
* **Морфы** (blend shapes, цели морфинга glTF): у `SkinnedMeshRenderer` свои веса у каждого экземпляра —
  `blendShapeCount`, `GetBlendShapeName(i)`, `GetBlendShapeIndex("Икры")` (−1, если такой нет),
  `GetBlendShapeWeight(i)`, `SetBlendShapeWeight(i, w)` и пачкой `SetBlendShapeWeights(span, start)` /
  `GetBlendShapeWeights(span, start)`. Вес 1 — цель целиком, допустимы отрицательные и больше 1 (в Unity шкала
  0..100). Экземпляр модели получает веса файла (`weights` узла или сетки). Веса, заданные в `Update` или
  `LateUpdate` (после анимации, например корректив по углу колена), видны в том же кадре. Морфы применяются на CPU
  перед скиннингом, к изображению и теням; у `MeshRenderer` их нет.
* **Деформер вершин** `SkinnedMeshRenderer` — для деформаций, которых нет в ключах формы (посадка одежды, расчётная
  сетка ткани): скрипт каждый кадр двигает несколько узлов, а движок разносит их смещения по вершинам.
  * Сетка рендера, как её импортировал движок (без морфов и костей, в его порядке вершин и осях — не в порядке файла
    модели): `vertexCount`, `indexCount`, `GetVertices(span, start)`, `GetNormals(span, start)`,
    `GetTriangles(span, start)` возвращают число записанных элементов.
  * Привязка, один раз: `SetDeformer(nodeCount, vertices, nodes, weights)` — запись `i` заставляет вершину
    `vertices[i]` следовать за узлом `nodes[i]` с весом `weights[i]`. Порядок записей любой, записи одной вершины и
    узла складываются, вершина без записей не движется. Узлов до 65536.
  * Каждый кадр: `SetDeformerOffsets(positions, normals, start)` — смещения узлов в пространстве сетки. Вершина
    сдвигается на сумму смещений своих узлов с их весами, после морфов и до костей. Нормали движок сам не
    пересчитывает: если они меняются, передайте смещения нормалей узлов (складываются так же, затем нормаль
    нормируется); без массива `normals` прежние смещения нормалей остаются.
  * `deformerNodeCount` (0 без деформера), `ClearDeformer()`.
  * Mesh Cloth добавляет свои смещения отдельным слоем и деформер скрипта не заменяет.
  * Деформер принадлежит рендеру и его нынешней сетке и живёт только во время игры: у копии объекта (`Instantiate`),
    после загрузки сцены и после смены сетки его нет. Границы объекта движок расширяет по наибольшему смещению.
  * Цена на сетке в 30 тыс. вершин с четырьмя узлами на вершину и 130 узлами — около 0,35 мс CPU за кадр, в котором
    смещения изменились (ноутбук, D3D12); без изменений — ничего.

  ```csharp
  var skin = GetComponent<SkinnedMeshRenderer>();
  var rest = new float3[skin.vertexCount];
  skin.GetVertices(rest);
  // Два узла: верх и низ сетки, веса по высоте.
  var vertices = new int[rest.Length * 2];
  var nodes = new int[rest.Length * 2];
  var weights = new float[rest.Length * 2];
  for (int v = 0; v < rest.Length; v++)
  {
      float t = math.saturate(rest[v].y);
      (vertices[2 * v], nodes[2 * v], weights[2 * v]) = (v, 0, 1f - t);
      (vertices[2 * v + 1], nodes[2 * v + 1], weights[2 * v + 1]) = (v, 1, t);
  }
  skin.SetDeformer(2, vertices, nodes, weights);
  skin.SetDeformerOffsets(new[] { float3.zero, new float3(0f, 0f, 0.1f) });
  ```
* **Второй UV** работает у `MeshRenderer` и `SkinnedMeshRenderer`. В `.mat` перечислите карты в
  `"uv1Maps": ["normalMap", ...]`. Доступны `albedoMap`, `normalMap`, `metallicRoughnessMap`,
  `occlusionMap`, `emissionMap`. Координаты лайтмапа независимы от UV материала. При импорте glTF
  сохраняются и `TEXCOORD_2` и выше. Standard одновременно читает UV0 и один дополнительный набор,
  при нескольких запрошенных наборах приоритет у младшего ненулевого номера.
* **Карты деталей** стандартного материала — вторая текстура того же назначения поверх основной (строчки, швы,
  поры): `detailAlbedoMap` (умножает альбедо на удвоенное значение, серый 0,5 (128) ничего не меняет),
  `detailNormalMap` с `detailNormalScale` и свой тайлинг `detailTiling`. По умолчанию они читают первую
  развёртку, а с `"detailMaps"` в `uv1Maps` — вторую (в инспекторе материала: Detail Maps → Detail UV). Так
  основная ткань может лежать на `TEXCOORD_0`, а строчки — на раскрое швов в `TEXCOORD_1`.
* **Частицы**: GameObject → Particle System; свойства — в Inspector, из скрипта: `Play()`, `Stop()`, `Emit(n)`,
  `emissionRate`, `startColor` и др.
* **Граф визуальных эффектов** (GPU-частицы, до миллионов): Create → Visual Effects → Visual Effect Graph создаёт
  `.vfx` и открывает окно графа — четыре контекста, как в Unity: Spawn (частиц в секунду, всплески по времени или
  по событию, события запуска и остановки), Initialize (ёмкость и блоки начальных значений: время жизни, позиция в
  сфере или коробке, скорость, цвет, размер), Update (гравитация, сила, сопротивление, турбулентность, отскок от
  плоскости, Collide with Depth Buffer — отскок от того, что видела камера в прошлом кадре; возраст и гибель —
  всегда) и Output (смешивание Alpha / Additive / Opaque, текстура, мировое или локальное пространство, Mesh — меш
  вместо квадов, Sort — от дальних к ближним, цвет и размер по времени жизни). Настройка блока — значение, открытое
  свойство графа или оператор (колонка слева: Add, Multiply, Lerp, Sine, Time, Random Range, Get Position, Particle
  Index и др.; входы оператора — тоже значения, свойства или другие операторы). Компонент
  `VisualEffect` проигрывает граф; из скрипта (`ZEngine.VFX`): `SetFloat/SetVector3/SetVector4/SetBool/SetInt`,
  `Get…`, `Has…`, `ResetOverride`, `SendEvent("OnHit")`, `Play()`, `Stop()`, `Reinit()`, `playRate`, `pause`.
  Симуляция и отрисовка — на GPU (вычислительные шейдеры), граф компилируется в HLSL и при сборке игры —
  заранее.
* **Спрайты**: GameObject → Sprite; `SpriteRenderer` поддерживает листы кадров (`columns/rows/frame`, свойство
  `frame` анимируется клипами), `sortingOrder`, `pointFilter`. В окне Scene включите «2D» для ортографического вида.
* **2D-освещение** (тот же единый пайплайн): компонент `Light2D` (`ZEngine.Rendering.Universal`) — `Global`
  (ровный свет), `Point` (внутренний и внешний радиус, внутренний и внешний угол конуса вдоль оси Y объекта, спад
  `falloffIntensity`) и `Sprite` (форма — текстура `lightCookieSprite` размером 100 пикселей на единицу, масштаб —
  объекта) и `Freeform` (многоугольник `SetShapePath(float3[])` в пространстве объекта светит ровно, снаружи свет
  гаснет на расстоянии `shapeLightFalloffSize`). `targetSortingLayers` — слои сортировки через запятую или `All`. Пока в кадре нет включённых 2D-источников,
  спрайты и тайлмапы рисуются без освещения, как раньше; с ними слой, на который светит хотя бы один источник,
  освещается суммой своих источников (темно там, куда свет не достаёт), остальные слои остаются неосвещёнными.
  Карта нормалей спрайта задаётся в инспекторе текстуры типа Sprite (вторичная текстура `_NormalMap`, как в Unity) и
  работает у источников с `normalMapQuality` не `Disabled` (`normalMapDistance` — высота источника над спрайтами).
  Тени: `ShadowCaster2D` на объекте (форма — прямоугольник его спрайта или `shapePath`) и `shadowsEnabled` /
  `shadowIntensity` у точечного или Freeform-источника (`ShadowCaster2D.SetShapePath` задаёт форму из скрипта); `selfShadows` — затенять ли объект собственной формой.
* **Постобработка**: компонент `PostProcess` на объекте камеры (экспозиция, тонмаппинг AgX по умолчанию / ACES Fitted / Reinhard, 6-уровневая пирамида bloom с подавлением Karis, экранные контактные тени, виньетка, цвет).
* **Сглаживание**: у камеры — `Camera.antiAliasing` (в инспекторе Antialiasing), по умолчанию `Default`: берётся
  настройка проекта (Project Settings → Graphics → Anti-aliasing, из скриптов `QualitySettings.antiAliasing`). Значения
  `AntiAliasingMode`:
  * `Default` у проекта (Auto) — SMAA у перспективных камер с автоматическим освещением, остальные без сглаживания;
  * `Off` — без сглаживания;
  * `FXAA` — самый дешёвый (0,12 мс GPU на 1080p, RTX 4050 Laptop), края объектов сглаживает слабее SMAA;
  * `SMAA` — своя реализация SMAA 1x уровня Medium (с поиском диагоналей и защитой мелкой шахматки): чище края объектов и тонкие детали,
    ровные участки не меняет (0,21 мс), но мелкую контрастную текстуру размывает сильнее FXAA, а на встроенной
    графике в браузере заметно дороже его; работает везде, годится для 2D;
  * `FastTAA` — лёгкое однопроходное временное сглаживание (с параметром резкости);
  * `TAA` — временное: AMD FSR 3.1.6 при полном разрешении по кадрам со сдвигом, восстанавливает тонкие линии
    (2,25 мс), резкость — FSR Sharpness. Векторы движения есть у мешей, инстансов, костей и камеры: на поверхностях,
    которые двигает только вершинный шейдер, возможен шлейф. Камеры, рисующие в текстуру, и отдельные области
    экрана хранят свою историю. При наложении поверх другой камеры используется FastTAA.
    В WebGL 2 и при захвате кадра применяется SMAA.
  * `MSAA4x` — четыре аппаратных сэмпла на пиксель для Forward на D3D12 и Vulkan. Поддерживает
    alpha-to-coverage на вырезных материалах. Для Deferred+, дополнительных целей G-buffer,
    чтения глубины или цвета в прозрачных материалах, команд камеры, захвата кадра, наложения
    и веб-бэкендов применяется SMAA.

  Для камер с одинаковой областью вывода в одном стеке FXAA и SMAA применяются после последнего наложения.
  Настройка проекта, кроме Auto, действует и на 2D-камеры, но не на камеры поверх чужого кадра (им — только своя).
  Выключенный `PostProcess` на камере отключает сглаживание при любых настройках. Апскейлинг FSR 3.1 — отдельная
  настройка: камеры экрана, очищающие цвет, он сглаживает сам (кроме WebGL 2), FXAA, SMAA и TAA к ним не добавляются,
  а `Off` и выключенный `PostProcess` его не отключают.
* **Апскейлинг** (Project Settings → Upscaling): сцена рисуется в разрешении Render Scale (0.25–1) от окна и
  поднимается билинейно или AMD FidelityFX Super Resolution 1 (FSR Sharpness — резкость); UI — в полном разрешении.
  Dynamic resolution (`dynamicResolution`, включено по умолчанию): где плеер знает время GPU на кадр (сейчас —
  WebGPU), он опускает масштаб ниже Render Scale (не ниже 0,5), пока GPU не успевает 60 кадров в секунду, и
  возвращает, когда запас появляется; без апскейлинга кадр поднимает FSR 1. С FSR 3.1 и в `--bench` масштаб не меняется.
* **Стриминг мипов** (Project Settings → Texture Streaming, флаг Streaming Mipmaps в настройках импорта текстуры):
  на GPU у текстуры только уровни, нужные объектам по их размеру на экране, в пределах бюджета памяти; из скриптов —
  `QualitySettings.streamingMipmapsActive`, `streamingMipmapsMemoryBudget` (МБ), `streamingMipmapsMaxLevelReduction`
  и счётчики `Texture.currentTextureMemory`, `Texture.streamingTextureCount` и другие (в байтах, по последнему виду).
* **Режимы экрана и курсор**: `Screen.fullScreen`, `Screen.fullScreenMode` (`FullScreenMode`: `ExclusiveFullScreen`, `FullScreenWindow`, `MaximizedWindow`, `Windowed`), `Screen.currentResolution`, `Screen.resolutions`, `Screen.SetResolution(w, h, mode, refreshRate)` и `Cursor.lockState` / `Cursor.visible`.
* **Профилирование (`ZEngine.Profiling`)**: `Profiler` (`BeginSample`/`EndSample`, `SetCounter`/`GetCounter`, `enabled`, `DeepEnabled`, счётчики управляемой кучи), `ProfilerMarker` (`Begin`/`End`/`Auto()`), `CustomSampler` и `ProfilerRecorder` (`StartNew(category, name)` — категории `Render`, `Scripts`, `Memory`, `Physics`, `Audio`, `Internal`, `Custom`).

```csharp
using ZEngine;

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
