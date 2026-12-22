---
name: zengine-ui
description: Интерфейсы в ZEngine: UI Toolkit (ZEngine.UIElements, UXML/USS, Flexbox, UIDocument, виртуализированные ListView/TreeView, привязка данных, UI Builder/Debugger), Canvas-UI (ZEngine.UI, RectTransform, Button, Toggle, Slider, Dropdown, ScrollRect, LayoutGroup, 9-slice, EventSystem) и UI окон редактора (CreateGUI/OnGUI). Применяй при создании игрового HUD, меню и инструментов редактора.
---

# Интерфейс в ZEngine: UI Toolkit и Canvas-UI

В движке две системы интерфейса. Для меню, списков, инвентарей, сложных экранов и окон редактора выбирай **UI Toolkit**; для простого HUD и быстрых прототипов — **Canvas-UI**.

## UI Toolkit (`ZEngine.UIElements`)

- Ассеты `.uxml` (разметка) и `.uss` (стили), вывод на экран через компонент `UIDocument` (*Source Asset*, *Style Sheet*, *Sorting Order*, масштабирование).
- Вёрстка на Flexbox (Yoga). Селекторы USS: тип (`Button`), `.class`, `#name`, псевдосостояния `:hover`, `:active`, `:focus`, `:checked`, `:disabled`, переменные `--name` / `var()`, `transition`.
- Элементы: `Label`, `Button`, `Image`, `Toggle`, `TextField`, `IntegerField`, `FloatField`, `Slider`, `ProgressBar`, `Foldout`, `ScrollView`, виртуализированные `ListView` и `TreeView` (множественный выбор), `DropdownField`, `RadioButtonGroup`, `Vector*Field`, `ColorField`, `HelpBox`, `GroupBox`, `TabView`, `IMGUIContainer`.
- События синхронные (фазы погружения `TrickleDown.TrickleDown` и всплытия, `StopPropagation()`, `PreventDefault()`): `PointerDown/Up/Move/Enter/Leave`, `Click`, `Wheel`, `KeyDown/Up`, `FocusIn/Out`, `ChangeEvent<T>`, `GeometryChanged`, `AttachToPanel`.
- Поиск и привязка: `root.Q<Button>("play")`, `RegisterValueChangedCallback`, двусторонний `binding-path`, планировщик `root.schedule.Execute(...).Every(ms)`.
- В редакторе: **Window → UI Toolkit → UI Builder** (визуальная правка `.uxml`/`.uss`) и **Window → UI Toolkit → Debugger** (Pick Element, дерево, box model, совпавшие правила USS).

## Canvas-UI (`ZEngine.UI`)

- Элементы живут как `GameObject` с `RectTransform` под `Canvas` (`CanvasRenderMode`: `ScreenSpaceOverlay`, `ScreenSpaceCamera`, `WorldSpace`; `CanvasScreenMatchMode`).
- Компоненты: `Text` (встроенный шрифт с Latin + кириллица или свой `.ttf`, `outline*`, `shadow*`), `Image` (простой, `Sliced` 9-slice по `TextureImporter.spriteBorder`, `Tiled`, fill), `Button`, `Toggle`, `Slider`, `Dropdown` (`options`, `value`, `onValueChanged`, `SetOptions`, `SetValueWithoutNotify`, `Dropdown.Create(...)`), `ScrollRect`, `Mask`, `RectMask2D`, `CanvasGroup`, `HorizontalLayoutGroup`, `VerticalLayoutGroup`, `ContentSizeFitter`, `LayoutElement`, `Outline`, `Shadow`.
- События указателя: `IPointerClickHandler`, `IPointerDownHandler`, `IPointerUpHandler`, `IPointerEnterHandler`, `IPointerExitHandler`, `PointerEventData`, `EventSystem.isPointerOverGameObject` (не передавай клик в игру, если курсор над UI).
- В `UI.Dropdown` для встроенного шрифта используется ASCII-индикатор раскрытия (учитывай при кастомизации шрифта/символов).

## UI редактора (`ZEngineEditor`)

- Рекомендуемый путь для `EditorWindow` — `CreateGUI()` и `rootVisualElement` (тот же UI Toolkit).
- Для совместимости и быстрых инспекторов доступны `OnGUI` / `OnInspectorGUI` (`GUI`, `GUILayout`, `EditorGUI`, `EditorGUILayout`) — внутри движка они тоже строят элементы UI Toolkit.

## Ограничения и проверка

- Шрифты `.ttf` / `.otf` растрируются в атласы (без SDF, цепочек резервных шрифтов и RTL).
- `Canvas-UI` не включает `InputField` (для текстового ввода бери `TextField` из UI Toolkit).
- Проверяй вёрстку снимками: `zengine run --headless --frames 10 --screenshot ui.png --size 1280x720` (и при другом соотношении сторон, например `1920x1080` и `1024x768`).
- Подробности: `tools/apidocs/guides/Guide-UI.md` и `docs/SCRIPTING.md`.
