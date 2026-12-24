---
name: zengine-world
description: "Создавай уровни ZEngine с Terrain, растительностью и подгрузкой чанков. Настраивай и отлаживай NavMesh, поиск пути, Tilemap и двумерное освещение."
---

# Мир и навигация ZEngine

Для нужного компонента используй `zengine -p <проект> schema component <тип> --json`. В `data.schema.properties` видны сериализуемые поля. Например, у Terrain это `layer0Albedo` и `tileGroup`. Внутренние имена полей Rust могут отличаться.

## Агент не доходит до цели

1. У `NavMeshSurface` проверь плоскость (`is2D` для XY), `collectObjects`, `layerMask` и `useGeometry`. Если запекаешь коллайдеры, один видимый меш не даст пола. Сопоставь ширину прохода и ступень с `agentRadius`, `agentHeight`, `cellSize`, `stepHeight` и `maxSlope`. Проверь назначение `navMeshData`. При построении в игре проверяй результат `BuildNavMesh()`.
2. Отдели поиск пути от движения. Для `ZEngine.AI.NavMeshAgent agent` и точки `float3 target` проверь достижимость с маской реального агента.

```csharp
var path = new NavMeshPath();
bool reachable = agent.isOnNavMesh
    && NavMesh.SamplePosition(target, out var hit, 1f, agent.areaMask)
    && agent.CalculatePath(hit.position, path)
    && path.status == NavMeshPathStatus.PathComplete;
```

Радиус поиска подбери под уровень. На этажах и у стен сравни найденную точку с исходной целью. Частичный путь не гарантирует прибытие. В текущем API расчёт синхронный, `pathPending` всегда возвращает false.

3. Проверь результат `SetDestination` для доступной точки. Если путь есть, а агент стоит, посмотри `isStopped`, `speed`, `updatePosition` и динамику `remainingDistance`. На разрыве проверь направление OffMeshLink и `autoTraverseOffMeshLink`. Для ручного перехода заверши его через `CompleteOffMeshLink()`.
4. Пройди доступную цель, заведомо изолированную и тот же маршрут после изменения препятствия. Для `NavMeshObstacle` с carving проверь перестроение пути.

## Ландшафт и подгрузка

- Сопоставь размер, высоту, разрешение и крайние отсчёты соседних Terrain. Для сшивки согласуй `tileX`, `tileZ` и `tileGroup`. Если виден шов, сравни силуэт и нормали отдельно от четырёх каналов splatmap и масштаба текстур.
- Для `FoliageInstancer` зафиксируй seed до сравнения плотности и теней. На дальней дистанции проверь упрощённый меш тени. Если меняешь LOD, осмотри границу переключения при движении камеры в обе стороны.
- Для `WorldStreamer` проверь `enabledStreaming`, точку отсчёта и наличие сцен чанков в поставке. Подбери `defaultUnloadDistance` больше `defaultLoadDistance`, чтобы исключить повторную загрузку около границы. Сопоставь `maxLoadsPerTick` и `maxUnloadsPerTick` со скоростью игрока. Проедь туда и обратно, проверь дубликаты объектов и коллизии на границе.

## Карта в XY

Проверь координаты ячейки и ориентацию `Grid`, содержимое `Tilemap`, слой сортировки `TilemapRenderer` и форму `TilemapCollider2D` независимо. После удаления тайла проверь соседей автотайла и проходимость образовавшегося проёма. Для `Light2D` начни с одного источника и спрайта, затем проверь нормали и силуэт `ShadowCaster2D`. Сравни кадры игровой камеры и реальные границы столкновений.
