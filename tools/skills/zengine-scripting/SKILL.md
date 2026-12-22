---
name: zengine-scripting
description: Написание C# 15 / .NET 11 скриптов в ZEngine: MonoBehaviour, жизненный цикл, сериализация, атрибуты Inspector, ScriptableObject, .asmdef, корутины, математика (float3, quaternion, math), Jobs/Collections/Burst, ECS (ZEngine.Entities на нативном zengine-ecs), ZEngine.Profiling и расширения редактора (ZEngineEditor). Применяй при создании, правке или отладке игрового и редакторского C#-кода.
---

# Скриптинг в ZEngine (C# 15 / .NET 11)

Скрипты лежат в `Assets/` и компилируются Roslyn внутри редактора. Пространства имён — `ZEngine` и `ZEngineEditor` (`using UnityEngine;` не компилируется).

## Базовые правила

- Математика едина во всём движке (стиль `Unity.Mathematics`, левосторонняя система, Y вверх): `float2`, `float3`, `float4`, `quaternion`, `float4x4`, `math`, `noise`, `RigidTransform`. Вместо `Vector3` / `Quaternion` / `Mathf` используй `float3` / `quaternion` / `math`.
- Сообщения жизненного цикла: `Awake`, `OnEnable`, `Start` (может быть `IEnumerator`), `Update`, `LateUpdate`, `FixedUpdate`, `OnDisable`, `OnDestroy`, `OnCollisionEnter/Exit(Collision)`, `OnTriggerEnter/Exit(Collider)`, `OnCollisionEnter2D/Exit2D(Collision2D)`, `OnTriggerEnter2D/Exit2D(Collider2D)`. Методов `OnCollisionStay` / `OnTriggerStay` нет — храни состояние между `Enter` и `Exit`.
- Экземпляры скриптов создаются и на неактивных объектах: `Awake` срабатывает при активации объекта, `OnEnable` и `Start` — когда активны объект и скрипт.
- Атрибуты жизненного цикла кода: `[OnCodeLoaded]`, `[OnCodeInitializing]`, `[OnCodeDeinitializing]`, `[OnCodeUnloading]`, `[OnEnteringPlayMode]`, `[OnExitingPlayMode]`, `[OnEnteringEditMode]`, `[OnExitingEditMode]`, `[RuntimeInitializeOnLoadMethod]`. `[InitializeOnLoad]` устарел.

## Сериализация и Inspector

- Сериализуются публичные поля (кроме `[NonSerialized]`) и закрытые с `[SerializeField]`: примитивы, `enum`, `float2/3/4`, `Color`, ссылки на `GameObject`/`Transform`/`Component`, ассеты (`TileBase`, `AnimationClip`, `ScriptableObject`, `SceneReference`), `T[]`, `List<T>` и вложенные `[Serializable]` типы (до 7 уровней).
- Атрибуты Unity: `[Header]`, `[Tooltip]`, `[Space]`, `[Range]`, `[Min]`, `[Multiline]`, `[TextArea]`, `[HideInInspector]`, `[ColorUsage]`, `[RequireComponent]`, `[DisallowMultipleComponent]`, `[ExecuteAlways]`, `[DefaultExecutionOrder]`.
- Odin-подобные атрибуты в `ZEngine`: `[Title]`, `[LabelText]`, `[SuffixLabel]`, `[ReadOnly]`, `[Required]`, `[InfoBox]`, `[ValidateInput]`, `[ShowIf]`, `[HideIf]`, `[FoldoutGroup]`, `[BoxGroup]`, `[TabGroup]`, `[EnumToggleButtons]`, `[ProgressBar]`, `[MinMaxSlider]`, `[ValueDropdown]`, `[TableList]`, `[Button]`, `[OnValueChanged]`, `[ShowInInspector]`.
- `ScriptableObject`: создаётся ассетом `.asset` (`zengine asset create scriptable-object ... --class Namespace.Type` или `AssetDatabase.CreateAsset`).

## Сборки, Jobs, Burst и ECS

- Дели код на `.asmdef` / `.asmref` (`includePlatforms`/`excludePlatforms`, `defineConstraints`, `versionDefines`, `allowUnsafeCode`). Editor-код клади в `Assets/Editor/` или editor-only сборку.
- Jobs и нативные коллекции: `ZEngine.Jobs` (`IJob`, `IJobParallelFor`, `IJobFor`, `IJobParallelForBatch`, `IJobParallelForDefer`), `ZEngine.Collections` (`NativeArray`, `NativeList`, `NativeHashMap`, `NativeHashSet`, `NativeQueue`, `NativeParallelMultiHashMap`, `NativeReference`, `FixedString32…4096Bytes`; обязательно освобождай `Dispose()`).
- Burst (`ZEngine.Burst`): `[BurstCompile]`, `[BurstDiscard]`, `FunctionPointer<T>`, `SharedStatic<T>` (проверка HPC#-подмножества BC1001–BC1008 при компиляции; код компилируется RyuJIT).
- ECS (`ZEngine.Entities` + `ZEngine.Transforms` поверх нативного Rust-ядра `zengine-ecs` с 16 КБ `#[repr(C)]` SoA-чанками): `Entity`, `IComponentData`, `IBufferElementData`, `ISharedComponentData`, `IEnableableComponent`, `ISystem`/`SystemBase`, `SystemAPI.Query`, `EntityQuery`, `IJobEntity`, `IJobChunk`, `EntityCommandBuffer`, `LocalTransform`, `LocalToWorld`, `Parent`.
- Мост `GameObject ↔ Entity`: `gameObject.entity` и расширения `EntityBridgeExtensions` (`HasGameObject`, `TryGetGameObject`, `GetGameObject`, `GetComponent<T>`, `AttachGameObject`, `HydrateToGameObject`).

## Профилирование из C# (`ZEngine.Profiling`)

```csharp
using ZEngine.Profiling;

static readonly ProfilerMarker WorkMarker = new(ProfilerCategory.Scripts, "AI.Tick");
using var _ = WorkMarker.Auto();
Profiler.SetCounter("Enemies", count);
```

Также доступны `CustomSampler.Create`, `ProfilerRecorder.StartNew`, `Profiler.DeepEnabled` и счётчики управляемой кучи (`GetTotalAllocatedMemoryLong`, `GetAllocatedBytesForCurrentThread` и др.).

## Расширения редактора (`ZEngineEditor`)

- `EditorWindow` (`CreateGUI`/`rootVisualElement` на UI Toolkit или `OnGUI`), `[CustomEditor]`/`Editor`, `PropertyDrawer`, `SerializedObject`/`SerializedProperty`.
- `[MenuItem]`, `[Shortcut]`, `[Overlay]`, `EditorTool`, `Handles`, `Gizmos`, `ScriptedImporter`, `AssetPostprocessor`, `[SettingsProvider]`, `Selection`, `Undo`, `AssetDatabase`, `EditorUtility`.
- Свои команды CLI: статический метод с `[CliCommand("level.spawn", "...")]` и `[CliArg(...)]` в editor-коде (`zengine cmd list/run`).

## Проверка после правок

1. `zengine -p $project scripts compile --strict --json` (для проверки без замены живых сборок — `--check-only --agent <id>`).
2. `zengine -p $project schema script <ClassName> --json` — проверка сериализованных полей.
3. `zengine -p $project schema api --filter <Name> --json` — точные сигнатуры из `ZEngine.dll`.
4. `zengine -p $project test run --platform all --json`.
5. Подробности: `docs/SCRIPTING.md` и `tools/apidocs/guides/`.
