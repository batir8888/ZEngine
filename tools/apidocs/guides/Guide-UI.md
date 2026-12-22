# Интерфейс: Canvas-UI и UI Toolkit

В движке два способа строить интерфейс игры:

| | Canvas-UI (`ZEngine.UI`) | UI Toolkit (`ZEngine.UIElements`) |
|---|---|---|
| Идея | Объекты с `RectTransform` под `Canvas` | Дерево `VisualElement`, разметка `.uxml`, стили `.uss` |
| Создание | **GameObject → UI** | Компонент `UIDocument` + `.uxml` |
| Раскладка | Якоря и опорная точка | Flexbox |
| Подходит для | Простых HUD, кнопок | Меню, списков, сложных экранов |

## Canvas-UI

Элементы — обычные объекты с `RectTransform` под `Canvas`. Меню **GameObject → UI** создаёт Canvas, Panel, Text,
Image, Button, Toggle, Slider, Dropdown. Canvas масштабируется по размеру экрана (`ScaleWithScreenSize`).
Текст рисуется встроенным шрифтом (Latin + кириллица) или любым `.ttf` из проекта.

```csharp
using ZEngine;
using ZEngine.UI;

public class HudMenu : MonoBehaviour
{
    float volume;

    void Start()
    {
        GetComponentInChildren<Button>()!.onClick += () => Debug.Log("Нажали");
        GetComponentInChildren<Slider>()!.onValueChanged += v => volume = v;
    }

    void Update()
    {
        // клик достался интерфейсу — не обрабатываем его в игре
        if (Input.GetMouseButtonDown(0) && EventSystem.isPointerOverGameObject) return;
    }
}
```

Типы: [[UI-Canvas|Canvas]], [[UI-RectTransform|RectTransform]], [[UI-Text|Text]], [[UI-Image|Image]],
[[UI-Button|Button]], [[UI-Toggle|Toggle]], [[UI-Slider|Slider]], [[UI-Dropdown|Dropdown]], [[UI-EventSystem|EventSystem]].

## UI Toolkit

Интерфейс описывается разметкой `.uxml` и стилями `.uss` и показывается компонентом **UIDocument**
(*Source Asset* — `.uxml`, *Style Sheet* — дополнительный `.uss`, *Sorting Order*, масштаб под экран).
Вёрстка — flexbox, селекторы: `Button`, `.class`, `#name`, `:hover`, `:active`, `:focus`, `:checked`,
`:disabled`; поддерживаются переменные `--name` / `var()` и переходы `transition`.

```xml
<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <ui:Style src="Menu.uss" />
    <ui:VisualElement class="menu">
        <ui:Label name="title" text="Main menu" />
        <ui:Button name="play" text="Play" />
        <ui:TextField name="player" label="Player" />
    </ui:VisualElement>
</ui:UXML>
```

```csharp
using System.Collections.Generic;
using ZEngine;
using ZEngine.UIElements;

public class Menu : MonoBehaviour
{
    public UIDocument document = null!;        // или GetComponent<UIDocument>()
    public VisualTreeAsset rowTemplate = null!;  // .uxml можно назначить в Inspector

    void Start()
    {
        VisualElement root = document.rootVisualElement;
        root.Q<Button>("play").clicked += () => Debug.Log("Play");
        root.Q<TextField>("player").RegisterValueChangedCallback(e => Debug.Log(e.newValue));
        root.RegisterCallback<KeyDownEvent>(e => { if (e.keyCode == KeyCode.Escape) e.StopPropagation(); });

        var box = new VisualElement();
        box.AddToClassList("card");
        box.style.width = 200;
        box.style.backgroundColor = Color.gray;
        root.Add(box);

        var items = new List<string> { "a", "b", "c" };
        var list = new ListView(items, 20, () => new Label(), (e, i) => ((Label)e).text = items[i]);
        list.selectionChanged += sel => Debug.Log(string.Join(",", sel));
        root.Add(list);

        root.schedule.Execute(() => box.ToggleInClassList("blink")).Every(500);
    }
}
```

### События

События вызываются **синхронно**: `StopPropagation()` и `PreventDefault()` действуют, обработчики с
`TrickleDown.TrickleDown` получают событие на пути вниз. Доступны `PointerDown/Up/Move/Enter/Leave`, `Click`,
`Wheel`, `KeyDown/KeyUp`, `FocusIn/Out`, `ChangeEvent<T>`, `GeometryChanged`, `AttachToPanel`.

Основные типы: [[UIElements-VisualElement|VisualElement]], [[UIElements-UIDocument|UIDocument]],
[[UIElements-VisualTreeAsset|VisualTreeAsset]], [[UIElements-Style|Style]], [[UIElements-ListView|ListView]],
[[UIElements-ScrollView|ScrollView]], [[UIElements-TextField|TextField]], [[UIElements-Button|Button]],
[[UIElements-Toggle|Toggle]], [[UIElements-Slider|Slider]].

> Та же система используется редактором: окна, написанные на `CreateGUI()`, строятся из таких же элементов —
> см. [[Guide-Editor-Extensions|Расширение редактора]].
