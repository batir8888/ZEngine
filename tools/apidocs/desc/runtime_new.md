@@ ZEngine.AntiAliasingMode
summary: Режим сглаживания камеры (отключено, FXAA, SMAA, TAA, MSAA, FSR).

@@ ZEngine.AudioClip
summary: Ассет звукового клипа (WAV, OGG/Opus, MP3, FLAC), воспроизводимый через `AudioSource`.

@@ ZEngine.CameraClearFlags
summary: Способ очистки цветового буфера и буфера глубины камеры перед рендером (скайбокс, сплошной цвет, только глубина, не очищать).

@@ ZEngine.Cloth
summary: Компонент физической симуляции ткани (XPBD): гравитация, ветер, ограничения растяжения и сгиба, коллайдеры и крепления.

@@ ZEngine.ClothCapsuleCollider
summary: Капсульный коллайдер для взаимодействия симуляции ткани `Cloth` с телами и персонажами.

@@ ZEngine.ClothCollisionMode
summary: Режим обработки столкновений ткани (с коллайдерами сцены, капсулами/сферами/плоскостями).

@@ ZEngine.ClothConnection
summary: Крепление вершин ткани к другому объекту или кости.

@@ ZEngine.ClothPlaneCollider
summary: Плоский коллайдер (пол или стена) для симуляции ткани `Cloth`.

@@ ZEngine.ClothPreset
summary: Предустановленный набор физических параметров материала ткани (шёлк, хлопок, кожа и др.).

@@ ZEngine.ClothSphereCollider
summary: Сферический коллайдер для взаимодействия симуляции ткани `Cloth`.

@@ ZEngine.ClothTeleportMode
summary: Поведение симуляции ткани при резком перемещении объекта (плавный перенос, сброс скоростей, сброс формы).

@@ ZEngine.ClothType
summary: Тип геометрии ткани (односторонняя поверхность, лента, объёмная оболочка).

@@ ZEngine.ClothVelocityMode
summary: Способ учёта инерции и скорости родительского объекта при движении ткани.

@@ ZEngine.ContactFilter2D
summary: Фильтр контактов для 2D-физических запросов и проверок пересечений (слои, триггеры, диапазон нормалей и глубины).

@@ ZEngine.CursorMode
summary: Режим отображения аппаратного или программного курсора мыши (`Auto`, `ForceSoftware`).

@@ ZEngine.EntityId
summary: Типизированный идентификатор объекта сцены (стабильный числовой ID сущности движка).

@@ ZEngine.Font
summary: Ассет шрифта (TTF/OTF), используемый текстовыми компонентами UI.

@@ ZEngine.GamepadType
summary: Тип подключённого геймпада (Xbox, PlayStation, Nintendo, общий).

@@ ZEngine.Graphics
summary: Статический класс низкоуровневых операций рендера (копирование текстур `Blit`, отрисовка мешей и процедурных примитивов).

@@ ZEngine.LightmapBakeType
summary: Режим участия источника света в запекании освещения (`Realtime`, `Mixed`, `Baked`).

@@ ZEngine.LoadSceneMode
summary: Режим загрузки сцены в `SceneManager`: замена текущей (`Single`) или добавление поверх (`Additive`).

@@ ZEngine.ReflectionProbe
summary: Компонент зонда отражений (кубическая карта окружения) для локальных зеркальных отражений PBR-материалов.

@@ ZEngine.ReflectionProbeRefresh
summary: Режим обновления зонда отражений (при пробуждении, каждый кадр или по запросу скрипта).

@@ ZEngine.RenderTexture
summary: Текстура-цель рендера на GPU, в которую может рисовать `Camera` или `CommandBuffer`.

@@ ZEngine.Resources
summary: Статический класс загрузки встроенных и проектных ресурсов во время выполнения.

@@ ZEngine.RigidbodyConstraints2D
summary: Битовые флаги заморозки перемещения по осям X/Y и вращения у `Rigidbody2D`.

@@ ZEngine.RigidbodyInterpolation2D
summary: Режим интерполяции или экстраполяции позиции `Rigidbody2D` между шагами физики.

@@ ZEngine.SceneLoadOperation
summary: Дескриптор асинхронной загрузки сцены (`SceneManager.LoadSceneAsync`), поддерживающий отслеживание прогресса и ожидание в корутине.

@@ ZEngine.SceneReference
summary: Сериализуемая ссылка на ассет сцены для безопасного указания в Inspector без строковых путей.

@@ ZEngine.ScriptableObject
summary: Базовый класс для сериализуемых ассетов данных и конфигураций, хранимых в проекте вне сцен.

@@ ZEngine.Sprite
summary: Двумерное графическое изображение (полная текстура или фрагмент атласа с pivot, границами 9-slice и PPU).

@@ ZEngine.SpriteDrawMode
summary: Режим отрисовки `SpriteRenderer`: обычный (`Simple`), 9-slice (`Sliced`) или плиточный (`Tiled`).

@@ ZEngine.SpriteRenderer
summary: Компонент отрисовки 2D-спрайта с поддержкой цвета, отражения, слоёв сортировки, 9-slice и материалов.

@@ ZEngine.Texture
summary: Базовый класс для всех текстур движка (`Texture2D`, `RenderTexture`).

@@ ZEngine.WaitForSecondsRealtime
summary: Инструкция корутины: приостанавливает выполнение на заданное число секунд реального времени (не зависит от `Time.timeScale`).

@@ ZEngine.Modeling.ModelSession
summary: Программная сессия моделирования (`zengine-model`): пошаговое применение операций (`Step`), построение сеток, морфов и экспорт GLB.

@@ ZEngine.Modeling.ModelTools
summary: Статические утилиты моделирования: рендер листов видов (`RenderSheet`), проверка топологии и пакетная сборка моделей.

@@ ZEngine.Rendering.AsyncGPUReadback
summary: Статический класс асинхронного чтения данных буферов и текстур с GPU без блокировки основного потока (работает и в веб-сборках).

@@ ZEngine.Rendering.AsyncGPUReadbackRequest
summary: Дескриптор запроса `AsyncGPUReadback` для проверки готовности, ошибок и получения прочитанных данных.

@@ ZEngine.Rendering.BuiltinRenderTextureType
summary: Идентификаторы встроенных буферов рендера для использования в `CommandBuffer`.

@@ ZEngine.Rendering.CameraEvent
summary: Точка в конвейере рендера камеры, в которую встраивается выполнение `CommandBuffer`.

@@ ZEngine.Rendering.CommandBuffer
summary: Буфер команд рендера (отрисовка мешей, `Blit`, compute-диспатчи, установка целей рендера и параметров шейдеров).

@@ ZEngine.Rendering.EntitiesGraphicsSystem
summary: Система ECS, передающая сущности с компонентом `RenderMesh` и `LocalToWorld` в конвейер рендера.

@@ ZEngine.Rendering.GiPreset
summary: Пресет качества глобального освещения (GI) для запекания и реального времени.

@@ ZEngine.Rendering.GiResolution
summary: Разрешение зондов и карт глобального освещения.

@@ ZEngine.Rendering.PostProcess
summary: Компонент постобработки, настраивающий эффекты кадра (блум, тональная компрессия, SSAO, SSR, виньетка, зерно плёнки).

@@ ZEngine.Rendering.PostProcessBase
summary: Базовый класс параметров и профилей постобработки.

@@ ZEngine.Rendering.RayTracingAccelerationStructure
summary: Ускоряющая структура трассировки лучей (TLAS/BLAS) для `RayTracingShader`.

@@ ZEngine.Rendering.RayTracingShader
summary: Ассет шейдера аппаратной трассировки лучей.

@@ ZEngine.Rendering.RenderMesh
summary: ECS-компонент, связывающий сущность с мешем и материалом для отрисовки через `EntitiesGraphicsSystem`.

@@ ZEngine.Rendering.RenderMeshUtility
summary: Вспомогательные методы добавления компонентов рендера к сущностям ECS.

@@ ZEngine.Rendering.RenderTargetIdentifier
summary: Обобщённый идентификатор цели рендера (`RenderTexture`, `Texture` или `BuiltinRenderTextureType`) для `CommandBuffer`.

@@ ZEngine.Rendering.SortingGroup
summary: Компонент, группирующий 2D-рендереры дочерней иерархии для совместной сортировки по слою и порядку.

@@ ZEngine.Rendering.TonemapMode
summary: Алгоритм тональной компрессии HDR → LDR (ACES, AgX, Neutral, None).

@@ ZEngine.Rendering.Volume
summary: Объём постобработки и настроек окружения (глобальный или локальный с плавным переходом `blendDistance`).

@@ ZEngine.Rendering.Universal.Light2D
summary: Источник двумерного освещения (точечный, глобальный, свободной формы) с поддержкой 2D-теней.

@@ ZEngine.Rendering.Universal.ShadowCaster2D
summary: Компонент, задающий контур отбрасывания теней от источников `Light2D`.

@@ ZEngine.VFX.VisualEffect
summary: Компонент воспроизведения GPU-графа визуальных эффектов (VFX Graph) с управлением параметрами и событиями.

@@ ZEngine.UI.CanvasGroup
summary: Групповое управление прозрачностью (`alpha`), интерактивностью и блокировкой лучей для ветви Canvas-UI.

@@ ZEngine.UI.CanvasRenderMode
summary: Режим отрисовки `Canvas`: поверх экрана (`ScreenSpaceOverlay`), в пространстве камеры (`ScreenSpaceCamera`) или в 3D-мире (`WorldSpace`).

@@ ZEngine.UI.CanvasScreenMatchMode
summary: Способ масштабирования `CanvasScaler` при несовпадении соотношения сторон экрана.

@@ ZEngine.UI.ContentSizeFitter
summary: Автоматически подгоняет размер `RectTransform` под предпочтительный или минимальный размер содержимого.

@@ ZEngine.UI.FitMode
summary: Режим подгонки оси в `ContentSizeFitter` (`Unconstrained`, `MinSize`, `PreferredSize`).

@@ ZEngine.UI.HorizontalLayoutGroup
summary: Автоматически выстраивает дочерние элементы Canvas-UI в горизонтальный ряд с отступами и выравниванием.

@@ ZEngine.UI.IPointerClickHandler
summary: Интерфейс обработчика клика указателем (`OnPointerClick`) для компонентов Canvas-UI.

@@ ZEngine.UI.IPointerDownHandler
summary: Интерфейс обработчика нажатия кнопки указателя (`OnPointerDown`) на элементе Canvas-UI.

@@ ZEngine.UI.IPointerEnterHandler
summary: Интерфейс обработчика входа курсора (`OnPointerEnter`) в область элемента Canvas-UI.

@@ ZEngine.UI.IPointerExitHandler
summary: Интерфейс обработчика выхода курсора (`OnPointerExit`) из области элемента Canvas-UI.

@@ ZEngine.UI.IPointerUpHandler
summary: Интерфейс обработчика отпускания кнопки указателя (`OnPointerUp`) на элементе Canvas-UI.

@@ ZEngine.UI.LayoutElement
summary: Переопределяет минимальные, предпочтительные и гибкие размеры элемента внутри `LayoutGroup`.

@@ ZEngine.UI.LayoutGroup
summary: Базовый класс компонентов автоматической раскладки дочерних элементов Canvas-UI.

@@ ZEngine.UI.Mask
summary: Обрезает отрисовку дочерних элементов Canvas-UI по форме маски (через буфер трафарета).

@@ ZEngine.UI.NavigationMode
summary: Режим навигации фокуса клавиатурой и геймпадом между элементами `Selectable`.

@@ ZEngine.UI.Outline
summary: Графический эффект контура (обводки) вокруг текста или изображения Canvas-UI.

@@ ZEngine.UI.PointerEventData
summary: Данные события указателя (позиция, смещение, кнопка, число кликов, целевой элемент) для интерфейсов `IPointer*Handler`.

@@ ZEngine.UI.RectMask2D
summary: Прямоугольная маска отсечения дочерних элементов Canvas-UI без использования буфера трафарета.

@@ ZEngine.UI.RectTransformUtility
summary: Вспомогательные методы преобразования экранных координат в локальные и мировые координаты `RectTransform` и проверки попадания точки.

@@ ZEngine.UI.ScrollMovementType
summary: Поведение содержимого `ScrollRect` у границ области прокрутки (`Unrestricted`, `Elastic`, `Clamped`).

@@ ZEngine.UI.ScrollRect
summary: Компонент прокручиваемой области Canvas-UI с инерцией, полосами прокрутки и ограничением границ.

@@ ZEngine.UI.Shadow
summary: Графический эффект падающей тени для текста и изображений Canvas-UI.

@@ ZEngine.UI.VerticalLayoutGroup
summary: Автоматически выстраивает дочерние элементы Canvas-UI в вертикальный столбец с отступами и выравниванием.

@@ ZEngineEditor.CliArgAttribute
summary: Описывает аргумент или флаг пользовательской команды CLI, объявленной через `[CliCommand]`.

@@ ZEngineEditor.CliCommandAttribute
summary: Регистрирует статический метод C# как пользовательскую подкоманду утилиты `zengine`.

@@ ZEngineEditor.AssetImporters.TextureImporterCompression
summary: Уровень сжатия текстуры при импорте и сборке игры (`Uncompressed`, `LowQuality`, `Normal`, `HighQuality`).

@@ ZEngine.FullScreenMode
summary: Режим отображения окна игры (`Screen.fullScreenMode`).
members:
ExclusiveFullScreen: Эксклюзивный полноэкранный режим.
FullScreenWindow: Полноэкранное окно без рамки на весь монитор.
MaximizedWindow: Развёрнутое окно с рамкой.
Windowed: Обычное оконное отображение.

@@ ZEngine.Resolution
summary: Разрешение экрана и частота обновления монитора (`Screen.currentResolution`, `Screen.resolutions`).
members:
.ctor: Создаёт описание разрешения с заданной шириной, высотой и частотой обновления (по умолчанию 60 Гц).
width: Ширина в пикселях.
height: Высота в пикселях.
refreshRate: Частота обновления в Гц.
Equals: Сравнивает два разрешения по ширине, высоте и частоте.
GetHashCode: Возвращает хеш-код разрешения.
operator ==: Проверяет равенство двух разрешений.
operator !=: Проверяет неравенство двух разрешений.
ToString: Форматирует разрешение в виде `width x height @ refreshRateHz`.

@@ ZEngine.Entities.EntityBridgeExtensions
summary: Методы расширения для двусторонней связи нативных ECS-сущностей `Entity` с объектами сцены `GameObject`.
members:
HasGameObject: Возвращает `true`, если с сущностью связан объект сцены `GameObject`.
TryGetGameObject: Пытается получить связанный `GameObject` для сущности.
GetGameObject: Возвращает связанный `GameObject` либо `null`.
GetComponent: Возвращает компонент типа `T` со связанного `GameObject`.
AttachGameObject: Связывает сущность с существующим объектом сцены `GameObject`.
HydrateToGameObject: Создаёт новый `GameObject` и привязывает его к сущности.

@@ ZEngine.UI.Dropdown
summary: Выпадающий список Canvas-UI с кнопкой, текстом текущего пункта и всплывающим меню вариантов.
members:
gameObject: Объект сцены, на котором размещён выпадающий список.
rectTransform: `RectTransform` корневого элемента списка.
button: Кнопка открытия и закрытия списка.
captionText: Текстовый компонент, отображающий выбранный пункт.
options: Список строк вариантов только для чтения.
isExpanded: `true`, если выпадающее меню сейчас открыто.
value: Индекс выбранного варианта (отсчёт с нуля).
onValueChanged: Событие, вызываемое при смене выбранного индекса.
SetValueWithoutNotify: Устанавливает индекс выбранного пункта без вызова `onValueChanged`.
SetOptions: Заменяет список вариантов и выбирает указанный индекс.
RefreshShownValue: Обновляет подпись кнопки по текущему индексу `value`.
Show: Раскрывает меню вариантов.
Hide: Скрывает меню вариантов.
Toggle: Переключает состояние раскрытия меню.
Create: Создаёт готовый иерархический `Dropdown` под указанным родителем `Transform`.

@@ ZEngine.Profiling.ProfilerCategory
summary: Категория выборки или счётчика профайлера (`Render`, `Scripts`, `Memory`, `Physics`, `Audio`, `Internal`, `Custom`).
members:
.ctor: Создаёт категорию с указанным именем (по умолчанию `"Custom"`).
Render: Категория проходов и ресурсов рендера.
Scripts: Категория пользовательских C#-скриптов.
Memory: Категория потребления памяти и аллокаций.
Physics: Категория шагов и запросов физики.
Audio: Категория аудиосистемы.
Internal: Внутренние подсистемы движка.
Custom: Пользовательские маркеры и счётчики.
Name: Имя категории.
Equals: Сравнивает две категории по имени.
GetHashCode: Возвращает хеш-код имени категории.
ToString: Возвращает имя категории.

@@ ZEngine.Profiling.ProfilerMarker
summary: Лёгкий маркер участка кода для профайлера CPU (`using var _ = marker.Auto();`).
members:
.ctor: Создаёт маркер с именем и необязательной категорией `ProfilerCategory` (по умолчанию `Scripts`).
Name: Имя маркера.
Category: Категория маркера.
Begin: Начинает измерение участка.
End: Завершает измерение участка.
Auto: Возвращает `AutoScope` для автоматического завершения блока через `using`.

@@ ZEngine.Profiling.ProfilerMarker.AutoScope
summary: Область автоматического закрытия `ProfilerMarker` при выходе из блока `using`.
members:
Dispose: Вызывает `End()` у связанного маркера.

@@ ZEngine.Profiling.CustomSampler
summary: Именованный сэмплер пользовательского кода, совместимый с профайлером CPU/GPU.
members:
Name: Имя сэмплера.
Create: Создаёт сэмплер с заданным именем.
Begin: Начинает замер (опционально с привязкой к `Object`).
End: Завершает замер.

@@ ZEngine.Profiling.ProfilerRecorder
summary: Считывает числовой счётчик профайлера по имени и категории в реальном времени.
members:
Name: Имя счётчика.
Category: Категория счётчика.
Valid: `true`, если рекордер активен и не освобождён.
LastValue: Последнее значение счётчика, округлённое до `long`.
CurrentValue: Текущее значение счётчика (`LastValue`).
CurrentValueAsDouble: Текущее значение счётчика с плавающей точкой `double`.
StartNew: Создаёт и запускает наблюдение за счётчиком по категории и имени.
Dispose: Останавливает наблюдение и помечает рекордер недействительным.

@@ ZEngine.Profiling.Profiler
summary: Статическое API профилирования CPU, глубокого профилирования скриптов, счётчиков и памяти управляемой кучи.
members:
enabled: Включает или выключает сбор пользовательских выборок.
DeepEnabled: Включает глубокое профилирование вызовов методов жизненного цикла скриптов.
BeginSample: Начинает именованную выборку профайлера (опционально с `Object`).
EndSample: Завершает последнюю открытую выборку.
BeginThreadProfiling: Обозначает начало профилирования именованного рабочего потока.
EndThreadProfiling: Завершает профилирование рабочего потока.
SetCounter: Устанавливает пользовательский числовой счётчик по имени.
GetCounter: Возвращает последнее значение счётчика по имени.
GetTotalAllocatedMemoryLong: Возвращает оценённый объём занятой управляемой памяти в байтах (`GC.GetTotalMemory(false)`).
GetMonoUsedSizeLong: Возвращает текущий размер используемой управляемой кучи в байтах.
GetMonoHeapSizeLong: Возвращает общий размер кучи GC в байтах.
GetTotalReservedMemoryLong: Возвращает объём зарезервированной (committed) памяти GC в байтах.
GetTotalUnusedReservedMemoryLong: Возвращает объём свободной памяти внутри зарезервированной кучи GC в байтах.
GetAllocatedBytesForCurrentThread: Возвращает число байт, аллоцированных текущим потоком.
