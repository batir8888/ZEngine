@@ ZEngine.Jobs.IJob
summary: Интерфейс одиночного фонового задания, выполняемого планировщиком потоков через метод `Execute()`.

@@ ZEngine.Jobs.IJobExtensions
summary: Методы расширения для планирования (`Schedule`) и немедленного запуска (`Run`) заданий `IJob`.

@@ ZEngine.Jobs.IJobFor
summary: Интерфейс задания для итерации по диапазону индексов `Execute(int index)` последовательно или параллельно.

@@ ZEngine.Jobs.IJobForExtensions
summary: Методы расширения для планирования (`Schedule`, `ScheduleParallel`) и запуска (`Run`) заданий `IJobFor`.

@@ ZEngine.Jobs.IJobParallelFor
summary: Интерфейс параллельного задания, обрабатывающего элементы массива по индексу `Execute(int index)` в нескольких рабочих потоках.

@@ ZEngine.Jobs.IJobParallelForBatch
summary: Интерфейс параллельного задания, обрабатывающего элементы пакетами `Execute(int startIndex, int count)`.

@@ ZEngine.Jobs.IJobParallelForBatchExtensions
summary: Методы расширения для планирования и запуска пакетных заданий `IJobParallelForBatch`.

@@ ZEngine.Jobs.IJobParallelForDefer
summary: Интерфейс параллельного задания, число итераций которого определяется отложенно из `NativeList<T>` во время выполнения.

@@ ZEngine.Jobs.IJobParallelForDeferExtensions
summary: Методы расширения для планирования отложенных заданий `IJobParallelForDefer`.

@@ ZEngine.Jobs.IJobParallelForExtensions
summary: Методы расширения для планирования (`Schedule`) и запуска (`Run`) заданий `IJobParallelFor`.

@@ ZEngine.Jobs.JobHandle
summary: Дескриптор запланированного задания для ожидания завершения (`Complete`) и связывания зависимостей (`CombineDependencies`).

@@ ZEngine.Jobs.LowLevel.Unsafe.JobRanges
summary: Низкоуровневая структура распределения диапазонов итераций параллельного задания между рабочими потоками.

@@ ZEngine.Jobs.LowLevel.Unsafe.JobsUtility
summary: Низкоуровневые утилиты планировщика заданий (число рабочих потоков, распределение диапазонов, запуск заданий).

@@ ZEngine.Burst.BurstAuthorizedExternalMethodAttribute
summary: Разрешает вызов внешнего управляемого метода из кода с `[BurstCompile]`.

@@ ZEngine.Burst.BurstCompileAttribute
summary: Помечает структуру задания, тип или статический метод для проверки совместимости с HPC# и агрессивной оптимизации.

@@ ZEngine.Burst.BurstCompiler
summary: Статический класс управления компиляцией Burst и создания указателей на оптимизированные функции (`CompileFunctionPointer`).

@@ ZEngine.Burst.BurstCompilerOptions
summary: Настройки работы компилятора Burst во время выполнения.

@@ ZEngine.Burst.BurstDiscardAttribute
summary: Исключает помеченный метод из скомпилированного Burst-кода (например, для отладочного логирования).

@@ ZEngine.Burst.BurstRuntime
summary: Вспомогательные функции времени выполнения Burst (хэширование типов, лог-сообщения, загрузка и выравнивание).

@@ ZEngine.Burst.FloatMode
summary: Режим оптимизации арифметики с плавающей точкой в `[BurstCompile]` (`Default`, `Strict`, `Deterministic`, `Fast`).

@@ ZEngine.Burst.FloatPrecision
summary: Требуемая точность математических функций (тригонометрия, логарифмы) в `[BurstCompile]`.

@@ ZEngine.Burst.FunctionPointer<T>
summary: Типизированная обёртка над нативным указателем на Burst-скомпилированную функцию делегата `T`.

@@ ZEngine.Burst.MonoPInvokeCallbackAttribute
summary: Помечает статический метод C# как обратный вызов, доступный для вызова из нативного кода.

@@ ZEngine.Burst.NoAliasAttribute
summary: Подсказка компилятору, что помеченные указатели или контейнеры не перекрываются в памяти.

@@ ZEngine.Burst.OptimizeFor
summary: Цель оптимизации для `[BurstCompile]` (скорость, размер кода, баланс).

@@ ZEngine.Burst.SharedStatic<T>
summary: Разделяемое статическое значение неуправляемого типа `T`, доступное как из обычного C#, так и из Burst-кода.

@@ ZEngine.Burst.CompilerServices.AssumeRangeAttribute
summary: Подсказка компилятору о гарантированном диапазоне значений целочисленного параметра или возвращаемого значения.

@@ ZEngine.Burst.CompilerServices.Constant
summary: Вспомогательные проверки константности выражений на этапе компиляции Burst (`IsConstantExpression`).

@@ ZEngine.Burst.CompilerServices.Hint
summary: Подсказки компилятору о вероятности ветвлений (`Likely`, `Unlikely`) и предположениях (`Assume`).

@@ ZEngine.Collections.Allocator
summary: Тип распределителя нативной памяти для контейнеров (`Temp`, `TempJob`, `Persistent`).

@@ ZEngine.Collections.CopyError
summary: Код результата копирования строк и буферов (`None`, `Truncation`).

@@ ZEngine.Collections.DeallocateOnJobCompletionAttribute
summary: Автоматически освобождает нативный контейнер поля задания сразу после его завершения.

@@ ZEngine.Collections.ExcludeFromBurstCompatTestingAttribute
summary: Исключает тип или метод из автоматических проверок совместимости с Burst.

@@ ZEngine.Collections.FixedString128Bytes
summary: Неуправляемая UTF-8 строка фиксированной ёмкости 128 байт без аллокаций в управляемой куче.

@@ ZEngine.Collections.FixedString32Bytes
summary: Неуправляемая UTF-8 строка фиксированной ёмкости 32 байта без аллокаций в управляемой куче.

@@ ZEngine.Collections.FixedString4096Bytes
summary: Неуправляемая UTF-8 строка фиксированной ёмкости 4096 байт без аллокаций в управляемой куче.

@@ ZEngine.Collections.FixedString512Bytes
summary: Неуправляемая UTF-8 строка фиксированной ёмкости 512 байт без аллокаций в управляемой куче.

@@ ZEngine.Collections.FixedString64Bytes
summary: Неуправляемая UTF-8 строка фиксированной ёмкости 64 байта без аллокаций в управляемой куче.

@@ ZEngine.Collections.FormatError
summary: Код результата форматирования чисел и строк в `FixedString*`.

@@ ZEngine.Collections.GenerateTestsForBurstCompatibilityAttribute
summary: Помечает обобщённый тип или метод для генерации проверок совместимости с Burst.

@@ ZEngine.Collections.IFixedString
summary: Общий интерфейс для всех неуправляемых UTF-8 строк фиксированного размера (`FixedString*Bytes`).

@@ ZEngine.Collections.KVPair<TKey, TValue>
summary: Пара «ключ — значение», возвращаемая при переборе `NativeHashMap<TKey, TValue>`.

@@ ZEngine.Collections.NativeArray<T>
summary: Неуправляемый массив фиксированной длины для передачи данных между заданиями, Burst и движком без участия GC.

@@ ZEngine.Collections.NativeArrayExtensions
summary: Методы расширения для `NativeArray<T>` (поиск, сортировка, реинтерпретация).

@@ ZEngine.Collections.NativeArrayOptions
summary: Опции инициализации памяти при создании `NativeArray<T>` (`ClearMemory`, `UninitializedMemory`).

@@ ZEngine.Collections.NativeDisableParallelForRestrictionAttribute
summary: Разрешает параллельному заданию записывать в произвольные индексы нативного контейнера (ответственность за отсутствие гонок на разработчике).

@@ ZEngine.Collections.NativeFixedLengthAttribute
summary: Фиксирует длину нативного контейнера в задании, запрещая изменение размера.

@@ ZEngine.Collections.NativeHashMap<TKey, TValue>
summary: Неуправляемая хэш-таблица «ключ — значение» с поддержкой параллельной записи (`AsParallelWriter`).

@@ ZEngine.Collections.NativeHashSet<T>
summary: Неуправляемое множество уникальных значений типа `T` без аллокаций в GC.

@@ ZEngine.Collections.NativeKeyValueArrays<TKey, TValue>
summary: Пара `NativeArray<TKey>` и `NativeArray<TValue>`, возвращаемая из `NativeHashMap.GetKeyValueArrays`.

@@ ZEngine.Collections.NativeLeakDetection
summary: Управление режимом отслеживания утечек неосвобождённых нативных контейнеров.

@@ ZEngine.Collections.NativeLeakDetectionMode
summary: Уровень диагностики утечек нативной памяти (`Disabled`, `Enabled`, `EnabledWithStackTrace`).

@@ ZEngine.Collections.NativeList<T>
summary: Неуправляемый динамический список с автоматическим ростом и поддержкой `AsDeferredJobArray`.

@@ ZEngine.Collections.NativeListExtensions
summary: Методы расширения для `NativeList<T>` (сортировка, поиск, операции с диапазонами).

@@ ZEngine.Collections.NativeParallelMultiHashMap<TKey, TValue>
summary: Неуправляемая мульти-хэш-таблица, допускающая несколько значений на один ключ и параллельную запись из заданий.

@@ ZEngine.Collections.NativeParallelMultiHashMapIterator<TKey>
summary: Итератор для перебора всех значений, связанных с одним ключом в `NativeParallelMultiHashMap`.

@@ ZEngine.Collections.NativeQueue<T>
summary: Неуправляемая очередь FIFO с поддержкой параллельного добавления элементов из заданий (`AsParallelWriter`).

@@ ZEngine.Collections.NativeReference<T>
summary: Неуправляемая ячейка памяти для хранения одного значения типа `T` и передачи его между заданиями.

@@ ZEngine.Collections.NativeSlice<T>
summary: Представление (срез) части `NativeArray<T>` с произвольным смещением и шагом (`Stride`) без копирования памяти.

@@ ZEngine.Collections.WriteOnlyAttribute
summary: Указывает планировщику заданий, что поле контейнера используется только на запись.

@@ ZEngine.Collections.LowLevel.Unsafe.AtomicSafetyHandle
summary: Дескриптор системы проверки безопасности доступа (чтение/запись/освобождение) для пользовательских нативных контейнеров.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeArrayUnsafeUtility
summary: Небезопасные операции получения и создания `NativeArray<T>` из сырых указателей.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeContainerAttribute
summary: Помечает пользовательскую структуру как нативный контейнер для проверок планировщика заданий.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeContainerIsAtomicWriteOnlyAttribute
summary: Помечает контейнер как допускающий атомарную параллельную запись из нескольких потоков.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeContainerIsReadOnlyAttribute
summary: Помечает контейнер как предназначенный только для чтения.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeContainerNeedsThreadIndexAttribute
summary: Запрашивает передачу индекса рабочего потока в пользовательский нативный контейнер.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeContainerSupportsDeallocateOnJobCompletionAttribute
summary: Показывает, что пользовательский контейнер поддерживает атрибут `[DeallocateOnJobCompletion]`.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeContainerSupportsDeferredConvertListToArray
summary: Показывает, что контейнер поддерживает отложенное преобразование списка в массив для `IJobParallelForDefer`.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeContainerSupportsMinMaxWriteRestrictionAttribute
summary: Показывает, что контейнер поддерживает ограничение записи диапазоном индексов в `IJobParallelFor`.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeDisableContainerSafetyRestrictionAttribute
summary: Отключает проверки безопасности параллельного доступа для конкретного поля контейнера в задании.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeDisableUnsafePtrRestrictionAttribute
summary: Разрешает использовать сырой указатель (`void*`, `T*`) как поле структуры задания.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeSetClassTypeToNullOnScheduleAttribute
summary: Обнуляет управляемую ссылку в копии задания при планировании.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeSetThreadIndexAttribute
summary: Заполняет целочисленное поле задания индексом текущего рабочего потока во время выполнения.

@@ ZEngine.Collections.LowLevel.Unsafe.NativeSliceUnsafeUtility
summary: Небезопасные операции получения сырых указателей и создания `NativeSlice<T>`.

@@ ZEngine.Collections.LowLevel.Unsafe.UnsafeList<T>
summary: Неуправляемый динамический список без проверок `AtomicSafetyHandle` для высокопроизводительного и вложенного хранения.

@@ ZEngine.Collections.LowLevel.Unsafe.UnsafeUtility
summary: Низкоуровневые операции с неуправляемой памятью (`Malloc`, `Free`, `MemCpy`, `SizeOf`, `As`, `PinGCObjectAndGetAddress`).
