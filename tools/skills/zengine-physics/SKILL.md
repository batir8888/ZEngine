---
name: zengine-physics
description: Физика 3D и 2D (Rapier) и симуляция ткани (Cloth) в ZEngine: Rigidbody, коллайдеры, CharacterController, суставы, триггеры, запросы Physics/Physics2D, слои, эффекторы 2D, Bone/Mesh Cloth и Physics Debugger. Применяй при настройке динамики, столкновений, трассировки лучей, персонажей и ткани.
---

# Физика и ткань в ZEngine

3D-физика (`rapier3d`) и 2D-физика (`rapier2d`) работают в `zengine-physics`. Симуляция ткани, волос и jiggle-костей (`zengine-cloth`) выполняется отдельным XPBD/PBD-решателем частиц на фиксированном шаге 90 Гц.

## 3D-физика (`Physics`, `Rigidbody`)

- Компоненты: `Rigidbody` (масса, демпфирование, гравитация, `isKinematic`, блокировка осей, continuous), `BoxCollider`, `SphereCollider`, `CapsuleCollider`, `MeshCollider` (точный только у статических тел; у движущихся — выпуклая оболочка), `CharacterController` (`Move`, `SimpleMove`, `isGrounded`, скольжение и автоступеньки), суставы `FixedJoint`, `HingeJoint`, `SpringJoint`.
- **Критично:** тело `Rigidbody` создаётся только при наличии включённого коллайдера на объекте — без него скорость читается как ноль, а силы игнорируются.
- События: `OnCollisionEnter(Collision)`, `OnCollisionExit(Collision)`, `OnTriggerEnter(Collider)`, `OnTriggerExit(Collider)`. Методов `OnCollisionStay` / `OnTriggerStay` нет — отслеживай состояние флагом между `Enter` и `Exit`.
- Запросы (принимают маску слоёв `LayerMask.GetMask(...)` и `QueryTriggerInteraction`):
  - `Raycast`, `Linecast`, `SphereCast`, `BoxCast`, `CapsuleCast`;
  - `*All` (до 256 ближайших попаданий по объекту) и `NonAlloc` (`RaycastNonAlloc`, `OverlapSphereNonAlloc`);
  - `OverlapSphere/Box/Capsule`, `CheckSphere/Box/Capsule`;
  - пакетный `RaycastBatch(RaycastCommand[])`.
- Слои (0–31) и матрица столкновений настраиваются в **Project Settings → Layers & Collision Matrix** (или `zengine project settings`).

## 2D-физика (`Physics2D`, `Rigidbody2D`)

- Работает в плоскости **XY** (поворот вокруг Z) на `rapier2d`:
  - `Rigidbody2D` (`dynamic`/`kinematic`/`static`, `constraints`, `interpolation`, `gravityScale`, `freezeRotation`, continuous);
  - `BoxCollider2D`, `CircleCollider2D`, `CapsuleCollider2D`, `PolygonCollider2D`, `EdgeCollider2D`, `CompositeCollider2D`;
  - суставы: `HingeJoint2D`, `DistanceJoint2D`, `SpringJoint2D`, `SliderJoint2D`, `WheelJoint2D`, `FixedJoint2D`;
  - эффекторы (требуют *Used By Effector* на коллайдере): `AreaEffector2D`, `PointEffector2D`, `SurfaceEffector2D`, `PlatformEffector2D`, `BuoyancyEffector2D`.
- Запросы: `Raycast`/`RaycastAll`, `Linecast`, `OverlapCircle/Box/Point`, `CircleCast`/`CircleCastAll`, `BoxCast`/`BoxCastAll`, `IgnoreCollision`, `IgnoreLayerCollision`, `GetIgnoreLayerCollision`, `GetLayerCollisionMask`.
- События: `OnCollisionEnter2D/Exit2D(Collision2D)`, `OnTriggerEnter2D/Exit2D(Collider2D)`. Триггеры не попадают в запросы, пока не включён `Physics2D.queriesHitTriggers`.

## Ткань и jiggle-кости (`Cloth`)

- Режимы: Bone Cloth (цепочки костей: `Lines`, `Sequence`, `Loop`), Bone Spring (jiggle) и Mesh Cloth (деформация вершин `SkinnedMeshRenderer` через второй деформер поверх скриптового деформера).
- Типы, пресеты и коллайдеры: `ClothType`, `ClothPreset`, `ClothSphereCollider`, `ClothCapsuleCollider`, `ClothPlaneCollider`, `ClothConnection`, `ClothCollisionMode`, `ClothTeleportMode`, `ClothVelocityMode`.
- Поддерживаются самопересечение и столкновения с другими тканями, paint map, закреплённые кости/высота, ветер и backstop. Расчёт идёт в одном потоке (совместимо с веб-плеером).

## Отладка и проверка

- **Window → Physics Debugger** показывает коллайдеры (цвет по состоянию: статическое, активное, спящее, кинематическое, триггер), точки и нормали контактов.
- Для проверки из CLI настрой сцену через `zengine scene component add/set`, проверь схему `zengine schema component Rigidbody`, прогони симуляцию в `zengine run --remote` с `player step` и `scene get --game` или через Play Mode тесты `zengine test run --platform play`.
- Подробности: `tools/apidocs/guides/Guide-Physics.md` и `docs/ARCHITECTURE.md`.
