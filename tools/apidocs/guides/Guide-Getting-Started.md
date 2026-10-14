# Быстрый старт

Скрипты — обычные `.cs`-файлы в папке `Assets/`. Редактор следит за изменениями и пересобирает их автоматически:
ошибки компиляции показываются в Console (двойной клик открывает файл на нужной строке), а вход в Play блокируется,
пока они не исправлены.

## Первый скрипт

1. В окне Project: **Create → Scripting → MonoBehaviour** (или просто создайте `.cs`-файл).
2. Назовите файл так же, как класс: `Mover.cs` → `class Mover`.
3. Перетащите скрипт на объект в Hierarchy — он станет компонентом.

```csharp
using PrismEngine;

public class Mover : MonoBehaviour
{
    [Header("Движение")]
    [Range(0f, 20f)] public float speed = 5f;          // публичное поле видно в Inspector
    public Vector3 direction = Vector3.forward;
    public GameObject target;                           // ссылка на объект сцены

    void Start() => Debug.Log($"{name} стартовал");

    void Update()
    {
        // перемещение в мировых координатах, независимо от частоты кадров
        transform.Translate(direction.normalized * (speed * Time.deltaTime), Space.World);

        if (Input.GetKeyDown(KeyCode.Space))
            GetComponent<Rigidbody>()?.AddForce(Vector3.up * 5f, ForceMode.Impulse);
    }

    void OnCollisionEnter(Collision c) => Debug.Log($"столкновение с {c.gameObject.name}");
    void OnTriggerEnter(Collider other) => Destroy(other.gameObject);
}
```

> **Совет.** Методы сообщений (`Start`, `Update` …) находятся по имени и могут быть `private`.
> Исключения внутри них перехватываются и пишутся в Console — игра не падает.

## Работа с объектами и компонентами

Каждый скрипт наследует от [[MonoBehaviour]], а значит — от [[Behaviour]], [[Component]] и [[Object]]:
у него есть `gameObject`, `transform`, `GetComponent<T>()` и т. д.

```csharp
using PrismEngine;

public class Spawner : MonoBehaviour
{
    public GameObject prefab;
    public int count = 10;

    void Start()
    {
        for (int i = 0; i < count; i++)
        {
            // клонирование: позиция, поворот, родитель
            GameObject clone = Instantiate(prefab, new Vector3(i * 2f, 0f, 0f), Quaternion.identity, transform)!;
            clone.name = $"Clone {i}";
            clone.AddComponent<Rigidbody>().mass = 2f;
        }

        GameObject.Find("Player")?.SetActive(false);
        Transform? child = transform.Find("Muzzle");
        var cam = Camera.main;
    }
}
```

| Задача | Как |
|---|---|
| Получить компонент | `GetComponent<T>()`, `GetComponentInChildren<T>()`, `GetComponentInParent<T>()` |
| Создать объект | `new GameObject("Имя")`, `GameObject.CreatePrimitive(PrimitiveType.Cube)`, `Instantiate(...)` |
| Найти объект | `GameObject.Find`, `GameObject.FindWithTag`, `Object.FindFirstObjectByType<T>()` |
| Удалить | `Destroy(obj)` или `Destroy(obj, секунды)` |
| Отправить сообщение | `SendMessage`, `BroadcastMessage`, `SendMessageUpwards` |

> **Нюансы поиска.** `GameObject.Find`, `FindWithTag` и `FindGameObjectsWithTag` видят только объекты, активные в
> иерархии; `Find` не принимает путь с `/` — для пути используйте `Transform.Find("a/b")`. Методы
> `FindObjectsByType<T>()` и `FindFirstObjectByType<T>()` без аргументов учитывают и неактивные объекты, а
> `FindObjectOfType`/`FindObjectsOfType` по умолчанию их исключают. `SendMessage` и его варианты вызывают только
> методы скриптов `MonoBehaviour`, молча игнорируя отсутствие получателя.

Подробнее: [[GameObject]], [[Component]], [[Object]], [[Transform]].

## Время и ввод

* `Time.deltaTime` — длительность кадра в секундах, `Time.fixedDeltaTime` — шаг физики, `Time.timeScale` — масштаб времени.
* Клавиатура и мышь — `Input.GetKey/GetKeyDown/GetKeyUp`, `Input.mousePosition`, `Input.GetAxis("Horizontal")`;
  современная система с картами действий — пространство [[PrismEngine.InputSystem]].
  Подробности в руководстве [[Guide-Input|«Ввод»]].

## Создание и пересборка

* Двойной клик по скрипту в Project, **Open in editor** или двойной клик по ошибке в Console открывает файл
  **внутри решения** — IntelliSense видит все скрипты и API `PrismEngine`.
* **Assets → Open C# Project** открывает решение `<Имя>.sln` / `<Имя>.slnx` целиком (файлы пересоздаются автоматически).
* Формат решения выбирается в **Project Settings → Script solution**: `Auto`, `.sln` или `.slnx`.

## Дальше

* [[Guide-Script-Lifecycle|Жизненный цикл скрипта]] — порядок вызова методов, `[ExecuteAlways]`.
* [[Guide-Serialization|Поля и Inspector]] — какие поля сохраняются в сцене.
* [[Guide-Coroutines|Корутины]] — действия, растянутые во времени.
