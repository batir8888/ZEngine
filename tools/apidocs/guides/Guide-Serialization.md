# Поля и Inspector

Публичные поля и закрытые поля с `[SerializeField]` сохраняются в сцене и редактируются в Inspector.
Поля с `[NonSerialized]` игнорируются, `[HideInInspector]` — сохраняется, но не показывается.

```csharp
using System;
using System.Collections.Generic;
using PrismEngine;

public enum Rarity { Common, Rare, Epic }

[Serializable]
public struct Item
{
    public string name;
    public int count;
    public Rarity rarity;
}

public class Inventory : MonoBehaviour
{
    [Header("Предметы")]
    [Space(12)] public Item[] items;
    public List<Transform> waypoints = new();

    [TextArea(2, 5)] public string notes = "";
    [Min(0)] public float health = 100f;
    [Range(0, 10)] public int level = 1;
    [Tooltip("Видно во всплывающей подсказке")] public bool godMode;

    [SerializeField] int hits;                   // закрытое, но сохраняется
    [HideInInspector] public float hidden;       // сохраняется, не показывается
    [NonSerialized] public float runtimeOnly;    // не сохраняется

    public int Score { get; set => field = Mathf.Max(0, value); }   // C# 14: ключевое слово field
}
```

## Поддерживаемые типы

| Категория | Типы |
|---|---|
| Числа и строки | `int`, `long`, `short`, `byte`, беззнаковые, `float`, `double`, `bool`, `string`, `enum` |
| Векторы | [[Vector2]], [[Vector3]], [[Vector4]], [[Color]] |
| Объекты сцены | [[GameObject]], [[Transform]] и любые наследники [[Component]] (включая ваши скрипты) |
| Ассеты проекта | [[TileBase]] / [[Tile]] (`.tile`) и [[AnimationClip]] — назначаются списком или перетаскиванием из Project |
| Коллекции | `T[]` и `List<T>` любого из перечисленных типов (вложенные коллекции не сериализуются) |
| Вложенные типы | классы и структуры с `[System.Serializable]` (до 7 уровней), в том числе в списках |

> **Ограничения.** Полиморфных ссылок (`[SerializeReference]`) нет. В списке новый элемент копирует последний.

## Атрибуты отображения

| Атрибут | Эффект |
|---|---|
| [[HeaderAttribute\|`[Header("…")]`]] | Заголовок над полем |
| [[TooltipAttribute\|`[Tooltip("…")]`]] | Подсказка при наведении |
| [[SpaceAttribute\|`[Space(px)]`]] | Вертикальный отступ |
| [[RangeAttribute\|`[Range(min, max)]`]] | Слайдер (int и float) |
| [[MinAttribute\|`[Min(v)]`]] | Нижняя граница значения |
| [[MultilineAttribute\|`[Multiline]`]] | Многострочное текстовое поле |
| [[TextAreaAttribute\|`[TextArea(min, max)]`]] | Текстовая область с прокруткой |
| [[HideInInspectorAttribute\|`[HideInInspector]`]] | Сохранять, но не показывать |
| [[SerializeFieldAttribute\|`[SerializeField]`]] | Сериализовать закрытое поле |

## Как значения хранятся в сцене

Значения записываются JSON-объектами и массивами, ссылки — как `{"$ref": id}`. Ссылки на компоненты
разрешаются после создания всех скриптов и **до первого `Awake`**, поэтому в `Awake` ссылки на другие объекты уже
валидны.

## Свои атрибуты и рисовальщики

Атрибут, унаследованный от [[PropertyAttribute]], можно связать с `PropertyDrawer` — это описано в руководстве
[[Guide-Editor-Extensions|«Расширение редактора»]].

## Редактирование в Edit mode

В режиме редактирования `GetComponent<MyScript>()` и `AddComponent<MyScript>()` возвращают экземпляр со
значениями из сцены (сообщения `Awake`/`Update` ему не посылаются); изменения его полей записываются в компонент
с поддержкой undo.
