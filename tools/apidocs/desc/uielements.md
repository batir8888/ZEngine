@@ PrismEngine.UIElements.Align
# enum Align
summary: Выравнивание элементов вдоль поперечной оси flex-контейнера (свойства `align-items`, `align-self`, `align-content`).
remarks: Значения записываются в USS как kebab-case: `Auto` — `auto`, `FlexStart` — `flex-start`, `Center` — `center`, `FlexEnd` — `flex-end`, `Stretch` — `stretch`. Значение по умолчанию для `align-items` в USS — `stretch`.
members:
# Auto = 0
Auto: USS `auto`: для `alignSelf` берётся значение `alignItems` родителя.
# FlexStart = 1
FlexStart: USS `flex-start`: прижимает элементы к началу поперечной оси.
# Center = 2
Center: USS `center`: центрирует элементы по поперечной оси.
# FlexEnd = 3
FlexEnd: USS `flex-end`: прижимает элементы к концу поперечной оси.
# Stretch = 4
Stretch: USS `stretch`: растягивает элементы на всю поперечную ось (если не задан явный размер).

@@ PrismEngine.UIElements.AttachToPanelEvent
# sealed class AttachToPanelEvent : EventBase
summary: Событие, возникающее, когда элемент (или его предок) добавлен в дерево панели и стал частью отображаемого интерфейса.
remarks: Не всплывает (`BubbleUp` не выполняется). Полезно для отложенной инициализации элемента, которому нужна панель, например для `schedule`.
members:
# public AttachToPanelEvent()
.ctor: Создаёт пустое событие; создавать вручную не требуется, события приходят от движка.

@@ PrismEngine.UIElements.BaseField<T>
# abstract class BaseField<T> : VisualElement
summary: Базовый класс полей ввода со значением типа `T` и необязательной подписью (`Toggle`, `TextField`, `Slider`, `DropdownField` и др.).
remarks: Изменение значения пользователем или через `value` порождает `ChangeEvent<T>`; `SetValueWithoutNotify` меняет значение молча. Подписаться удобно через `RegisterValueChangedCallback`. Тип `T` в обработчике должен совпадать с типом значения поля, иначе `newValue`/`previousValue` будут равны значению по умолчанию.
example: Реакция на изменение значения полей
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class SettingsPanel : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        var volume = new Slider("Громкость", 0f, 1f) { value = 0.5f };
        volume.RegisterValueChangedCallback(e => Debug.Log("Громкость: " + e.newValue));
        root.Add(volume);

        var fullscreen = new Toggle("Во весь экран");
        fullscreen.RegisterValueChangedCallback(e => Debug.Log("Fullscreen: " + e.newValue));
        root.Add(fullscreen);

        // Установка значения без вызова обработчиков
        fullscreen.SetValueWithoutNotify(true);
    }
}
```
members:
# protected BaseField()
# protected BaseField(string label)
.ctor: Создаёт поле; перегрузка со `label` сразу задаёт подпись. Конструкторы защищённые: используйте конкретные поля.
# public string label { get; set; }
label: Текст подписи поля, отображаемой слева от значения.
# public virtual T? value { get; set; }
value: Текущее значение поля. Присваивание порождает `ChangeEvent<T>`, если значение изменилось; при отсутствии значения возвращается значение по умолчанию для `T`.
# public void SetValueWithoutNotify(T? newValue)
SetValueWithoutNotify: Устанавливает значение, не порождая `ChangeEvent<T>`.

@@ PrismEngine.UIElements.Box
# class Box : VisualElement
summary: Контейнер с видом «рамки» из темы по умолчанию (фон и граница); не имеет собственного поведения.
members:
# public Box()
.ctor: Создаёт пустой `Box`.

@@ PrismEngine.UIElements.Button
# class Button : TextElement
summary: Кнопка с текстом; по клику вызывает событие `clicked`.
remarks: `clicked` реализовано поверх `ClickEvent`, поэтому нажатие по отключённой кнопке (`SetEnabled(false)`) не вызывает обработчик. Текст кнопки задаётся свойством `text`.
example: Кнопки с обработчиками
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class MainMenu : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        // Кнопка из UXML: <ui:Button name="play" text="Играть" />
        var play = root.Q<Button>("play");
        if (play != null) play.clicked += () => Debug.Log("Играть");

        // Кнопка, созданная из кода
        var quit = new Button(() => Debug.Log("Выход")) { text = "Выход" };
        quit.style.marginTop = 8;
        root.Add(quit);
    }
}
```
members:
# public Button()
# public Button(Action clickEvent)
.ctor: Создаёт кнопку; перегрузка с `clickEvent` сразу подписывает обработчик на `clicked`.
# public event Action clicked
clicked: Вызывается при клике по кнопке.

@@ PrismEngine.UIElements.ChangeEvent<T>
# sealed class ChangeEvent<T> : EventBase
summary: Событие изменения значения поля (`BaseField<T>`): содержит прежнее и новое значения.
remarks: Приходит на сам элемент и всплывает вверх по иерархии. На уровне движка тип события общий (`Change`), поэтому `T` должен совпадать с типом значения поля (`bool` для `Toggle`, `string` для `TextField`, `float` для `Slider`, `int` для `IntegerField` и т. д.). Получать удобнее через `RegisterValueChangedCallback`.
members:
# public ChangeEvent()
.ctor: Создаёт пустое событие; события приходят от движка.
# public T? previousValue { get; }
previousValue: Значение поля до изменения.
# public T? newValue { get; }
newValue: Значение поля после изменения.

@@ PrismEngine.UIElements.ClickEvent
# sealed class ClickEvent : PointerEventBase
summary: Событие клика: указатель нажат и отпущен над одним и тем же элементом.
remarks: На него подписан `Button.clicked`. Всплывает вверх по иерархии.
members:
# public ClickEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.ColorField
# class ColorField : BaseField<Color>
summary: Поле выбора цвета (`Color`); по умолчанию белое.
members:
# public ColorField()
# public ColorField(string label)
.ctor: Создаёт поле цвета; перегрузка со `label` задаёт подпись.

@@ PrismEngine.UIElements.ContextClickEvent
# sealed class ContextClickEvent : PointerEventBase
summary: Событие контекстного клика (обычно правая кнопка мыши) по элементу.
members:
# public ContextClickEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.DetachFromPanelEvent
# sealed class DetachFromPanelEvent : EventBase
summary: Событие, возникающее, когда элемент удаляется из дерева панели.
remarks: Не всплывает.
members:
# public DetachFromPanelEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.DisplayStyle
# enum DisplayStyle
summary: Режим отображения элемента (USS-свойство `display`).
members:
# Flex = 0
Flex: USS `flex`: элемент участвует в раскладке и отображается.
# None = 1
None: USS `none`: элемент не отображается и не занимает места в раскладке.

@@ PrismEngine.UIElements.DropdownField
# class DropdownField : BaseField<string>
summary: Выпадающий список строк; значение (`value`) — выбранная строка.
remarks: Пока ничего не выбрано, `index` равен -1, а `value` — пустая строка. Присваивание индекса вне диапазона сбрасывает выбор в -1. Изменение выбора порождает `ChangeEvent<string>`.
example: Выпадающий список качества графики
```csharp
using System.Collections.Generic;
using PrismEngine;
using PrismEngine.UIElements;

public class QualityMenu : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;
        var choices = new List<string> { "Низкое", "Среднее", "Высокое" };

        var quality = new DropdownField("Качество", choices, 1);
        quality.RegisterValueChangedCallback(e =>
            Debug.Log($"Выбрано: {e.newValue} (индекс {quality.index})"));
        root.Add(quality);
    }
}
```
members:
# public DropdownField()
# public DropdownField(string label)
# public DropdownField(string label, List<string> choices, int defaultIndex)
.ctor: Создаёт выпадающий список: пустой, с подписью `label` или с подписью, набором `choices` и выбранным `defaultIndex`.
# public List<string> choices { get; set; }
choices: Список вариантов. Геттер возвращает новую копию списка; изменение копии на поле не влияет — присвойте список заново.
# public int index { get; set; }
index: Индекс выбранного варианта; -1, если выбора нет.

@@ PrismEngine.UIElements.EventBase
# abstract class EventBase
summary: Базовый класс всех событий UI Toolkit: хранит цель, текущий элемент, фазу распространения и позволяет остановить распространение.
remarks: Событие проходит три фазы: `TrickleDown` (от корня вниз к родителю цели), `AtTarget` (на цели) и `BubbleUp` (от цели вверх к корню). Обработчики, зарегистрированные с `TrickleDown.TrickleDown`, выполняются на пути вниз и на цели; обычные — на цели и на пути вверх. Не всплывают `PointerEnterEvent`, `PointerLeaveEvent`, `AttachToPanelEvent`, `DetachFromPanelEvent`, `GeometryChangedEvent`. Обработчики вызываются синхронно, поэтому `StopPropagation()` и `PreventDefault()` действуют немедленно. События ввода не доходят до отключённых (`SetEnabled(false)`) элементов.
example: Перехват события на пути вниз и остановка всплытия
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class ModalBlocker : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        // Фаза TrickleDown: обработчик на корне видит клик раньше цели
        root.RegisterCallback<ClickEvent>(e =>
        {
            Debug.Log($"Клик по {e.target?.name}, фаза {e.propagationPhase}");
        }, TrickleDown.TrickleDown);

        // Обычный обработчик: срабатывает на цели и при всплытии
        var panel = new VisualElement { name = "panel" };
        panel.RegisterCallback<ClickEvent>(e =>
        {
            e.StopPropagation();   // выше по дереву клик не пойдёт
        });
        root.Add(panel);
    }
}
```
members:
# protected EventBase()
.ctor: Защищённый конструктор; события создаёт движок.
# public VisualElement? target { get; }
target: Элемент, для которого событие возникло (самый глубокий элемент под указателем, элемент с фокусом и т. п.).
# public VisualElement? currentTarget { get; }
currentTarget: Элемент, чей обработчик выполняется в данный момент (при всплытии отличается от `target`).
# public PropagationPhase propagationPhase { get; }
propagationPhase: Текущая фаза распространения события.
# public bool isPropagationStopped { get; }
isPropagationStopped: true, если вызван `StopPropagation` или `StopImmediatePropagation`.
# public bool isImmediatePropagationStopped { get; }
isImmediatePropagationStopped: true, если вызван `StopImmediatePropagation`.
# public bool isDefaultPrevented { get; }
isDefaultPrevented: true, если вызван `PreventDefault`.
# public void StopPropagation()
StopPropagation: Останавливает передачу события следующим элементам пути; остальные обработчики на текущем элементе всё равно выполнятся.
# public void StopImmediatePropagation()
StopImmediatePropagation: Останавливает передачу события дальше, в том числе прекращает вызов оставшихся обработчиков на текущем элементе.
# public void PreventDefault()
PreventDefault: Отменяет стандартное поведение элемента на это событие (например, смену фокуса по Tab или нажатие кнопки).

@@ PrismEngine.UIElements.EventCallback<TEvent>
# delegate EventCallback<TEvent>
summary: Делегат обработчика события UI Toolkit; принимает событие типа `TEvent`.
members:
# public EventCallback(object object, IntPtr method)
.ctor: Конструктор делегата (создаётся компилятором).
# public virtual void Invoke(TEvent? evt)
Invoke: Вызывает обработчик с событием `evt`.
# public virtual IAsyncResult BeginInvoke(TEvent? evt, AsyncCallback callback, object object)
BeginInvoke: Асинхронный вызов делегата (стандартный член делегатов .NET).
# public virtual void EndInvoke(IAsyncResult result)
EndInvoke: Завершает асинхронный вызов делегата (стандартный член делегатов .NET).

@@ PrismEngine.UIElements.EventModifiers
# enum EventModifiers
summary: Флаги модификаторов клавиатуры, нажатых в момент события; комбинируются побитово.
members:
# None = 0
None: Модификаторы не нажаты.
# Shift = 1
Shift: Нажат Shift.
# Control = 2
Control: Нажат Ctrl.
# Alt = 4
Alt: Нажат Alt.

@@ PrismEngine.UIElements.FlexDirection
# enum FlexDirection
summary: Направление главной оси flex-контейнера (USS `flex-direction`).
remarks: По умолчанию в USS используется `column`.
members:
# Column = 0
Column: USS `column`: дочерние элементы идут сверху вниз.
# ColumnReverse = 1
ColumnReverse: USS `column-reverse`: дочерние элементы идут снизу вверх.
# Row = 2
Row: USS `row`: дочерние элементы идут слева направо.
# RowReverse = 3
RowReverse: USS `row-reverse`: дочерние элементы идут справа налево.

@@ PrismEngine.UIElements.FloatField
# class FloatField : BaseField<float>
summary: Числовое поле для значения с плавающей точкой (`float`).
members:
# public FloatField()
# public FloatField(string label)
.ctor: Создаёт поле; перегрузка со `label` задаёт подпись.

@@ PrismEngine.UIElements.FocusInEvent
# sealed class FocusInEvent : EventBase
summary: Событие получения фокуса элементом.
members:
# public FocusInEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.FocusOutEvent
# sealed class FocusOutEvent : EventBase
summary: Событие потери фокуса элементом.
members:
# public FocusOutEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.Foldout
# class Foldout : BaseField<bool>
summary: Сворачиваемая секция с заголовком; дочерние элементы лежат внутри и скрываются при сворачивании.
remarks: `value` — состояние «развёрнуто» (по умолчанию `true`). Дочерние элементы, добавленные через `Add`, попадают в содержимое секции. Свойство `label` на Foldout действия не имеет — используйте `text`.
members:
# public Foldout()
.ctor: Создаёт развёрнутый пустой фолдаут.
# public string text { set; }
text: Задаёт текст заголовка секции.

@@ PrismEngine.UIElements.FontStyle
# enum FontStyle
summary: Начертание шрифта (USS-свойство `-unity-font-style`).
members:
# Normal = 0
Normal: USS `normal`: обычное начертание.
# Bold = 1
Bold: USS `bold`: полужирное.
# Italic = 2
Italic: USS `italic`: курсив.
# BoldAndItalic = 3
BoldAndItalic: USS `bold-and-italic`: полужирный курсив.

@@ PrismEngine.UIElements.GeometryChangedEvent
# sealed class GeometryChangedEvent : EventBase
summary: Событие изменения размера или положения элемента после пересчёта раскладки.
remarks: Не всплывает.
members:
# public GeometryChangedEvent()
.ctor: Создаёт пустое событие; события приходят от движка.
# public Rect newRect { get; }
newRect: Новый прямоугольник раскладки элемента (относительно родителя), в пикселях панели.

@@ PrismEngine.UIElements.GroupBox
# class GroupBox : VisualElement
summary: Контейнер для группы связанных элементов с необязательным заголовком.
members:
# public GroupBox()
# public GroupBox(string text)
.ctor: Создаёт группу; перегрузка с `text` задаёт заголовок.
# public string text { set; }
text: Задаёт текст заголовка группы.

@@ PrismEngine.UIElements.HelpBox
# class HelpBox : VisualElement
summary: Информационный блок с текстом и иконкой типа сообщения (подсказка, предупреждение, ошибка).
members:
# public HelpBox()
# public HelpBox(string text, HelpBoxMessageType type)
.ctor: Создаёт блок; перегрузка задаёт текст и тип сообщения.
# public string text { set; }
text: Задаёт текст сообщения.
# public HelpBoxMessageType messageType { set; }
messageType: Задаёт тип сообщения, определяющий иконку и оформление.

@@ PrismEngine.UIElements.HelpBoxMessageType
# enum HelpBoxMessageType
summary: Тип сообщения `HelpBox`.
members:
# None = 0
None: Без иконки и особого оформления.
# Info = 1
Info: Информационное сообщение.
# Warning = 2
Warning: Предупреждение.
# Error = 3
Error: Сообщение об ошибке.

@@ PrismEngine.UIElements.Image
# class Image : VisualElement
summary: Элемент, отображающий текстуру, заданную путём в проекте.
remarks: Путь указывается относительно проекта (например `Assets/Icons/play.png`). Свойство `alignment` в текущей реализации ничего не делает (заглушка); режим масштабирования задаётся стилями.
members:
# public Image()
.ctor: Создаёт пустой `Image`.
# public string imagePath { set; }
imagePath: Задаёт путь к текстуре в проекте.
# public TextAnchor alignment { set; }
alignment: Заглушка: значение принимается, но не используется.

@@ PrismEngine.UIElements.INotifyValueChanged<T>
# interface INotifyValueChanged<T>
summary: Интерфейс элемента со значением типа `T`, об изменении которого сообщается событием `ChangeEvent<T>`.
members:
# public abstract T? value { get; set; }
value: Текущее значение; присваивание порождает `ChangeEvent<T>`.
# public abstract void SetValueWithoutNotify(T? newValue)
SetValueWithoutNotify: Устанавливает значение без порождения `ChangeEvent<T>`.

@@ PrismEngine.UIElements.INotifyValueChangedExtensions
# static class INotifyValueChangedExtensions
summary: Методы расширения для подписки на изменение значения полей (`INotifyValueChanged<T>`).
members:
# public static bool RegisterValueChangedCallback<T>(this INotifyValueChanged<T> control, EventCallback<ChangeEvent<T>> callback)
RegisterValueChangedCallback: Регистрирует обработчик `ChangeEvent<T>` на элементе; возвращает false, если `control` не является `VisualElement`.
# public static bool UnregisterValueChangedCallback<T>(this INotifyValueChanged<T> control, EventCallback<ChangeEvent<T>> callback)
UnregisterValueChangedCallback: Снимает ранее зарегистрированный обработчик; возвращает false, если `control` не является `VisualElement`.

@@ PrismEngine.UIElements.IntegerField
# class IntegerField : BaseField<int>
summary: Числовое поле для целого значения (`int`).
members:
# public IntegerField()
# public IntegerField(string label)
.ctor: Создаёт поле; перегрузка со `label` задаёт подпись.

@@ PrismEngine.UIElements.IVisualElementScheduledItem
# interface IVisualElementScheduledItem
summary: Задача, запланированная через `VisualElement.schedule`; позволяет настроить задержку, повтор, условие остановки и управлять выполнением.
remarks: Планировщик работает по реальному времени и опрашивается раз в кадр (пока в сцене есть работающие скрипты), поэтому точность — до кадра. Задача выполняется не раньше следующего кадра после `Execute`. Методы настройки возвращают тот же объект, что позволяет строить цепочки. Исключение в действии логируется и не прерывает планировщик.
example: Периодическое действие с условием остановки
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class Countdown : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;
        var label = new Label("10");
        root.Add(label);

        int left = 10;
        // Каждую секунду, начиная через 1 с, пока не дойдёт до нуля
        IVisualElementScheduledItem item = label.schedule
            .Execute(() => label.text = (--left).ToString())
            .StartingIn(1000)
            .Every(1000)
            .Until(() => left <= 0);

        // item.Pause() / item.Resume() позволяют приостановить таймер
    }
}
```
members:
# public abstract VisualElement element { get; }
element: Элемент, которому принадлежит задача.
# public abstract bool isActive { get; }
isActive: true, пока задача не приостановлена (`Pause`).
# public abstract IVisualElementScheduledItem StartingIn(long delayMs)
StartingIn: Задаёт задержку перед первым выполнением, в миллисекундах от текущего момента.
# public abstract IVisualElementScheduledItem Every(long intervalMs)
Every: Включает повтор: после каждого выполнения действие запускается снова через `intervalMs` миллисекунд.
# public abstract IVisualElementScheduledItem Until(Func<bool> stopCondition)
Until: Задаёт условие остановки: перед каждым запуском вызывается `stopCondition`, и если она вернула true, задача удаляется без выполнения действия.
# public abstract void Pause()
Pause: Приостанавливает задачу (`isActive` становится false).
# public abstract void Resume()
Resume: Возобновляет приостановленную задачу (и возвращает её в планировщик, если она была из него удалена).
# public abstract void ExecuteLater(long delayMs)
ExecuteLater: Перепланирует выполнение через `delayMs` миллисекунд и активирует задачу.

@@ PrismEngine.UIElements.Justify
# enum Justify
summary: Выравнивание дочерних элементов вдоль главной оси flex-контейнера (USS `justify-content`).
members:
# FlexStart = 0
FlexStart: USS `flex-start`: элементы прижаты к началу главной оси.
# Center = 1
Center: USS `center`: элементы по центру главной оси.
# FlexEnd = 2
FlexEnd: USS `flex-end`: элементы прижаты к концу главной оси.
# SpaceBetween = 3
SpaceBetween: USS `space-between`: свободное место поровну между элементами, крайние прижаты к краям.
# SpaceAround = 4
SpaceAround: USS `space-around`: свободное место поровну вокруг каждого элемента.
# SpaceEvenly = 5
SpaceEvenly: USS `space-evenly`: одинаковые промежутки между элементами и краями.

@@ PrismEngine.UIElements.KeyboardEventBase
# abstract class KeyboardEventBase : EventBase
summary: Базовый класс клавиатурных событий: код клавиши и модификаторы.
remarks: Событие приходит элементу с фокусом, а при отсутствии фокуса — корню панели. В `keyCode` передаётся ограниченный набор клавиш (Tab, Backspace, Enter, Escape, Space, Page Up/Down, Home/End, стрелки, Delete, F2, буквы A–Z, `[` и `]`); остальные дают `KeyCode.None`. `character` в событиях KeyDown/KeyUp не заполняется (всегда `'\0'`).
members:
# protected KeyboardEventBase()
.ctor: Защищённый конструктор; события создаёт движок.
# public KeyCode keyCode { get; }
keyCode: Код нажатой клавиши (значения `KeyCode`).
# public char character { get; }
character: Символ клавиши; в текущей реализации не заполняется и равен `'\0'`.
# public EventModifiers modifiers { get; }
modifiers: Флаги модификаторов (Shift/Ctrl/Alt), зажатых в момент события.
# public bool shiftKey { get; }
shiftKey: true, если зажат Shift.
# public bool ctrlKey { get; }
ctrlKey: true, если зажат Ctrl.
# public bool altKey { get; }
altKey: true, если зажат Alt.

@@ PrismEngine.UIElements.KeyDownEvent
# sealed class KeyDownEvent : KeyboardEventBase
summary: Событие нажатия клавиши.
remarks: Если не вызвать `PreventDefault()`, Tab переключает фокус на следующий элемент (Shift+Tab — на предыдущий).
members:
# public KeyDownEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.KeyUpEvent
# sealed class KeyUpEvent : KeyboardEventBase
summary: Событие отпускания клавиши; приходит только элементу с фокусом.
members:
# public KeyUpEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.Label
# class Label : TextElement
summary: Элемент для отображения неизменяемого пользователем текста.
members:
# public Label()
# public Label(string text)
.ctor: Создаёт метку; перегрузка с `text` сразу задаёт текст.

@@ PrismEngine.UIElements.Length
# struct Length
summary: Длина для стилей: число и единица измерения (пиксели или проценты).
remarks: Неявно приводится из `float` (пиксели) и далее к `StyleLength`, поэтому `style.width = 200` означает `200px`, а `style.width = Length.Percent(50)` — `50%`.
members:
# public Length(float v, LengthUnit u = LengthUnit.Pixel)
.ctor: Создаёт длину со значением `v` в единицах `u` (по умолчанию пиксели).
# public float value
value: Числовое значение длины.
# public LengthUnit unit
unit: Единица измерения (`Pixel` или `Percent`).
# public static Length Percent(float v)
Percent: Создаёт длину в процентах.
# public static implicit operator Length(float v)
operator Implicit: Неявное преобразование `float` в длину в пикселях.

@@ PrismEngine.UIElements.LengthUnit
# enum LengthUnit
summary: Единица измерения `Length`.
members:
# Pixel = 0
Pixel: Пиксели панели (USS `px`).
# Percent = 1
Percent: Проценты от размера родителя (USS `%`).

@@ PrismEngine.UIElements.ListView
# class ListView : VisualElement
summary: Прокручиваемый список с виртуализацией: элементы создаются по мере надобности через `makeItem` и заполняются данными через `bindItem`.
remarks: Данные берутся из `itemsSource`, но список запоминает только число элементов: после изменения содержимого или длины коллекции вызовите `RefreshItems()` (перепривязка видимых строк) или `Rebuild()` (пересоздание строк). По умолчанию выбор одиночный (`SelectionType.Single`), высота строки 22 пикселя. `itemsChosen` вызывается при двойном клике или Enter. `makeItem` и `bindItem` можно задавать до или после `itemsSource`. Если `makeItem` не задан или вернул `null`, строки создаются как пустые `Label`.
example: Список строк с выбором
```csharp
using System.Collections.Generic;
using PrismEngine;
using PrismEngine.UIElements;

public class InventoryList : MonoBehaviour
{
    readonly List<string> items = new() { "Меч", "Щит", "Зелье", "Ключ" };

    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        var list = new ListView(items, 24,
            () => new Label(),
            (element, i) => ((Label)element).text = items[i]);
        list.selectionType = SelectionType.Single;
        list.style.height = 120;
        list.selectionChanged += chosen =>
        {
            foreach (object o in chosen) Debug.Log("Выбран: " + o);
        };
        list.itemsChosen += chosen => Debug.Log("Двойной клик");
        root.Add(list);

        items.Add("Карта");
        list.RefreshItems();   // коллекция изменилась
    }
}
```
members:
# public ListView()
# public ListView(IList itemsSource, float itemHeight, Func<VisualElement> makeItem, Action<VisualElement, int> bindItem)
.ctor: Создаёт список: пустой или сразу с коллекцией, высотой строки `itemHeight` и функциями создания и привязки элементов.
# public Func<VisualElement>? makeItem { get; set; }
makeItem: Функция, создающая визуальный элемент строки; присваивание пересоздаёт строки.
# public Action<VisualElement, int>? bindItem { get; set; }
bindItem: Метод, заполняющий данными элемент строки (аргументы: элемент и индекс в `itemsSource`); присваивание перепривязывает строки.
# public IList? itemsSource { get; set; }
itemsSource: Коллекция данных. При присваивании запоминается её длина; об изменении содержимого сообщите вызовом `RefreshItems()` или `Rebuild()`.
# public float fixedItemHeight { set; }
fixedItemHeight: Задаёт фиксированную высоту строки в пикселях.
# public SelectionType selectionType { set; }
selectionType: Задаёт режим выбора строк.
# public bool showAlternatingRowBackgrounds { set; }
showAlternatingRowBackgrounds: Включает (true) или отключает чередующийся фон строк.
# public IEnumerable<int> selectedIndices { get; }
selectedIndices: Индексы выбранных строк в порядке возрастания; пусто, если ничего не выбрано.
# public int selectedIndex { get; set; }
selectedIndex: Индекс первой выбранной строки (-1, если выбора нет); присваивание выбирает строку (как `SetSelection(int)`).
# public object? selectedItem { get; }
selectedItem: Выбранный элемент `itemsSource` или null, если выбора нет.
# public IEnumerable<object> selectedItems { get; }
selectedItems: Элементы `itemsSource`, соответствующие выбранным индексам.
# public event Action<IEnumerable<object>> selectionChanged
selectionChanged: Вызывается при изменении выбора; аргумент — выбранные элементы.
# public event Action<IEnumerable<object>> itemsChosen
itemsChosen: Вызывается, когда пользователь «выбрал» элементы двойным кликом или Enter.
# public event Action<IEnumerable<int>> selectedIndicesChanged
selectedIndicesChanged: Вызывается при изменении выбора; аргумент — индексы выбранных строк.
# public void SetSelection(int index)
# public void SetSelection(IEnumerable<int> indices)
SetSelection: Выбирает строку по индексу или набор строк; недопустимые индексы отбрасываются, а количество ограничивается режимом `selectionType`.
# public void ClearSelection()
ClearSelection: Снимает выбор со всех строк.
# public void RefreshItems()
RefreshItems: Обновляет число элементов по длине `itemsSource` и перепривязывает видимые строки через `bindItem`.
# public void Rebuild()
Rebuild: Обновляет число элементов и полностью пересоздаёт строки (вызывая `makeItem` заново).
# public void ScrollToItem(int index)
ScrollToItem: Прокручивает список так, чтобы строка с индексом `index` стала видимой; неверный индекс игнорируется.

@@ PrismEngine.UIElements.Overflow
# enum Overflow
summary: Поведение содержимого, выходящего за границы элемента (USS `overflow`).
members:
# Visible = 0
Visible: USS `visible`: содержимое отображается за границами элемента.
# Hidden = 1
Hidden: USS `hidden`: содержимое обрезается по границам элемента.

@@ PrismEngine.UIElements.PickingMode
# enum PickingMode
summary: Определяет, участвует ли элемент в определении цели указателя.
members:
# Position = 0
Position: Элемент получает события указателя по своему положению (по умолчанию).
# Ignore = 1
Ignore: Элемент прозрачен для указателя: события получает элемент под ним.

@@ PrismEngine.UIElements.PointerDownEvent
# sealed class PointerDownEvent : PointerEventBase
summary: Событие нажатия кнопки мыши/касания над элементом.
members:
# public PointerDownEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.PointerEnterEvent
# sealed class PointerEnterEvent : PointerEventBase
summary: Событие входа указателя в границы элемента.
remarks: Не всплывает.
members:
# public PointerEnterEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.PointerEventBase
# abstract class PointerEventBase : EventBase
summary: Базовый класс событий указателя: координаты, кнопка, количество кликов и модификаторы.
remarks: Координаты — в пикселях панели; ось Y направлена вниз. `Vector3.z` всегда равен 0.
example: Перетаскивание элемента мышью
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class DragWindow : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        var window = new VisualElement();
        window.style.position = Position.Absolute;
        window.style.left = 50;
        window.style.top = 50;
        window.style.width = 200;
        window.style.height = 100;
        window.style.backgroundColor = Color.gray;
        root.Add(window);

        bool dragging = false;
        window.RegisterCallback<PointerDownEvent>(e => dragging = e.button == 0);
        window.RegisterCallback<PointerUpEvent>(e => dragging = false);
        window.RegisterCallback<PointerMoveEvent>(e =>
        {
            if (!dragging) return;
            window.style.left = window.layout.x + e.deltaPosition.x;
            window.style.top = window.layout.y + e.deltaPosition.y;
        });
    }
}
```
members:
# protected PointerEventBase()
.ctor: Защищённый конструктор; события создаёт движок.
# public Vector3 position { get; }
position: Позиция указателя в координатах панели.
# public Vector3 localPosition { get; }
localPosition: Позиция указателя в локальных координатах `currentTarget`.
# public Vector3 deltaPosition { get; }
deltaPosition: Смещение указателя с предыдущего события (для колеса — величина прокрутки).
# public int button { get; }
button: Номер кнопки мыши (0 — левая, 1 — правая, 2 — средняя).
# public int clickCount { get; }
clickCount: Количество последовательных кликов (2 — двойной клик).
# public EventModifiers modifiers { get; }
modifiers: Флаги модификаторов, зажатых в момент события.
# public bool shiftKey { get; }
shiftKey: true, если зажат Shift.
# public bool ctrlKey { get; }
ctrlKey: true, если зажат Ctrl.
# public bool altKey { get; }
altKey: true, если зажат Alt.

@@ PrismEngine.UIElements.PointerLeaveEvent
# sealed class PointerLeaveEvent : PointerEventBase
summary: Событие выхода указателя за границы элемента.
remarks: Не всплывает.
members:
# public PointerLeaveEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.PointerMoveEvent
# sealed class PointerMoveEvent : PointerEventBase
summary: Событие перемещения указателя над элементом.
members:
# public PointerMoveEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.PointerUpEvent
# sealed class PointerUpEvent : PointerEventBase
summary: Событие отпускания кнопки мыши/касания над элементом.
members:
# public PointerUpEvent()
.ctor: Создаёт пустое событие; события приходят от движка.

@@ PrismEngine.UIElements.Position
# enum Position
summary: Способ позиционирования элемента (USS `position`).
members:
# Relative = 0
Relative: USS `relative`: элемент участвует в раскладке родителя; `left`/`top` задают смещение от нормального положения.
# Absolute = 1
Absolute: USS `absolute`: элемент выводится из раскладки и позиционируется относительно родителя через `left`/`top`/`right`/`bottom`.

@@ PrismEngine.UIElements.ProgressBar
# class ProgressBar : VisualElement
summary: Индикатор прогресса: заполненная часть пропорциональна положению `value` в диапазоне `lowValue`..`highValue`.
remarks: По умолчанию диапазон 0..100, значение 0. Значение вне диапазона отображается как граничное. Изменение `value` не порождает `ChangeEvent`.
example: Полоса загрузки, обновляемая по таймеру
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class LoadingBar : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;
        var bar = new ProgressBar { lowValue = 0, highValue = 100, title = "Загрузка" };
        root.Add(bar);

        bar.schedule.Execute(() => bar.value += 5)
            .Every(100)
            .Until(() => bar.value >= 100);
    }
}
```
members:
# public ProgressBar()
.ctor: Создаёт индикатор с диапазоном 0..100 и значением 0.
# public float value { get; set; }
value: Текущее значение прогресса.
# public float lowValue { get; set; }
lowValue: Нижняя граница диапазона (значение, соответствующее пустой полосе).
# public float highValue { get; set; }
highValue: Верхняя граница диапазона (значение, соответствующее полной полосе).
# public string title { get; set; }
title: Текст, отображаемый поверх полосы.

@@ PrismEngine.UIElements.PropagationPhase
# enum PropagationPhase
summary: Фаза распространения события по дереву элементов.
members:
# None = 0
None: Событие не распространяется (обработчик вызван вне диспетчеризации).
# TrickleDown = 1
TrickleDown: Событие идёт вниз от корня к родителю цели; его получают обработчики, зарегистрированные с `TrickleDown.TrickleDown`.
# AtTarget = 2
AtTarget: Событие находится на целевом элементе.
# BubbleUp = 3
BubbleUp: Событие всплывает от цели вверх к корню; его получают обычные обработчики предков.

@@ PrismEngine.UIElements.RadioButtonGroup
# class RadioButtonGroup : BaseField<int>
summary: Группа переключателей (радиокнопок), из которых выбран не более одного; значение — индекс выбранного варианта.
remarks: Пока ничего не выбрано, `value` равен -1. Список вариантов можно только задать (`choices` доступно для записи).
members:
# public RadioButtonGroup()
# public RadioButtonGroup(string label, List<string>? choices = null)
.ctor: Создаёт группу: пустую или с подписью `label` и вариантами `choices`.
# public IEnumerable<string> choices { set; }
choices: Задаёт список подписей вариантов; пересоздаёт переключатели.

@@ PrismEngine.UIElements.ResolvedStyle
# sealed class ResolvedStyle
summary: Итоговые (вычисленные) значения стиля элемента после применения USS, inline-стилей и раскладки; только для чтения.
remarks: Значения валидны после первого расчёта раскладки; сразу после создания элемента или добавления в дерево могут быть нулевыми. Для получения размеров в локальных координатах используйте также `VisualElement.layout`.
members:
# public float width { get; }
width: Ширина элемента в пикселях по результатам раскладки.
# public float height { get; }
height: Высота элемента в пикселях по результатам раскладки.
# public float left { get; }
left: Положение левой границы относительно родителя, в пикселях.
# public float top { get; }
top: Положение верхней границы относительно родителя, в пикселях.
# public float opacity { get; }
opacity: Итоговая прозрачность элемента (0..1).
# public float fontSize { get; }
fontSize: Итоговый размер шрифта в пикселях.
# public float flexGrow { get; }
flexGrow: Итоговый коэффициент `flex-grow`.
# public float rotate { get; }
rotate: Итоговый угол поворота в градусах.
# public Color color { get; }
color: Итоговый цвет текста.
# public Color backgroundColor { get; }
backgroundColor: Итоговый цвет фона.
# public DisplayStyle display { get; }
display: Итоговый режим отображения.
# public Visibility visibility { get; }
visibility: Итоговая видимость элемента.

@@ PrismEngine.UIElements.ScrollView
# class ScrollView : VisualElement
summary: Контейнер с прокруткой содержимого, превышающего его размер.
remarks: Дочерние элементы, добавленные через `Add`, помещаются в прокручиваемое содержимое. Задайте контейнеру ограниченный размер (`style.height`, `flexGrow`), иначе он растянется по содержимому и прокручивать будет нечего.
members:
# public ScrollView()
# public ScrollView(ScrollViewMode mode)
.ctor: Создаёт область прокрутки: по умолчанию вертикальную или с заданным режимом.
# public ScrollViewMode mode { set; }
mode: Задаёт направления прокрутки.
# public Vector2 scrollOffset { get; set; }
scrollOffset: Текущее смещение прокрутки в пикселях (x — по горизонтали, y — по вертикали).

@@ PrismEngine.UIElements.ScrollViewMode
# enum ScrollViewMode
summary: Направления прокрутки `ScrollView`.
members:
# Vertical = 0
Vertical: Только вертикальная прокрутка.
# Horizontal = 1
Horizontal: Только горизонтальная прокрутка.
# VerticalAndHorizontal = 2
VerticalAndHorizontal: Прокрутка в обоих направлениях.

@@ PrismEngine.UIElements.SelectionType
# enum SelectionType
summary: Режим выбора строк в `ListView`.
members:
# None = 0
None: Выбор запрещён.
# Single = 1
Single: Можно выбрать не более одной строки.
# Multiple = 2
Multiple: Можно выбрать несколько строк.

@@ PrismEngine.UIElements.Slider
# class Slider : BaseField<float>
summary: Ползунок для выбора значения `float` в диапазоне `lowValue`..`highValue`.
remarks: По умолчанию диапазон 0..10. Значение, присваиваемое `value`, ограничивается диапазоном. Изменение порождает `ChangeEvent<float>`.
members:
# public Slider()
# public Slider(string label, float start = 0f, float end = 10f)
# public Slider(float start, float end)
.ctor: Создаёт ползунок: с диапазоном по умолчанию, с подписью и границами `start`..`end` или только с границами.
# public float lowValue { get; set; }
lowValue: Нижняя граница диапазона.
# public float highValue { get; set; }
highValue: Верхняя граница диапазона.
# public bool showInputField { set; }
showInputField: Показывает (true) или скрывает числовое поле ввода рядом с ползунком.

@@ PrismEngine.UIElements.SliderInt
# class SliderInt : BaseField<int>
summary: Ползунок для выбора целого значения в диапазоне `lowValue`..`highValue`.
remarks: По умолчанию диапазон 0..10. Значение округляется до целого и ограничивается диапазоном.
members:
# public SliderInt()
# public SliderInt(string label, int start = 0, int end = 10)
.ctor: Создаёт ползунок: с диапазоном по умолчанию либо с подписью и границами `start`..`end`.
# public int lowValue { get; set; }
lowValue: Нижняя граница диапазона.
# public int highValue { get; set; }
highValue: Верхняя граница диапазона.
# public bool showInputField { set; }
showInputField: Показывает (true) или скрывает числовое поле ввода рядом с ползунком.

@@ PrismEngine.UIElements.Style
# sealed class Style
summary: Inline-стиль элемента (`VisualElement.style`): свойства задаются как USS-значения, которые имеют приоритет над таблицами стилей.
remarks: Только запись: геттеров нет, текущие итоговые значения читайте через `VisualElement.resolvedStyle`. Значения типов `StyleLength`/`StyleFloat`/`StyleColor`/`StyleEnum<T>` переводятся в USS-строки; число означает пиксели (`style.width = 200` — `200px`), `Length.Percent` — проценты, `Color` — `rgba(...)`. Ключевое слово `StyleKeyword.Undefined`, `Null` или `Initial` удаляет inline-значение, после чего снова действует USS. Для свойств без типизированной обёртки используйте `Set("css-property", "value")`. Имена enum-значений соответствуют USS в kebab-case (`FlexStart` — `flex-start`).
example: Задание стилей из кода
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class StyledBox : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        var card = new VisualElement();
        card.style.width = Length.Percent(50);
        card.style.height = 80;
        card.style.flexDirection = FlexDirection.Row;
        card.style.justifyContent = Justify.SpaceBetween;
        card.style.alignItems = Align.Center;
        card.style.paddingLeft = 8;
        card.style.paddingRight = 8;
        card.style.backgroundColor = new Color(0.2f, 0.2f, 0.25f, 1f);
        card.style.borderTopLeftRadius = 6;
        card.style.borderBottomLeftRadius = 6;
        card.style.marginTop = StyleKeyword.Auto;
        card.style.Set("transition", "background-color 0.2s");
        root.Add(card);

        // Вернуть управление этим свойством таблице стилей
        card.style.backgroundColor = StyleKeyword.Null;
    }
}
```
members:
# public StyleLength width { set; }
width: Ширина (USS `width`).
# public StyleLength height { set; }
height: Высота (USS `height`).
# public StyleLength minWidth { set; }
minWidth: Минимальная ширина (USS `min-width`).
# public StyleLength minHeight { set; }
minHeight: Минимальная высота (USS `min-height`).
# public StyleLength maxWidth { set; }
maxWidth: Максимальная ширина (USS `max-width`).
# public StyleLength maxHeight { set; }
maxHeight: Максимальная высота (USS `max-height`).
# public StyleLength left { set; }
left: Смещение от левого края родителя (USS `left`).
# public StyleLength top { set; }
top: Смещение от верхнего края родителя (USS `top`).
# public StyleLength right { set; }
right: Смещение от правого края родителя (USS `right`).
# public StyleLength bottom { set; }
bottom: Смещение от нижнего края родителя (USS `bottom`).
# public StyleLength marginLeft { set; }
marginLeft: Внешний отступ слева (USS `margin-left`).
# public StyleLength marginTop { set; }
marginTop: Внешний отступ сверху (USS `margin-top`).
# public StyleLength marginRight { set; }
marginRight: Внешний отступ справа (USS `margin-right`).
# public StyleLength marginBottom { set; }
marginBottom: Внешний отступ снизу (USS `margin-bottom`).
# public StyleLength paddingLeft { set; }
paddingLeft: Внутренний отступ слева (USS `padding-left`).
# public StyleLength paddingTop { set; }
paddingTop: Внутренний отступ сверху (USS `padding-top`).
# public StyleLength paddingRight { set; }
paddingRight: Внутренний отступ справа (USS `padding-right`).
# public StyleLength paddingBottom { set; }
paddingBottom: Внутренний отступ снизу (USS `padding-bottom`).
# public StyleFloat borderLeftWidth { set; }
borderLeftWidth: Толщина левой границы в пикселях (USS `border-left-width`).
# public StyleFloat borderTopWidth { set; }
borderTopWidth: Толщина верхней границы в пикселях (USS `border-top-width`).
# public StyleFloat borderRightWidth { set; }
borderRightWidth: Толщина правой границы в пикселях (USS `border-right-width`).
# public StyleFloat borderBottomWidth { set; }
borderBottomWidth: Толщина нижней границы в пикселях (USS `border-bottom-width`).
# public StyleColor borderLeftColor { set; }
borderLeftColor: Цвет левой границы (USS `border-left-color`).
# public StyleColor borderTopColor { set; }
borderTopColor: Цвет верхней границы (USS `border-top-color`).
# public StyleColor borderRightColor { set; }
borderRightColor: Цвет правой границы (USS `border-right-color`).
# public StyleColor borderBottomColor { set; }
borderBottomColor: Цвет нижней границы (USS `border-bottom-color`).
# public StyleLength borderTopLeftRadius { set; }
borderTopLeftRadius: Радиус скругления верхнего левого угла (USS `border-top-left-radius`).
# public StyleLength borderTopRightRadius { set; }
borderTopRightRadius: Радиус скругления верхнего правого угла (USS `border-top-right-radius`).
# public StyleLength borderBottomLeftRadius { set; }
borderBottomLeftRadius: Радиус скругления нижнего левого угла (USS `border-bottom-left-radius`).
# public StyleLength borderBottomRightRadius { set; }
borderBottomRightRadius: Радиус скругления нижнего правого угла (USS `border-bottom-right-radius`).
# public StyleColor backgroundColor { set; }
backgroundColor: Цвет фона (USS `background-color`).
# public StyleBackground backgroundImage { set; }
backgroundImage: Фоновое изображение — путь к текстуре в проекте (USS `background-image`); `StyleKeyword` даёт `none`.
# public StyleColor unityBackgroundImageTintColor { set; }
unityBackgroundImageTintColor: Цвет-оттенок фонового изображения (USS `-unity-background-image-tint-color`).
# public StyleColor color { set; }
color: Цвет текста (USS `color`); наследуется потомками.
# public StyleLength fontSize { set; }
fontSize: Размер шрифта (USS `font-size`); наследуется потомками.
# public StyleEnum<FontStyle> unityFontStyleAndWeight { set; }
unityFontStyleAndWeight: Начертание шрифта (USS `-unity-font-style`).
# public StyleEnum<TextAnchor> unityTextAlign { set; }
unityTextAlign: Выравнивание текста (USS `-unity-text-align`: `upper-left`, `upper-center`, `upper-right`, `middle-left`, `middle-center`, `middle-right`, `lower-left`, `lower-center`, `lower-right`).
# public StyleEnum<WhiteSpace> whiteSpace { set; }
whiteSpace: Перенос текста по словам (USS `white-space`).
# public StyleEnum<TextOverflow> textOverflow { set; }
textOverflow: Поведение при переполнении текста (USS `text-overflow`).
# public StyleFloat opacity { set; }
opacity: Прозрачность элемента, 0..1 (USS `opacity`).
# public StyleEnum<DisplayStyle> display { set; }
display: Режим отображения (USS `display`).
# public StyleEnum<Visibility> visibility { set; }
visibility: Видимость элемента (USS `visibility`); скрытый элемент занимает место в раскладке.
# public StyleEnum<Position> position { set; }
position: Способ позиционирования (USS `position`).
# public StyleEnum<FlexDirection> flexDirection { set; }
flexDirection: Направление главной оси (USS `flex-direction`).
# public StyleEnum<Wrap> flexWrap { set; }
flexWrap: Перенос дочерних элементов на новые строки (USS `flex-wrap`).
# public StyleFloat flexGrow { set; }
flexGrow: Коэффициент растяжения вдоль главной оси (USS `flex-grow`).
# public StyleFloat flexShrink { set; }
flexShrink: Коэффициент сжатия вдоль главной оси (USS `flex-shrink`).
# public StyleLength flexBasis { set; }
flexBasis: Базовый размер вдоль главной оси (USS `flex-basis`).
# public StyleEnum<Align> alignItems { set; }
alignItems: Выравнивание дочерних элементов по поперечной оси (USS `align-items`).
# public StyleEnum<Align> alignSelf { set; }
alignSelf: Выравнивание самого элемента по поперечной оси родителя (USS `align-self`).
# public StyleEnum<Align> alignContent { set; }
alignContent: Распределение строк по поперечной оси при переносе (USS `align-content`).
# public StyleEnum<Justify> justifyContent { set; }
justifyContent: Выравнивание дочерних элементов по главной оси (USS `justify-content`).
# public StyleEnum<Overflow> overflow { set; }
overflow: Поведение содержимого за границами элемента (USS `overflow`).
# public float rotate { set; }
rotate: Поворот элемента в градусах (USS `rotate`).
# public Vector2 scale { set; }
scale: Масштаб элемента по осям X и Y (USS `scale`).
# public Vector2 translate { set; }
translate: Смещение элемента в пикселях по осям X и Y (USS `translate`).
# public void Set(string ussProperty, string value)
Set: Устанавливает inline-значение произвольного USS-свойства строкой (например `"transition"`); пустая строка удаляет inline-значение.

@@ PrismEngine.UIElements.StyleBackground
# struct StyleBackground
summary: Значение USS-свойства `background-image`: путь к текстуре проекта либо ключевое слово.
members:
# public static implicit operator StyleBackground(string projectPath)
# public static implicit operator StyleBackground(StyleKeyword k)
operator Implicit: Неявное преобразование из пути к текстуре (пустая строка означает `none`) или из `StyleKeyword` (любое ключевое слово даёт `none`).

@@ PrismEngine.UIElements.StyleColor
# struct StyleColor
summary: Значение USS-свойства цвета: `Color` либо ключевое слово.
members:
# public static implicit operator StyleColor(Color c)
# public static implicit operator StyleColor(StyleKeyword k)
operator Implicit: Неявное преобразование из `Color` (записывается как `rgba(...)`) или из `StyleKeyword` (ключевое слово удаляет inline-значение).

@@ PrismEngine.UIElements.StyleEnum<T>
# struct StyleEnum<T>
summary: Значение USS-свойства, имеющего перечислимый тип: значение enum `T` либо ключевое слово.
remarks: Имя значения enum переводится в USS как kebab-case (`SpaceBetween` — `space-between`), для `NoWrap` — `nowrap`.
members:
# public StyleEnum(T v)
.ctor: Создаёт значение из элемента перечисления `v`.
# public static implicit operator StyleEnum<T>(T v)
# public static implicit operator StyleEnum<T>(StyleKeyword k)
operator Implicit: Неявное преобразование из значения enum `T` или из `StyleKeyword` (ключевое слово удаляет inline-значение).

@@ PrismEngine.UIElements.StyleFloat
# struct StyleFloat
summary: Значение числового USS-свойства (`opacity`, `flex-grow`, толщина границы и т. п.): `float` либо ключевое слово.
members:
# public static implicit operator StyleFloat(float v)
# public static implicit operator StyleFloat(StyleKeyword k)
operator Implicit: Неявное преобразование из `float` или из `StyleKeyword` (ключевое слово удаляет inline-значение).

@@ PrismEngine.UIElements.StyleKeyword
# enum StyleKeyword
summary: Ключевое слово вместо значения стилевого свойства: позволяет задать `auto`/`none` или сбросить inline-значение.
remarks: Сброс означает удаление inline-объявления, после чего свойство снова определяется таблицами стилей USS. Для `StyleBackground` любое слово даёт `none`.
members:
# Undefined = 0
Undefined: Значение не задано: inline-значение удаляется.
# Null = 1
Null: То же, что `Undefined`: inline-значение удаляется.
# Auto = 2
Auto: USS `auto`; для `StyleLength` записывается как `auto`, для остальных типов удаляет inline-значение.
# None = 3
None: USS `none`; для `StyleLength` записывается как `none` (например `max-width`), для `StyleBackground` — `none`, для остальных типов удаляет inline-значение.
# Initial = 4
Initial: Начальное значение: в текущей реализации удаляет inline-значение (как `Undefined`), а не записывает USS `initial`.

@@ PrismEngine.UIElements.StyleLength
# struct StyleLength
summary: Значение USS-свойства длины (`width`, `margin-*`, `padding-*`, `font-size` и т. п.): число, `Length` либо ключевое слово.
remarks: `float` записывается в пикселях (`px`), `Length` — в своих единицах, `StyleKeyword.Auto` и `None` — как `auto` и `none`; прочие ключевые слова удаляют inline-значение.
members:
# public static implicit operator StyleLength(float v)
# public static implicit operator StyleLength(Length l)
# public static implicit operator StyleLength(StyleKeyword k)
operator Implicit: Неявное преобразование из `float` (пиксели), из `Length` (пиксели или проценты) или из `StyleKeyword`.

@@ PrismEngine.UIElements.StyleSheet
# sealed class StyleSheet
summary: Ссылка на таблицу стилей `.uss` проекта; подключается к элементу через `VisualElement.styleSheets`.
members:
# public string path { get; }
path: Путь к `.uss` в проекте.
# public static StyleSheet? Load(string pathOrGuid)
Load: Возвращает ссылку на таблицу стилей по пути в проекте (строка со слэшем) или GUID; null возвращается только если GUID не удалось разрешить в путь. Существование файла по пути не проверяется.

@@ PrismEngine.UIElements.StyleSheetList
# sealed class StyleSheetList
summary: Список таблиц стилей элемента (`VisualElement.styleSheets`); стили применяются к элементу и его потомкам.
example: Подключение таблицы стилей из кода
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class ThemeLoader : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        StyleSheet sheet = StyleSheet.Load("Assets/UI/Theme.uss");
        if (sheet != null) root.styleSheets.Add(sheet);
    }
}
```
members:
# public void Add(StyleSheet s)
Add: Подключает таблицу стилей к элементу.
# public void Remove(StyleSheet s)
Remove: Отключает таблицу стилей от элемента.

@@ PrismEngine.UIElements.Tab
# class Tab : VisualElement
summary: Вкладка внутри `TabView`: заголовок и содержимое.
members:
# public Tab()
# public Tab(string label)
.ctor: Создаёт вкладку; перегрузка с `label` задаёт заголовок.
# public string label { set; }
label: Задаёт заголовок вкладки.

@@ PrismEngine.UIElements.TabView
# class TabView : VisualElement
summary: Контейнер вкладок: показывает заголовки `Tab` и содержимое выбранной вкладки.
remarks: Собственных членов в скриптовом API нет; вкладки добавляются через `Add(new Tab(...))` или разметкой UXML.
members:
# public TabView()
.ctor: Создаёт пустой `TabView`.

@@ PrismEngine.UIElements.TemplateContainer
# class TemplateContainer : VisualElement
summary: Контейнер, в который разворачивается экземпляр `VisualTreeAsset`; корень клонированного UXML-дерева.
members:
# public TemplateContainer()
.ctor: Создаёт пустой контейнер.

@@ PrismEngine.UIElements.TextElement
# class TextElement : VisualElement
summary: Базовый элемент с текстом; от него наследуются `Label` и `Button`.
members:
# public TextElement()
.ctor: Создаёт элемент с пустым текстом.
# public string text { get; set; }
text: Отображаемый текст.

@@ PrismEngine.UIElements.TextField
# class TextField : BaseField<string>
summary: Поле ввода текста с поддержкой многострочного режима, пароля и ограничения длины.
remarks: `ChangeEvent<string>` возникает при каждом изменении текста; при `isDelayed = true` — только по Enter или при потере фокуса. Свойство `text` — синоним `value`.
example: Поле имени игрока
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class NameEntry : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        var name = new TextField("Имя") { maxLength = 16, isDelayed = true };
        name.value = "Игрок";
        name.RegisterValueChangedCallback(e => Debug.Log($"{e.previousValue} -> {e.newValue}"));
        root.Add(name);

        var password = new TextField("Пароль") { isPasswordField = true };
        root.Add(password);
    }
}
```
members:
# public TextField()
# public TextField(string label)
.ctor: Создаёт текстовое поле; перегрузка со `label` задаёт подпись.
# public bool multiline { get; set; }
multiline: true — многострочный ввод.
# public bool isPasswordField { get; set; }
isPasswordField: true — вводимые символы скрываются.
# public int maxLength { set; }
maxLength: Максимальное число вводимых символов (отрицательное значение — без ограничения).
# public bool isReadOnly { set; }
isReadOnly: true — текст нельзя редактировать.
# public bool isDelayed { set; }
isDelayed: true — изменение значения сообщается только по Enter или при потере фокуса.
# public string text { get; set; }
text: Текст поля; то же, что `value`.

@@ PrismEngine.UIElements.TextOverflow
# enum TextOverflow
summary: Поведение текста, не помещающегося в элемент (USS `text-overflow`).
members:
# Clip = 0
Clip: USS `clip`: текст обрезается.
# Ellipsis = 1
Ellipsis: USS `ellipsis`: конец текста заменяется многоточием.

@@ PrismEngine.UIElements.Toggle
# class Toggle : BaseField<bool>
summary: Флажок (чекбокс) с логическим значением.
members:
# public Toggle()
# public Toggle(string label)
.ctor: Создаёт флажок; перегрузка со `label` задаёт подпись.
# public string text { set; }
text: Задаёт текст рядом с флажком (в отличие от `label`, расположенного слева).

@@ PrismEngine.UIElements.TrickleDown
# enum TrickleDown
summary: Выбор фазы, на которой выполняется обработчик, зарегистрированный через `RegisterCallback`.
members:
# NoTrickleDown = 0
NoTrickleDown: Обработчик вызывается на цели (`AtTarget`) и при всплытии (`BubbleUp`).
# TrickleDown = 1
TrickleDown: Обработчик вызывается на пути вниз от корня (`TrickleDown`) и на цели; позволяет перехватить событие раньше потомков.

@@ PrismEngine.UIElements.UIDocument
# sealed class UIDocument : Behaviour
summary: Компонент, показывающий UXML-документ (`VisualTreeAsset`) поверх сцены как экранный интерфейс.
remarks: Корень дерева — `rootVisualElement`; к нему обращаются из `Start` скрипта на том же объекте. Документы рисуются по возрастанию `sortingOrder` (больший — поверх). Дополнительные таблицы стилей назначаются в Inspector или подключаются через `rootVisualElement.styleSheets`. Если корень ещё не построен, он создаётся при первом обращении; при отсутствии панели возвращается null.
example: Меню на основе UIDocument
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class MenuController : MonoBehaviour
{
    void Start()
    {
        var doc = GetComponent<UIDocument>();
        VisualElement root = doc.rootVisualElement;

        root.Q<Button>("play").clicked += () => Debug.Log("Старт");
        root.Q<Label>("title").text = "Главное меню";
        doc.sortingOrder = 10;
    }
}
```
members:
# public UIDocument()
.ctor: Создаёт компонент; на практике добавляется через Inspector или `AddComponent<UIDocument>()`.
# public VisualElement? rootVisualElement { get; }
rootVisualElement: Корневой элемент интерфейса документа, в который развёрнут UXML; null, если панель недоступна.
# public VisualTreeAsset? visualTreeAsset { get; set; }
visualTreeAsset: UXML-ассет, показываемый документом (Source Asset); null, если не назначен.
# public float sortingOrder { get; set; }
sortingOrder: Порядок отрисовки документа: чем больше значение, тем выше документ среди других UIDocument. Хранится как целое число.

@@ PrismEngine.UIElements.UQueryBuilder<T>
# struct UQueryBuilder<T>
summary: Построитель запроса к дереву элементов: фильтры по имени и USS-классу и методы получения результата.
remarks: Запрос не кэшируется и выполняется заново при каждом вызове `ToList`/`First`/`Last`/`AtIndex`/`ForEach`. Поиск идёт по всем потомкам в порядке обхода в глубину; сам корень в результат не входит. Вызовы `Name` и `Class` не накапливаются, а заменяют соответствующий фильтр. В результат попадают только элементы типа `T` (или производных).
example: Выборка нескольких элементов
```csharp
using System.Collections.Generic;
using PrismEngine;
using PrismEngine.UIElements;

public class QueryDemo : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        // Все кнопки с классом "danger"
        List<Button> danger = root.Query<Button>(className: "danger").ToList();

        // Подсветить все метки внутри первого элемента с именем "sidebar"
        var sidebar = root.Q("sidebar");
        sidebar?.Query<Label>().ForEach(l => l.style.color = Color.yellow);

        Debug.Log(danger.Count);
    }
}
```
members:
# public List<T> ToList()
ToList: Возвращает все найденные элементы в порядке обхода.
# public T? First()
First: Возвращает первый найденный элемент или null.
# public T? Last()
Last: Возвращает последний найденный элемент или null.
# public T? AtIndex(int i)
AtIndex: Возвращает найденный элемент с индексом `i` или null, если индекс вне диапазона.
# public void ForEach(Action<T> a)
ForEach: Вызывает `a` для каждого найденного элемента.
# public UQueryBuilder<T> Name(string n)
Name: Возвращает построитель с фильтром по точному имени элемента (`name`).
# public UQueryBuilder<T> Class(string c)
Class: Возвращает построитель с фильтром по USS-классу: элемент должен содержать класс `c`.

@@ PrismEngine.UIElements.UQueryExtensions
# static class UQueryExtensions
summary: Методы расширения `VisualElement` для поиска потомков по имени, USS-классу и типу (`Q`, `Query`).
remarks: Поиск идёт по всему поддереву в глубину, сам элемент не учитывается. Параметры `name` и `className` комбинируются по «И»; если оба `null`, подходит любой потомок указанного типа. `Q` возвращает первого найденного или null. `Q<T>` находит элементы типа `T` и производных от него. Неизвестные движку типы элементов приходят как обычный `VisualElement`.
example: Поиск элементов по имени, типу и классу
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class HudBinder : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        var health = root.Q<ProgressBar>("health");           // по имени и типу
        var title = root.Q<Label>(className: "title");        // по классу
        var any = root.Q("settings");                          // по имени, любой тип

        if (health != null) health.value = 75;
        if (title != null) title.text = "HUD";
        if (any != null) any.style.display = DisplayStyle.None;

        foreach (var btn in root.Query<Button>().ToList())
            btn.tooltip = btn.text;
    }
}
```
members:
# public static T? Q<T>(this VisualElement e, string? name = null, string? className = null) where T : VisualElement
# public static VisualElement? Q(this VisualElement e, string? name = null, string? className = null)
Q: Возвращает первого потомка заданного типа `T` (или любого типа в необобщённой версии) с указанными именем и классом либо null, если такого нет.
# public static UQueryBuilder<T> Query<T>(this VisualElement e, string? name = null, string? className = null) where T : VisualElement
# public static UQueryBuilder<VisualElement> Query(this VisualElement e, string? name = null, string? className = null)
Query: Создаёт построитель запроса по всем потомкам заданного типа с начальными фильтрами по имени и классу; результат получают через `ToList`, `First`, `ForEach` и др.

@@ PrismEngine.UIElements.Vector2Field
# class Vector2Field : BaseField<Vector2>
summary: Поле ввода двумерного вектора `Vector2`.
members:
# public Vector2Field()
# public Vector2Field(string label)
.ctor: Создаёт поле; перегрузка со `label` задаёт подпись.

@@ PrismEngine.UIElements.Vector3Field
# class Vector3Field : BaseField<Vector3>
summary: Поле ввода трёхмерного вектора `Vector3`.
members:
# public Vector3Field()
# public Vector3Field(string label)
.ctor: Создаёт поле; перегрузка со `label` задаёт подпись.

@@ PrismEngine.UIElements.Visibility
# enum Visibility
summary: Видимость элемента (USS `visibility`); в отличие от `display`, скрытый элемент сохраняет место в раскладке.
members:
# Visible = 0
Visible: USS `visible`: элемент отображается.
# Hidden = 1
Hidden: USS `hidden`: элемент не отображается, но занимает место.

@@ PrismEngine.UIElements.VisualElement
# class VisualElement
summary: Базовый элемент дерева UI Toolkit: узел иерархии со стилями, USS-классами, раскладкой, событиями и планировщиком.
remarks: Объекты-обёртки лишь ссылаются на нативные элементы движка, поэтому один и тот же элемент всегда представлен одним и тем же объектом, а созданные в UXML элементы приходят как объект подходящего класса (`Button`, `Label` и т. д.). Иерархия учитывает контейнер содержимого (у `ScrollView`, `Foldout`, `ListView`). Элемент, созданный через `new` и не добавленный в дерево, не отображается. События: регистрируйте обработчики через `RegisterCallback<TEvent>`; см. `EventBase` про фазы распространения. Поиск потомков — `Q<T>`/`Query<T>`.
example: Построение дерева, классы и события
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class Panel : MonoBehaviour
{
    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;

        var row = new VisualElement { name = "row" };
        row.style.flexDirection = FlexDirection.Row;
        row.AddToClassList("toolbar");
        root.Add(row);

        for (int i = 0; i < 3; i++)
        {
            int id = i;
            var b = new Button(() => Debug.Log("Кнопка " + id)) { text = "№" + id };
            b.tooltip = "Подсказка " + id;
            row.Add(b);
        }

        row.RegisterCallback<PointerEnterEvent>(e => row.AddToClassList("hover"));
        row.RegisterCallback<PointerLeaveEvent>(e => row.RemoveFromClassList("hover"));

        row.SetEnabled(true);
        Debug.Log($"Дочерних элементов: {row.childCount}");
    }
}
```
members:
# public VisualElement()
.ctor: Создаёт пустой элемент, не присоединённый ни к какому дереву.
# public string name { get; set; }
name: Имя элемента (аналог `name` в UXML), используется в запросах `Q` и селекторах USS `#name`.
# public string tooltip { get; set; }
tooltip: Текст всплывающей подсказки при наведении.
# public string viewDataKey { get; set; }
viewDataKey: Ключ для сохранения состояния вида элемента (поддержка внешних механизмов сохранения).
# public object? userData { get; set; }
userData: Произвольный объект пользователя, привязанный к элементу; движком не используется.
# public bool enabledSelf { get; }
enabledSelf: true, если сам элемент включён (`SetEnabled`), без учёта родителей.
# public bool enabledInHierarchy { get; }
enabledInHierarchy: true, если элемент и все его предки включены.
# public bool visible { get; set; }
visible: true, если элемент видим (`visibility` не `hidden`); присваивание задаёт inline-стиль `visibility`, место в раскладке сохраняется.
# public bool focusable { get; set; }
focusable: true, если элемент может получать фокус.
# public int tabIndex { get; set; }
tabIndex: Порядок перехода фокуса по Tab.
# public PickingMode pickingMode { get; set; }
pickingMode: Участвует ли элемент в определении цели указателя (`Position`) или игнорируется (`Ignore`).
# public string bindingPath { get; set; }
bindingPath: Путь свойства для привязки данных (binding-path в UXML), используется механизмом привязки поля к значению.
# public Style style { get; }
style: Inline-стиль элемента; только для записи значений (читайте через `resolvedStyle`).
# public ResolvedStyle resolvedStyle { get; }
resolvedStyle: Вычисленные значения стиля элемента (только чтение).
# public Rect layout { get; }
layout: Прямоугольник элемента в системе координат родителя по результатам раскладки (пиксели панели).
# public Rect worldBound { get; }
worldBound: Прямоугольник элемента в координатах панели (мировой для UI).
# public Rect contentRect { get; }
contentRect: Прямоугольник содержимого элемента за вычетом границ и отступов.
# public VisualElementScheduler schedule { get; }
schedule: Планировщик отложенных и периодических действий для элемента.
# public StyleSheetList styleSheets { get; }
styleSheets: Таблицы стилей USS, подключённые к элементу.
# public VisualElement? parent { get; }
parent: Родительский элемент (логический, через контейнер содержимого) или null, если элемент не присоединён.
# public int childCount { get; }
childCount: Количество дочерних элементов.
# public VisualElement this[int index] { get; }
this[]: Возвращает дочерний элемент по индексу; при неверном индексе выбрасывает исключение.
# public void SetEnabled(bool on)
SetEnabled: Включает или отключает элемент; отключённый элемент и его потомки не получают события ввода и получают псевдокласс `:disabled`.
# public IEnumerable<VisualElement> Children()
Children: Возвращает дочерние элементы (копию списка).
# public void Add(VisualElement child)
Add: Добавляет элемент в конец списка дочерних; если он уже где-то в дереве, переносится. Добавление себя или предка игнорируется.
# public void Insert(int index, VisualElement child)
Insert: Вставляет элемент в список дочерних на позицию `index`.
# public void Remove(VisualElement child)
Remove: Удаляет дочерний элемент из иерархии (ничего не делает, если `child` не является потомком).
# public void RemoveAt(int index)
RemoveAt: Удаляет дочерний элемент по индексу.
# public void RemoveFromHierarchy()
RemoveFromHierarchy: Отсоединяет элемент от родителя; сам элемент остаётся жить и может быть добавлен снова.
# public void Clear()
Clear: Удаляет всех дочерних элементов.
# public int IndexOf(VisualElement e)
IndexOf: Возвращает индекс дочернего элемента или -1, если `e` не является прямым потомком.
# public bool Contains(VisualElement e)
Contains: true, если `e` лежит в поддереве элемента (на любой глубине); сам элемент не считается.
# public void AddToClassList(string c)
AddToClassList: Добавляет USS-класс.
# public void RemoveFromClassList(string c)
RemoveFromClassList: Удаляет USS-класс.
# public void ToggleInClassList(string c)
ToggleInClassList: Переключает наличие USS-класса.
# public void EnableInClassList(string c, bool enable)
EnableInClassList: Добавляет класс при `enable == true`, иначе удаляет.
# public bool ClassListContains(string c)
ClassListContains: true, если элемент имеет USS-класс `c`.
# public IEnumerable<string> GetClasses()
GetClasses: Возвращает список USS-классов элемента.
# public void ClearClassList()
ClearClassList: Удаляет все USS-классы элемента.
# public void Focus()
Focus: Передаёт элементу фокус ввода.
# public void Blur()
Blur: Снимает фокус с элемента, если он им владеет.
# public void MarkDirtyRepaint()
MarkDirtyRepaint: Заглушка: ничего не делает (перерисовка выполняется движком автоматически).
# public void RegisterCallback<TEvent>(EventCallback<TEvent> callback, TrickleDown useTrickleDown = TrickleDown.NoTrickleDown) where TEvent : EventBase, new()
RegisterCallback: Регистрирует обработчик события типа `TEvent`; `useTrickleDown` выбирает фазу (на пути вниз или при всплытии). Повторная регистрация того же делегата с той же фазой игнорируется.
# public void UnregisterCallback<TEvent>(EventCallback<TEvent> callback, TrickleDown useTrickleDown = TrickleDown.NoTrickleDown) where TEvent : EventBase, new()
UnregisterCallback: Снимает обработчик, зарегистрированный с теми же делегатом и фазой.
# public override string ToString()
ToString: Возвращает строку вида «ТипЭлемента имя».

@@ PrismEngine.UIElements.VisualElementScheduler
# sealed class VisualElementScheduler
summary: Планировщик действий элемента (`VisualElement.schedule`).
members:
# public IVisualElementScheduledItem Execute(Action action)
Execute: Планирует однократное выполнение `action` на ближайшем кадре и возвращает задачу, у которой можно настроить задержку (`StartingIn`), повтор (`Every`) и условие остановки (`Until`).

@@ PrismEngine.UIElements.VisualTreeAsset
# sealed class VisualTreeAsset
summary: UXML-ассет — описание дерева элементов; из него создаются экземпляры интерфейса.
example: Создание интерфейса из UXML-шаблона
```csharp
using PrismEngine;
using PrismEngine.UIElements;

public class RowSpawner : MonoBehaviour
{
    public VisualTreeAsset rowTemplate;   // назначается в Inspector

    void Start()
    {
        var root = GetComponent<UIDocument>().rootVisualElement;
        VisualTreeAsset template = rowTemplate ?? VisualTreeAsset.Load("Assets/UI/Row.uxml");
        if (template == null) return;

        for (int i = 0; i < 3; i++)
        {
            TemplateContainer row = template.Instantiate();
            var label = row.Q<Label>("title");
            if (label != null) label.text = "Строка " + i;
            root.Add(row);
        }
    }
}
```
members:
# public string path { get; }
path: Путь к `.uxml` в проекте.
# public static VisualTreeAsset? Load(string pathOrGuid)
Load: Возвращает ссылку на UXML-ассет по пути в проекте (строка со слэшем) или GUID; null возвращается только если GUID не удалось разрешить в путь. Существование файла по пути здесь не проверяется — ошибка проявится при `CloneTree`.
# public TemplateContainer CloneTree()
# public void CloneTree(VisualElement target)
CloneTree: Создаёт копию дерева элементов: без аргументов возвращает новый `TemplateContainer` (при неудаче загрузки — null), с `target` — добавляет содержимое в существующий элемент.
# public TemplateContainer Instantiate()
Instantiate: Создаёт и возвращает экземпляр дерева в `TemplateContainer` (то же, что `CloneTree()`); при неудаче загрузки возвращает null.

@@ PrismEngine.UIElements.WheelEvent
# sealed class WheelEvent : PointerEventBase
summary: Событие прокрутки колеса мыши над элементом.
members:
# public WheelEvent()
.ctor: Создаёт пустое событие; события приходят от движка.
# public Vector3 delta { get; }
delta: Величина прокрутки колеса (то же, что `deltaPosition`).

@@ PrismEngine.UIElements.WhiteSpace
# enum WhiteSpace
summary: Перенос текста по словам (USS `white-space`).
members:
# Normal = 0
Normal: USS `normal`: текст переносится по границе элемента.
# NoWrap = 1
NoWrap: USS `nowrap`: текст остаётся в одной строке.

@@ PrismEngine.UIElements.Wrap
# enum Wrap
summary: Перенос дочерних элементов на новые строки flex-контейнера (USS `flex-wrap`).
members:
# NoWrap = 0
NoWrap: USS `nowrap`: все элементы в одной линии.
# Wrap = 1
Wrap: USS `wrap`: элементы переносятся на новые линии.
# WrapReverse = 2
WrapReverse: USS `wrap-reverse`: перенос с обратным порядком линий.
