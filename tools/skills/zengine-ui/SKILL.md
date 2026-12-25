---
name: zengine-ui
description: "Создавай и отлаживай меню, HUD, формы и окна редактора в ZEngine. Применяй для UI Toolkit, UIDocument, UXML/USS, Canvas-UI, раскладки и обработки кликов."
---

# Интерфейсы ZEngine

**Взаимодействуй с ZEngine только через CLI `zengine` и публичный C# API движка.** Не управляй GUI, не вызывай RPC и внутренние функции напрямую, не читай и не изменяй файлы сцен, префабов, моделей `.zmodel`, метаданных и настроек в обход этих интерфейсов. Если оба интерфейса не поддерживают нужную операцию, сообщи об ограничении.

Сохраняй систему интерфейса существующего экрана. Определи её через `zengine -p <проект> scene tree --json`. В UI Toolkit на сцене виден объект с `UIDocument`, а вложенные кнопки находятся в дереве `VisualElement`. В Canvas-UI элементы сами являются объектами сцены.

## Сделай меню доступным с первого кадра

Стандартный старт ZEngine — `CursorLockMode.Locked` и `Cursor.visible == false`. Для меню с мышью вызови этот метод при входе, в том числе из `Awake`, если игра начинается с меню.

```csharp
static void ShowMenuPointer()
{
    Cursor.lockState = CursorLockMode.None;
    Cursor.visible = true;
}
```

При закрытии последнего окна восстанови режим активного игрового экрана. Например, для обзора мышью нужны `Locked` и `false`. Не меняй захват при показе обычного индикатора здоровья. В модальном окне отключай стрельбу и вращение камеры, включая кадр закрытия. UI получает события до игрового `Update`, и тот же клик может попасть в оба обработчика.

При `Time.timeScale = 0f` ввод и `Update` продолжают работать. Для анимации меню используй `Time.unscaledDeltaTime`. При выходе восстанови прежний масштаб времени. Команда CLI `player pause` останавливает сам цикл игры до шага или возобновления.

## UI Toolkit

Подходит для разметки, прокрутки, виртуализированных списков и текстового ввода. Пример файла `Assets/Menu.uxml` для уже существующего объекта Menu с `UIDocument`.

```xml
<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <ui:VisualElement class="menu">
        <ui:Button name="play" text="Начать" />
    </ui:VisualElement>
</ui:UXML>
```

Создай `Assets/Menu.uss` для центрирования и назначения размера.

```css
.menu { flex-grow: 1; align-items: center; justify-content: center; }
#play { width: 280px; height: 72px; font-size: 30px; }
```

Оставь фон и выравнивание на дочернем контейнере `.menu`. При изменении логического размера панель заменяет встроенные стили `rootVisualElement` шириной и высотой. При создании интерфейса из C# добавь дочерний `VisualElement` с `style.flexGrow = 1f` и задавай стили ему.

В PowerShell `$z` и `$project` — пути к CLI и проекту. После импорта проверь привязки и масштабирование.

```powershell
& $z -p $project scene component set Menu UIDocument sourceAsset Assets/Menu.uxml --json
& $z -p $project scene component set Menu UIDocument styleSheet Assets/Menu.uss --json
& $z -p $project scene get Menu --component UIDocument --json
```

В `MonoBehaviour` используй `using ZEngine.UIElements;`. В `Start` получи `GetComponent<UIDocument>()?.rootVisualElement`, найди `root?.Q<Button>("play")` по атрибуту name и подключи `button.clicked += StartGame`. При повторном создании экрана сними подписку со старого элемента и привяжись к новому. Если результат поиска пуст, проверь момент создания дерева и назначение UXML через **UI Toolkit → Debugger**. Для текстового ввода используй `TextField`.

## Canvas и редактор

- У `ZEngine.UI` проверь родительский Canvas, режим экранного или мирового пространства, опорную точку и якоря. `RectTransform` — отдельный компонент с двумерным `localScale`. Получай его через `GetComponent<RectTransform>()`. Для растягиваемой панели Sliced проверь границы `spriteBorder`. При обрезке списка проверь ScrollRect и маску.
- У кнопки Canvas подписывайся на `onClick`. Проверь `EventSystem.isPointerOverGameObject` в обработчике игрового ввода, если клик по HUD одновременно действует на мир. При обновлении Dropdown из модели используй `SetValueWithoutNotify` для предотвращения обратного вызова.
- Для `ZEngineEditor.EditorWindow` создавай дерево в `CreateGUI()` через `rootVisualElement`. В существующем инспекторе IMGUI используй `OnInspectorGUI`. Проверь повторное открытие и смену выделения.

## Проверка

В стартовой сцене плеера `Awake` и `Start` могут видеть `Screen.width` и `Screen.height` равными 1280×720 даже при другом разрешении. Для ручного позиционирования читай размеры с первого `Update` и отслеживай их изменения. Для вёрстки предпочитай Flexbox или якоря.

Сними игровой кадр при широком и узком экране через `run --headless --frames 10 --size 1280x720 --screenshot <путь.png>` и, например, `1024x768`. Сравни переносы длинных подписей, наложения, отступы, видимость фокуса и доступность кнопок. Для UIDocument проверь `scaleMode`, `referenceResolution` и `match`.

В `run --remote` сравни нажатие, отпускание и клик за пределами элемента. Сними кадры и проверь однократное изменение состояния. Для `$zengine-playtest` выбирай координаты по контрольному снимку в том же разрешении.

Через `player input` проверь наведение на кнопки в разных углах до первого Escape и после возврата из игры. Сверь `Cursor.visible` и `Cursor.lockState` в C#. В редакторе для ввода нужен фокус Game View, а Escape сам освобождает захваченную мышь. Успешный клик через CLI не подтверждает, что указатель ОС виден и свободен.
