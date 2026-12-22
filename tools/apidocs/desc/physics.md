@@ ZEngine.Rigidbody
# sealed class Rigidbody : Component
summary: Компонент твёрдого тела 3D-физики: подчиняет объект симуляции (гравитация, силы, столкновения) или, в режиме `isKinematic`, позволяет двигать объект из кода, толкая другие тела.
remarks: Тело создаётся, только если на том же объекте есть хотя бы один включённый `Collider` (или Terrain); без коллайдера `Rigidbody` не симулируется, `velocity` возвращает `float3.zero`, а силы отбрасываются. Коллайдер без `Rigidbody` образует статическое тело. Силы и скорость действуют только на динамическое тело (не `isKinematic`); для кинематического они игнорируются. Изменение `position`/`rotation` у динамического тела телепортирует его и обнуляет линейную и угловую скорость. Силы с режимом `Force`/`Acceleration` действуют один шаг физики, поэтому вызывайте их из `FixedUpdate`. Центр масс для `AddForceAtPosition` и `GetPointVelocity` — это позиция `Transform` (`worldCenterOfMass`), а не вычисленный по форме.
example: Движение и прыжок
```csharp
using ZEngine;

public class BallController : MonoBehaviour
{
    public float moveForce = 20f;
    public float jumpImpulse = 6f;
    Rigidbody rb;
    bool jumpRequested;

    void Start() => rb = GetComponent<Rigidbody>();

    void Update()
    {
        // Ввод читаем в Update, силы применяем в FixedUpdate.
        if (Input.GetKeyDown(KeyCode.Space)) jumpRequested = true;
    }

    void FixedUpdate()
    {
        var dir = new float3(Input.GetAxis("Horizontal"), 0f, Input.GetAxis("Vertical"));
        rb.AddForce(dir * moveForce, ForceMode.Force);
        if (jumpRequested)
        {
            rb.AddForce(math.up() * jumpImpulse, ForceMode.Impulse);
            jumpRequested = false;
        }
    }
}
```
example: Взрыв, отталкивающий тела вокруг
```csharp
using ZEngine;

public class Explosion : MonoBehaviour
{
    public float radius = 6f;
    public float force = 15f;

    public void Boom()
    {
        // Все объекты с коллайдерами в радиусе.
        foreach (Collider c in Physics.OverlapSphere(transform.position, radius))
        {
            Rigidbody body = c.gameObject.GetComponent<Rigidbody>();
            if (body != null)
                body.AddExplosionForce(force, transform.position, radius, 0.5f, ForceMode.Impulse);
        }
    }
}
```
members:
# public Rigidbody()
.ctor: Создаёт компонент; обычно тело добавляют через `AddComponent<Rigidbody>()` или Inspector.
# public float mass { get; set; }
mass: Масса тела (по умолчанию 1). Заменяет массу, вычисленную из формы коллайдеров; значения меньше 0.001 приравниваются к 0.001. Изменение во время игры пересоздаёт тело, сохраняя скорость.
# public float drag { get; set; }
drag: Линейное демпфирование: чем больше значение, тем быстрее гаснет линейная скорость (по умолчанию 0.05).
# public float angularDrag { get; set; }
angularDrag: Угловое демпфирование вращения (по умолчанию 0.05).
# public bool useGravity { get; set; }
useGravity: true, если на тело действует `Physics.gravity` (по умолчанию true).
# public bool isKinematic { get; set; }
isKinematic: true, если тело не управляется силами: его двигают через `Transform`/`MovePosition`, при этом оно толкает динамические тела.
# public bool freezeRotation { get; set; }
freezeRotation: true, если вращение заблокировано по всем трём осям; независимо от флагов `constraints`.
# public bool continuous { get; set; }
continuous: true, если включено непрерывное обнаружение столкновений (быстрые тела не пролетают сквозь тонкую геометрию); по умолчанию false.
# public RigidbodyConstraints constraints { get; set; }
constraints: Маска заморозки позиции и вращения по осям (мировые оси для позиции). Значение собирается из отдельных флагов; `freezeRotation` в маске не отражается.
# public float3 velocity { get; set; }
velocity: Линейная скорость в единицах в секунду (мировые координаты). Без созданного тела возвращает нулевой вектор; для кинематического тела запись игнорируется.
# public float3 angularVelocity { get; set; }
angularVelocity: Угловая скорость в радианах в секунду (мировые оси, вектор оси вращения). Для кинематического тела запись игнорируется.
# public float3 position { get; set; }
position: Позиция тела в мировых координатах; то же, что `transform.position`. Для динамического тела запись телепортирует его и обнуляет скорости.
# public quaternion rotation { get; set; }
rotation: Поворот тела в мировых координатах; то же, что `transform.rotation`. Для динамического тела запись телепортирует его и обнуляет скорости.
# public float3 worldCenterOfMass { get; }
worldCenterOfMass: Центр масс в мировых координатах; в текущей реализации равен `transform.position`.
# public void AddForce(float3 force, ForceMode mode = ForceMode.Force)
AddForce: Прикладывает силу к центру тела (мировые оси). Режим `mode` задаёт смысл вектора: `Force` и `Impulse` зависят от массы, `VelocityChange` и `Acceleration` её игнорируют. Для кинематического тела игнорируется.
# public void AddTorque(float3 torque, ForceMode mode = ForceMode.Force)
AddTorque: Прикладывает вращающий момент (мировые оси). `Impulse` и `VelocityChange` дают мгновенный угловой импульс, `Force` и `Acceleration` — непрерывный момент; на массу режимы `VelocityChange`/`Acceleration` не пересчитываются.
# public void MovePosition(float3 position)
MovePosition: Перемещает тело в указанную мировую позицию, устанавливая `transform.position` немедленно; для кинематического тела так двигать правильно (физика получит скорость от смещения).
# public void MoveRotation(quaternion rot)
MoveRotation: Поворачивает тело в указанное мировое вращение, устанавливая `transform.rotation` немедленно.
# public void AddRelativeForce(float3 force, ForceMode mode = ForceMode.Force)
AddRelativeForce: Как `AddForce`, но вектор силы задан в локальных осях тела (поворачивается на `transform.rotation`).
# public void AddRelativeTorque(float3 torque, ForceMode mode = ForceMode.Force)
AddRelativeTorque: Как `AddTorque`, но вектор момента задан в локальных осях тела.
# public void AddForceAtPosition(float3 force, float3 position, ForceMode mode = ForceMode.Force)
AddForceAtPosition: Прикладывает силу в мировой точке: центральную силу плюс момент `Cross(position - worldCenterOfMass, force)`. Режим применяется и к силе, и к моменту.
# public void AddExplosionForce(float explosionForce, float3 explosionPosition, float explosionRadius, float upwardsModifier = 0f, ForceMode mode = ForceMode.Force)
AddExplosionForce: Отталкивает тело от точки взрыва с линейным затуханием до нуля на `explosionRadius` (за радиусом ничего не происходит; при радиусе 0 затухания нет). `upwardsModifier` добавляется к вертикальной составляющей направления, подбрасывая тело; момент не создаётся.
# public float3 GetPointVelocity(float3 worldPoint)
GetPointVelocity: Возвращает скорость точки тела, заданной в мировых координатах (линейная скорость плюс вклад вращения).
# public float3 GetRelativePointVelocity(float3 relativePoint)
GetRelativePointVelocity: Возвращает скорость точки тела, заданной в локальных координатах объекта.

@@ ZEngine.Collider
# class Collider : Component
summary: Базовый класс 3D-коллайдеров (`BoxCollider`, `SphereCollider`, `CapsuleCollider`, `MeshCollider`, `CharacterController`): общие параметры формы контакта и режим триггера.
remarks: Коллайдер без `Rigidbody` на том же объекте — статический; для объекта, который часто двигается, добавьте кинематический `Rigidbody`. Размеры коллайдеров умножаются на мировой масштаб объекта. Матрица столкновений слоёв задаётся в Project Settings, на запросы (`Physics.Raycast` и др.) она не влияет — там работает только маска слоёв.
example: Триггерная зона и сбор предметов
```csharp
using ZEngine;

public class Pickup : MonoBehaviour
{
    void Start()
    {
        // Делаем коллайдер триггером: сквозь него проходят, но вызывается OnTriggerEnter.
        GetComponent<Collider>().isTrigger = true;
    }

    void OnTriggerEnter(Collider other)
    {
        Debug.Log($"{other.gameObject.name} подобрал {name}");
        Destroy(gameObject);
    }
}
```
members:
# public Collider()
.ctor: Создаёт компонент; создавайте через `AddComponent` конкретного наследника.
# public bool enabled { get; set; }
enabled: Включён ли коллайдер. Выключенный не участвует в симуляции и в запросах `Physics`; тело объекта пересобирается на следующем шаге физики.
# public bool isTrigger { get; set; }
isTrigger: true, если коллайдер — триггер: не создаёт физического столкновения, а только сообщения `OnTriggerEnter`/`OnTriggerExit`. Событие возникает, когда в паре участвует движущееся тело.
# public float friction { get; set; }
friction: Трение поверхности (по умолчанию 0.5).
# public float bounciness { get; set; }
bounciness: Упругость, коэффициент восстановления от 0 (нет отскока) до 1 (по умолчанию 0).

@@ ZEngine.BoxCollider
# sealed class BoxCollider : Collider
summary: Коллайдер в форме прямоугольного параллелепипеда.
members:
# public BoxCollider()
.ctor: Создаёт коллайдер-параллелепипед размером (1, 1, 1).
# public float3 center { get; set; }
center: Центр коробки в локальных координатах объекта (по умолчанию нулевой).
# public float3 size { get; set; }
size: Размер коробки по трём осям в локальных единицах (по умолчанию (1, 1, 1)); умножается на мировой масштаб объекта.

@@ ZEngine.SphereCollider
# sealed class SphereCollider : Collider
summary: Коллайдер в форме сферы.
members:
# public SphereCollider()
.ctor: Создаёт коллайдер-сферу радиусом 0.5.
# public float radius { get; set; }
radius: Радиус сферы в локальных единицах (по умолчанию 0.5); умножается на наибольшую из абсолютных компонент масштаба объекта.

@@ ZEngine.CapsuleCollider
# sealed class CapsuleCollider : Collider
summary: Коллайдер в форме капсулы, вытянутой вдоль локальной оси Y.
members:
# public CapsuleCollider()
.ctor: Создаёт вертикальную капсулу радиусом 0.5 и высотой 2.
# public float radius { get; set; }
radius: Радиус цилиндра и полусфер капсулы (по умолчанию 0.5); масштабируется по большей из осей X и Z.
# public float height { get; set; }
height: Полная высота капсулы вместе с полусферами (по умолчанию 2); масштабируется по оси Y.

@@ ZEngine.MeshCollider
# sealed class MeshCollider : Collider
summary: Коллайдер по форме меша: точный по треугольникам у статических тел или выпуклая оболочка.
remarks: Точный (невыпуклый) коллайдер работает только у статических тел. У движущегося тела (с `Rigidbody`) всегда строится выпуклая оболочка (около 40 вершин), независимо от `convex`.
members:
# public MeshCollider()
.ctor: Создаёт коллайдер, использующий меш объекта.
# public string sharedMesh { get; set; }
sharedMesh: Ссылка на меш-ассет строкой; пустая строка означает меш из `MeshRenderer` того же объекта.
# public bool convex { get; set; }
convex: true, если используется выпуклая оболочка меша (по умолчанию true); false — точная треугольная геометрия, только для статических тел.

@@ ZEngine.CharacterController
# sealed class CharacterController : Collider
summary: Капсульный контроллер персонажа, который двигается вызовами `Move`/`SimpleMove` со скольжением по поверхностям, подъёмом по ступеням и ограничением уклона, без участия силовой симуляции.
remarks: Контроллер работает без `Rigidbody`. Как в Unity, это `Collider`: его находят `GetComponent<Collider>()`, `RaycastHit.collider` и `Physics.Overlap*`. `Move` сразу после `AddComponent` или включения уже двигает персонажа; выключенный (`enabled = false`) или неактивный контроллер не двигается, а его капсула пропадает из физики на следующем шаге. Динамические тела при касании толкаются. Контроллер сообщает о перекрытии триггеров (`OnTriggerEnter`/`OnTriggerExit`); `OnCollisionEnter` для него не вызывается. Свойства `isTrigger`, `friction` и `bounciness` у контроллера не действуют. `skinWidth` в текущей реализации не влияет на движение.
example: Ходьба и прыжок
```csharp
using ZEngine;

public class Walker : MonoBehaviour
{
    public float speed = 5f;
    public float jumpSpeed = 6f;
    CharacterController cc;
    float verticalSpeed;

    void Start() => cc = GetComponent<CharacterController>();

    void Update()
    {
        float3 move = new float3(Input.GetAxis("Horizontal"), 0f, Input.GetAxis("Vertical")) * speed;

        if (cc.isGrounded)
        {
            verticalSpeed = -1f;
            if (Input.GetKeyDown(KeyCode.Space)) verticalSpeed = jumpSpeed;
        }
        else
        {
            verticalSpeed += Physics.gravity.y * Time.deltaTime;
        }

        move.y = verticalSpeed;
        // Move принимает смещение за кадр, а не скорость.
        CollisionFlags flags = cc.Move(move * Time.deltaTime);
        if ((flags & CollisionFlags.Above) != 0 && verticalSpeed > 0f) verticalSpeed = 0f;
    }
}
```
members:
# public CharacterController()
.ctor: Создаёт контроллер с капсулой высотой 2 и радиусом 0.5.
# public float height { get; set; }
height: Полная высота капсулы в локальных единицах (по умолчанию 2); умножается на масштаб по Y.
# public float radius { get; set; }
radius: Радиус капсулы (по умолчанию 0.5); умножается на большую из компонент масштаба X и Z.
# public float3 center { get; set; }
center: Центр капсулы в локальных координатах объекта (по умолчанию ноль); изменение пересоздаёт капсулу на следующем шаге физики.
# public CollisionFlags collisionFlags { get; }
collisionFlags: Флаги касаний последнего `Move` (или `SimpleMove`) этого контроллера.
# public float slopeLimit { get; set; }
slopeLimit: Максимальный угол уклона в градусах, по которому можно стоять и подниматься (по умолчанию 45; значение ограничивается диапазоном 0–89).
# public float stepOffset { get; set; }
stepOffset: Максимальная высота ступени, которую контроллер преодолевает при движении по земле (по умолчанию 0.3; умножается на масштаб по Y).
# public float skinWidth { get; set; }
skinWidth: Толщина «кожи» контакта (по умолчанию 0.05); изменение пересоздаёт контроллер, но на результат `Move` в текущей реализации не влияет.
# public bool isGrounded { get; }
isGrounded: true, если после последнего `Move`/`SimpleMove` контроллер стоит на поверхности с допустимым уклоном; до первого движения — false.
# public float3 velocity { get; }
velocity: Фактическая скорость контроллера за последний `Move`: смещение, делённое на 1/60 с (а не на реальный `deltaTime`).
# public CollisionFlags Move(float3 motion)
Move: Двигает контроллер на смещение `motion` (в мировых единицах за этот вызов, не скорость) со скольжением по препятствиям; сразу обновляет `transform.position`. Возвращает флаги касаний (`Sides`, `Above`, `Below`); `None` и никакого движения, если контроллер выключен или объект неактивен.
# public bool SimpleMove(float3 speed)
SimpleMove: Двигает контроллер по горизонтали со скоростью `speed` (единиц/с; компонента Y игнорируется), добавляя смещение `gravity * deltaTime` за вызов без накопления вертикальной скорости. Возвращает `isGrounded`.

@@ ZEngine.Joint
# abstract class Joint : Component
summary: Базовый класс 3D-суставов (`FixedJoint`, `HingeJoint`, `SpringJoint`), связывающих тело своего объекта с другим телом или с точкой мира.
remarks: Сустав создаётся между телом своего объекта и `connectedBody`; без `connectedBody` второй конец закреплён в мире. У обоих объектов должно быть тело физики (`Collider`). Точка крепления (`anchor`) и ось шарнира задаются в Inspector, из C# недоступны. Изменение параметров во время игры пересоздаёт сустав.
example: Подвешивание объекта на пружине к телу
```csharp
using ZEngine;

public class Tether : MonoBehaviour
{
    public Rigidbody anchorBody;

    void Start()
    {
        SpringJoint spring = gameObject.AddComponent<SpringJoint>();
        spring.connectedBody = anchorBody;
        spring.frequency = 3f;      // колебаний в секунду
        spring.damping = 0.4f;
        spring.maxDistance = 4f;    // не дальше 4 единиц
        spring.enableCollision = false;
    }
}
```
members:
# protected Joint()
.ctor: Защищённый конструктор; создавайте конкретные суставы через `AddComponent`.
# public Rigidbody? connectedBody { get; set; }
connectedBody: Тело, к которому присоединён сустав; null закрепляет второй конец в мире.
# public bool enableCollision { get; set; }
enableCollision: true, если связанные суставом тела могут сталкиваться друг с другом (по умолчанию false).

@@ ZEngine.FixedJoint
# sealed class FixedJoint : Joint
summary: Жёсткое соединение: тела закрепляются друг относительно друга (сварка), как одно твёрдое тело.
members:
# public FixedJoint()
.ctor: Создаёт жёсткий сустав.

@@ ZEngine.HingeJoint
# sealed class HingeJoint : Joint
summary: Шарнирный сустав: тело может вращаться вокруг одной оси (дверь, колесо), опционально в пределах углов.
remarks: Ось вращения и точка крепления задаются в Inspector. Углы пределов ограничиваются диапазоном: нижний −178…0, верхний 0…178 градусов.
members:
# public HingeJoint()
.ctor: Создаёт шарнирный сустав с осью Y.
# public bool useLimits { get; set; }
useLimits: true, если вращение ограничено углами `minAngle`…`maxAngle` (по умолчанию false).
# public float minAngle { get; set; }
minAngle: Нижний предел угла в градусах (по умолчанию −45; значение сужается до диапазона −178…0).
# public float maxAngle { get; set; }
maxAngle: Верхний предел угла в градусах (по умолчанию 45; значение сужается до диапазона 0…178).

@@ ZEngine.SpringJoint
# sealed class SpringJoint : Joint
summary: Пружинный сустав (distance-сустав): удерживает точки тел на расстоянии, как пружина, канат или жёсткая штанга.
remarks: Режим зависит от параметров: при `frequency > 0` — упругая пружина с пределами длины; при `frequency = 0` и `maxDistance > minDistance` — канат (свободен между пределами, без силы пружины); иначе — жёсткая штанга длины покоя. Длина покоя — расстояние между точками в момент создания сустава.
members:
# public SpringJoint()
.ctor: Создаёт пружинный сустав.
# public float frequency { get; set; }
frequency: Частота колебаний пружины в герцах (по умолчанию 2); 0 отключает пружину.
# public float damping { get; set; }
damping: Коэффициент затухания пружины (по умолчанию 0.3); 0 — без затухания, 1 — критическое.
# public float minDistance { get; set; }
minDistance: Минимальная длина; 0 означает длину покоя (расстояние при создании).
# public float maxDistance { get; set; }
maxDistance: Максимальная длина; 0 означает длину покоя (расстояние при создании).

@@ ZEngine.Physics
# static class Physics
summary: Статический доступ к 3D-физике: гравитация и запросы к сцене — лучи, развёртки форм (cast) и проверки пересечений.
remarks: **Маска слоёв.** Параметр `layerMask` — битовая маска: бит `i` включает слой `i` (`1 << layer`, `LayerMask.GetMask("Ground")`, инверсия — `~mask`). Значение по умолчанию `Physics.DefaultRaycastLayers` (-1) включает все 32 слоя, в том числе `Ignore Raycast`. Матрица столкновений на запросы не влияет. **Триггеры.** По умолчанию триггер-коллайдеры игнорируются; чтобы их учесть, передайте `queryTriggers = true` или `QueryTriggerInteraction.Collide` (`UseGlobal` равно `Ignore`: глобальной настройки нет). **Промах.** При отсутствии попадания методы возвращают `false`, а `out RaycastHit hit` получает `default` (нулевые `point`/`normal`/`distance`, `gameObject == null`). **Направление и дальность.** `direction` нормализуется внутри; нулевой вектор даёт промах. `maxDistance` равное бесконечности (по умолчанию) или `<= 0` трактуется как 100 000 единиц. **Результаты.** Варианты `*All` возвращают по одному (ближайшему) попаданию на объект, по возрастанию расстояния, не более 256; `Overlap*` — по одному `Collider` на объект (первый коллайдер объекта), не более 64 для `OverlapSphere`/`OverlapBox` и 256 для `OverlapCapsule`. Вне Play-режима `Raycast` ищет по мешам рендереров без учёта масок и триггеров, остальные запросы ничего не находят.
example: Выбор объекта кликом мыши
```csharp
using ZEngine;

public class ClickSelector : MonoBehaviour
{
    public LayerMask selectable;   // маска слоёв из Inspector

    void Update()
    {
        if (!Input.GetMouseButtonDown(0)) return;

        Ray ray = Camera.main.ScreenPointToRay(Input.mousePosition);
        if (Physics.Raycast(ray, out RaycastHit hit, 100f, selectable.value))
        {
            Debug.Log($"Попали в {hit.gameObject.name} на расстоянии {hit.distance:F1}, точка {hit.point}");
            Debug.DrawRay(hit.point, hit.normal, Color.green, 1f);
        }
    }
}
```
example: Проверка пола и обзор вокруг
```csharp
using ZEngine;

public class Sensors : MonoBehaviour
{
    void FixedUpdate()
    {
        // Земля под ногами: короткий луч вниз, только слой Default.
        int ground = LayerMask.GetMask("Default");
        bool grounded = Physics.Raycast(transform.position, math.down(), 1.1f, ground);

        // Все коллайдеры в радиусе 5 (триггеры учитываем).
        Collider[] near = Physics.OverlapSphere(transform.position, 5f, Physics.DefaultRaycastLayers, true);

        // Линия видимости до цели.
        bool blocked = Physics.Linecast(transform.position, transform.position + transform.forward * 10f);

        Debug.Log($"grounded={grounded}, рядом={near.Length}, перекрыто={blocked}");
    }
}
```
members:
# public const int DefaultRaycastLayers = -1
DefaultRaycastLayers: Маска слоёв по умолчанию (-1): учитываются все слои, включая `Ignore Raycast`.
# public static float3 gravity { get; set; }
gravity: Вектор гравитации мира в единицах/с² (по умолчанию (0, −9.81, 0)); можно менять во время игры.
# public static bool Raycast(float3 origin, float3 direction, out RaycastHit hit, float maxDistance = Infinityf)
# public static bool Raycast(float3 origin, float3 direction, float maxDistance = Infinityf)
# public static bool Raycast(float3 origin, float3 direction, float maxDistance, int layerMask, bool queryTriggers = false)
# public static bool Raycast(Ray ray, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
# public static bool Raycast(float3 origin, float3 direction, out RaycastHit hit, float maxDistance, int layerMask, QueryTriggerInteraction queryTriggerInteraction)
# public static bool Raycast(Ray ray, out RaycastHit hit, float maxDistance, int layerMask, QueryTriggerInteraction queryTriggerInteraction)
# public static bool Raycast(float3 origin, float3 direction, out RaycastHit hit, float maxDistance, int layerMask, bool queryTriggers = false)
# public static bool Raycast(Ray ray, out RaycastHit hit, float maxDistance = Infinityf)
# public static bool Raycast(Ray ray, out RaycastHit hit, float maxDistance, int layerMask, bool queryTriggers = false)
Raycast: Пускает луч и сообщает, есть ли попадание. Перегрузки: с `out RaycastHit hit` возвращают данные ближайшего попадания; без `hit` — только `bool`; принимают `Ray` или пару `origin`/`direction`, `maxDistance`, `layerMask`, а триггеры задаются либо `bool queryTriggers`, либо `QueryTriggerInteraction` (только `Collide` включает триггеры). Без `layerMask` проверяются все слои.
# public static RaycastHit[] RaycastAll(Ray ray, float maxDistance, int layerMask, QueryTriggerInteraction queryTriggerInteraction)
# public static RaycastHit[] RaycastAll(float3 origin, float3 direction, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
# public static RaycastHit[] RaycastAll(Ray ray, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
RaycastAll: Возвращает все попадания луча (ближайшее на каждый объект), отсортированные по расстоянию; пустой массив при промахе. Принимает `Ray` либо `origin`/`direction`; триггеры — `bool` или `QueryTriggerInteraction`.
# public static bool SphereCast(Ray ray, float radius, out RaycastHit hit, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
# public static bool SphereCast(float3 origin, float radius, float3 direction, out RaycastHit hit, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
SphereCast: Протягивает сферу радиуса `radius` вдоль луча и возвращает ближайшее попадание (`hit.distance` — путь центра сферы, `hit.point` — точка касания). Перегрузки принимают `Ray` или `origin` + `direction`. Вне Play всегда false.
# public static Collider[] OverlapSphere(float3 position, float radius, int layerMask, QueryTriggerInteraction queryTriggerInteraction)
# public static Collider[] OverlapSphere(float3 center, float radius, int layerMask = -1, bool queryTriggers = false)
OverlapSphere: Возвращает коллайдеры, пересекающие сферу (по одному на объект, порядок не связан с расстоянием, максимум 64). Перегрузка с `QueryTriggerInteraction` вместо `bool queryTriggers`.
# public static bool CheckSphere(float3 center, float radius, int layerMask = -1, bool queryTriggers = false)
CheckSphere: Возвращает true, если сферу пересекает хотя бы один коллайдер выбранных слоёв.
# public static Collider[] OverlapBox(float3 center, float3 halfExtents, quaternion? orientation = default, int layerMask = -1, bool queryTriggers = false)
OverlapBox: Возвращает коллайдеры, пересекающие коробку с центром `center`, половинными размерами `halfExtents` и ориентацией `orientation` (null — без поворота); максимум 64.
# public static bool Linecast(float3 start, float3 end, out RaycastHit hit, int layerMask = -1, bool queryTriggers = false)
# public static bool Linecast(float3 start, float3 end, int layerMask = -1, bool queryTriggers = false)
Linecast: Проверяет отрезок от `start` до `end`: true, если на нём есть коллайдер; перегрузка с `out RaycastHit` возвращает ближайшее попадание. При `start == end` всегда false.
# public static bool BoxCast(float3 center, float3 halfExtents, float3 direction, out RaycastHit hit, quaternion? orientation = default, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
BoxCast: Протягивает коробку (`center`, `halfExtents`, `orientation`) вдоль `direction` и возвращает ближайшее попадание. Порядок аргументов: `direction` и `out hit` идут перед `orientation` (отличается от Unity).
# public static bool CapsuleCast(float3 point1, float3 point2, float radius, float3 direction, out RaycastHit hit, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
CapsuleCast: Протягивает капсулу, заданную центрами полусфер `point1`, `point2` и радиусом, вдоль `direction`; возвращает ближайшее попадание.
# public static bool CheckBox(float3 center, float3 halfExtents, quaternion? orientation = default, int layerMask = -1, bool queryTriggers = false)
CheckBox: Возвращает true, если коробку пересекает хотя бы один коллайдер выбранных слоёв.
# public static bool CheckCapsule(float3 start, float3 end, float radius, int layerMask = -1, bool queryTriggers = false)
CheckCapsule: Возвращает true, если капсулу (центры полусфер `start`, `end`, радиус) пересекает хотя бы один коллайдер выбранных слоёв.
# public static Collider[] OverlapCapsule(float3 point0, float3 point1, float radius, int layerMask = -1, bool queryTriggers = false)
OverlapCapsule: Возвращает коллайдеры, пересекающие капсулу с центрами полусфер `point0`, `point1` и радиусом `radius` (по одному на объект, максимум 256).
# public static int OverlapSphereNonAlloc(float3 position, float radius, Collider[] results, int layerMask = -1, bool queryTriggers = false)
OverlapSphereNonAlloc: Записывает пересекающие сферу коллайдеры в `results` и возвращает их число; лишние сверх длины массива отбрасываются. Внутри всё равно выделяет временный массив.
# public static int RaycastNonAlloc(Ray ray, RaycastHit[] results, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
RaycastNonAlloc: Записывает попадания луча в `results` (по возрастанию расстояния) и возвращает их число; лишние сверх длины массива отбрасываются.
# public static RaycastHit[] SphereCastAll(float3 origin, float radius, float3 direction, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
SphereCastAll: Возвращает все попадания развёртки сферы (ближайшее на объект), по возрастанию расстояния, максимум 256.
# public static RaycastHit[] BoxCastAll(float3 center, float3 halfExtents, float3 direction, quaternion? orientation = default, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
BoxCastAll: Возвращает все попадания развёртки коробки (ближайшее на объект), по возрастанию расстояния, максимум 256.
# public static RaycastHit[] CapsuleCastAll(float3 point1, float3 point2, float radius, float3 direction, float maxDistance = Infinityf, int layerMask = -1, bool queryTriggers = false)
CapsuleCastAll: Возвращает все попадания развёртки капсулы (ближайшее на объект), по возрастанию расстояния, максимум 256.
# public static void RaycastBatch(ReadOnlySpan<RaycastCommand> commands, Span<RaycastHit> results)
RaycastBatch: Выполняет набор лучей и записывает ближайшее попадание команды `i` в `results[i]` (`default`, если попадания нет); обрабатывается минимум из длин обоих массивов, выполняется последовательно.

@@ ZEngine.RaycastHit
# struct RaycastHit
summary: Результат запроса `Physics.Raycast` и аналогов: точка, нормаль, расстояние и объект попадания.
remarks: Это структура: при промахе запросы записывают `default` (нулевые векторы, `gameObject == null`). `collider` и `rigidbody` находятся по объекту попадания: `collider` — первый `Collider` объекта (при нескольких коллайдерах не обязательно тот, в который попал луч), `rigidbody` — `Rigidbody` того же объекта (не родителя). У попавшего в `CharacterController` `collider` — сам контроллер; у попавшего в Terrain `collider` равен null, а `gameObject` задан.
members:
# public float3 point
point: Точка попадания в мировых координатах.
# public float3 normal
normal: Нормаль поверхности в точке попадания (мировые координаты).
# public float distance
distance: Расстояние от начала луча (для развёрток — путь формы) до попадания.
# public GameObject? gameObject
gameObject: Объект, в который попали; null при промахе.
# public Transform? transform { get; }
transform: `Transform` объекта попадания; null, если `gameObject` равен null.
# public Collider? collider { get; }
collider: Первый `Collider` объекта попадания; null, если объекта нет или у него нет `Collider`.
# public Rigidbody? rigidbody { get; }
rigidbody: `Rigidbody` объекта попадания; null, если его нет.

@@ ZEngine.RaycastCommand
# struct RaycastCommand
summary: Описание одного луча для пакетного запроса `Physics.RaycastBatch`.
members:
# public RaycastCommand(float3 from, float3 direction, float distance = Infinityf, int layerMask = -1)
.ctor: Создаёт команду луча; `distance` по умолчанию бесконечно, `layerMask` — `Physics.DefaultRaycastLayers`, `queryTriggers` — false.
# public float3 from
from: Начало луча в мировых координатах.
# public float3 direction
direction: Направление луча (нормализуется при выполнении).
# public float distance
distance: Максимальная длина луча; бесконечность или значение `<= 0` означает 100 000 единиц.
# public int layerMask
layerMask: Маска слоёв: бит `i` включает слой `i`.
# public bool queryTriggers
queryTriggers: true, если луч должен попадать в триггеры (по умолчанию false).

@@ ZEngine.Collision
# sealed class Collision
summary: Данные столкновения, передаваемые в `OnCollisionEnter(Collision)` и `OnCollisionExit(Collision)`; описывают второго участника.
remarks: Сообщения приходят обоим участникам; `Collision` всегда описывает другой объект. Есть только `Enter` и `Exit` (нет `Stay`). В текущей реализации `contacts` содержит не более одной точки (при выходе — пусто). Нормаль контакта в 3D направлена от получателя сообщения к другому объекту (в `Collision2D` — наоборот).
example: Реакция на удар
```csharp
using ZEngine;

public class ImpactDamage : MonoBehaviour
{
    public float threshold = 5f;

    void OnCollisionEnter(Collision collision)
    {
        float speed = math.length(collision.relativeVelocity);
        if (speed < threshold) return;

        Debug.Log($"Сильный удар ({speed:F1}) об {collision.gameObject.name}");
        if (collision.contacts.Length > 0)
            Debug.DrawRay(collision.contacts[0].point, collision.contacts[0].normal * 2f, Color.red, 2f);
    }
}
```
members:
# public GameObject gameObject { get; }
gameObject: Другой объект, с которым произошло столкновение.
# public Transform transform { get; }
transform: `Transform` другого объекта.
# public Collider? collider { get; }
collider: Первый `Collider` другого объекта; null, если коллайдеров нет.
# public Rigidbody? rigidbody { get; }
rigidbody: `Rigidbody` другого объекта; null, если его нет.
# public float3 relativeVelocity { get; }
relativeVelocity: Относительная скорость тел в момент контакта (для сильного удара — вдоль нормали).
# public ContactPoint[] contacts { get; }
contacts: Точки контакта; в текущей реализации не более одной (пустой массив, если данных нет).

@@ ZEngine.ContactPoint
# struct ContactPoint
summary: Точка контакта двух коллайдеров: положение и нормаль.
members:
# public float3 point
point: Точка контакта в мировых координатах.
# public float3 normal
normal: Нормаль контакта (мировые координаты); направлена от получателя сообщения к другому объекту.

@@ ZEngine.ForceMode
# enum ForceMode
summary: Способ применения силы или момента в `Rigidbody.AddForce`/`AddTorque`: непрерывное или мгновенное воздействие, с учётом массы или без.
members:
# Force = 0
Force: Непрерывная сила (ньютоны): действует на протяжении шага, зависит от массы.
# Impulse = 1
Impulse: Мгновенный импульс (кг·м/с): изменение скорости зависит от массы.
# VelocityChange = 2
VelocityChange: Мгновенное изменение скорости, масса игнорируется.
# Acceleration = 3
Acceleration: Непрерывное ускорение (м/с²), масса игнорируется.

@@ ZEngine.RigidbodyConstraints
# enum RigidbodyConstraints
summary: Флаги заморозки движения и вращения `Rigidbody` по осям; комбинируются через `|`.
members:
# None = 0
None: Ничего не заморожено.
# FreezePositionX = 2
FreezePositionX: Запрещает смещение вдоль мировой оси X.
# FreezePositionY = 4
FreezePositionY: Запрещает смещение вдоль мировой оси Y.
# FreezePositionZ = 8
FreezePositionZ: Запрещает смещение вдоль мировой оси Z.
# FreezeRotationX = 16
FreezeRotationX: Запрещает вращение вокруг оси X.
# FreezeRotationY = 32
FreezeRotationY: Запрещает вращение вокруг оси Y.
# FreezeRotationZ = 64
FreezeRotationZ: Запрещает вращение вокруг оси Z.
# FreezePosition = 14
FreezePosition: Запрещает смещение по всем трём осям (X, Y, Z).
# FreezeRotation = 112
FreezeRotation: Запрещает вращение вокруг всех трёх осей.
# FreezeAll = 126
FreezeAll: Запрещает и смещение, и вращение по всем осям.

@@ ZEngine.QueryTriggerInteraction
# enum QueryTriggerInteraction
summary: Режим учёта триггер-коллайдеров в запросах `Physics`, принимающих это перечисление.
remarks: В запросах, где вместо перечисления есть параметр `bool queryTriggers`, `true` соответствует `Collide`, `false` — `Ignore`.
members:
# UseGlobal = 0
UseGlobal: Использовать глобальную настройку; отдельной глобальной настройки нет, поэтому триггеры игнорируются (как `Ignore`).
# Ignore = 1
Ignore: Запрос не видит триггеры.
# Collide = 2
Collide: Запрос попадает в триггеры наравне с обычными коллайдерами.

@@ ZEngine.CollisionFlags
# enum CollisionFlags
summary: Флаги сторон, с которыми контроллер столкнулся при `CharacterController.Move`; комбинируются через `|`.
members:
# None = 0
None: Столкновений не было (или тело контроллера ещё не создано).
# Sides = 1
Sides: Движение по горизонтали заблокировано: пройдено менее 90% запрошенного смещения.
# Above = 2
Above: Контроллер упёрся в препятствие сверху при движении вверх.
# Below = 4
Below: Контроллер стоит на поверхности (то же, что `isGrounded`).

@@ ZEngine.Physics2D
# static class Physics2D
summary: Статический доступ к 2D-физике (мир Box2D в плоскости XY): гравитация и запросы — лучи, развёртки и проверки пересечений.
remarks: **Маска слоёв.** `layerMask` — битовая маска: бит `i` включает слой `i` (`1 << layer`, `LayerMask.GetMask(...)`). Лучи и развёртки (`Raycast`, `RaycastAll`, `Linecast`, `CircleCast`, `BoxCast`) по умолчанию используют `DefaultRaycastLayers` (-5: все слои, кроме `Ignore Raycast`), `Overlap*` — `AllLayers` (-1). **Триггеры.** Запросы не видят триггеры, пока `queriesHitTriggers` равен false (по умолчанию false, в отличие от Unity). **Промах.** Одиночные запросы возвращают `default(RaycastHit2D)`: `collider == null`, неявное приведение к `bool` даёт false, векторы нулевые; `Overlap*` возвращают null или пустой массив. **Направление и дальность.** Нулевое направление даёт промах; бесконечная `distance` (по умолчанию) трактуется как 1 000 000 единиц. Запросы работают только в Play-режиме и видят только коллайдеры 2D.
example: Проверка земли и обзор вокруг
```csharp
using ZEngine;

public class Sensors2D : MonoBehaviour
{
    void FixedUpdate()
    {
        // Земля под ногами: луч вниз, исключая слой самого объекта.
        int mask = ~(1 << gameObject.layer);
        RaycastHit2D ground = Physics2D.Raycast(transform.position.xy, new float2(0f, -1f), 0.6f, mask);
        if (ground)
            Debug.Log($"Стоим на {ground.collider.gameObject.name}, нормаль {ground.normal}");

        // Ближайший коллайдер в радиусе 3.
        Collider2D enemy = Physics2D.OverlapCircle(transform.position.xy, 3f);
        if (enemy != null) Debug.Log($"Рядом {enemy.gameObject.name}");
    }
}
```
members:
# public const int DefaultRaycastLayers = -5
DefaultRaycastLayers: Маска слоёв по умолчанию для лучей и развёрток (-5): все слои, кроме `Ignore Raycast` (слой 2).
# public const int AllLayers = -1
AllLayers: Маска, включающая все слои (-1); значение по умолчанию у `Overlap*`.
# public static bool queriesHitTriggers { get; set; }
queriesHitTriggers: true, если запросы попадают в триггер-коллайдеры; по умолчанию false. Статическая настройка, действует на все запросы.
# public static float2 gravity { get; set; }
gravity: Гравитация 2D-мира в единицах/с² (по умолчанию (0, −9.81)); запись обновляет и текущий мир, и значение в настройках проекта.
# public static RaycastHit2D Raycast(float2 origin, float2 direction, float distance = Infinityf, int layerMask = -5)
Raycast: Пускает луч и возвращает ближайшее попадание; при промахе — `default` (приводится к false).
# public static RaycastHit2D[] RaycastAll(float2 origin, float2 direction, float distance = Infinityf, int layerMask = -5)
RaycastAll: Возвращает все попадания луча (одно на коллайдер, ближайшее) по возрастанию расстояния; пустой массив при промахе.
# public static RaycastHit2D Linecast(float2 start, float2 end, int layerMask = -5)
Linecast: Проверяет отрезок от `start` до `end` и возвращает ближайшее попадание; при `start == end` — промах.
# public static Collider2D[] OverlapCircleAll(float2 point, float radius, int layerMask = -1)
OverlapCircleAll: Возвращает все коллайдеры, пересекающие круг (по одному на объект — первый `Collider2D` объекта).
# public static Collider2D? OverlapCircle(float2 point, float radius, int layerMask = -1)
OverlapCircle: Возвращает один коллайдер из пересекающих круг (не обязательно ближайший) или null.
# public static Collider2D[] OverlapBoxAll(float2 point, float2 size, float angle, int layerMask = -1)
OverlapBoxAll: Возвращает все коллайдеры, пересекающие прямоугольник с центром `point`, полным размером `size`, повёрнутый на `angle` градусов вокруг Z.
# public static Collider2D? OverlapBox(float2 point, float2 size, float angle, int layerMask = -1)
OverlapBox: Возвращает один коллайдер из пересекающих прямоугольник или null.
# public static Collider2D[] OverlapPointAll(float2 point, int layerMask = -1)
OverlapPointAll: Возвращает все коллайдеры, содержащие точку `point`.
# public static Collider2D? OverlapPoint(float2 point, int layerMask = -1)
OverlapPoint: Возвращает один коллайдер, содержащий точку, или null.
# public static RaycastHit2D CircleCast(float2 origin, float radius, float2 direction, float distance = Infinityf, int layerMask = -5)
CircleCast: Протягивает круг радиуса `radius` вдоль `direction` и возвращает ближайшее попадание (`distance` — путь центра круга).
# public static RaycastHit2D BoxCast(float2 origin, float2 size, float angle, float2 direction, float distance = Infinityf, int layerMask = -5)
BoxCast: Протягивает прямоугольник (`size`, `angle` в градусах) вдоль `direction` и возвращает ближайшее попадание.
CircleCastAll: Возвращает все попадания вдоль движения круга `CircleCast`.
BoxCastAll: Возвращает все попадания вдоль движения прямоугольника `BoxCast`.
GetLayerCollisionMask: Возвращает битовую маску слоёв, с которыми сталкивается указанный слой.
IgnoreLayerCollision: Включает или отключает столкновения между двумя слоями.
GetIgnoreLayerCollision: Возвращает `true`, если столкновения между указанными слоями отключены.
IgnoreCollision: Включает или отключает столкновения между двумя конкретными `Collider2D`.

@@ ZEngine.Rigidbody2D
# sealed class Rigidbody2D : Behaviour
summary: Компонент твёрдого тела 2D-физики: динамическое, кинематическое или статическое тело в плоскости XY с вращением вокруг Z.
remarks: Тело владеет коллайдерами 2D на своём объекте и на дочерних объектах без собственного `Rigidbody2D` (составное тело). Коллайдеры без `Rigidbody2D` — статические. Позиция берётся из `transform.position` (X, Y), поворот — из `transform.eulerAngles.z`; Z-координата и наклон не изменяются. Силы и скорость работают только в Play-режиме при включённом `simulated`; пока тело не создано, `velocity` возвращает нулевой вектор. Угловые величины — в градусах.
example: Движение и прыжок платформера
```csharp
using ZEngine;

public class Mover2D : MonoBehaviour
{
    public float speed = 5f;
    public float jumpImpulse = 7f;
    Rigidbody2D rb;

    void Start() => rb = GetComponent<Rigidbody2D>();

    void FixedUpdate()
    {
        // Горизонтальная скорость задаётся напрямую, вертикальная остаётся от физики.
        rb.velocity = new float2(Input.GetAxis("Horizontal") * speed, rb.velocity.y);

        if (Input.GetKey(KeyCode.Space) && math.abs(rb.velocity.y) < 0.01f)
            rb.AddForce(new float2(0f, 1f) * jumpImpulse, ForceMode2D.Impulse);
    }
}
```
members:
# public Rigidbody2D()
.ctor: Создаёт компонент `Rigidbody2D` (динамическое тело массой 1).
# public RigidbodyType2D bodyType { get; set; }
bodyType: Тип тела: `Dynamic` (силы и столкновения), `Kinematic` (двигается кодом, толкает динамические), `Static` (неподвижное).
# public bool isKinematic { get; set; }
isKinematic: true, если `bodyType` равно `Kinematic`; установка true включает `Kinematic`, false — `Dynamic`.
# public float mass { get; set; }
mass: Масса тела (по умолчанию 1); при активной симуляции возвращает действующую массу тела.
# public float drag { get; set; }
drag: Линейное демпфирование скорости (по умолчанию 0).
# public float angularDrag { get; set; }
angularDrag: Угловое демпфирование (по умолчанию 0.05).
# public float gravityScale { get; set; }
gravityScale: Множитель действующей на тело гравитации (по умолчанию 1; 0 — без гравитации, отрицательное — вверх).
# public bool freezeRotation { get; set; }
freezeRotation: true, если вращение тела вокруг Z заблокировано.
# public bool simulated { get; set; }
simulated: true, если тело участвует в симуляции (по умолчанию true); при false тело не создаётся (силы и скорость не действуют), а коллайдеры объекта остаются в мире как статические.
# public CollisionDetectionMode2D collisionDetectionMode { get; set; }
collisionDetectionMode: Режим обнаружения столкновений: `Discrete` или `Continuous` (для быстрых тел, не пролетающих сквозь тонкие коллайдеры).
# public float2 velocity { get; set; }
velocity: Линейная скорость в единицах/с. Запись немедленно меняет скорость тела.
# public float angularVelocity { get; set; }
angularVelocity: Угловая скорость в градусах/с.
# public float2 position { get; }
position: Позиция тела (XY) в мировых координатах; только чтение, берётся из `Transform`.
# public float rotation { get; }
rotation: Угол поворота вокруг Z в градусах; только чтение, берётся из `transform.eulerAngles.z`.
# public void AddForce(float2 force, ForceMode2D mode = ForceMode2D.Force)
AddForce: Прикладывает силу к центру тела; `ForceMode2D.Force` действует непрерывно, `Impulse` — мгновенно (зависят от массы). Вне Play игнорируется.
# public void AddForceAtPosition(float2 force, float2 position, ForceMode2D mode = ForceMode2D.Force)
AddForceAtPosition: Прикладывает силу в мировой точке `position`, создавая и линейное, и вращательное воздействие.
# public void AddTorque(float torque, ForceMode2D mode = ForceMode2D.Force)
AddTorque: Прикладывает вращающий момент вокруг Z (`Force` — непрерывный, `Impulse` — мгновенный).
# public void MovePosition(float2 position)
MovePosition: Задаёт телу скорость, при которой оно за 1/50 с придёт в позицию `position`; предназначен для кинематических тел (толкает динамические).
# public void MoveRotation(float angle)
MoveRotation: Поворачивает тело к углу `angle` (градусы) аналогично `MovePosition`.
# public bool IsAwake()
IsAwake: Возвращает true, если тело бодрствует, а не «спит» (в покое физика усыпляет тела).
# public void WakeUp()
WakeUp: Пробуждает тело.
# public void Sleep()
Sleep: Усыпляет тело (оно перестанет участвовать в расчёте до воздействия).
constraints: Флаги заморозки перемещения и вращения (`RigidbodyConstraints2D`).
interpolation: Режим интерполяции позиции тела между шагами физики (`RigidbodyInterpolation2D`).

@@ ZEngine.Collider2D
# class Collider2D : Behaviour
summary: Базовый класс 2D-коллайдеров: общие параметры контакта, режим триггера и связь с эффекторами.
remarks: Коллайдер принадлежит ближайшему `Rigidbody2D` среди своего объекта и предков; без него — статический. Изменение формы во время игры пересоздаёт фигуры коллайдера. Размеры масштабируются по мировому масштабу объекта.
example: Одностороння платформа
```csharp
using ZEngine;

public class OneWayPlatform : MonoBehaviour
{
    void Start()
    {
        // Коллайдер работает с эффектором платформы на этом же объекте.
        var col = GetComponent<BoxCollider2D>();
        col.usedByEffector = true;
        col.friction = 0.8f;

        var platform = gameObject.AddComponent<PlatformEffector2D>();
        platform.useOneWay = true;
        platform.surfaceArc = 160f;
    }
}
```
members:
# public Collider2D()
.ctor: Создаёт компонент; создавайте через `AddComponent` конкретного наследника.
# public float2 offset { get; set; }
offset: Смещение формы коллайдера от центра объекта в локальных координатах.
# public bool isTrigger { get; set; }
isTrigger: true, если коллайдер — триггер (сообщения `OnTriggerEnter2D`/`OnTriggerExit2D`, без физического отклика).
# public bool usedByEffector { get; set; }
usedByEffector: true, если коллайдер обслуживает эффектор (`Area`/`Point`/`Buoyancy`/`Surface`/`Platform`) на том же объекте; по умолчанию false.
# public bool usedByComposite { get; set; }
usedByComposite: true, если коллайдер помечен как часть составного коллайдера; в текущей реализации только хранится и на симуляцию не влияет.
# public float friction { get; set; }
friction: Трение поверхности (по умолчанию 0.4).
# public float bounciness { get; set; }
bounciness: Упругость, от 0 до 1 (по умолчанию 0).
# public Rigidbody2D? attachedRigidbody { get; }
attachedRigidbody: Ближайший `Rigidbody2D` на объекте коллайдера или его предках; null, если тела нет.

@@ ZEngine.BoxCollider2D
# sealed class BoxCollider2D : Collider2D
summary: Коллайдер 2D в форме прямоугольника.
members:
# public BoxCollider2D()
.ctor: Создаёт прямоугольный коллайдер размером (1, 1).
# public float2 size { get; set; }
size: Ширина и высота прямоугольника в локальных единицах (по умолчанию (1, 1)).
# public float edgeRadius { get; set; }
edgeRadius: Радиус скругления углов (по умолчанию 0); увеличивает размер формы на эту величину по краям.

@@ ZEngine.CircleCollider2D
# sealed class CircleCollider2D : Collider2D
summary: Коллайдер 2D в форме круга.
members:
# public CircleCollider2D()
.ctor: Создаёт круглый коллайдер радиусом 0.5.
# public float radius { get; set; }
radius: Радиус круга в локальных единицах (по умолчанию 0.5); масштабируется по большей из компонент масштаба X и Y.

@@ ZEngine.CapsuleCollider2D
# sealed class CapsuleCollider2D : Collider2D
summary: Коллайдер 2D в форме капсулы (прямоугольник со скруглёнными концами).
members:
# public CapsuleCollider2D()
.ctor: Создаёт вертикальную капсулу размером (0.5, 1).
# public float2 size { get; set; }
size: Размеры капсулы (по умолчанию (0.5, 1)): для `Vertical` X — диаметр, Y — полная длина; для `Horizontal` — наоборот.
# public CapsuleDirection2D direction { get; set; }
direction: Ориентация капсулы: `Vertical` или `Horizontal`.

@@ ZEngine.PolygonCollider2D
# sealed class PolygonCollider2D : PointsCollider2D
summary: Коллайдер 2D в форме многоугольника по списку вершин `points`; допускает вогнутые контуры.
remarks: Вогнутые и крупные (больше 8 вершин) контуры автоматически разбиваются на выпуклые треугольники. По умолчанию это квадрат со стороной 1.
members:
# public PolygonCollider2D()
.ctor: Создаёт коллайдер-квадрат со стороной 1.

@@ ZEngine.EdgeCollider2D
# sealed class EdgeCollider2D : PointsCollider2D
summary: Коллайдер 2D в виде ломаной линии (цепочки отрезков) без заливки; используется для земли и границ.
remarks: Ломаная разомкнута. Вершины задаются `points`; по умолчанию это отрезок от (−1, 0) до (1, 0).
members:
# public EdgeCollider2D()
.ctor: Создаёт коллайдер-отрезок от (−1, 0) до (1, 0).
# public float edgeRadius { get; set; }
edgeRadius: Толщина (радиус) линии (по умолчанию 0): при значении больше нуля отрезки получают скруглённые концы.

@@ ZEngine.CompositeCollider2D
# sealed class CompositeCollider2D : Behaviour
summary: Маркер составного коллайдера: предназначен для объединения дочерних коллайдеров в одно тело.
remarks: В текущей реализации компонент не имеет свойств и не меняет симуляцию: коллайдеры дочерних объектов и так входят в тело ближайшего `Rigidbody2D`. Фактически это заглушка.
members:
# public CompositeCollider2D()
.ctor: Создаёт компонент.

@@ ZEngine.PointsCollider2D
# abstract class PointsCollider2D : Collider2D
summary: Базовый класс 2D-коллайдеров, форма которых задаётся списком точек (`PolygonCollider2D`, `EdgeCollider2D`).
members:
# protected PointsCollider2D()
.ctor: Защищённый конструктор; создавайте `PolygonCollider2D` или `EdgeCollider2D` через `AddComponent`.
# public float2[] points { get; set; }
points: Вершины в локальных координатах объекта (смещение `offset` добавляется отдельно). Геттер возвращает копию: после изменения массива присвойте его обратно. Присваивание заменяет форму целиком.

@@ ZEngine.Collision2D
# sealed class Collision2D
summary: Данные 2D-столкновения, передаваемые в `OnCollisionEnter2D(Collision2D)` и `OnCollisionExit2D(Collision2D)`; описывают другого участника.
remarks: Сообщения приходят обоим участникам. Есть только `Enter` и `Exit` (нет `Stay`). `contacts` содержит не более одной точки (при выходе — пусто). Нормаль направлена от другого объекта к получателю.
example: Отскок и урон при падении
```csharp
using ZEngine;

public class FallDamage2D : MonoBehaviour
{
    void OnCollisionEnter2D(Collision2D collision)
    {
        if (collision.contactCount == 0) return;

        ContactPoint2D contact = collision.GetContact(0);
        // Нормаль смотрит от другого объекта к нам: вверх означает приземление на пол.
        bool landedOnGround = contact.normal.y > 0.7f;
        float impact = math.length(collision.relativeVelocity);
        if (landedOnGround && impact > 8f)
            Debug.Log($"Урон от падения: {impact:F1}, точка {contact.point}");
    }
}
```
members:
# public GameObject gameObject { get; }
gameObject: Другой объект, с которым произошло столкновение.
# public Transform transform { get; }
transform: `Transform` другого объекта.
# public Collider2D? collider { get; }
collider: Первый `Collider2D` другого объекта; null, если коллайдеров нет.
# public Rigidbody2D? rigidbody { get; }
rigidbody: `Rigidbody2D`, к которому прикреплён коллайдер другого объекта (на нём или предках); null для статических коллайдеров.
# public float2 relativeVelocity { get; }
relativeVelocity: Относительная скорость тел в момент контакта.
# public ContactPoint2D[] contacts { get; }
contacts: Точки контакта; в текущей реализации не более одной.
# public int contactCount { get; }
contactCount: Число точек в `contacts`.
# public ContactPoint2D GetContact(int index)
GetContact: Возвращает точку контакта по индексу (`0`…`contactCount - 1`); при выходе за границы выбрасывает `IndexOutOfRangeException`.

@@ ZEngine.ContactPoint2D
# struct ContactPoint2D
summary: Точка контакта двух 2D-коллайдеров: положение и нормаль.
members:
# public float2 point
point: Точка контакта в мировых координатах.
# public float2 normal
normal: Нормаль контакта; направлена от другого объекта к получателю сообщения.

@@ ZEngine.RaycastHit2D
# struct RaycastHit2D
summary: Результат 2D-запроса (`Physics2D.Raycast`, `Linecast`, `CircleCast`, `BoxCast`): точка, нормаль, расстояние и коллайдер.
remarks: Приводится к `bool` неявно: `if (Physics2D.Raycast(...))` истинно при попадании. При промахе структура равна `default`: `collider == null`, векторы и числа нулевые.
members:
# public float2 point
point: Точка попадания в мировых координатах.
# public float2 normal
normal: Нормаль поверхности в точке попадания.
# public float distance
distance: Расстояние от начала запроса до попадания в мировых единицах.
# public float fraction
fraction: Доля пройденного пути запроса, от 0 до 1 (`distance` / полная длина).
# public Collider2D? collider { get; }
collider: Первый `Collider2D` объекта попадания; null при промахе.
# public Transform? transform { get; }
transform: `Transform` объекта попадания; null при промахе.
# public Rigidbody2D? rigidbody { get; }
rigidbody: `Rigidbody2D`, к которому прикреплён коллайдер попадания; null, если тела нет или промах.
# public static implicit operator bool(RaycastHit2D h)
operator Implicit: Неявное приведение к `bool`: true, если запрос во что-то попал.

@@ ZEngine.Joint2D
# abstract class Joint2D : Behaviour
summary: Базовый класс 2D-суставов, соединяющих тело своего объекта с другим телом или с точкой мира.
remarks: Сустав создаётся при старте Play или включении компонента; параметры в текущей реализации считываются в момент создания, поэтому изменение их во время игры вступает в силу только после выключения компонента (на шаг физики) и повторного включения. Без `connectedBody` второй конец закреплён в мире. Угловые величины — в градусах.
example: Подвесной мост из шарниров
```csharp
using ZEngine;

public class RopeLink : MonoBehaviour
{
    public Rigidbody2D previous;

    void Start()
    {
        var hinge = gameObject.AddComponent<HingeJoint2D>();
        hinge.connectedBody = previous;
        hinge.anchor = new float2(-0.5f, 0f);      // крепление на левом краю звена
        hinge.autoConfigureConnectedAnchor = true;  // точка на соседнем теле подберётся сама
        hinge.useLimits = true;
        hinge.limits = new JointAngleLimits2D { min = -30f, max = 30f };
    }
}
```
members:
# protected Joint2D()
.ctor: Защищённый конструктор; создавайте конкретные суставы через `AddComponent`.
# public Rigidbody2D? connectedBody { get; set; }
connectedBody: Присоединённое тело; null закрепляет второй конец в мире.
# public float2 anchor { get; set; }
anchor: Точка крепления на теле этого объекта в локальных координатах.
# public float2 connectedAnchor { get; set; }
connectedAnchor: Точка крепления на присоединённом теле (в его локальных координатах) или, без `connectedBody`, в мировых координатах; используется при `autoConfigureConnectedAnchor` равном false.
# public bool autoConfigureConnectedAnchor { get; set; }
autoConfigureConnectedAnchor: true, если точка на втором теле подбирается автоматически под `anchor` (по умолчанию true).
# public bool enableCollision { get; set; }
enableCollision: true, если соединённые тела могут сталкиваться друг с другом (по умолчанию false).

@@ ZEngine.DistanceJoint2D
# sealed class DistanceJoint2D : Joint2D
summary: Сустав, удерживающий две точки на заданном расстоянии (жёсткая штанга) или не дальше него (канат).
members:
# public DistanceJoint2D()
.ctor: Создаёт сустав расстояния.
# public float distance { get; set; }
distance: Расстояние между точками; отрицательное значение (по умолчанию −1) берёт расстояние на момент создания сустава.
# public bool maxDistanceOnly { get; set; }
maxDistanceOnly: true, если сустав только ограничивает максимальное расстояние (канат), а не удерживает его жёстко.

@@ ZEngine.FixedJoint2D
# sealed class FixedJoint2D : Joint2D
summary: Жёсткое соединение двух тел друг с другом (сварка): положение и угол между ними фиксируются.
remarks: Частота и затухание пружинности настраиваются только в Inspector (по умолчанию жёсткое).
members:
# public FixedJoint2D()
.ctor: Создаёт жёсткий сустав.

@@ ZEngine.HingeJoint2D
# sealed class HingeJoint2D : Joint2D
summary: Шарнир: тело вращается вокруг точки крепления, опционально с мотором и пределами угла.
members:
# public HingeJoint2D()
.ctor: Создаёт шарнирный сустав.
# public bool useMotor { get; set; }
useMotor: true, если мотор вращает шарнир со скоростью `motor.motorSpeed`.
# public bool useLimits { get; set; }
useLimits: true, если угол ограничен пределами `limits`.
# public JointMotor2D motor { get; set; }
motor: Параметры мотора: целевая скорость в градусах/с и максимальный момент (по умолчанию 0 и 10000).
# public JointAngleLimits2D limits { get; set; }
limits: Пределы угла шарнира в градусах (по умолчанию −45…45); действуют при `useLimits`.

@@ ZEngine.SliderJoint2D
# sealed class SliderJoint2D : Joint2D
summary: Ползун: тело скользит вдоль оси относительно второго тела, без вращения.
remarks: Пределы смещения (`lowerTranslation`/`upperTranslation`) и параметры мотора (скорость, сила) задаются только в Inspector (по умолчанию −1…1).
members:
# public SliderJoint2D()
.ctor: Создаёт сустав-ползун.
# public float angle { get; set; }
angle: Угол оси скольжения в градусах в системе координат тела (по умолчанию 0 — вдоль X).
# public bool useLimits { get; set; }
useLimits: true, если смещение вдоль оси ограничено пределами из Inspector.
# public bool useMotor { get; set; }
useMotor: true, если включён линейный мотор вдоль оси (параметры мотора — в Inspector).

@@ ZEngine.SpringJoint2D
# sealed class SpringJoint2D : Joint2D
summary: Пружина между двумя точками: тянет их к заданному расстоянию с колебаниями.
members:
# public SpringJoint2D()
.ctor: Создаёт пружинный сустав.
# public float distance { get; set; }
distance: Длина покоя пружины; отрицательное значение (по умолчанию −1) берёт расстояние на момент создания сустава.
# public float frequency { get; set; }
frequency: Частота колебаний в герцах (по умолчанию 1); чем больше, тем жёстче пружина.
# public float dampingRatio { get; set; }
dampingRatio: Коэффициент затухания от 0 (без затухания) до 1 (по умолчанию 0.3).

@@ ZEngine.WheelJoint2D
# sealed class WheelJoint2D : Joint2D
summary: Колёсный сустав: колесо на подвеске с возможным мотором, для транспорта.
remarks: Параметры подвески (частота, затухание, угол оси) задаются только в Inspector.
members:
# public WheelJoint2D()
.ctor: Создаёт колёсный сустав.
# public bool useMotor { get; set; }
useMotor: true, если мотор вращает колесо со скоростью `motorSpeed`.
# public float motorSpeed { get; set; }
motorSpeed: Целевая скорость вращения колеса мотором в градусах/с (по умолчанию 0).

@@ ZEngine.JointAngleLimits2D
# struct JointAngleLimits2D
summary: Нижний и верхний пределы угла сустава в градусах.
members:
# public float min
min: Нижний предел угла в градусах.
# public float max
max: Верхний предел угла в градусах.

@@ ZEngine.JointMotor2D
# struct JointMotor2D
summary: Параметры мотора сустава: целевая скорость и предельный момент.
members:
# public float motorSpeed
motorSpeed: Целевая скорость вращения мотора в градусах/с.
# public float maxMotorTorque
maxMotorTorque: Максимальный момент, который мотор может приложить (по умолчанию 10000).

@@ ZEngine.AreaEffector2D
# sealed class AreaEffector2D : Behaviour
summary: Эффектор области: постоянно толкает динамические тела внутри триггера в заданном направлении (ветер, поток).
remarks: Работает с триггер-коллайдером на том же объекте с включённым `usedByEffector`. Действует на динамические тела внутри триггера. Направление — относительно поворота объекта.
members:
# public AreaEffector2D()
.ctor: Создаёт эффектор области.
# public float forceAngle { get; set; }
forceAngle: Угол направления силы в градусах относительно поворота объекта (0 — вдоль +X).
# public float forceMagnitude { get; set; }
forceMagnitude: Величина силы (по умолчанию 10).

@@ ZEngine.BuoyancyEffector2D
# sealed class BuoyancyEffector2D : Behaviour
summary: Эффектор плавучести: выталкивает погружённые в триггер тела вверх и тормозит их, имитируя жидкость.
remarks: Работает с триггер-коллайдером на том же объекте с включённым `usedByEffector`. Сила зависит от доли погружения тела; затухание задаётся в Inspector.
members:
# public BuoyancyEffector2D()
.ctor: Создаёт эффектор плавучести.
# public float surfaceLevel { get; set; }
surfaceLevel: Высота поверхности жидкости относительно позиции объекта по Y (по умолчанию 0).
# public float density { get; set; }
density: Плотность жидкости (по умолчанию 2); чем больше, тем сильнее выталкивание.

@@ ZEngine.PlatformEffector2D
# sealed class PlatformEffector2D : Behaviour
summary: Эффектор платформы: делает коллайдер односторонним, чтобы тела проходили сквозь него снизу и опирались сверху.
remarks: Работает с обычным (не триггерным) коллайдером на том же объекте с включённым `usedByEffector`.
members:
# public PlatformEffector2D()
.ctor: Создаёт эффектор платформы.
# public bool useOneWay { get; set; }
useOneWay: true, если платформа односторонняя (по умолчанию true).
# public float surfaceArc { get; set; }
surfaceArc: Угол сектора в градусах (по умолчанию 180), в пределах которого платформа непроходима; симметричен относительно её «верха».

@@ ZEngine.PointEffector2D
# sealed class PointEffector2D : Behaviour
summary: Точечный эффектор: притягивает или отталкивает динамические тела внутри триггера относительно позиции объекта.
remarks: Работает с триггер-коллайдером на том же объекте с включённым `usedByEffector`. Режим затухания силы с расстоянием задаётся в Inspector (по умолчанию обратно пропорционально расстоянию).
members:
# public PointEffector2D()
.ctor: Создаёт точечный эффектор.
# public float forceMagnitude { get; set; }
forceMagnitude: Величина силы: положительная отталкивает, отрицательная притягивает (по умолчанию −10).

@@ ZEngine.SurfaceEffector2D
# sealed class SurfaceEffector2D : Behaviour
summary: Эффектор поверхности: конвейер, придающий касающимся телам скорость вдоль поверхности коллайдера.
remarks: Работает с обычным (не триггерным) коллайдером на том же объекте с включённым `usedByEffector`; смена параметра пересоздаёт фигуры коллайдера.
members:
# public SurfaceEffector2D()
.ctor: Создаёт эффектор поверхности.
# public float speed { get; set; }
speed: Скорость движения поверхности вдоль неё (по умолчанию 2); знак задаёт направление.

@@ ZEngine.ForceMode2D
# enum ForceMode2D
summary: Способ применения силы или момента в `Rigidbody2D.AddForce`/`AddTorque`.
members:
# Force = 0
Force: Непрерывная сила: действует на протяжении шага, зависит от массы.
# Impulse = 1
Impulse: Мгновенный импульс: изменяет скорость тела сразу, зависит от массы.

@@ ZEngine.RigidbodyType2D
# enum RigidbodyType2D
summary: Тип тела `Rigidbody2D`.
members:
# Dynamic = 0
Dynamic: Полностью симулируется: гравитация, силы, столкновения.
# Kinematic = 1
Kinematic: Двигается кодом (`MovePosition`, `velocity`), не подчиняется силам, но толкает динамические тела.
# Static = 2
Static: Неподвижное тело; не двигается и не рассчитывается физикой.

@@ ZEngine.CollisionDetectionMode2D
# enum CollisionDetectionMode2D
summary: Режим обнаружения столкновений `Rigidbody2D`.
members:
# Discrete = 0
Discrete: Положение проверяется на каждом шаге; быстрые тела могут пролететь сквозь тонкие коллайдеры.
# Continuous = 1
Continuous: Путь между шагами проверяется непрерывно; точнее, но дороже.

@@ ZEngine.CapsuleDirection2D
# enum CapsuleDirection2D
summary: Ориентация капсулы `CapsuleCollider2D`.
members:
# Vertical = 0
Vertical: Капсула вытянута по вертикали (диаметр по X, длина по Y).
# Horizontal = 1
Horizontal: Капсула вытянута по горизонтали (диаметр по Y, длина по X).
