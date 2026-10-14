# Жизненный цикл скрипта

## Сообщения MonoBehaviour

Редактор находит методы по имени. Параметры не нужны (кроме столкновений и триггеров), модификатор доступа — любой.

| Сообщение | Когда вызывается |
|---|---|
| `Awake()` | Один раз при создании компонента, до `Start` и после восстановления ссылок на поля |
| `OnEnable()` | Каждый раз, когда компонент или объект становится активным |
| `Start()` | Перед первым `Update` (может быть `IEnumerator` — тогда выполняется как корутина) |
| `FixedUpdate()` | С фиксированным шагом физики (`Time.fixedDeltaTime`) |
| `Update()` | Раз в кадр |
| `LateUpdate()` | Раз в кадр после всех `Update` |
| `OnDisable()` | Компонент или объект выключен |
| `OnDestroy()` | Объект или компонент уничтожается |
| `OnCollisionEnter(Collision)` / `OnCollisionExit(Collision)` | Начало и конец контакта 3D-коллайдеров |
| `OnTriggerEnter(Collider)` / `OnTriggerExit(Collider)` | Вход в триггер и выход из него |
| `OnCollisionEnter2D(Collision2D)` / `OnCollisionExit2D(Collision2D)` | То же для 2D-физики |
| `OnTriggerEnter2D(Collider2D)` / `OnTriggerExit2D(Collider2D)` | То же для 2D-триггеров |
| `OnDrawGizmos()` / `OnDrawGizmosSelected()` | Рисование гизмо в окне Scene (только редактор) |

События клипов анимации вызывают методы скриптов объекта аниматора по имени — параметр метода может быть
`AnimationEvent`, `string`, `float`, `int` или отсутствовать.

```csharp
using PrismEngine;

public class Lifecycle : MonoBehaviour
{
    void Awake()      { Debug.Log("Awake: ссылки на свои компоненты"); }
    void OnEnable()   { Debug.Log("OnEnable: подписки на события"); }
    void Start()      { Debug.Log("Start: ссылки на другие объекты"); }
    void FixedUpdate() { /* физика */ }
    void Update()     { /* логика */ }
    void LateUpdate() { /* камера следует за целью */ }
    void OnDisable()  { Debug.Log("OnDisable: отписки"); }
    void OnDestroy()  { Debug.Log("OnDestroy: освободить ресурсы"); }
}
```

> **Чего нет.** Сообщения `OnGUI`, `OnValidate`, `OnApplicationQuit`, `OnMouseDown`, `OnCollisionStay` и
> `OnTriggerStay` для игровых скриптов не вызываются. Для выхода из приложения подпишитесь через
> `[RuntimeInitializeOnLoadMethod]` / `[OnExitingPlayMode]`.

> **Исключения.** Ошибка в любом из сообщений перехватывается, пишется в Console вместе со стеком вызовов
> (клик переходит к строке), а остальные скрипты продолжают работать.

## Порядок выполнения скриптов

* Атрибут `[DefaultExecutionOrder(n)]` или **Project Settings → Script Execution Order** — чем меньше число, тем раньше.
* `[ExecuteAlways]` (синоним `[ExecuteInEditMode]`) — скрипт работает и в режиме редактирования;
  `Application.isPlaying` при этом `false`.
* `[RequireComponent(typeof(T))]` — добавляет зависимый компонент и запрещает его удаление.
* `[DisallowMultipleComponent]` — запрещает несколько экземпляров на объекте.

```csharp
using PrismEngine;

[DefaultExecutionOrder(-100)]          // выполняется раньше остальных
[RequireComponent(typeof(Rigidbody))]
[DisallowMultipleComponent]
public class GameBootstrap : MonoBehaviour
{
    void Awake() => Debug.Log("Первым в кадре");
}
```

## Статические точки входа

Статические методы без параметров с атрибутами жизненного цикла вызываются при загрузке и перезагрузке кода.
Атрибуты `RuntimeInitializeOnLoad` и `OnEnteringPlayMode` / `OnExitingPlayMode` лежат в `PrismEngine`, остальные — в
`PrismEngine.Scripting.LifecycleManagement`.

| Атрибут | Когда |
|---|---|
| [[CodeLifecycle-OnCodeDeinitializingAttribute\|`[OnCodeDeinitializing]`]] | Перед сохранением состояния объектов для перезагрузки |
| [[CodeLifecycle-OnCodeUnloadingAttribute\|`[OnCodeUnloading]`]] | Непосредственно перед выгрузкой старого кода |
| [[CodeLifecycle-OnCodeLoadedAttribute\|`[OnCodeLoaded]`]] | После загрузки кода (старт редактора/плеера, каждая перезагрузка) |
| [[CodeLifecycle-OnCodeInitializingAttribute\|`[OnCodeInitializing]`]] | После восстановления объектов |
| [[CodeLifecycle-OnExitingEditModeAttribute\|`[OnExitingEditMode]`]] / [[CodeLifecycle-OnEnteringEditModeAttribute\|`[OnEnteringEditMode]`]] | Переходы редактора из Edit mode и обратно |
| [[OnEnteringPlayModeAttribute\|`[OnEnteringPlayMode]`]] / [[OnExitingPlayModeAttribute\|`[OnExitingPlayMode]`]] | Вход в Play (после отключения Edit-объектов) и выход |
| [[RuntimeInitializeOnLoadMethodAttribute\|`[RuntimeInitializeOnLoadMethod]`]] | Инициализация при старте игры; задаётся [[RuntimeInitializeLoadType]] |

```csharp
using PrismEngine;
using PrismEngine.Scripting.LifecycleManagement;

static class Boot
{
    [OnCodeLoaded]
    static void Loaded() => Debug.Log("код загружен");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void BeforeScene() => Debug.Log("до загрузки сцены");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void AfterScene() => Debug.Log("после загрузки сцены");
}
```

### Порядок событий при входе в Play и выходе

```text
Вход:  OnExitingEditMode → OnCodeDeinitializing → OnCodeUnloading → OnCodeLoaded → OnCodeInitializing
       → OnEnteringPlayMode → RuntimeInitializeOnLoadMethod (SubsystemRegistration, AfterAssembliesLoaded,
         BeforeSplashScreen, BeforeSceneLoad) → Awake / OnEnable
       → RuntimeInitializeOnLoadMethod (AfterSceneLoad) → Start
Выход: OnExitingPlayMode → OnDisable / OnDestroy → OnEnteringEditMode
```

`[InitializeOnLoad]` и `[InitializeOnLoadMethod]` работают, но помечены устаревшими (предупреждение компилятора) —
используйте `[OnCodeInitializing]`.

## Изменения скриптов во время Play

В **Preferences → Script changes while playing** выбирается поведение:

| Вариант | Что происходит |
|---|---|
| **Recompile and continue playing** (по умолчанию) | Работающие скрипты переключаются на новый код; сериализуемые поля сохраняются, вызываются `OnDisable` → `OnEnable`, `Awake`/`Start` не повторяются; корутины и несериализуемое состояние теряются |
| Stop playing | Остановить Play и пересобрать |
| Recompile after finished playing | Перекомпилировать после выхода из Play |

**Project Settings → Reset script statics on Play** перезагружает сборки при каждом входе в Play — статические поля
начинаются заново (на CoreCLR это ≈ 5 мс).

См. также: [[Guide-Assemblies|Сборки и горячая перезагрузка]].
