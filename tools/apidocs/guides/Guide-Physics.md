# Физика и запросы

## 3D-физика

| Компонент | Назначение |
|---|---|
| [[Rigidbody]] | Динамика: масса, гравитация, `isKinematic`, `AddForce`, ограничения осей |
| [[BoxCollider]], [[SphereCollider]], [[CapsuleCollider]], [[MeshCollider]] | Формы столкновений; `isTrigger` делает коллайдер триггером |
| [[CharacterController]] | Управление персонажем без Rigidbody: `Move`, `SimpleMove`, `isGrounded` |
| [[FixedJoint]], [[HingeJoint]], [[SpringJoint]] | Соединения тел |
| [[Physics]] | Глобальные настройки и запросы в сцене |

```csharp
using PrismEngine;

[RequireComponent(typeof(Rigidbody))]
public class Jump : MonoBehaviour
{
    public float force = 6f;
    Rigidbody body;
    bool grounded;

    void Awake() => body = GetComponent<Rigidbody>()!;

    void Update()
    {
        if (grounded && Input.GetKeyDown(KeyCode.Space))
            body.AddForce(Vector3.up * force, ForceMode.Impulse);
    }

    void OnCollisionEnter(Collision c) => grounded = true;
    void OnCollisionExit(Collision c) => grounded = false;
    void OnTriggerEnter(Collider other) => Debug.Log($"вошёл в триггер {other.name}");
}
```

> **Движок.** 3D-физика — Box3D. Меш-коллайдеры точные только у статических тел, у движущихся используется
> выпуклая оболочка (до ≈ 40 вершин). События триггера возникают, когда участвует движущееся тело.

> **Важно.** Тело `Rigidbody` создаётся, только если на объекте есть включённый коллайдер: без него скорость
> читается как ноль, а силы отбрасываются. Сообщений `OnCollisionStay` / `OnTriggerStay` нет — используйте флаг в
> `Enter` / `Exit`, как в примере выше.

## Запросы

Все запросы принимают **маску слоёв** (`1 << layer` или `LayerMask.GetMask("Default")`) и режим учёта триггеров.

```csharp
using PrismEngine;

public class Picker : MonoBehaviour
{
    void Update()
    {
        if (!Input.GetMouseButtonDown(0)) return;

        Ray ray = Camera.main!.ScreenPointToRay(Input.mousePosition);
        if (Physics.Raycast(ray, out RaycastHit hit, 100f, LayerMask.GetMask("Default")))
            Debug.Log($"{hit.gameObject.name} в точке {hit.point}, нормаль {hit.normal}");

        // точка на плоскости земли под курсором
        var ground = new Plane(Vector3.up, Vector3.zero);
        if (ground.Raycast(ray, out float t)) transform.position = ray.GetPoint(t);
    }
}
```

| Группа | Методы |
|---|---|
| Лучи и фигуры | `Raycast`, `Linecast`, `SphereCast`, `BoxCast`, `CapsuleCast` |
| Все попадания | `RaycastAll`, `SphereCastAll`, `BoxCastAll`, `CapsuleCastAll` — ближайшее попадание на объект, по возрастанию расстояния, не более 256 |
| В свой массив | `RaycastNonAlloc`, `OverlapSphereNonAlloc` — заполняют переданный массив |
| Перекрытия | `OverlapSphere`, `OverlapBox`, `OverlapCapsule`, `CheckSphere`, `CheckBox`, `CheckCapsule` |
| Пакетные | `RaycastBatch(RaycastCommand[])` — результат `i`-й команды в `results[i]` (пустой `RaycastHit`, если попадания нет) |

Подробности — на странице [[Physics]]. Имена слоёв и матрица столкновений настраиваются в
**Project Settings → Layers & Collision Matrix**, гравитация и шаг — в **Physics & Time**.

## 2D-физика

Отдельный мир Box2D в плоскости **XY** (ось Z — поворот).

| Компонент | Назначение |
|---|---|
| [[Rigidbody2D]] | Тело: dynamic / kinematic / static |
| [[BoxCollider2D]], [[CircleCollider2D]], [[CapsuleCollider2D]], [[PolygonCollider2D]], [[EdgeCollider2D]], [[CompositeCollider2D]] | Коллайдеры |
| [[HingeJoint2D]], [[DistanceJoint2D]], [[SpringJoint2D]], [[SliderJoint2D]], [[WheelJoint2D]], [[FixedJoint2D]] | Суставы |
| [[AreaEffector2D]], [[PointEffector2D]], [[SurfaceEffector2D]], [[PlatformEffector2D]], [[BuoyancyEffector2D]] | Эффекторы |
| [[Physics2D]] | Запросы: `Raycast`, `Linecast`, `OverlapCircle`, `OverlapBox`, `CircleCast`, `BoxCast` … |

```csharp
using PrismEngine;

public class Jumper : MonoBehaviour
{
    Rigidbody2D rb;
    void Start() => rb = GetComponent<Rigidbody2D>()!;

    void FixedUpdate()
    {
        bool grounded = Physics2D.Raycast(rb.position, Vector2.down, 0.6f, ~(1 << gameObject.layer));
        if (grounded && Input.GetKeyDown(KeyCode.Space))
            rb.AddForce(Vector2.up * 6f, ForceMode2D.Impulse);
    }

    void OnCollisionEnter2D(Collision2D c) => Debug.Log($"{c.gameObject.name}, нормаль {c.GetContact(0).normal}");
    void OnTriggerEnter2D(Collider2D other) => Destroy(other.gameObject);
}
```

* Коллайдеры без `Rigidbody2D` — статические; коллайдеры дочерних объектов без собственного тела входят в тело родителя.
* Эффектор работает с коллайдером своего объекта, отмеченным *Used By Effector*.
* Нормаль контакта направлена от другого объекта к получателю.
* Запросы по умолчанию **не видят триггеры** — включается `Physics2D.queriesHitTriggers`.
