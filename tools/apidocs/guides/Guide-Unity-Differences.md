# Отличия от Unity

API ZEngine строится по образцу Unity, поэтому большинство привычных приёмов работает без изменений. Эта
страница собирает места, где поведение или имена отличаются, и перечень того, чего пока нет.

> Сопоставление с Unity выполнено по именам типов и членов; полный перечень пробелов хранится в репозитории движка
> (`docs/API_GAP.md`, `docs/COVERAGE.md`).

## Имена и окружение

| | Unity | ZEngine |
|---|---|---|
| Пространства имён | `UnityEngine`, `UnityEditor` | `ZEngine`, `ZEngineEditor` (`using UnityEngine;` не компилируется) |
| Язык и рантайм | C# + Mono / IL2CPP | C# 15, .NET 11: **CoreCLR** (JIT), **NativeAOT** (настольные ОС), интерпретатор **Mono** (веб) |
| Платформа | Много платформ | Windows x64 (Direct3D 12, Vulkan), Linux x86_64 (Vulkan), Web (WebGPU, WebGL 2) |
| Тестовый атрибут корутин | `[UnityTest]` | `[ZEngineTest]` |
| `InitializeOnLoad` | основной способ | работает, но устарел — используйте `[OnCodeInitializing]` / `[OnCodeLoaded]` |
| Тесты | NUnit | собственный фреймворк `ZEngine.Testing` с NUnit 3-отчётом |
| Сцены | несколько одновременно | поддерживаются режимы `Single` и `Additive`, а также асинхронная загрузка |

## Скриптинг

| Тема | Как в ZEngine |
|---|---|
| Сообщения MonoBehaviour | Основной набор (`Awake`…`OnDestroy`, столкновения и триггеры 3D/2D); список — в [[Guide-Script-Lifecycle]] |
| Корутины | Поддерживаются; `WaitForSeconds` **нельзя кэшировать**, `WaitForEndOfFrame` и `WaitForFixedUpdate` сейчас продолжаются в следующем кадре |
| `Destroy` / `DestroyImmediate` | `DestroyImmediate` для `GameObject` работает как `Destroy` (в конце кадра); `Transform` удалить нельзя |
| `PlayerPrefs.SetInt` | Значение хранится как `float` — целые больше 16 777 216 теряют точность |
| `SceneManager` | `LoadScene` выполняется в конце кадра; поддерживаются `LoadSceneMode.Single`/`Additive` и `LoadSceneAsync` |
| Датчики и `Input` | `Input.gyro`, `Input.acceleration` — заглушки; `KeyCode.LeftShift`/`RightShift` неразличимы |
| `SerializeReference` | Нет — полиморфные ссылки не сериализуются |
| Burst / Jobs / Collections | Есть (`ZEngine.Burst/Jobs/Collections`); Burst — проверка HPC# и полная оптимизация JIT, машинный код даёт RyuJIT, а не LLVM |
| `async` и главный поток | Нет возврата в главный поток; используйте корутины (`WebRequest` умеет `await`) |
| Сброс статики на входе в Play | Включается настройкой *Reset script statics on Play* |
| Отладчик | Встроенного нет; подключайтесь IDE-инструментами к проекту `.sln` |

## Особенности отдельных типов

| Тип | Отличие |
|---|---|
| [[float3]], [[float2]], [[float4]] | Вместо `Vector2`/`Vector3`/`Vector4` — типы в духе Unity.Mathematics. `*` и `/` покомпонентные (бывший `Vector3.Scale`); `==` и `!=` сравнивают точно, без допуска, и возвращают логический вектор (`bool3` для `float3`) — в условиях `math.all(a == b)` / `math.any(a != b)`. Неявных преобразований `float3` ↔ `float2` нет: `v.xy`, `new float3(p, 0f)`. Длина и направление — `math.length`, `math.normalizesafe` (`math.normalize` нулевого вектора даёт NaN); `Vector2Int`/`Vector3Int` — `int2`/`int3` |
| [[quaternion]] | Углы в радианах: `quaternion.Euler(math.radians(new float3(x, y, z)))`, `quaternion.AxisAngle(axis, angle)` (ось единичная, порядок аргументов обратный `AngleAxis`), `math.Euler(q)` возвращает радианы в диапазоне −π..π. Операторов `*` и `==` нет: композиция и поворот вектора — `math.mul(a, b)`, `math.mul(q, v)`, сравнение — `math.dot` или `Equals`. `LookRotation` требует единичных неколлинеарных векторов, для произвольных — `LookRotationSafe`. API `Transform` (`eulerAngles`, `Rotate`, `RotateAround`) остаётся в градусах |
| [[float4x4]] | `*` покомпонентный, произведение матриц — `math.mul(a, b)` (порядок как у `a * b` в Unity); точка и вектор — `math.transform(m, p)` и `math.rotate(m, v)`, с делением на w — `math.transformpoint`. `float4x4.LookAt` строит матрицу объекта в мир, а не видовую |
| [[math]] | Вместо `Mathf` — функции в нижнем регистре. `math.lerp` не ограничивает `t` (`math.lerp(a, b, math.saturate(t))` — как `Mathf.Lerp`); `math.smoothstep(min, max, x)` возвращает 0..1, а не значение между `from` и `to`; `math.sign(0)` равно `0`; угловые функции (`angle`, `signedangle`, `deltaangle`, `lerpangle`, `movetowardsangle`, `smoothdampangle`) работают в радианах; `smoothdamp` принимает `deltaTime` последним аргументом. Шум — в [[noise]]: `noise.perlin(new float2(x, y))` вместо `Mathf.PerlinNoise` |
| [[Camera]] | `current` всегда равна `main`; поддерживаются `clearFlags` и `RenderTexture` |
| [[Material]], [[Mesh]], [[Texture2D]] | Это данные для `ScriptedImporter`; в `MeshRenderer.mesh/material` назначаются строки-ссылки (`"builtin:Имя"` или GUID) |
| [[GUI]], [[GUILayout]] | Работают только в редакторе (окна, инспекторы, оверлеи); в плеере ничего не рисуют. Для интерфейса игры — [[Guide-UI|Canvas-UI или UI Toolkit]] |
| [[Animator]] | `SetBool` и `SetInteger` хранят значение как float |
| [[UI-RectTransform\|RectTransform]] | Не наследует `Transform`; `localScale` двумерный |
| [[Transform]] | Пакетные `TransformPoints`/`TransformVectors` (SIMD, `Span`) |
| [[Physics]] | Есть `RaycastBatch`; `*All`-запросы возвращают не более 256 попаданий |

## Чего пока нет

* Типы математики: `Gradient`, `Hash128`, `RectInt`.
* Камеры: пользовательский SRP-API (`ScriptableRenderPipeline`; `CommandBuffer` и `RenderTexture` уже есть).
* UI: `InputField` в Canvas-UI (`ScrollRect`, группы раскладки, маски и `ContentSizeFitter` уже есть; в UI Toolkit есть `ScrollView`, `ListView`, `TextField`).
* Гуманоидный риг и ретаргетинг, IK, root motion, подавтоматы аниматора.
* Terrain: слои текстур, деревья и трава.
* XR, облачные сервисы, магазин пакетов.
* Сетевая игра (кроме HTTP-запросов `WebRequest`).

> **Совет.** Если привычного члена не нашлось, поищите его в [[API-Index|алфавитном указателе]] — часть
> функциональности называется иначе или находится в другом типе.
