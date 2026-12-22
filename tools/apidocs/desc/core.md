@@ ZEngine.Object
# abstract class Object
summary: Базовый класс всех объектов движка: `GameObject`, компонентов и ресурсов. Задаёт имя, идентификатор экземпляра, создание копий (`Instantiate`), уничтожение (`Destroy`) и поиск объектов сцены.
remarks: Уничтоженный объект сравнивается с `null` как равный (`obj == null` даёт `true`), а в условии `if (obj)` считается `false`, хотя ссылка на C#-обёртку остаётся валидной. Оператор `?.` и `??` это правило не учитывают — для проверки используйте `==` или `if (obj)`.
example: Создание и удаление копий
```csharp
using ZEngine;

public class Spawner : MonoBehaviour
{
    public GameObject prefab;      // объект сцены или префаб, назначенный в Inspector
    public float lifetime = 3f;

    void Update()
    {
        if (!Input.GetKeyDown(KeyCode.Space)) return;

        // Копия появляется в позиции спавнера и через lifetime секунд удаляется.
        GameObject clone = Instantiate(prefab, transform.position, transform.rotation);
        if (clone != null) Destroy(clone, lifetime);
    }
}
```
example: Поиск объектов и проверка на уничтоженный объект
```csharp
using ZEngine;

public class Finder : MonoBehaviour
{
    public Rigidbody body;

    void Start()
    {
        Camera cam = FindFirstObjectByType<Camera>();
        Debug.Log("Камера: " + (cam != null ? cam.name : "нет"));

        // Все источники света, включая неактивные объекты.
        foreach (Light l in FindObjectsByType<Light>(FindObjectsInactive.Include, FindObjectsSortMode.None))
            Debug.Log(l.name);
    }

    void Update()
    {
        if (!body) return;          // не назначен или уже уничтожен
        body.AddForce(math.up());
    }
}
```
members:
# protected Object()
.ctor: Защищённый конструктор: объекты создаются движком (через `new GameObject(...)`, `AddComponent`, `Instantiate`), а не напрямую.
# public abstract string name { get; set; }
name: Имя объекта. Для компонента это имя его `GameObject`.
# public int GetInstanceID()
GetInstanceID: Возвращает числовой идентификатор экземпляра, уникальный среди живых объектов сцены.
# public static bool operator ==(Object? a, Object? b)
operator Equality: Сравнивает два объекта. Уничтоженный объект и `null` считаются равными; иначе объекты равны, если это один и тот же экземпляр.
# public static bool operator !=(Object? a, Object? b)
operator Inequality: Обратное к `==`: `true`, если объекты различаются (с учётом правила «уничтоженный равен `null`»).
# public static implicit operator bool(Object? o)
operator Implicit: Неявное приведение к `bool`: `true`, если ссылка не `null` и объект ещё существует. Позволяет писать `if (obj)`.
# public override bool Equals(object? obj)
Equals: Равенство по тем же правилам, что и оператор `==`.
# public override int GetHashCode()
GetHashCode: Возвращает хэш-код, совпадающий с идентификатором экземпляра.
# public override string ToString()
ToString: Возвращает строку вида `Имя (ТипКласса)`.
# public static void Destroy(Object? obj)
# public static void Destroy(Object? obj, float delay)
Destroy: Уничтожает `GameObject` вместе с дочерними объектами или удаляет компонент. Объект сцены удаляется в конце текущего кадра, компонент — сразу. С `delay` > 0 уничтожение откладывается на указанное число секунд (по `Time.time`); при `delay` <= 0 выполняется сразу. `null` игнорируется, компонент `Transform` удалить нельзя.
# public static void DestroyImmediate(Object? obj)
DestroyImmediate: Уничтожает объект. В текущей реализации ведёт себя как `Destroy` без задержки: `GameObject` удаляется в конце кадра.
# public static GameObject? Instantiate(GameObject original)
# public static GameObject? Instantiate(GameObject original, Transform? parent)
# public static GameObject? Instantiate(GameObject original, float3 position, quaternion rotation, Transform? parent = null)
# public static T? Instantiate<T>(T original) where T : Component
# public static T? Instantiate<T>(T original, Transform? parent) where T : Component
# public static T? Instantiate<T>(T original, float3 position, quaternion rotation, Transform? parent = null) where T : Component
Instantiate: Создаёт копию объекта вместе с дочерними объектами и компонентами и возвращает её (`null`, если оригинал `null` или уничтожен). Варианты: без параметров — копия в корне сцены с позой оригинала; `parent` — копия становится дочерней; `position, rotation` — копия помещается в заданную мировую позицию и поворот (при необходимости под `parent`). Для компонента копируется весь его объект, возвращается соответствующий компонент копии. Скрипты копии доступны сразу (`GetComponent<T>()` после `Instantiate`); у активной копии `Awake`/`OnEnable` выполняются до возврата, у неактивной (копия неактивного шаблона) — при `SetActive(true)`.
# public static T[] FindObjectsByType<T>(FindObjectsSortMode sortMode) where T : Component
# public static T[] FindObjectsByType<T>(FindObjectsInactive findObjectsInactive, FindObjectsSortMode sortMode) where T : Component
# public static T[] FindObjectsByType<T>() where T : Component
FindObjectsByType: Возвращает все компоненты типа `T` в сцене. `FindObjectsInactive.Exclude` пропускает неактивные в иерархии объекты, `Include` их учитывает; `FindObjectsSortMode.InstanceID` сортирует по идентификатору экземпляра. Перегрузка без параметров учитывает и неактивные объекты и не сортирует; перегрузка только с `sortMode` — только активные.
# public static T? FindFirstObjectByType<T>(FindObjectsInactive findObjectsInactive) where T : Component
# public static T? FindFirstObjectByType<T>() where T : Component
FindFirstObjectByType: Возвращает первый найденный компонент типа `T` или `null`. Перегрузка с `FindObjectsInactive` позволяет включить неактивные объекты; перегрузка без параметров ищет среди всех объектов, включая неактивные.
# public static T? FindAnyObjectByType<T>() where T : Component
# public static T? FindAnyObjectByType<T>(FindObjectsInactive findObjectsInactive) where T : Component
FindAnyObjectByType: Возвращает какой-либо компонент типа `T` или `null`. Без аргумента ищет только среди активных объектов; с `FindObjectsInactive.Include` — среди всех.
# public static T? FindObjectOfType<T>() where T : Component
# public static T? FindObjectOfType<T>(bool includeInactive) where T : Component
FindObjectOfType: Возвращает первый найденный компонент типа `T` или `null`. По умолчанию неактивные объекты не учитываются; `includeInactive: true` включает их.
# public static T[] FindObjectsOfType<T>() where T : Component
# public static T[] FindObjectsOfType<T>(bool includeInactive) where T : Component
FindObjectsOfType: Возвращает все компоненты типа `T` в сцене (без сортировки). По умолчанию неактивные объекты не учитываются; `includeInactive: true` включает их.
GetEntityId: Возвращает типизированный идентификатор `EntityId` объекта.
DontDestroyOnLoad: Помечает объект так, чтобы он не уничтожался при загрузке новой сцены в режиме `LoadSceneMode.Single`.

@@ ZEngine.GameObject
# sealed class GameObject : Object
summary: Объект сцены — контейнер компонентов с именем, тегом, слоем и состоянием активности. Положение в иерархии задаёт его `Transform`.
remarks: Объект создаётся в корне сцены активным, с тегом `Untagged` и слоем 0. `Find`, `FindWithTag` и `FindGameObjectsWithTag` учитывают только объекты, активные в иерархии.
example: Создание объекта из кода
```csharp
using ZEngine;

public class Builder : MonoBehaviour
{
    void Start()
    {
        // Шар с физикой над сценой.
        GameObject ball = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        ball.name = "Ball";
        ball.transform.position = new float3(0f, 5f, 0f);
        Rigidbody rb = ball.AddComponent<Rigidbody>();
        rb.mass = 2f;

        // Пустой объект сразу с нужным компонентом.
        var lamp = new GameObject("Lamp", typeof(Light));
        lamp.GetComponent<Light>().intensity = 2f;
        lamp.transform.SetParent(transform, false);
    }
}
```
example: Поиск и сообщения
```csharp
using ZEngine;

public class Alarm : MonoBehaviour
{
    void Start()
    {
        GameObject door = GameObject.Find("Door");
        if (door != null) door.SetActive(false);

        foreach (GameObject enemy in GameObject.FindGameObjectsWithTag("Enemy"))
            enemy.SendMessage("OnAlarm");   // вызовет OnAlarm() у скриптов врага
    }
}
```
members:
# public GameObject()
# public GameObject(string name)
# public GameObject(string name, params Type[] components)
.ctor: Создаёт новый активный объект в корне сцены. Без имени получает имя `GameObject`; перегрузка с `components` сразу добавляет компоненты указанных типов.
# public override string name { get; set; }
name: Имя объекта.
# public string tag { get; set; }
tag: Тег объекта (строка). Новый объект получает тег `Untagged`.
# public int layer { get; set; }
layer: Номер слоя объекта (0–31); используется масками физики, камер и матрицей столкновений.
# public bool activeSelf { get; }
activeSelf: `true`, если объект включён сам по себе (флаг `SetActive`), независимо от родителей.
# public bool activeInHierarchy { get; }
activeInHierarchy: `true`, если объект и все его родители активны, то есть он реально участвует в сцене.
# public Transform transform { get; }
transform: Компонент `Transform` объекта (есть у любого объекта).
# public GameObject gameObject { get; }
gameObject: Возвращает сам объект (для единообразия с `Component.gameObject`).
# public void SetActive(bool value)
SetActive: Включает или выключает объект. Выключенный объект и его потомки не получают `Update` и не отрисовываются. В Play скрипты объекта и потомков получают `Awake`/`OnEnable` (при включении) или `OnDisable` (при выключении) до возврата из `SetActive`; `Start` — перед ближайшим `Update`.
# public bool CompareTag(string t)
CompareTag: Возвращает `true`, если тег объекта равен `t`.
# public T? GetComponent<T>() where T : Component
# public Component? GetComponent(Type type)
GetComponent: Возвращает первый компонент указанного типа (включая наследников) или `null`, если такого нет. Вариант с `Type` возвращает `Component`.
# public T[] GetComponents<T>() where T : Component
# public Component[] GetComponents(Type type)
GetComponents: Возвращает все компоненты указанного типа (включая наследников) в порядке их расположения на объекте; пустой массив, если их нет.
# public bool TryGetComponent<T>(out T? component) where T : Component
TryGetComponent: Пытается получить компонент типа `T`; возвращает `true` и записывает его в `component`, иначе `false` и `null`.
# public T? GetComponentInChildren<T>() where T : Component
# public T? GetComponentInChildren<T>(bool includeInactive) where T : Component
# public Component? GetComponentInChildren(Type type, bool includeInactive = false)
GetComponentInChildren: Ищет компонент на этом объекте, затем среди потомков (в глубину). Перегрузка без параметров не проверяет активность. С `includeInactive: false` неактивные объекты и их потомки пропускаются; `true` — ищет среди всех.
# public T? GetComponentInParent<T>() where T : Component
# public T? GetComponentInParent<T>(bool includeInactive) where T : Component
# public Component? GetComponentInParent(Type type, bool includeInactive = false)
GetComponentInParent: Ищет компонент на этом объекте, затем у предков вверх по иерархии. Перегрузка без параметров не проверяет активность. С `includeInactive: false` неактивные объекты пропускаются.
# public T[] GetComponentsInChildren<T>(bool includeInactive = false) where T : Component
GetComponentsInChildren: Возвращает компоненты типа `T` этого объекта и всех потомков в порядке обхода в глубину. По умолчанию неактивные объекты (вместе с их потомками) пропускаются.
# public T[] GetComponentsInParent<T>(bool includeInactive = false) where T : Component
GetComponentsInParent: Возвращает компоненты типа `T` этого объекта и его предков, начиная с ближайшего. По умолчанию неактивные объекты пропускаются.
# public T AddComponent<T>() where T : Component
# public Component AddComponent(Type type)
AddComponent: Добавляет компонент указанного типа и возвращает его. Для скриптов (`MonoBehaviour`) создаёт экземпляр и добавляет требуемые `[RequireComponent]`. Для UI-компонентов при необходимости сначала добавляется `RectTransform`. Для типа, который нельзя добавить из кода, выбрасывает `ArgumentException`.
# public void BroadcastMessage(string methodName, object? value = null)
BroadcastMessage: Вызывает метод `methodName` у скриптов этого объекта и всех его потомков. Метод может быть любой видимости, без параметров или с одним параметром, подходящим по типу к `value`. Если подходящего метода нет, ничего не происходит.
# public void SendMessageUpwards(string methodName, object? value = null)
SendMessageUpwards: Вызывает метод `methodName` у скриптов этого объекта и всех его предков (правила поиска метода те же, что у `SendMessage`).
# public void SendMessage(string methodName, object? value = null)
SendMessage: Вызывает метод `methodName` у всех скриптов этого объекта, включая выключенные. Неактивному объекту сообщение не доставляется. Метод может быть любой видимости, без параметров или с одним параметром, тип которого подходит к `value`. Отсутствие подходящего метода не считается ошибкой.
# public static GameObject? Find(string name)
Find: Возвращает первый активный в иерархии объект с точным именем `name` или `null`. Поиск идёт по всей сцене; пути с `/` не поддерживаются (для пути используйте `Transform.Find`).
# public static GameObject? FindWithTag(string tag)
FindWithTag: Возвращает первый активный в иерархии объект с указанным тегом или `null`.
# public static GameObject[] FindGameObjectsWithTag(string tag)
FindGameObjectsWithTag: Возвращает все активные в иерархии объекты с указанным тегом; пустой массив, если таких нет.
# public static GameObject CreatePrimitive(PrimitiveType type)
CreatePrimitive: Создаёт готовый примитив (меш и коллайдер подходящей формы) с именем по типу, например `Cube`.

@@ ZEngine.Component
# class Component : Object
summary: Базовый класс всего, что можно прикрепить к `GameObject`: встроенных компонентов (`Transform`, `Rigidbody`, `Camera`…) и пользовательских скриптов.
remarks: Методы поиска компонентов делегируют вызовы объекту `gameObject`, поэтому ведут себя так же, как одноимённые методы `GameObject`. `Component.name` и `tag` — это имя и тег объекта, а не отдельного компонента.
example: Доступ к соседним компонентам
```csharp
using ZEngine;

public class Health : MonoBehaviour
{
    Rigidbody body;
    Light[] lights;

    void Awake()
    {
        body = GetComponent<Rigidbody>();                    // null, если компонента нет
        lights = GetComponentsInChildren<Light>(true);       // включая неактивные дочерние объекты

        if (TryGetComponent<MeshRenderer>(out var mr))
            mr.color = Color.red;
    }

    void OnTriggerEnter(Collider other)
    {
        if (other.CompareTag("Damage")) SendMessage("OnHit", 10);
    }
}
```
members:
# public Component()
.ctor: Создаёт обёртку компонента. Компоненты не создаются напрямую: используйте `GameObject.AddComponent`.
# public GameObject gameObject { get; }
gameObject: `GameObject`, к которому прикреплён компонент.
# public Transform transform { get; }
transform: `Transform` объекта, к которому прикреплён компонент.
# public override string name { get; set; }
name: Имя объекта, на котором находится компонент; присваивание переименовывает объект.
# public string tag { get; set; }
tag: Тег объекта, на котором находится компонент.
# public bool CompareTag(string t)
CompareTag: Возвращает `true`, если тег объекта равен `t`.
# public T? GetComponent<T>() where T : Component
# public Component? GetComponent(Type t)
GetComponent: Возвращает компонент указанного типа с того же объекта или `null`. См. `GameObject.GetComponent`.
# public T[] GetComponents<T>() where T : Component
# public Component[] GetComponents(Type type)
GetComponents: Возвращает все компоненты указанного типа с того же объекта. См. `GameObject.GetComponents`.
# public T? GetComponentInChildren<T>() where T : Component
# public T? GetComponentInChildren<T>(bool includeInactive) where T : Component
# public Component? GetComponentInChildren(Type type, bool includeInactive = false)
GetComponentInChildren: Ищет компонент на своём объекте и среди потомков. Параметр `includeInactive` управляет учётом неактивных объектов (см. `GameObject.GetComponentInChildren`).
# public T? GetComponentInParent<T>() where T : Component
# public T? GetComponentInParent<T>(bool includeInactive) where T : Component
# public Component? GetComponentInParent(Type type, bool includeInactive = false)
GetComponentInParent: Ищет компонент на своём объекте и у предков. Параметр `includeInactive` управляет учётом неактивных объектов.
# public bool TryGetComponent<T>(out T? component) where T : Component
TryGetComponent: Пытается получить компонент типа `T` с того же объекта; возвращает `true` при успехе.
# public T[] GetComponentsInChildren<T>(bool includeInactive = false) where T : Component
GetComponentsInChildren: Возвращает компоненты типа `T` своего объекта и всех потомков; `includeInactive` включает неактивные объекты.
# public T[] GetComponentsInParent<T>(bool includeInactive = false) where T : Component
GetComponentsInParent: Возвращает компоненты типа `T` своего объекта и предков, начиная с ближайшего; `includeInactive` включает неактивные объекты.
# public void SendMessage(string methodName, object? value = null)
SendMessage: Вызывает метод `methodName` у скриптов того же объекта (см. `GameObject.SendMessage`).
# public void BroadcastMessage(string methodName, object? value = null)
BroadcastMessage: Вызывает метод `methodName` у скриптов объекта и всех его потомков.
# public void SendMessageUpwards(string methodName, object? value = null)
SendMessageUpwards: Вызывает метод `methodName` у скриптов объекта и всех его предков.

@@ ZEngine.Behaviour
# class Behaviour : Component
summary: Компонент, который можно включать и выключать (`enabled`). Базовый класс скриптов и многих встроенных компонентов (`Camera`, `Light`, `MeshRenderer`, `Animator`…).
members:
# public Behaviour()
.ctor: Создаёт обёртку компонента; используйте `GameObject.AddComponent`.
# public bool enabled { get; set; }
enabled: Включён ли компонент. Выключенный скрипт не получает `Update`, а компонент не оказывает своего действия (например, `MeshRenderer` не рисуется). У скрипта на активном объекте включение сразу вызывает `OnEnable`, выключение — `OnDisable`; `Start` — перед ближайшим `Update`.
# public bool isActiveAndEnabled { get; }
isActiveAndEnabled: `true`, если компонент включён (`enabled`) и его объект активен в иерархии.

@@ ZEngine.MonoBehaviour
# class MonoBehaviour : Behaviour
summary: Базовый класс пользовательских скриптов. Наследник прикрепляется к `GameObject`, его публичные поля и поля с `[SerializeField]` видны в Inspector, а методы с особыми именами вызываются движком.
remarks: Сообщения ищутся по имени (методы могут быть `private`): `Awake`, `OnEnable`, `Start` (может возвращать `IEnumerator` — тогда выполняется как корутина), `Update`, `LateUpdate`, `FixedUpdate`, `OnDisable`, `OnDestroy`, `OnCollisionEnter/Exit(Collision)`, `OnTriggerEnter/Exit(Collider)` и их 2D-варианты `OnCollisionEnter2D/Exit2D(Collision2D)`, `OnTriggerEnter2D/Exit2D(Collider2D)`. Других сообщений Unity (`OnGUI`, `OnValidate`, `OnApplicationQuit`, `OnMouseDown` и т. п.) нет. Как в Unity, экземпляр скрипта существует и на неактивном объекте, и в выключенном компоненте (его находят `GetComponent` и ссылки в полях): `Awake` вызывается, когда объект становится активным (даже если скрипт выключен), `OnEnable` и `Start` — когда активны и объект, и скрипт. Исключения из сообщений перехватываются и пишутся в Console. Корутины продвигаются вместе с `Update` скрипта.
example: Корутина и включение/выключение
```csharp
using System.Collections;
using ZEngine;

public class Blinker : MonoBehaviour
{
    public float interval = 0.5f;
    Coroutine routine;

    void OnEnable() => routine = StartCoroutine(Blink());
    void OnDisable() => StopCoroutine(routine);

    IEnumerator Blink()
    {
        var mr = GetComponent<MeshRenderer>();
        while (true)
        {
            mr.enabled = !mr.enabled;
            yield return new WaitForSeconds(interval);
        }
    }
}
```
example: Отложенные вызовы Invoke
```csharp
using ZEngine;

public class Bomb : MonoBehaviour
{
    void Start()
    {
        InvokeRepeating(nameof(Tick), 1f, 0.5f);   // первый раз через 1 с, затем каждые 0.5 с
        Invoke(nameof(Explode), 3f);
    }

    void Tick() => Debug.Log("тик " + Time.time);

    void Explode()
    {
        CancelInvoke(nameof(Tick));
        Destroy(gameObject);
    }
}
```
members:
# public MonoBehaviour()
.ctor: Создаёт обёртку скрипта. Экземпляры создаёт движок при добавлении скрипта на объект; не вызывайте `new` для наследников.
# public Coroutine StartCoroutine(IEnumerator routine)
StartCoroutine: Запускает корутину и возвращает `Coroutine`, который можно передать в `StopCoroutine` или `yield return`. Корутина привязана к этому скрипту и прекращается при его уничтожении. Бросает `InvalidOperationException`, если скрипт не запущен.
# public void StopCoroutine(Coroutine? co)
StopCoroutine: Останавливает корутину, возвращённую `StartCoroutine`. `null` игнорируется.
# public void StopAllCoroutines()
StopAllCoroutines: Останавливает все корутины этого скрипта.
# public void Invoke(string methodName, float time)
Invoke: Вызывает метод по имени (без параметров, любой видимости) один раз через `time` секунд (по масштабируемому времени). Если метода нет, пишет ошибку в Console.
# public void InvokeRepeating(string methodName, float time, float repeatRate)
InvokeRepeating: Вызывает метод по имени через `time` секунд, затем повторяет каждые `repeatRate` секунд, пока не будет вызван `CancelInvoke`.
# public void CancelInvoke()
# public void CancelInvoke(string methodName)
CancelInvoke: Отменяет отложенные вызовы `Invoke` и `InvokeRepeating`: все у скрипта или только для метода `methodName`.
# public bool IsInvoking(string methodName)
# public bool IsInvoking()
IsInvoking: Возвращает `true`, если есть ожидающий вызов `Invoke`/`InvokeRepeating`: для метода `methodName` или для любого метода (без аргумента).
# public static void print(object? message)
print: Выводит сообщение в Console (эквивалент `Debug.Log`).

@@ ZEngine.Transform
# sealed class Transform : Component
summary: Положение, поворот и масштаб объекта, а также его место в иерархии родитель—потомки. Есть у каждого `GameObject`.
remarks: `Transform` перечисляется в `foreach` как набор прямых дочерних `Transform`. `localToWorldMatrix` строится из мировых позиции, поворота и `lossyScale`, поэтому не передаёт перекос при несоразмерном масштабе родителей. Методы с `Span` не выделяют память; результат можно писать в тот же буфер.
example: Движение и поворот
```csharp
using ZEngine;

public class Mover : MonoBehaviour
{
    public float speed = 5f;         // единиц в секунду
    public float turnSpeed = 90f;    // градусов в секунду

    void Update()
    {
        float h = Input.GetAxis("Horizontal");
        float v = Input.GetAxis("Vertical");

        // Вперёд по локальной оси Z и поворот вокруг мировой оси Y.
        transform.Translate(0f, 0f, v * speed * Time.deltaTime, Space.Self);
        transform.Rotate(math.up(), h * turnSpeed * Time.deltaTime, Space.World);
    }
}
```
example: Иерархия и орбита
```csharp
using ZEngine;

public class Orbit : MonoBehaviour
{
    public Transform center;
    public float degreesPerSecond = 30f;

    void Start()
    {
        foreach (Transform child in transform)
            Debug.Log("потомок: " + child.name);

        Transform muzzle = transform.Find("Gun/Muzzle");   // путь через /
        if (muzzle != null) muzzle.SetParent(center, true); // мировая поза сохраняется
    }

    void Update()
    {
        if (center == null) return;
        transform.RotateAround(center.position, math.up(), degreesPerSecond * Time.deltaTime);
        transform.LookAt(center);
    }
}
```
members:
# public Transform()
.ctor: Создаёт обёртку компонента; `Transform` создаётся вместе с `GameObject` и добавлять его отдельно не нужно.
# public float3 position { get; set; }
position: Позиция в мировых координатах.
# public float3 localPosition { get; set; }
localPosition: Позиция относительно родителя (в мировых координатах, если родителя нет).
# public quaternion rotation { get; set; }
rotation: Поворот в мировых координатах (кватернион).
# public quaternion localRotation { get; set; }
localRotation: Поворот относительно родителя.
# public float3 localScale { get; set; }
localScale: Масштаб относительно родителя.
# public float3 lossyScale { get; }
lossyScale: Приблизительный глобальный масштаб (только чтение); при поворотах и неравномерном масштабе родителей не точен.
# public float3 eulerAngles { get; set; }
eulerAngles: Поворот в мировых координатах в виде углов Эйлера в градусах.
# public float3 localEulerAngles { get; set; }
localEulerAngles: Поворот относительно родителя в виде углов Эйлера в градусах.
# public float3 forward { get; set; }
forward: Направление локальной оси Z в мировых координатах. Присваивание разворачивает объект так, чтобы он смотрел вдоль заданного вектора (верх — `math.up()`).
# public float3 right { get; }
right: Направление локальной оси X в мировых координатах.
# public float3 up { get; }
up: Направление локальной оси Y в мировых координатах.
# public Transform? parent { get; set; }
parent: Родительский `Transform` или `null` для корневого объекта. Присваивание равно `SetParent(value, true)`: мировая поза объекта сохраняется.
# public Transform root { get; }
root: Корневой `Transform` иерархии (сам объект, если родителя нет).
# public int childCount { get; }
childCount: Количество прямых потомков.
# public float4x4 localToWorldMatrix { get; }
localToWorldMatrix: Матрица перехода из локального пространства в мировое (позиция, поворот и `lossyScale`).
# public float4x4 worldToLocalMatrix { get; }
worldToLocalMatrix: Матрица перехода из мирового пространства в локальное (обратная к `localToWorldMatrix`).
# public Transform GetChild(int index)
GetChild: Возвращает потомка по индексу (0…`childCount`-1). Индекс вне диапазона вызывает исключение.
# public int GetSiblingIndex()
GetSiblingIndex: Возвращает порядковый индекс объекта среди потомков того же родителя (или среди корневых объектов).
# public Transform? Find(string childName)
Find: Ищет прямого потомка по имени; строка вида `a/b/c` проходит вниз по цепочке имён. Возвращает `null`, если не найден. Учитывает и неактивные объекты.
# public bool IsChildOf(Transform? parent)
IsChildOf: Возвращает `true`, если `parent` — этот же объект либо один из его предков.
# public void SetSiblingIndex(int index)
SetSiblingIndex: Перемещает объект на позицию `index` среди потомков родителя (отрицательное значение считается нулём).
# public void SetAsFirstSibling()
SetAsFirstSibling: Перемещает объект на первое место среди потомков родителя.
# public void SetAsLastSibling()
SetAsLastSibling: Перемещает объект на последнее место среди потомков родителя.
# public void DetachChildren()
DetachChildren: Отсоединяет всех потомков от этого объекта; они становятся корневыми и сохраняют мировую позу.
# public void SetPositionAndRotation(float3 position, quaternion rotation)
SetPositionAndRotation: Задаёт мировые позицию и поворот за один вызов.
# public void GetPositionAndRotation(out float3 position, out quaternion rotation)
GetPositionAndRotation: Возвращает мировые позицию и поворот через `out`-параметры.
# public void SetLocalPositionAndRotation(float3 localPosition, quaternion localRotation)
SetLocalPositionAndRotation: Задаёт локальные позицию и поворот за один вызов.
# public void GetLocalPositionAndRotation(out float3 localPosition, out quaternion localRotation)
GetLocalPositionAndRotation: Возвращает локальные позицию и поворот через `out`-параметры.
# public float3 TransformDirection(float x, float y, float z)
# public float3 TransformDirection(float3 d)
TransformDirection: Переводит направление из локального пространства в мировое. Учитывает только поворот: масштаб и позиция не применяются.
# public float3 TransformPoint(float x, float y, float z)
# public float3 TransformPoint(float3 p)
TransformPoint: Переводит точку из локального пространства в мировое с учётом позиции, поворота и масштаба.
# public float3 InverseTransformDirection(float x, float y, float z)
# public float3 InverseTransformDirection(float3 d)
InverseTransformDirection: Переводит направление из мирового пространства в локальное (только поворот).
# public float3 InverseTransformPoint(float x, float y, float z)
# public float3 InverseTransformPoint(float3 p)
InverseTransformPoint: Переводит точку из мирового пространства в локальное. Ось с нулевым масштабом даёт 0.
# public void TransformPoints(ReadOnlySpan<float3> positions, Span<float3> transformedPositions)
TransformPoints: Переводит массив точек из локального пространства в мировое (пакетный вариант `TransformPoint`). Обрабатывается меньшая из длин буферов.
# public void InverseTransformPoints(ReadOnlySpan<float3> positions, Span<float3> transformedPositions)
InverseTransformPoints: Переводит массив точек из мирового пространства в локальное.
# public void TransformVectors(ReadOnlySpan<float3> vectors, Span<float3> transformedVectors)
TransformVectors: Переводит массив векторов из локального пространства в мировое с учётом поворота и масштаба (без смещения).
# public void InverseTransformVectors(ReadOnlySpan<float3> vectors, Span<float3> transformedVectors)
InverseTransformVectors: Переводит массив векторов из мирового пространства в локальное с учётом поворота и масштаба.
# public void TransformDirections(ReadOnlySpan<float3> directions, Span<float3> transformedDirections)
TransformDirections: Переводит массив направлений из локального пространства в мировое (только поворот, длины сохраняются).
# public void InverseTransformDirections(ReadOnlySpan<float3> directions, Span<float3> transformedDirections)
InverseTransformDirections: Переводит массив направлений из мирового пространства в локальное (только поворот).
# public void SetParent(Transform? p, bool worldPositionStays = true)
SetParent: Делает `p` родителем объекта (`null` — корневой объект). При `worldPositionStays` = `true` мировая поза сохраняется (локальные значения пересчитываются), при `false` сохраняются локальные значения.
# public void Translate(float3 translation, Space relativeTo = Space.Self)
# public void Translate(float x, float y, float z, Space relativeTo = Space.Self)
Translate: Сдвигает объект на вектор `translation` (либо на `x, y, z`). В `Space.Self` (по умолчанию) сдвиг задаётся в локальных осях объекта, в `Space.World` — в мировых.
# public void Rotate(float3 eulers, Space relativeTo = Space.Self)
# public void Rotate(float x, float y, float z, Space relativeTo = Space.Self)
# public void Rotate(float3 axis, float angle, Space relativeTo = Space.Self)
Rotate: Поворачивает объект. `eulers` (или `x, y, z`) — углы Эйлера в градусах; вариант `axis, angle` — поворот на `angle` градусов вокруг оси. В `Space.Self` (по умолчанию) поворот применяется в локальных осях, в `Space.World` — в мировых.
# public void RotateAround(float3 point, float3 axis, float angle)
RotateAround: Поворачивает объект вокруг мировой точки `point` по мировой оси `axis` на `angle` градусов, меняя и позицию, и поворот.
# public void LookAt(float3 worldPosition, float3 worldUp)
# public void LookAt(float3 worldPosition)
# public void LookAt(Transform target)
LookAt: Поворачивает объект так, чтобы ось `forward` смотрела на цель (мировая точка или `Transform`). `worldUp` задаёт направление «вверх» (по умолчанию `math.up()`). Если цель совпадает с позицией объекта, ничего не меняется.
# public float3 TransformVector(float3 v)
TransformVector: Переводит вектор из локального пространства в мировое с учётом поворота и масштаба (без смещения).
# public float3 InverseTransformVector(float3 v)
InverseTransformVector: Переводит вектор из мирового пространства в локальное с учётом поворота и масштаба.
# public IEnumerator GetEnumerator()
GetEnumerator: Перечисляет прямых потомков (`Transform`) в порядке их индексов; позволяет писать `foreach (Transform child in transform)`.

@@ ZEngine.Coroutine
# sealed class Coroutine : YieldInstruction
summary: Дескриптор запущенной корутины — результат `MonoBehaviour.StartCoroutine`. Его можно передать в `StopCoroutine` или вернуть через `yield return` для ожидания завершения.
members:

@@ ZEngine.YieldInstruction
# class YieldInstruction
summary: Базовый класс инструкций ожидания корутин: `WaitForSeconds`, `WaitUntil`, `WaitWhile`, `WaitForEndOfFrame`, `WaitForFixedUpdate`, `Coroutine`, `AsyncOperation`.
remarks: Корутина — метод, возвращающий `IEnumerator`. Поддерживаются ожидания: `yield return null` (до следующего кадра), `WaitForSeconds` (по масштабируемому времени), `WaitUntil`, `WaitWhile`, вложенная `Coroutine` и `AsyncOperation`. `WaitForEndOfFrame` и `WaitForFixedUpdate` фактически работают как ожидание следующего кадра. Вложенный `IEnumerator` напрямую не поддерживается — оберните его в `StartCoroutine`.
example: Последовательность ожиданий
```csharp
using System.Collections;
using ZEngine;

public class Intro : MonoBehaviour
{
    IEnumerator Start()
    {
        yield return StartCoroutine(Countdown(3));           // дождаться вложенной корутины
        Debug.Log("Старт! Нажмите пробел");
        yield return new WaitUntil(() => Input.GetKeyDown(KeyCode.Space));
        yield return null;                                    // один кадр
        Debug.Log("Поехали");
    }

    IEnumerator Countdown(int seconds)
    {
        for (int i = seconds; i > 0; i--)
        {
            Debug.Log(i);
            yield return new WaitForSeconds(1f);
        }
    }
}
```
members:
# public YieldInstruction()
.ctor: Создаёт пустую инструкцию ожидания (для собственных наследников); сама по себе ожидания не задаёт.

@@ ZEngine.WaitForSeconds
# sealed class WaitForSeconds : YieldInstruction
summary: Приостанавливает корутину на заданное число секунд игрового времени (с учётом `Time.timeScale`).
remarks: Счётчик оставшегося времени хранится в самом объекте, поэтому один экземпляр нельзя использовать повторно (кэшировать): создавайте `new WaitForSeconds(...)` при каждом `yield return`.
example: Пауза в корутине
```csharp
using System.Collections;
using ZEngine;

public class Flash : MonoBehaviour
{
    public Light lamp;

    IEnumerator Start()
    {
        lamp.enabled = true;
        yield return new WaitForSeconds(0.2f);
        lamp.enabled = false;
    }
}
```
members:
# public WaitForSeconds(float seconds)
.ctor: Создаёт ожидание на `seconds` секунд.

@@ ZEngine.WaitForEndOfFrame
# sealed class WaitForEndOfFrame : YieldInstruction
summary: Инструкция ожидания «до конца кадра».
remarks: В текущей реализации не отличается от `yield return null`: корутина продолжится в следующем кадре, а не после отрисовки текущего.
members:
# public WaitForEndOfFrame()
.ctor: Создаёт инструкцию ожидания.

@@ ZEngine.WaitForFixedUpdate
# sealed class WaitForFixedUpdate : YieldInstruction
summary: Инструкция ожидания «до следующего шага физики».
remarks: В текущей реализации не отличается от `yield return null`: корутина продолжится в следующем кадре, а не после шага `FixedUpdate`.
members:
# public WaitForFixedUpdate()
.ctor: Создаёт инструкцию ожидания.

@@ ZEngine.WaitUntil
# sealed class WaitUntil : YieldInstruction
summary: Приостанавливает корутину, пока заданное условие не станет `true`.
remarks: Условие проверяется один раз за кадр, начиная со следующего кадра после `yield return`.
members:
# public WaitUntil(Func<bool> predicate)
.ctor: Создаёт ожидание с условием `predicate`; корутина продолжится, когда оно вернёт `true`.

@@ ZEngine.WaitWhile
# sealed class WaitWhile : YieldInstruction
summary: Приостанавливает корутину, пока заданное условие остаётся `true`.
remarks: Условие проверяется один раз за кадр, начиная со следующего кадра после `yield return`.
members:
# public WaitWhile(Func<bool> predicate)
.ctor: Создаёт ожидание с условием `predicate`; корутина продолжится, когда оно вернёт `false`.

@@ ZEngine.AsyncOperation
# class AsyncOperation : YieldInstruction
summary: Операция, которая завершается позже: её можно ожидать через `yield return` в корутине, через `await` или подпиской на событие `completed`.
remarks: Базовый экземпляр считается завершённым сразу (`isDone` = `true`); реальные операции (например, `WebRequest.SendWebRequest`) переопределяют `isDone` и `progress`. `priority` и `allowSceneActivation` хранят значения, но в текущей реализации на выполнение операций не влияют.
example: Ожидание асинхронной операции
```csharp
using System.Collections;
using ZEngine;

public class Waiter : MonoBehaviour
{
    public IEnumerator Watch(AsyncOperation op)
    {
        while (!op.isDone)
        {
            Debug.Log($"Готово: {op.progress:P0}");
            yield return null;
        }
        Debug.Log("Завершено");
    }

    public void Subscribe(AsyncOperation op) => op.completed += o => Debug.Log("completed");
}
```
members:
# public AsyncOperation()
.ctor: Создаёт операцию, которая считается завершённой.
# public virtual bool isDone { get; }
isDone: `true`, когда операция завершена.
# public virtual float progress { get; }
progress: Прогресс от 0 до 1.
# public int priority { get; set; }
priority: Приоритет операции (хранится, на выполнение не влияет).
# public bool allowSceneActivation { get; set; }
allowSceneActivation: Разрешение активировать сцену по готовности (хранится, на выполнение не влияет).
# public event Action<AsyncOperation> completed
completed: Событие, вызываемое в главном потоке по завершении операции; если операция уже завершена — подписчик вызывается сразу.
# public AsyncOperation.Awaiter GetAwaiter()
GetAwaiter: Возвращает объект ожидания, позволяющий писать `await operation`.

@@ ZEngine.AsyncOperation.Awaiter
# NESTED struct AsyncOperation.Awaiter
summary: Структура-ожидатель, которая делает `AsyncOperation` пригодной для `await`. Напрямую не используется.
members:
IsCompleted: `true`, если операция уже завершена.
GetResult: Завершает ожидание; результата не возвращает.
OnCompleted: Регистрирует продолжение, которое будет вызвано по завершении операции.

@@ ZEngine.AssetObject
# abstract class AssetObject : Object
summary: Базовый класс объектов-ресурсов (`Mesh`, `Texture2D`, `Material`, `TextAsset`), не являющихся объектами сцены. Такой объект существует, пока на него есть ссылки.
members:
# protected AssetObject()
.ctor: Защищённый конструктор для наследников.
# public override string name { get; set; }
name: Имя ресурса (пустая строка по умолчанию; `null` заменяется пустой строкой).

@@ ZEngine.Scene
# struct Scene
summary: Описание загруженной сцены: имя, путь к файлу и индекс в Build Settings.
members:
# public string name
name: Имя сцены (имя файла без расширения).
# public string path
path: Путь к файлу сцены относительно проекта.
# public int buildIndex
buildIndex: Индекс сцены в Build Settings или -1, если сцены нет в сборке.
# public bool IsValid()
IsValid: Возвращает `true`, если путь сцены задан (сцена существует).

@@ ZEngine.SceneManager
# static class SceneManager
summary: Загрузка сцен и сведения об активной сцене.
remarks: `LoadScene` не загружает сцену мгновенно: загрузка выполняется в конце текущего кадра, вся текущая сцена заменяется новой. В Edit mode вызов ничего не делает. Загрузка поверх текущей сцены (additive) и асинхронная загрузка не поддерживаются.
example: Перезапуск и смена сцены
```csharp
using ZEngine;

public class LevelFlow : MonoBehaviour
{
    void Update()
    {
        if (Input.GetKeyDown(KeyCode.R))
            SceneManager.LoadScene(SceneManager.GetActiveScene().name);   // перезапуск уровня

        if (Input.GetKeyDown(KeyCode.N))
        {
            int next = SceneManager.GetActiveScene().buildIndex + 1;
            if (next < SceneManager.sceneCountInBuildSettings) SceneManager.LoadScene(next);
        }
    }
}
```
members:
# public static int sceneCountInBuildSettings { get; }
sceneCountInBuildSettings: Количество включённых сцен в Build Settings.
# public static Scene GetActiveScene()
GetActiveScene: Возвращает описание текущей сцены.
# public static string GetScenePathByBuildIndex(int buildIndex)
GetScenePathByBuildIndex: Возвращает путь к сцене по индексу в Build Settings (пустая строка, если индекса нет).
# public static void LoadScene(int buildIndex)
# public static void LoadScene(string nameOrPath)
LoadScene: Загружает сцену по индексу Build Settings или по имени/пути. Имя без `/` ищется сначала среди сцен сборки, затем как `Assets/Scenes/<имя>.scene`; расширение `.scene` добавляется при необходимости. Неизвестный индекс пишет ошибку в Console.

@@ ZEngine.Application
# static class Application
summary: Сведения о приложении и управление им: состояние запуска, пути, параметры проекта, частота кадров и выход.
example: Выход и частота кадров
```csharp
using ZEngine;

public class AppSettings : MonoBehaviour
{
    void Start()
    {
        Application.targetFrameRate = 60;
        Debug.Log($"{Application.productName} {Application.version}, данные: {Application.persistentDataPath}");
    }

    void Update()
    {
        if (Input.GetKeyDown(KeyCode.Escape)) Application.Quit();
    }
}
```
members:
# public static bool isPlaying { get; }
isPlaying: `true` в режиме Play (в том числе на паузе) и в плеере, `false` в Edit mode редактора.
# public static bool isBatchMode { get; }
isBatchMode: `true` в серверных сборках и пакетных запусках без окна, графики и звука.
# public static bool isEditor { get; }
isEditor: `true`, если код выполняется внутри редактора.
# public static int targetFrameRate { get; set; }
targetFrameRate: Ограничение частоты кадров; значение <= 0 снимает ограничение (вертикальная синхронизация всё равно может ограничивать). По умолчанию -1 (без ограничения).
# public static string dataPath { get; }
dataPath: Путь к папке `Assets` проекта.
# public static string persistentDataPath { get; }
persistentDataPath: Путь к папке пользовательских данных приложения (там же хранится файл `PlayerPrefs`).
# public static string productName { get; }
productName: Название продукта из настроек проекта.
# public static string companyName { get; }
companyName: Название компании из настроек проекта.
# public static string version { get; }
version: Версия приложения из настроек проекта.
# public static void Quit()
Quit: Запрашивает завершение приложения; в редакторе останавливает режим Play.

@@ ZEngine.Time
# static class Time
summary: Игровое время: время с начала Play, длительность кадра и шага физики, масштаб времени.
remarks: `deltaTime` ограничен 0.1 с (до применения `timeScale`), чтобы долгие кадры не приводили к скачкам. На паузе в редакторе время не идёт. При остановке Play `timeScale` возвращается к 1. Значения `time` и производные хранятся в `float`, поэтому на очень долгих сессиях теряют точность.
example: Замедление времени
```csharp
using ZEngine;

public class SlowMo : MonoBehaviour
{
    void Update()
    {
        if (Input.GetKeyDown(KeyCode.T))
            Time.timeScale = Time.timeScale < 1f ? 1f : 0.2f;   // замедление / нормальная скорость

        // Не зависит от timeScale: работает и при паузе (timeScale = 0).
        transform.Rotate(0f, 90f * Time.unscaledDeltaTime, 0f);
    }
}
```
members:
# public static float time { get; }
time: Время в секундах с начала Play с учётом `timeScale`.
# public static float deltaTime { get; }
deltaTime: Длительность последнего кадра в секундах с учётом `timeScale` (не больше 0.1 с до масштабирования).
# public static float fixedDeltaTime { get; }
fixedDeltaTime: Шаг физики и `FixedUpdate` в секундах (из настроек проекта).
# public static int frameCount { get; }
frameCount: Номер текущего кадра с начала Play.
# public static float unscaledDeltaTime { get; }
unscaledDeltaTime: Длительность последнего кадра в секундах без учёта `timeScale`.
# public static float timeScale { get; set; }
timeScale: Масштаб игрового времени: 1 — обычная скорость, 0 — остановка, меньше 1 — замедление. Отрицательные значения заменяются нулём.
# public static float fixedTime { get; }
fixedTime: Время последнего шага физики в секундах (растёт на `fixedDeltaTime` за каждый `FixedUpdate`).
# public static float fixedUnscaledDeltaTime { get; }
fixedUnscaledDeltaTime: Шаг физики без учёта `timeScale`; совпадает с `fixedDeltaTime`.
# public static float unscaledTime { get; }
unscaledTime: Реальное время в секундах с начала Play без учёта `timeScale` и пауз.
# public static float timeSinceLevelLoad { get; }
timeSinceLevelLoad: Время с загрузки сцены; в текущей реализации совпадает с `time`.
# public static float smoothDeltaTime { get; }
smoothDeltaTime: Сглаженная длительность кадра; в текущей реализации совпадает с `deltaTime`.
# public static double timeAsDouble { get; }
timeAsDouble: Значение `time` в `double` (точность — как у `float`).
# public static float realtimeSinceStartup { get; }
realtimeSinceStartup: Реальное время в секундах с запуска процесса.
# public static float captureDeltaTime { get; set; }
captureDeltaTime: Для записи кадров: если больше 0, каждый кадр продвигает игровое время ровно на это значение, сколько бы он ни занял на самом деле (кадры записи идут с постоянным шагом). 0 (по умолчанию) — реальное время. Сбрасывается при выходе из Play.
# public static int captureFramerate { get; set; }
captureFramerate: То же, что `captureDeltaTime`, в кадрах в секунду: 30 задаёт шаг 1/30 с, 0 выключает.

@@ ZEngine.ScreenCapture
# static class ScreenCapture
summary: Снимки игрового экрана в PNG.
remarks: Снимок пишется после отрисовки текущего кадра (вместе с UI). В редакторе снимается окно Game (пока оно скрыто, запрос ждёт); в плеере — кадр игры. Для записи последовательности кадров задайте `Time.captureFramerate` и снимайте каждый кадр, либо запустите плеер с `--record <папка>`.
example: Снимок по клавише
```csharp
using ZEngine;

public class Screenshotter : MonoBehaviour
{
    int n;

    void Update()
    {
        if (Input.GetKeyDown(KeyCode.F12))
            ScreenCapture.CaptureScreenshot($"Screenshots/shot_{++n}.png");
    }
}
```
members:
# public static void CaptureScreenshot(string filename, int superSize = 1)
CaptureScreenshot: Записывает следующий отрисованный кадр в PNG-файл `filename`. Относительный путь берётся от папки проекта в редакторе и от рабочей папки в плеере; недостающие папки создаются. `superSize` больше 1 не поддерживается (предупреждение, снимок в 1x). Выделенный сервер ничего не рисует и файлов не пишет.

@@ ZEngine.Debug
# static class Debug
summary: Вывод сообщений в Console редактора и отладочная отрисовка линий в сценах.
remarks: К сообщениям `Log*` добавляется стек вызовов скриптов (файл и строка). Сообщения об ошибках и исключения в тестах проваливают тест, если не ожидаются через `LogAssert.Expect`.
example: Логи и отладочные линии
```csharp
using ZEngine;

public class Probe : MonoBehaviour
{
    void Update()
    {
        Debug.DrawRay(transform.position, transform.forward * 5f, Color.green);   // один кадр
        Debug.DrawLine(transform.position, float3.zero, Color.yellow, 2f);         // 2 секунды

        if (Physics.Raycast(transform.position, transform.forward, out RaycastHit hit, 5f))
            Debug.Log($"Луч попал в {hit.gameObject.name}");

        Debug.Assert(Time.timeScale > 0f, "timeScale = 0");
    }
}
```
members:
# public static void Log(object? message)
Log: Выводит информационное сообщение (`message.ToString()`; `null` выводится как `null`).
# public static void LogWarning(object? message)
LogWarning: Выводит предупреждение.
# public static void LogError(object? message)
LogError: Выводит сообщение об ошибке.
# public static void LogException(Exception e)
LogException: Выводит исключение со стеком вызовов как ошибку уровня «exception».
# public static void LogFormat(string format, params object[] args)
LogFormat: Выводит информационное сообщение, форматируя строку через `string.Format`.
# public static void LogWarningFormat(string format, params object[] args)
LogWarningFormat: Выводит предупреждение, форматируя строку через `string.Format`.
# public static void LogErrorFormat(string format, params object[] args)
LogErrorFormat: Выводит сообщение об ошибке, форматируя строку через `string.Format`.
# public static void Assert(bool condition, string? message = null)
Assert: Если `condition` равно `false`, выводит ошибку `Assertion failed` с необязательным `message`. Выполнение не прерывается.
# public static void DrawLine(float3 start, float3 end, Color? color = default, float duration = 0f)
DrawLine: Рисует линию между двумя мировыми точками в окнах Scene и Game на `duration` секунд (0 — один кадр). Цвет по умолчанию — белый.
# public static void DrawRay(float3 start, float3 dir, Color? color = default, float duration = 0f)
DrawRay: Рисует луч от `start` в направлении и на длину вектора `dir` (линия от `start` до `start + dir`).

@@ ZEngine.Screen
# static class Screen
summary: Размер игрового экрана и управление разрешением.
members:
# public static int width { get; }
width: Ширина игрового экрана в пикселях.
# public static int height { get; }
height: Высота игрового экрана в пикселях.
# public static bool fullScreen { set; }
fullScreen: Включает или выключает полноэкранный режим (только запись). Действует в автономном плеере; Game view редактора это значение игнорирует.
# public static void SetResolution(int width, int height, bool fullscreen)
SetResolution: Запрашивает разрешение окна `width`×`height` и полноэкранный режим (`bool` или `FullScreenMode`). Действует в автономном плеере; в редакторе игнорируется.
safeArea: Безопасная прямоугольная область экрана в пикселях.
fullScreenMode: Режим окна игры (`ExclusiveFullScreen`, `FullScreenWindow`, `MaximizedWindow`, `Windowed`).
currentResolution: Текущее разрешение и частота обновления активного монитора.
resolutions: Список поддерживаемых разрешений монитора.

@@ ZEngine.Cursor
# static class Cursor
summary: Видимость и блокировка системного курсора мыши.
remarks: В редакторе запросы игры применяются, только пока Game view в фокусе; нажатие Esc снимает блокировку и возвращает курсор. При остановке Play курсор восстанавливается.
example: Управление камерой от первого лица
```csharp
using ZEngine;

public class MouseLook : MonoBehaviour
{
    public float sensitivity = 0.15f;
    float pitch;

    void Start()
    {
        Cursor.lockState = CursorLockMode.Locked;
        Cursor.visible = false;
    }

    void Update()
    {
        float yaw = Input.GetAxis("Mouse X") * sensitivity;
        pitch = math.clamp(pitch - Input.GetAxis("Mouse Y") * sensitivity, -85f, 85f);
        transform.localRotation = quaternion.Euler(math.radians(new float3(pitch, 0f, 0f)));
        transform.parent?.Rotate(0f, yaw, 0f);
    }
}
```
members:
# public static bool visible { get; set; }
visible: Показывается ли курсор (по умолчанию `true`).
# public static CursorLockMode lockState { get; set; }
lockState: Режим блокировки курсора (по умолчанию `CursorLockMode.None`).

@@ ZEngine.CursorLockMode
# enum CursorLockMode
summary: Режим блокировки курсора мыши.
members:
# None = 0
None: Курсор свободен.
# Locked = 1
Locked: Курсор заперт в окне и возвращается в его центр каждый кадр (удобно для управления камерой мышью).
# Confined = 2
Confined: Курсор не выходит за границы окна, но свободно двигается внутри.

@@ ZEngine.PlayerPrefs
# static class PlayerPrefs
summary: Постоянное хранилище пар «ключ — значение», которое сохраняется между запусками (хранится в файле `prefs.json` в `Application.persistentDataPath`).
remarks: Числа хранятся как `float`, поэтому целые значения по модулю больше 16 777 216 теряют точность. Чтение значения другого типа возвращает значение по умолчанию. Данные записываются на диск при выходе из Play и при вызове `Save`.
example: Лучший результат
```csharp
using ZEngine;

public class Score : MonoBehaviour
{
    int score;

    public void Add(int points)
    {
        score += points;
        if (score > PlayerPrefs.GetInt("best", 0))
        {
            PlayerPrefs.SetInt("best", score);
            PlayerPrefs.Save();
        }
    }

    void Start() => Debug.Log("Рекорд: " + PlayerPrefs.GetInt("best"));
}
```
members:
# public static bool HasKey(string key)
HasKey: Возвращает `true`, если ключ существует.
# public static float GetFloat(string key, float defaultValue = 0f)
GetFloat: Возвращает число по ключу или `defaultValue`, если ключа нет или значение не число.
# public static int GetInt(string key, int defaultValue = 0)
GetInt: Возвращает целое по ключу или `defaultValue`, если ключа нет или значение не число.
# public static string GetString(string key, string defaultValue = "")
GetString: Возвращает строку по ключу или `defaultValue`, если ключа нет или значение не строка.
# public static void SetFloat(string key, float value)
SetFloat: Записывает число по ключу.
# public static void SetInt(string key, int value)
SetInt: Записывает целое по ключу (хранится как число с плавающей точкой).
# public static void SetString(string key, string value)
SetString: Записывает строку по ключу.
# public static void DeleteKey(string key)
DeleteKey: Удаляет ключ.
# public static void DeleteAll()
DeleteAll: Удаляет все ключи.
# public static void Save()
Save: Немедленно записывает хранилище на диск.

@@ ZEngine.SystemInfo
# static class SystemInfo
summary: Сведения о системе, на которой запущено приложение.
members:
# public static bool supportsComputeShaders { get; }
supportsComputeShaders: `true`, если поддерживаются вычислительные шейдеры (`ComputeShader`).
# public static string operatingSystem { get; }
operatingSystem: Строка версии операционной системы.
# public static int processorCount { get; }
processorCount: Количество логических процессоров.
supportsRayTracing: `true`, если графическое устройство поддерживает трассировку лучей.
supportsInlineRayTracing: `true`, если устройство поддерживает inline ray tracing (`RayQuery` / `TraceRayInline`).
supportsRayTracingShaders: `true`, если поддерживаются шейдеры `.raytrace`.

@@ ZEngine.QualitySettings
# static class QualitySettings
summary: Настройки качества, доступные из скриптов.
members:
# public static int vSyncCount { get; set; }
vSyncCount: Вертикальная синхронизация: 0 — выключена, любое другое значение — включена (по умолчанию 1).
antiAliasing: Глобальный режим сглаживания проекта (`Off`, `FXAA`, `SMAA`, `FastTAA`, `TAA` или `Default`).
streamingMipmapsActive: Включает или выключает стриминг мип-уровней текстур.
streamingMipmapsMemoryBudget: Бюджет памяти GPU для стриминга мип-уровней в мегабайтах.
streamingMipmapsMaxLevelReduction: Максимальное число отбрасываемых старших мип-уровней при нехватке бюджета.

@@ ZEngine.Input
# static class Input
summary: Классический опрос ввода: клавиатура, мышь, оси, геймпад (через `KeyCode.JoystickButton*` и оси), касания и перо.
remarks: В редакторе ввод передаётся игре, только пока окно Game в фокусе и Play не на паузе; иначе все состояния возвращают `false`/0. Координаты мыши и касаний — в пикселях игрового экрана с началом в левом нижнем углу. Для действий, карт и перепривязки используйте `ZEngine.InputSystem`.
example: Перемещение клавишами и мышью
```csharp
using ZEngine;

public class Walker : MonoBehaviour
{
    public float speed = 4f;

    void Update()
    {
        // Оси "Horizontal"/"Vertical": WASD, стрелки или левый стик геймпада, со сглаживанием.
        float3 move = new float3(Input.GetAxis("Horizontal"), 0f, Input.GetAxis("Vertical"));
        transform.Translate(move * (speed * Time.deltaTime), Space.World);

        if (Input.GetKeyDown(KeyCode.Space)) Debug.Log("прыжок");
        if (Input.GetKey(KeyCode.LeftShift)) speed = 8f; else speed = 4f;

        if (Input.GetMouseButtonDown(0))
        {
            Ray ray = Camera.main.ScreenPointToRay(Input.mousePosition);
            Debug.Log("клик, луч из " + ray.origin);
        }
    }
}
```
example: Касания
```csharp
using ZEngine;

public class TouchDrag : MonoBehaviour
{
    void Update()
    {
        for (int i = 0; i < Input.touchCount; i++)
        {
            Touch t = Input.GetTouch(i);
            if (t.phase == TouchPhase.Moved)
                transform.Translate(t.deltaPosition.x * 0.01f, t.deltaPosition.y * 0.01f, 0f, Space.World);
            else if (t.phase == TouchPhase.Ended && t.tapCount == 2)
                Debug.Log("двойной тап");
        }
    }
}
```
members:
# public static Touch[] touches { get; }
touches: Массив текущих касаний пальцев (за кадр кэшируется). Пустой, если касаний нет или ввод отключён.
# public static int touchCount { get; }
touchCount: Количество текущих касаний.
# public static bool touchSupported { get; }
touchSupported: `true`, если у устройства есть сенсорный экран.
# public static bool stylusTouchSupported { get; }
stylusTouchSupported: `true`, если поддерживается перо (см. `Pen.supported`).
# public static bool multiTouchEnabled { get; set; }
multiTouchEnabled: Флаг мультитача; в текущей реализации хранится, но поведение не меняет (по умолчанию `true`).
# public static bool simulateMouseWithTouches { get; }
simulateMouseWithTouches: Всегда `true`: касания дополнительно приходят как события мыши.
# public static float3 acceleration { get; }
acceleration: Показания акселерометра; на настольной Windows всегда `float3.zero`.
# public static Input.Gyroscope gyro { get; }
gyro: Гироскоп; заглушка с постоянными значениями «в покое» (датчиков на настольной Windows нет).
# public static float3 mousePosition { get; }
mousePosition: Позиция курсора в пикселях игрового экрана с началом в левом нижнем углу; `z` равно 0.
# public static float2 mouseScrollDelta { get; }
mouseScrollDelta: Прокрутка колеса мыши за кадр; значение в `y`, `x` всегда 0.
# public static Touch GetTouch(int index)
GetTouch: Возвращает касание по индексу (0…`touchCount`-1). Индекс вне диапазона вызывает `ArgumentOutOfRangeException`.
# public static bool GetKey(KeyCode key)
GetKey: `true`, пока клавиша удерживается (включая `JoystickButton*` геймпада).
# public static bool GetKeyDown(KeyCode key)
GetKeyDown: `true` только в кадре, когда клавиша была нажата.
# public static bool GetKeyUp(KeyCode key)
GetKeyUp: `true` только в кадре, когда клавиша была отпущена.
# public static bool GetMouseButton(int button)
GetMouseButton: `true`, пока удерживается кнопка мыши: 0 — левая, 1 — правая, 2 — средняя.
# public static bool GetMouseButtonDown(int button)
GetMouseButtonDown: `true` только в кадре нажатия кнопки мыши (0 — левая, 1 — правая, 2 — средняя).
# public static bool GetMouseButtonUp(int button)
GetMouseButtonUp: `true` только в кадре отпускания кнопки мыши.
# public static float GetAxisRaw(string axisName)
GetAxisRaw: Возвращает значение оси без сглаживания. Поддерживаются `Horizontal`/`Vertical` (WASD или стрелки, иначе левый стик), `Look X`/`Look Y` (правый стик), `Mouse X`/`Mouse Y` (сдвиг мыши за кадр в пикселях), `Mouse ScrollWheel`, `Jump` (Space или кнопка A геймпада) и `Fire1` (левая кнопка мыши или JoystickButton2). Неизвестное имя даёт 0.
# public static float GetAxis(string axisName)
GetAxis: Возвращает значение оси. Для `Horizontal` и `Vertical` значение плавно приближается к цели (скорость 8 единиц в секунду), остальные оси возвращаются как в `GetAxisRaw`. Список поддерживаемых имён — см. `GetAxisRaw`.

@@ ZEngine.Input.Gyroscope
# NESTED class Input.Gyroscope
summary: Заглушка гироскопа (`Input.gyro`). Датчиков на настольной Windows нет, поэтому значения постоянны.
members:
enabled: Всегда `false`; присваивание игнорируется.
rotationRate: Скорость вращения; всегда `float3.zero`.
gravity: Вектор гравитации; всегда `(0, -1, 0)`.
userAcceleration: Ускорение без гравитации; всегда `float3.zero`.
attitude: Ориентация устройства; всегда `quaternion.identity`.

@@ ZEngine.KeyCode
# enum KeyCode
summary: Коды клавиш клавиатуры и кнопок геймпада для `Input.GetKey*`. Значения клавиатуры совпадают с виртуальными кодами Windows (VK).
remarks: `LeftShift` и `RightShift` имеют одно значение (16), как и `LeftControl`/`RightControl` (17) и `LeftAlt`/`RightAlt` (18): различить левую и правую клавиши нельзя, срабатывает любая. `JoystickButton0…13` соответствуют кнопкам `GamepadButton` в том же порядке (A, B, X, Y, LB, RB, Back, Start, нажатие левого и правого стиков, D-pad вверх/вниз/влево/вправо).
members:
# None = 0
None: Клавиша не задана.
# Backspace = 8
Backspace: Клавиша Backspace.
# Tab = 9
Tab: Клавиша Tab.
# Return = 13
Return: Клавиша Enter (Return).
# Escape = 27
Escape: Клавиша Esc.
# Space = 32
Space: Клавиша пробела.
# PageUp = 33
PageUp: Клавиша Page Up.
# PageDown = 34
PageDown: Клавиша Page Down.
# End = 35
End: Клавиша End.
# Home = 36
Home: Клавиша Home.
# LeftArrow = 37
LeftArrow: Стрелка влево.
# UpArrow = 38
UpArrow: Стрелка вверх.
# RightArrow = 39
RightArrow: Стрелка вправо.
# DownArrow = 40
DownArrow: Стрелка вниз.
# Insert = 45
Insert: Клавиша Insert.
# Delete = 46
Delete: Клавиша Delete.
# Alpha0 = 48
Alpha0: Цифровая клавиша `0` верхнего ряда.
# Alpha1 = 49
Alpha1: Цифровая клавиша `1` верхнего ряда.
# Alpha2 = 50
Alpha2: Цифровая клавиша `2` верхнего ряда.
# Alpha3 = 51
Alpha3: Цифровая клавиша `3` верхнего ряда.
# Alpha4 = 52
Alpha4: Цифровая клавиша `4` верхнего ряда.
# Alpha5 = 53
Alpha5: Цифровая клавиша `5` верхнего ряда.
# Alpha6 = 54
Alpha6: Цифровая клавиша `6` верхнего ряда.
# Alpha7 = 55
Alpha7: Цифровая клавиша `7` верхнего ряда.
# Alpha8 = 56
Alpha8: Цифровая клавиша `8` верхнего ряда.
# Alpha9 = 57
Alpha9: Цифровая клавиша `9` верхнего ряда.
# A = 65
A: Клавиша `A`.
# B = 66
B: Клавиша `B`.
# C = 67
C: Клавиша `C`.
# D = 68
D: Клавиша `D`.
# E = 69
E: Клавиша `E`.
# F = 70
F: Клавиша `F`.
# G = 71
G: Клавиша `G`.
# H = 72
H: Клавиша `H`.
# I = 73
I: Клавиша `I`.
# J = 74
J: Клавиша `J`.
# K = 75
K: Клавиша `K`.
# L = 76
L: Клавиша `L`.
# M = 77
M: Клавиша `M`.
# N = 78
N: Клавиша `N`.
# O = 79
O: Клавиша `O`.
# P = 80
P: Клавиша `P`.
# Q = 81
Q: Клавиша `Q`.
# R = 82
R: Клавиша `R`.
# S = 83
S: Клавиша `S`.
# T = 84
T: Клавиша `T`.
# U = 85
U: Клавиша `U`.
# V = 86
V: Клавиша `V`.
# W = 87
W: Клавиша `W`.
# X = 88
X: Клавиша `X`.
# Y = 89
Y: Клавиша `Y`.
# Z = 90
Z: Клавиша `Z`.
# Keypad0 = 96
Keypad0: Цифра `0` на цифровой клавиатуре (Numpad).
# Keypad1 = 97
Keypad1: Цифра `1` на цифровой клавиатуре (Numpad).
# Keypad2 = 98
Keypad2: Цифра `2` на цифровой клавиатуре (Numpad).
# Keypad3 = 99
Keypad3: Цифра `3` на цифровой клавиатуре (Numpad).
# Keypad4 = 100
Keypad4: Цифра `4` на цифровой клавиатуре (Numpad).
# Keypad5 = 101
Keypad5: Цифра `5` на цифровой клавиатуре (Numpad).
# Keypad6 = 102
Keypad6: Цифра `6` на цифровой клавиатуре (Numpad).
# Keypad7 = 103
Keypad7: Цифра `7` на цифровой клавиатуре (Numpad).
# Keypad8 = 104
Keypad8: Цифра `8` на цифровой клавиатуре (Numpad).
# Keypad9 = 105
Keypad9: Цифра `9` на цифровой клавиатуре (Numpad).
# F1 = 112
F1: Функциональная клавиша F1.
# F2 = 113
F2: Функциональная клавиша F2.
# F3 = 114
F3: Функциональная клавиша F3.
# F4 = 115
F4: Функциональная клавиша F4.
# F5 = 116
F5: Функциональная клавиша F5.
# F6 = 117
F6: Функциональная клавиша F6.
# F7 = 118
F7: Функциональная клавиша F7.
# F8 = 119
F8: Функциональная клавиша F8.
# F9 = 120
F9: Функциональная клавиша F9.
# F10 = 121
F10: Функциональная клавиша F10.
# F11 = 122
F11: Функциональная клавиша F11.
# F12 = 123
F12: Функциональная клавиша F12.
# LeftShift = 16
LeftShift: Клавиша Shift; значение совпадает с `RightShift` (16), срабатывает любая из двух.
# RightShift = 16
RightShift: Клавиша Shift; значение совпадает с `LeftShift` (16), срабатывает любая из двух.
# LeftControl = 17
LeftControl: Клавиша Ctrl; значение совпадает с `RightControl` (17), срабатывает любая из двух.
# RightControl = 17
RightControl: Клавиша Ctrl; значение совпадает с `LeftControl` (17), срабатывает любая из двух.
# LeftAlt = 18
LeftAlt: Клавиша Alt; значение совпадает с `RightAlt` (18), срабатывает любая из двух.
# RightAlt = 18
RightAlt: Клавиша Alt; значение совпадает с `LeftAlt` (18), срабатывает любая из двух.
# JoystickButton0 = 330
JoystickButton0: Кнопка геймпада A (`GamepadButton.A`).
# JoystickButton1 = 331
JoystickButton1: Кнопка геймпада B (`GamepadButton.B`).
# JoystickButton2 = 332
JoystickButton2: Кнопка геймпада X (`GamepadButton.X`).
# JoystickButton3 = 333
JoystickButton3: Кнопка геймпада Y (`GamepadButton.Y`).
# JoystickButton4 = 334
JoystickButton4: Левый бампер геймпада (`GamepadButton.LeftShoulder`).
# JoystickButton5 = 335
JoystickButton5: Правый бампер геймпада (`GamepadButton.RightShoulder`).
# JoystickButton6 = 336
JoystickButton6: Кнопка Back геймпада.
# JoystickButton7 = 337
JoystickButton7: Кнопка Start геймпада.
# JoystickButton8 = 338
JoystickButton8: Нажатие левого стика геймпада.
# JoystickButton9 = 339
JoystickButton9: Нажатие правого стика геймпада.
# JoystickButton10 = 340
JoystickButton10: Крестовина геймпада — вверх.
# JoystickButton11 = 341
JoystickButton11: Крестовина геймпада — вниз.
# JoystickButton12 = 342
JoystickButton12: Крестовина геймпада — влево.
# JoystickButton13 = 343
JoystickButton13: Крестовина геймпада — вправо.

@@ ZEngine.Gamepad
# static class Gamepad
summary: Состояние первого подключённого геймпада (XInput): стики, триггеры и кнопки.
remarks: Значения стиков и триггеров приходят с учётом мёртвой зоны. Когда геймпад не подключён или ввод отключён, оси равны 0, кнопки не нажаты.
example: Управление стиками
```csharp
using ZEngine;

public class PadMover : MonoBehaviour
{
    void Update()
    {
        if (!Gamepad.isConnected) return;

        float2 stick = Gamepad.leftStick;                    // -1..1 по каждой оси
        transform.Translate(stick.x * Time.deltaTime * 5f, 0f, stick.y * Time.deltaTime * 5f);

        float boost = Gamepad.rightTrigger;                  // 0..1
        transform.Rotate(0f, Gamepad.rightStick.x * 120f * Time.deltaTime, 0f);

        if (Gamepad.GetButton(GamepadButton.A)) Debug.Log("A, форсаж " + boost);
    }
}
```
members:
# public static bool isConnected { get; }
isConnected: `true`, если подключён геймпад.
# public static float2 leftStick { get; }
leftStick: Левый стик: `x` — вправо, `y` — вверх, значения от -1 до 1.
# public static float2 rightStick { get; }
rightStick: Правый стик: `x` — вправо, `y` — вверх, значения от -1 до 1.
# public static float leftTrigger { get; }
leftTrigger: Левый триггер от 0 (отпущен) до 1 (нажат до конца).
# public static float rightTrigger { get; }
rightTrigger: Правый триггер от 0 (отпущен) до 1 (нажат до конца).
# public static bool GetButton(GamepadButton b)
GetButton: Возвращает `true`, пока удерживается указанная кнопка.

@@ ZEngine.GamepadButton
# enum GamepadButton
summary: Кнопки геймпада для `Gamepad.GetButton`.
members:
# A = 0
A: Нижняя кнопка лицевой панели (A).
# B = 1
B: Правая кнопка лицевой панели (B).
# X = 2
X: Левая кнопка лицевой панели (X).
# Y = 3
Y: Верхняя кнопка лицевой панели (Y).
# LeftShoulder = 4
LeftShoulder: Левый бампер (LB).
# RightShoulder = 5
RightShoulder: Правый бампер (RB).
# Back = 6
Back: Кнопка Back (View).
# Start = 7
Start: Кнопка Start (Menu).
# LeftStick = 8
LeftStick: Нажатие левого стика.
# RightStick = 9
RightStick: Нажатие правого стика.
# DPadUp = 10
DPadUp: Крестовина — вверх.
# DPadDown = 11
DPadDown: Крестовина — вниз.
# DPadLeft = 12
DPadLeft: Крестовина — влево.
# DPadRight = 13
DPadRight: Крестовина — вправо.

@@ ZEngine.Pen
# sealed class Pen
summary: Состояние пера (стилуса) в текущем кадре. Получить экземпляр можно через `Pen.current`.
remarks: Позиция и сдвиг — в пикселях игрового экрана с началом в левом нижнем углу. Касания пера приходят и как события мыши. Экземпляр создаётся заново каждый кадр, не храните ссылку между кадрами.
example: Рисование с учётом нажима
```csharp
using ZEngine;

public class PenBrush : MonoBehaviour
{
    void Update()
    {
        Pen pen = Pen.current;
        if (pen == null) return;                 // перо не рядом с экраном

        if (pen.eraser) Debug.Log("ластик");
        if (pen.tip)
        {
            float width = 1f + pen.pressure * 9f;
            Debug.Log($"штрих в {pen.position}, толщина {width:F1}, наклон {pen.tilt}");
        }
        if (pen.barrelButtonPressedThisFrame) Debug.Log("боковая кнопка");
    }
}
```
members:
# public Pen()
.ctor: Создаёт пустое состояние пера; для получения реального используйте `Pen.current`.
# public bool inRange
inRange: `true`, если перо находится в зоне распознавания над экраном.
# public bool tip
tip: `true`, пока кончик пера касается экрана.
# public bool eraser
eraser: `true`, если используется «ластик» (обратный конец пера).
# public bool barrelButton
barrelButton: `true`, пока нажата боковая кнопка пера.
# public bool tipPressedThisFrame
tipPressedThisFrame: `true` в кадре, когда кончик коснулся экрана.
# public bool tipReleasedThisFrame
tipReleasedThisFrame: `true` в кадре, когда кончик оторвался от экрана.
# public bool barrelButtonPressedThisFrame
barrelButtonPressedThisFrame: `true` в кадре, когда была нажата боковая кнопка.
# public float2 position
position: Позиция пера в пикселях игрового экрана (начало — левый нижний угол).
# public float2 delta
delta: Сдвиг пера с прошлого кадра в пикселях.
# public float2 tilt
tilt: Наклон пера по осям X и Y в градусах.
# public float pressure
pressure: Сила нажатия от 0 до 1.
# public float twist
twist: Поворот пера вокруг своей оси в градусах.
# public static bool supported { get; }
supported: `true`, если устройство поддерживает перо.
# public static Pen? current { get; }
current: Состояние пера в текущем кадре или `null`, если перо не находится в зоне над экраном.

@@ ZEngine.Touch
# struct Touch
summary: Данные одного касания пальцем (или пером) на сенсорном экране; получается через `Input.GetTouch` и `Input.touches`.
members:
# public int fingerId
fingerId: Идентификатор пальца, неизменный на всём протяжении касания.
# public float2 position
position: Позиция касания в пикселях игрового экрана (начало — левый нижний угол).
# public float2 deltaPosition
deltaPosition: Сдвиг касания с прошлого кадра в пикселях.
# public float2 rawPosition
rawPosition: Позиция касания без обработки; в текущей реализации совпадает с `position`.
# public TouchPhase phase
phase: Фаза касания (`TouchPhase`).
# public float pressure
pressure: Сила нажатия от 0 до 1.
# public float maximumPossiblePressure
maximumPossiblePressure: Максимально возможная сила нажатия; всегда 1.
# public float radius
radius: Радиус области касания в пикселях.
# public float deltaTime
deltaTime: Время с прошлого кадра в секундах (равно `Time.deltaTime`).
# public int tapCount
tapCount: Количество последовательных тапов (двойной тап даёт 2).
# public TouchType type
type: Тип касания (`TouchType`); в текущей реализации всегда `Direct`.

@@ ZEngine.TouchPhase
# enum TouchPhase
summary: Фаза жизни касания.
members:
# Began = 0
Began: Палец коснулся экрана.
# Moved = 1
Moved: Палец сдвинулся.
# Stationary = 2
Stationary: Палец лежит на экране без движения.
# Ended = 3
Ended: Палец оторван от экрана.
# Canceled = 4
Canceled: Система отменила касание.

@@ ZEngine.TouchType
# enum TouchType
summary: Тип источника касания.
members:
# Direct = 0
Direct: Прямое касание пальцем по экрану.
# Indirect = 1
Indirect: Косвенное касание (тачпад и т. п.).
# Stylus = 2
Stylus: Касание пером.

@@ ZEngine.Space
# enum Space
summary: Система координат, в которой выполняется операция `Transform.Translate` или `Transform.Rotate`.
members:
# World = 0
World: Мировые координаты.
# Self = 1
Self: Локальные координаты самого объекта.

@@ ZEngine.PrimitiveType
# enum PrimitiveType
summary: Тип встроенного примитива для `GameObject.CreatePrimitive`.
members:
# Cube = 0
Cube: Куб.
# Sphere = 1
Sphere: Сфера.
# Capsule = 2
Capsule: Капсула.
# Cylinder = 3
Cylinder: Цилиндр; коллайдер — `CapsuleCollider`.
# Plane = 4
Plane: Плоскость 10×10 единиц в плоскости XZ, обращённая вверх (+Y); коллайдер — тонкий `BoxCollider`.
# Quad = 5
Quad: Квадрат 1×1 в плоскости XY, обращённый к -Z; коллайдер — тонкий `BoxCollider`.

@@ ZEngine.FindObjectsInactive
# enum FindObjectsInactive
summary: Учитывать ли неактивные объекты при поиске `Object.FindObjectsByType` и родственных методах.
members:
# Exclude = 0
Exclude: Только объекты, активные в иерархии.
# Include = 1
Include: Включать и неактивные объекты.

@@ ZEngine.FindObjectsSortMode
# enum FindObjectsSortMode
summary: Порядок результатов `Object.FindObjectsByType`.
members:
# None = 0
None: Без сортировки (порядок объектов в сцене).
# InstanceID = 1
InstanceID: По возрастанию идентификатора экземпляра (`GetInstanceID`).

@@ ZEngine.RuntimeInitializeLoadType
# enum RuntimeInitializeLoadType
summary: Момент запуска статического метода с атрибутом `RuntimeInitializeOnLoadMethod`.
members:
# AfterSceneLoad = 0
AfterSceneLoad: После `Awake` и `OnEnable` объектов первой сцены, до `Start` (значение по умолчанию).
# BeforeSceneLoad = 1
BeforeSceneLoad: До пробуждения объектов первой сцены.
# AfterAssembliesLoaded = 2
AfterAssembliesLoaded: После загрузки сборок.
# BeforeSplashScreen = 3
BeforeSplashScreen: Перед показом заставки.
# SubsystemRegistration = 4
SubsystemRegistration: Самый ранний момент — до остальных.

@@ ZEngine.TextAsset
# sealed class TextAsset : AssetObject
summary: Текстовый ресурс: строка и её представление в байтах. Создаётся из кода, например в `ScriptedImporter`.
members:
# public TextAsset(string text)
.ctor: Создаёт ресурс из строки (`null` заменяется пустой строкой).
# public readonly string text
text: Содержимое в виде строки.
# public byte[] bytes { get; }
bytes: Содержимое в байтах (UTF-8); каждый вызов создаёт новый массив.

@@ ZEngine.DefaultExecutionOrderAttribute
# sealed class DefaultExecutionOrderAttribute : Attribute
summary: Задаёт порядок выполнения сообщений скрипта (`Awake`, `Update` и т. д.) относительно других скриптов: чем меньше число, тем раньше.
remarks: Значение можно переопределить в Project Settings → Script Execution Order.
example: Порядок выполнения
```csharp
using ZEngine;

[DefaultExecutionOrder(-100)]       // раньше остальных скриптов
public class GameBootstrap : MonoBehaviour
{
    public static GameBootstrap Instance;
    void Awake() => Instance = this;
}

[DefaultExecutionOrder(100)]        // позже остальных
public class CameraFollow : MonoBehaviour
{
    public Transform target;
    void LateUpdate() { if (target != null) transform.position = target.position + math.back() * 10f; }
}
```
members:
# public DefaultExecutionOrderAttribute(int order)
.ctor: Создаёт атрибут с порядком `order` (по умолчанию у скриптов 0).
# public readonly int order
order: Порядок выполнения; меньшие значения выполняются раньше.

@@ ZEngine.DisallowMultipleComponentAttribute
# sealed class DisallowMultipleComponentAttribute : Attribute
summary: Запрещает добавлять к одному `GameObject` второй компонент этого скрипта.
remarks: Ограничение проверяется только при добавлении через Inspector (Add Component); `GameObject.AddComponent` из кода его не проверяет.
members:
# public DisallowMultipleComponentAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.ExecuteAlwaysAttribute
# sealed class ExecuteAlwaysAttribute : Attribute
summary: Скрипт выполняется и в Edit mode (`Awake`, `OnEnable`, `Start`, `Update`, `LateUpdate`, `OnDisable`, `OnDestroy`). `Application.isPlaying` в таком режиме равно `false`.
example: Скрипт, работающий в редакторе
```csharp
using ZEngine;

[ExecuteAlways]
public class Billboard : MonoBehaviour
{
    void Update()
    {
        Camera cam = Camera.main;
        if (cam == null) return;
        if (!Application.isPlaying) Debug.DrawRay(transform.position, math.up(), Color.cyan);
        transform.rotation = cam.transform.rotation;   // всегда лицом к камере, даже в Edit mode
    }
}
```
members:
# public ExecuteAlwaysAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.ExecuteInEditModeAttribute
# sealed class ExecuteInEditModeAttribute : Attribute
summary: Синоним `ExecuteAlways`: скрипт выполняется и в Edit mode редактора.
members:
# public ExecuteInEditModeAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.HeaderAttribute
# sealed class HeaderAttribute : PropertyAttribute
summary: Выводит над полем в Inspector заголовок-разделитель.
members:
# public HeaderAttribute(string header)
.ctor: Создаёт атрибут с текстом заголовка.
# public readonly string header
header: Текст заголовка.

@@ ZEngine.HideInInspectorAttribute
# sealed class HideInInspectorAttribute : Attribute
summary: Скрывает поле в Inspector. Поле при этом сериализуется (сохраняется в сцене), если оно иначе подлежит сериализации.
members:
# public HideInInspectorAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.InitializeOnLoadAttribute
# sealed class InitializeOnLoadAttribute : Attribute
summary: Устарело: при загрузке кода в редакторе запускает статический конструктор класса. Используйте статический метод с `[OnCodeInitializing]` из `ZEngine.Scripting.LifecycleManagement`.
members:
# public InitializeOnLoadAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.InitializeOnLoadMethodAttribute
# sealed class InitializeOnLoadMethodAttribute : Attribute
summary: Устарело: статический метод вызывается при загрузке кода в редакторе. Используйте `[OnCodeInitializing]` из `ZEngine.Scripting.LifecycleManagement`.
members:
# public InitializeOnLoadMethodAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.MinAttribute
# sealed class MinAttribute : PropertyAttribute
summary: Задаёт минимальное значение числового поля (`int` или `float`) в Inspector: меньшее значение ввести нельзя.
members:
# public MinAttribute(float min)
.ctor: Создаёт атрибут с минимальным значением `min`.
# public readonly float min
min: Минимально допустимое значение.

@@ ZEngine.MultilineAttribute
# sealed class MultilineAttribute : PropertyAttribute
summary: Показывает строковое поле в Inspector как многострочный текстовый редактор фиксированной высоты.
members:
# public MultilineAttribute()
# public MultilineAttribute(int lines)
.ctor: Создаёт атрибут; без аргумента высота — 3 строки, иначе `lines`.
# public readonly int lines
lines: Высота редактора в строках.

@@ ZEngine.OnEnteringPlayModeAttribute
# sealed class OnEnteringPlayModeAttribute : Attribute
summary: Помечает статический метод без параметров, вызываемый при входе в Play (после отключения объектов Edit mode, до пробуждения сцены).
members:
# public OnEnteringPlayModeAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.OnExitingPlayModeAttribute
# sealed class OnExitingPlayModeAttribute : Attribute
summary: Помечает статический метод без параметров, вызываемый при выходе из Play (до отключения и уничтожения объектов Play mode).
members:
# public OnExitingPlayModeAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.PropertyAttribute
# abstract class PropertyAttribute : Attribute
summary: Базовый класс пользовательских атрибутов полей, для которых можно написать `PropertyDrawer` (`[CustomPropertyDrawer(typeof(MyAttribute))]`).
members:
# protected PropertyAttribute()
.ctor: Защищённый конструктор для наследников.
# public int order { get; set; }
order: Порядок применения атрибутов к одному полю.

@@ ZEngine.RangeAttribute
# sealed class RangeAttribute : PropertyAttribute
summary: Ограничивает числовое поле (`int` или `float`) диапазоном и показывает его в Inspector как ползунок.
example: Атрибуты полей Inspector
```csharp
using System.Collections.Generic;
using ZEngine;

public class Turret : MonoBehaviour
{
    [Header("Стрельба")]
    [Range(0f, 20f)] public float fireRate = 2f;
    [Min(0)] public int ammo = 30;
    [Tooltip("Дальность в метрах")] public float range = 25f;

    [Space(12), Header("Служебное")]
    [SerializeField] Transform muzzle;           // закрытое, но сериализуемое
    [HideInInspector] public int shotsFired;     // сериализуется, но не показывается
    [TextArea(2, 5)] public string notes = "";
    public List<Transform> waypoints = new();
}
```
members:
# public RangeAttribute(float min, float max)
.ctor: Создаёт атрибут с границами `min` и `max`.
# public readonly float min
min: Нижняя граница диапазона.
# public readonly float max
max: Верхняя граница диапазона.

@@ ZEngine.RequireComponentAttribute
# sealed class RequireComponentAttribute : Attribute
summary: Требует наличия на объекте указанных компонентов: при создании скрипта недостающие компоненты добавляются автоматически.
example: Обязательные компоненты
```csharp
using ZEngine;

[RequireComponent(typeof(Rigidbody), typeof(BoxCollider))]
[DisallowMultipleComponent]
public class Crate : MonoBehaviour
{
    Rigidbody body;

    void Awake()
    {
        body = GetComponent<Rigidbody>();   // гарантированно не null
        body.mass = 5f;
    }
}
```
members:
# public RequireComponentAttribute(params Type[] types)
.ctor: Создаёт атрибут со списком обязательных типов компонентов.
# public readonly Type[] types
types: Типы обязательных компонентов.

@@ ZEngine.RuntimeInitializeOnLoadMethodAttribute
# sealed class RuntimeInitializeOnLoadMethodAttribute : Attribute
summary: Помечает статический метод без параметров, который вызывается при старте игры (в режиме Play или в плеере) до или после загрузки первой сцены.
example: Инициализация при старте игры
```csharp
using ZEngine;

public static class Boot
{
    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void Init()
    {
        Debug.Log("Игра запускается");
        Application.targetFrameRate = 60;
    }

    [RuntimeInitializeOnLoadMethod]   // AfterSceneLoad
    static void AfterLoad() => Debug.Log("Сцена загружена");
}
```
members:
# public RuntimeInitializeOnLoadMethodAttribute()
# public RuntimeInitializeOnLoadMethodAttribute(RuntimeInitializeLoadType loadType)
.ctor: Создаёт атрибут; без аргумента метод вызывается в момент `RuntimeInitializeLoadType.AfterSceneLoad`.
# public readonly RuntimeInitializeLoadType loadType
loadType: Момент вызова метода.

@@ ZEngine.SerializeFieldAttribute
# sealed class SerializeFieldAttribute : Attribute
summary: Включает сериализацию закрытого (`private`/`protected`) поля: оно появляется в Inspector и сохраняется в сцене.
remarks: Действует на нестатические поля поддерживаемых типов; поля `readonly` не сериализуются. Публичные поля сериализуются и без атрибута (исключение — `[NonSerialized]`).
members:
# public SerializeFieldAttribute()
.ctor: Создаёт атрибут.

@@ ZEngine.SpaceAttribute
# sealed class SpaceAttribute : PropertyAttribute
summary: Добавляет вертикальный отступ перед полем в Inspector.
members:
# public SpaceAttribute()
# public SpaceAttribute(float height)
.ctor: Создаёт атрибут; без аргумента отступ равен 8, иначе `height`.
# public readonly float height
height: Высота отступа.

@@ ZEngine.TextAreaAttribute
# sealed class TextAreaAttribute : PropertyAttribute
summary: Показывает строковое поле в Inspector как многострочную текстовую область.
members:
# public TextAreaAttribute()
# public TextAreaAttribute(int minLines, int maxLines)
.ctor: Создаёт атрибут; без аргументов высота — 3 строки, иначе задаются `minLines` и `maxLines`.
# public readonly int minLines
minLines: Минимальное число строк. Фактическая высота области — большее из `minLines` и `maxLines`.
# public readonly int maxLines
maxLines: Максимальное число строк. Фактическая высота области — большее из `minLines` и `maxLines`.

@@ ZEngine.TooltipAttribute
# sealed class TooltipAttribute : PropertyAttribute
summary: Задаёт всплывающую подсказку поля в Inspector.
members:
# public TooltipAttribute(string tooltip)
.ctor: Создаёт атрибут с текстом подсказки.
# public readonly string tooltip
tooltip: Текст подсказки.
