---
name: zengine-ui
description: "Создавай и отлаживай меню, HUD, формы и окна редактора в ZEngine. Применяй для UI Toolkit, UIDocument, UXML/USS, Canvas-UI, раскладки и обработки кликов."
---

# Интерфейсы ZEngine

Сохраняй систему интерфейса существующего экрана. Определи её через `zengine -p <проект> scene tree --json`. В UI Toolkit на сцене виден объект с `UIDocument`, а вложенные кнопки находятся в дереве `VisualElement`. В Canvas-UI элементы сами являются объектами сцены.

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

В PowerShell `$z` и `$project` — пути к CLI и проекту. После импорта проверь привязки и масштабирование.

```powershell
& $z -p $project scene component set Menu UIDocument sourceAsset Assets/Menu.uxml --json
& $z -p $project scene component set Menu UIDocument styleSheet Assets/Menu.uss --json
& $z -p $project scene get Menu --component UIDocument --json
```

В `MonoBehaviour` используй `using ZEngine.UIElements;`. В `Start` получи `GetComponent<UIDocument>()?.rootVisualElement`, найди `root?.Q<Button>("play")` по атрибуту name и подключи `button.clicked += StartGame`. При повторном создании экрана сними подписку со старого элемента и привяжись к новому. Если результат поиска пуст, проверь момент создания дерева и назначение UXML через **UI Toolkit → Debugger**. Для текстового ввода используй `TextField`.

## Canvas и редактор

- У `ZEngine.UI` проверь родительский Canvas, режим экранного или мирового пространства, опорную точку и якоря RectTransform. Для растягиваемой панели Sliced проверь границы `spriteBorder`. При обрезке списка проверь ScrollRect и маску.
- У кнопки Canvas подписывайся на `onClick`. Проверь `EventSystem.isPointerOverGameObject` в обработчике игрового ввода, если клик по HUD одновременно действует на мир. При обновлении Dropdown из модели используй `SetValueWithoutNotify` для предотвращения обратного вызова.
- Для `ZEngineEditor.EditorWindow` создавай дерево в `CreateGUI()` через `rootVisualElement`. В существующем инспекторе IMGUI используй `OnInspectorGUI`. Проверь повторное открытие и смену выделения.

## Проверка

Сними игровой кадр при широком и узком экране через `run --headless --frames 10 --size 1280x720 --screenshot <путь.png>` и, например, `1024x768`. Сравни переносы длинных подписей, наложения, отступы, видимость фокуса и доступность кнопок. Для UIDocument проверь `scaleMode`, `referenceResolution` и `match`.

В `run --remote` сравни нажатие, отпускание и клик за пределами элемента. Сними кадры и проверь однократное изменение состояния. Для `$zengine-playtest` выбирай координаты по контрольному снимку в том же разрешении.
