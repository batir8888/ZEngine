# Отличия от Unity

API PrismEngine строится по образцу Unity, поэтому большинство привычных приёмов работает без изменений. Эта
страница собирает места, где поведение или имена отличаются, и перечень того, чего пока нет.

> Сопоставление с Unity выполнено по именам типов и членов; полный перечень пробелов хранится в репозитории движка
> (`docs/API_GAP.md`, `docs/COVERAGE.md`).

## Имена и окружение

| | Unity | PrismEngine |
|---|---|---|
| Пространства имён | `UnityEngine`, `UnityEditor` | `PrismEngine`, `PrismEditor` (`using UnityEngine;` не компилируется) |
| Язык и рантайм | C# + Mono / IL2CPP | C# 14, .NET 10, **CoreCLR** (JIT); Mono и AOT нет |
| Платформа | Много платформ | Windows x64, Direct3D 11 |
| Тестовый атрибут корутин | `[UnityTest]` | `[PrismTest]` |
| `InitializeOnLoad` | основной способ | работает, но устарел — используйте `[OnCodeInitializing]` / `[OnCodeLoaded]` |
| Тесты | NUnit | собственный фреймворк `PrismEngine.Testing` с NUnit 3-отчётом |
| Сцены | несколько одновременно | одна открытая сцена |

## Скриптинг

| Тема | Как в PrismEngine |
|---|---|
| Сообщения MonoBehaviour | Основной набор (`Awake`…`OnDestroy`, столкновения и триггеры 3D/2D); список — в [[Guide-Script-Lifecycle]] |
| Корутины | Поддерживаются; `WaitForSeconds` **нельзя кэшировать**, `WaitForEndOfFrame` и `WaitForFixedUpdate` сейчас продолжаются в следующем кадре |
| `Destroy` / `DestroyImmediate` | `DestroyImmediate` для `GameObject` работает как `Destroy` (в конце кадра); `Transform` удалить нельзя |
| `PlayerPrefs.SetInt` | Значение хранится как `float` — целые больше 16 777 216 теряют точность |
| `SceneManager` | `LoadScene` выполняется в конце кадра; additive и async-загрузки нет |
| Датчики и `Input` | `Input.gyro`, `Input.acceleration` — заглушки; `KeyCode.LeftShift`/`RightShift` неразличимы |
| `SerializeReference` | Нет — полиморфные ссылки не сериализуются |
| Burst / Jobs / Collections | Нет |
| `async` и главный поток | Нет возврата в главный поток; используйте корутины (`WebRequest` умеет `await`) |
| Сброс статики на входе в Play | Включается настройкой *Reset script statics on Play* |
| Отладчик | Встроенного нет; подключайтесь IDE-инструментами к проекту `.sln` |

## Особенности отдельных типов

| Тип | Отличие |
|---|---|
| [[Quaternion]] | `eulerAngles` — только чтение; присваивайте через `Quaternion.Euler(...)` |
| [[Vector3]] | Нет `Vector3 * Vector3` и `Vector3 / Vector3` — используйте `Vector3.Scale` |
| [[Matrix4x4]] | Нет `Matrix4x4 * Vector3`; используйте `MultiplyPoint*` и `MultiplyVector`. `LookAt` возвращает видовую матрицу |
| [[Mathf]] | `Round`/`RoundToInt` округляют к чётному; `Sign(0)` возвращает `1` |
| [[Camera]] | `current` всегда равна `main`; нет `targetTexture`, `clearFlags`, нормализованного `rect` |
| [[Material]], [[Mesh]], [[Texture2D]] | Это данные для `ScriptedImporter`; в `MeshRenderer.mesh/material` назначаются строки-ссылки (`"builtin:Имя"` или GUID) |
| [[GUI]], [[GUILayout]] | Работают только в редакторе (окна, инспекторы, оверлеи); в плеере ничего не рисуют. Для интерфейса игры — [[Guide-UI|Canvas-UI или UI Toolkit]] |
| [[Animator]] | `SetBool` и `SetInteger` хранят значение как float |
| [[UI-RectTransform\|RectTransform]] | Не наследует `Transform`; `localScale` двумерный |
| [[Transform]] | Пакетные `TransformPoints`/`TransformVectors` (SIMD, `Span`) |
| [[Physics]] | Есть `RaycastBatch`; `*All`-запросы возвращают не более 256 попаданий |

## Чего пока нет

* Типы математики: `Gradient`, `Hash128`, `RectInt`.
* Камеры: `CommandBuffer`, SRP-API, `targetTexture`.
* UI: `InputField`, `ScrollView` и раскладки в Canvas-UI (в UI Toolkit есть `ScrollView`, `ListView`, `TextField`).
* Гуманоидный риг и ретаргетинг, IK, root motion, подавтоматы аниматора.
* Terrain: слои текстур, деревья и трава.
* XR, DOTS, облачные сервисы, магазин пакетов.
* Сетевая игра (кроме HTTP-запросов `WebRequest`).

> **Совет.** Если привычного члена не нашлось, поищите его в [[API-Index|алфавитном указателе]] — часть
> функциональности называется иначе или находится в другом типе.
