@@ ZEngine.Entities.ArchetypeChunk
summary: Непрерывный блок памяти ECS, хранящий плотные массивы компонентов для сущностей одного архетипа.

@@ ZEngine.Entities.Baker<TAuthoring>
summary: Базовый класс запекателя (baker), преобразующего `MonoBehaviour`-компонент `TAuthoring` в ECS-компоненты сущности.

@@ ZEngine.Entities.BeginFixedStepSimulationEntityCommandBufferSystem
summary: Системный буфер команд, воспроизводимый в начале группы `FixedStepSimulationSystemGroup`.

@@ ZEngine.Entities.BeginInitializationEntityCommandBufferSystem
summary: Системный буфер команд, воспроизводимый в начале группы `InitializationSystemGroup`.

@@ ZEngine.Entities.BeginPresentationEntityCommandBufferSystem
summary: Системный буфер команд, воспроизводимый в начале группы `PresentationSystemGroup`.

@@ ZEngine.Entities.BeginSimulationEntityCommandBufferSystem
summary: Системный буфер команд, воспроизводимый в начале группы `SimulationSystemGroup`.

@@ ZEngine.Entities.BufferAccessor<T>
summary: Доступ к динамическим буферам `DynamicBuffer<T>` всех сущностей внутри `ArchetypeChunk`.

@@ ZEngine.Entities.BufferLookup<T>
summary: Произвольный доступ к `DynamicBuffer<T>` по `Entity` из систем и заданий.

@@ ZEngine.Entities.BufferTypeHandle<T>
summary: Типизированный дескриптор для чтения или записи `DynamicBuffer<T>` при итерации по чанкам (`IJobChunk`).

@@ ZEngine.Entities.ChunkEntityEnumerator
summary: Перечислитель индексов активных сущностей внутри `ArchetypeChunk` с учётом битовой маски включённости.

@@ ZEngine.Entities.CompanionComponent<T>
summary: Компонент-обёртка, привязывающий управляемый компонент `T` к сущности через companion-объект.

@@ ZEngine.Entities.CompanionLink
summary: Компонент связи между ECS-сущностью и соответствующим `GameObject` сцены.

@@ ZEngine.Entities.ComponentKind
summary: Категория ECS-компонента (обычный неуправляемый, тег нулевого размера, буфер, разделяемый, управляемый).

@@ ZEngine.Entities.ComponentLookup<T>
summary: Произвольный доступ к компоненту `T` по `Entity` из систем и заданий.

@@ ZEngine.Entities.ComponentSystemGroup
summary: Группа ECS-систем, управляющая порядком обновления дочерних систем и вложенных групп.

@@ ZEngine.Entities.ComponentType
summary: Дескриптор типа ECS-компонента с флагами доступа (чтение/запись) для построения архетипов и запросов.

@@ ZEngine.Entities.ComponentTypeHandle<T>
summary: Типизированный дескриптор для получения `NativeArray<T>` компонентов `T` из `ArchetypeChunk`.

@@ ZEngine.Entities.ConvertToEntityAttribute
summary: Помечает `MonoBehaviour` или сцену для автоматической конвертации объектов в ECS-сущности.

@@ ZEngine.Entities.CopyTransformFromGameObjectSystem
summary: Система синхронизации трансформации из `Transform` связанного `GameObject` в ECS-компоненты.

@@ ZEngine.Entities.CopyTransformToGameObjectSystem
summary: Система синхронизации трансформации из ECS (`LocalToWorld`) обратно в `Transform` связанного `GameObject`.

@@ ZEngine.Entities.DefaultWorldInitialization
summary: Инициализация стандартного мира ECS и регистрация систем по умолчанию при запуске.

@@ ZEngine.Entities.DisableAutoCreationAttribute
summary: Запрещает автоматическое создание и добавление ECS-системы в стандартный мир.

@@ ZEngine.Entities.Disabled
summary: Тег-компонент, исключающий сущность из обычных запросов `EntityQuery` (аналог неактивного `GameObject`).

@@ ZEngine.Entities.DynamicBuffer<T>
summary: Динамический массив неуправляемых элементов `T` (`IBufferElementData`), прикреплённый к конкретной сущности.

@@ ZEngine.Entities.EnabledRefRO<T>
summary: Ссылка только для чтения на флаг включённости компонента `IEnableableComponent`.

@@ ZEngine.Entities.EnabledRefRW<T>
summary: Ссылка для чтения и изменения флага включённости компонента `IEnableableComponent`.

@@ ZEngine.Entities.EndFixedStepSimulationEntityCommandBufferSystem
summary: Системный буфер команд, воспроизводимый в конце группы `FixedStepSimulationSystemGroup`.

@@ ZEngine.Entities.EndInitializationEntityCommandBufferSystem
summary: Системный буфер команд, воспроизводимый в конце группы `InitializationSystemGroup`.

@@ ZEngine.Entities.EndSimulationEntityCommandBufferSystem
summary: Системный буфер команд, воспроизводимый в конце группы `SimulationSystemGroup`.

@@ ZEngine.Entities.Entity
summary: Лёгкий идентификатор сущности ECS (индекс и версия), не содержащий данных сам по себе.

@@ ZEngine.Entities.EntityArchetype
summary: Уникальный набор типов компонентов, определяющий структуру хранения сущностей в чанках.

@@ ZEngine.Entities.EntityCommandBuffer
summary: Буфер отложенных структурных изменений ECS (создание/удаление сущностей, добавление/удаление/установка компонентов), безопасный для записи из заданий.

@@ ZEngine.Entities.EntityCommandBufferSystem
summary: Базовый класс систем, накапливающих и воспроизводящих `EntityCommandBuffer` в заданной точке кадра.

@@ ZEngine.Entities.EntityManager
summary: Центральный менеджер мира ECS: создание и уничтожение сущностей, управление компонентами, буферами и запросами.

@@ ZEngine.Entities.EntityQuery
summary: Запрос, выбирающий все сущности (и чанки), удовлетворяющие набору обязательных, любых и исключаемых компонентов.

@@ ZEngine.Entities.EntityQueryBuilder
summary: Построитель запросов `EntityQuery` без аллокаций в управляемой куче (`WithAll`, `WithAny`, `WithNone`).

@@ ZEngine.Entities.EntityQueryDesc
summary: Описание критериев фильтрации для создания `EntityQuery`.

@@ ZEngine.Entities.EntityQueryOptions
summary: Флаги поведения `EntityQuery` (включать `Disabled`, `Prefab`, игнорировать фильтры включённости и др.).

@@ ZEngine.Entities.EntityStorageInfoLookup
summary: Проверка существования сущности и получение её положения в чанке из заданий.

@@ ZEngine.Entities.EntityTypeHandle
summary: Дескриптор для получения массива `Entity` внутри `ArchetypeChunk`.

@@ ZEngine.Entities.FixedStepSimulationSystemGroup
summary: Группа ECS-систем, обновляемая с фиксированным шагом времени (для физики и детерминированной симуляции).

@@ ZEngine.Entities.IBufferElementData
summary: Маркерный интерфейс неуправляемой структуры, хранимой в `DynamicBuffer<T>` сущности.

@@ ZEngine.Entities.IComponentData
summary: Маркерный интерфейс неуправляемого компонента данных ECS.

@@ ZEngine.Entities.ICustomBootstrap
summary: Интерфейс пользовательской инициализации миров и систем ECS вместо стандартной.

@@ ZEngine.Entities.IDebugOnAdded
summary: Отладочный интерфейс обратного вызова при добавлении компонента сущности.

@@ ZEngine.Entities.IDebugOnRemoved
summary: Отладочный интерфейс обратного вызова при удалении компонента у сущности.

@@ ZEngine.Entities.IEnableableComponent
summary: Интерфейс компонента, который можно быстро включать и отключать без структурных изменений архетипа.

@@ ZEngine.Entities.IJobChunk
summary: Интерфейс параллельного задания, обрабатывающего чанки `ArchetypeChunk`, выбранные `EntityQuery`.

@@ ZEngine.Entities.IJobEntity<T1>
summary: Интерфейс параллельного задания над сущностями с одним компонентом `T1`.

@@ ZEngine.Entities.IJobEntity<T1, T2>
summary: Интерфейс параллельного задания над сущностями с двумя компонентами `T1`, `T2`.

@@ ZEngine.Entities.IJobEntity<T1, T2, T3>
summary: Интерфейс параллельного задания над сущностями с тремя компонентами `T1`, `T2`, `T3`.

@@ ZEngine.Entities.IJobEntity<T1, T2, T3, T4>
summary: Интерфейс параллельного задания над сущностями с четырьмя компонентами `T1`, `T2`, `T3`, `T4`.

@@ ZEngine.Entities.InitializationSystemGroup
summary: Группа ECS-систем, выполняемых в начале кадра (инициализация и спавн).

@@ ZEngine.Entities.ISharedComponentData
summary: Маркерный интерфейс разделяемого компонента ECS, группирующего сущности с одинаковым значением в общие чанки.

@@ ZEngine.Entities.ISystem
summary: Интерфейс неуправляемой ECS-системы (структуры) с методами жизненного цикла `OnCreate`, `OnUpdate`, `OnDestroy`.

@@ ZEngine.Entities.ISystemStartStop
summary: Дополнительный интерфейс для `ISystem` с обратными вызовами `OnStartRunning` и `OnStopRunning`.

@@ ZEngine.Entities.JobChunkExtensions
summary: Методы расширения для планирования (`Schedule`, `ScheduleParallel`) и запуска (`Run`) заданий `IJobChunk`.

@@ ZEngine.Entities.LinkGameObjectsSystem
summary: Система поддержки связей между ECS-сущностями и объектами сцены `GameObject`.

@@ ZEngine.Entities.ObjectRef<T>
summary: Неуправляемая ссылка-индекс на управляемый объект `T` для безопасного хранения в ECS-компонентах.

@@ ZEngine.Entities.Prefab
summary: Тег-компонент, помечающий сущность как префаб (исключается из обычных запросов до инстанцирования).

@@ ZEngine.Entities.PresentationSystemGroup
summary: Группа ECS-систем, выполняемых в конце кадра (подготовка данных к рендеру и отображению).

@@ ZEngine.Entities.QueryEnumerable<T1>
summary: Перечислитель `SystemAPI.Query<T1>()` для итерации в `foreach` по сущностям с одним компонентом.

@@ ZEngine.Entities.QueryEnumerable<T1, T2>
summary: Перечислитель `SystemAPI.Query<T1, T2>()` для итерации в `foreach` по сущностям с двумя компонентами.

@@ ZEngine.Entities.QueryEnumerable<T1, T2, T3>
summary: Перечислитель `SystemAPI.Query<T1, T2, T3>()` для итерации в `foreach` по сущностям с тремя компонентами.

@@ ZEngine.Entities.QueryEnumerable<T1, T2, T3, T4>
summary: Перечислитель `SystemAPI.Query<T1, T2, T3, T4>()` для итерации в `foreach` по сущностям с четырьмя компонентами.

@@ ZEngine.Entities.QueryEnumerableWithEntity<T1>
summary: Перечислитель `SystemAPI.Query<T1>().WithEntityAccess()` с доступом к компоненту и `Entity`.

@@ ZEngine.Entities.QueryEnumerableWithEntity<T1, T2>
summary: Перечислитель `SystemAPI.Query<T1, T2>().WithEntityAccess()` с доступом к компонентам и `Entity`.

@@ ZEngine.Entities.QueryEnumerableWithEntity<T1, T2, T3>
summary: Перечислитель `SystemAPI.Query<T1, T2, T3>().WithEntityAccess()` с доступом к компонентам и `Entity`.

@@ ZEngine.Entities.QueryEnumerableWithEntity<T1, T2, T3, T4>
summary: Перечислитель `SystemAPI.Query<T1, T2, T3, T4>().WithEntityAccess()` с доступом к компонентам и `Entity`.

@@ ZEngine.Entities.RefRO<T>
summary: Ссылка только для чтения на компонент `T` при итерации через `SystemAPI.Query`.

@@ ZEngine.Entities.RefRW<T>
summary: Ссылка для чтения и изменения компонента `T` при итерации через `SystemAPI.Query`.

@@ ZEngine.Entities.RequireMatchingQueriesForUpdateAttribute
summary: Автоматически пропускает `OnUpdate` системы, если её запросы не находят ни одной сущности.

@@ ZEngine.Entities.SharedComponentTypeHandle<T>
summary: Дескриптор для чтения значения `ISharedComponentData` у `ArchetypeChunk`.

@@ ZEngine.Entities.SimulationSystemGroup
summary: Основная группа ECS-систем игровой логики и симуляции, обновляемая каждый кадр.

@@ ZEngine.Entities.SystemAPI
summary: Удобный статический фасад для запросов (`Query`), синглтонов (`GetSingleton`), времени (`Time`) и буферов команд в ECS-системах.

@@ ZEngine.Entities.SystemBase
summary: Базовый класс управляемой ECS-системы с доступом к `EntityManager`, `World` и методам жизненного цикла.

@@ ZEngine.Entities.SystemHandle
summary: Лёгкий неуправляемый дескриптор зарегистрированной системы в `WorldUnmanaged`.

@@ ZEngine.Entities.SystemState
summary: Состояние неуправляемой системы `ISystem` (доступ к `EntityManager`, зависимостям `Dependency`, запросам и времени).

@@ ZEngine.Entities.TimeData
summary: Данные времени ECS-мира (`ElapsedTime`, `DeltaTime`).

@@ ZEngine.Entities.TransformSystemGroup
summary: Группа систем пересчёта иерархии трансформаций (`LocalTransform` → `LocalToWorld`).

@@ ZEngine.Entities.TransformUsageFlags
summary: Флаги, указывающие запекателю `Baker<T>`, какие компоненты трансформации нужны сущности.

@@ ZEngine.Entities.TypeManager
summary: Реестр индексов и метаданных всех типов ECS-компонентов.

@@ ZEngine.Entities.UpdateAfterAttribute
summary: Задаёт выполнение ECS-системы после указанной системы в той же группе.

@@ ZEngine.Entities.UpdateBeforeAttribute
summary: Задаёт выполнение ECS-системы перед указанной системой в той же группе.

@@ ZEngine.Entities.UpdateInGroupAttribute
summary: Назначает ECS-систему в указанную группу (`ComponentSystemGroup`).

@@ ZEngine.Entities.World
summary: Изолированный контейнер ECS: владеет собственным `EntityManager` и набором систем.

@@ ZEngine.Entities.WorldUnmanaged
summary: Неуправляемое представление `World` для доступа к системам и времени из `ISystem` и Burst-кода.

@@ ZEngine.Transforms.LocalToWorld
summary: ECS-компонент итоговой матрицы трансформации `float4x4` из локального пространства сущности в мировое.

@@ ZEngine.Transforms.LocalToWorldSystem
summary: Система ECS, вычисляющая `LocalToWorld` по `LocalTransform` и иерархии `Parent`.

@@ ZEngine.Transforms.LocalTransform
summary: ECS-компонент локальной трансформации сущности (позиция `float3`, поворот `quaternion`, равномерный масштаб `float`).

@@ ZEngine.Transforms.Parent
summary: ECS-компонент ссылки на родительскую сущность `Entity` в иерархии трансформаций.
