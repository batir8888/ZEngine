# Сборки, символы компиляции, горячая перезагрузка

## Сборки (`.asmdef`)

Папка с файлом `Имя.asmdef` (**Project → Create → Assembly Definition**) образует отдельную сборку: в неё попадают
все скрипты папки и подпапок, кроме подпапок со своим `.asmdef`. Файл `.asmref` (`{"reference": "Имя"}`)
добавляет папку к существующей сборке. Остальные скрипты компилируются в `Assembly-CSharp`, которая видит все
сборки с `autoReferenced`. Код в папках `Editor` попадает в `Assembly-CSharp-Editor`.

```json
{
    "name": "Game.Play",
    "references": ["Game.Core"],
    "includePlatforms": [],              // ["Editor"] — только редактор, в игру не попадает
    "excludePlatforms": [],              // имена платформ: Editor, WindowsStandalone64
    "defineConstraints": ["FEATURE_X"],  // сборка компилируется, только если все символы определены ("!X", "A || B")
    "versionDefines": [{ "name": "ZEngine", "expression": "[0.4,1.0)", "define": "ZENGINE_0_4" }],
    "allowUnsafeCode": false,
    "autoReferenced": true
}
```

| Поле | Назначение |
|---|---|
| `name` | Имя сборки |
| `references` | Другие сборки проекта |
| `includePlatforms` / `excludePlatforms` | Платформы: `Editor`, `WindowsStandalone64` |
| `defineConstraints` | Условия компиляции: символы, `"!X"`, `"A \|\| B"` |
| `versionDefines` | Символы, зависящие от версии движка |
| `allowUnsafeCode` | Разрешить `unsafe` |
| `autoReferenced` | Видна ли `Assembly-CSharp` |

Пересобираются только изменённые сборки и зависящие от них.

| Код | Ошибка |
|---|---|
| `ZENGINE0005` | Нет такой сборки |
| `ZENGINE0007` | Цикл ссылок между сборками |
| `ZENGINE0008` | Сборка пропущена из-за ошибок в зависимости |

## Символы компиляции

Символы для всех скриптов задаются в **Project Settings → Scripting defines**. Всегда определены:

| Символ | Когда |
|---|---|
| `ZENGINE` | Всегда |
| `ZENGINE_STANDALONE`, `ZENGINE_STANDALONE_WIN` | Игра на Windows |
| `ZENGINE_EDITOR` | В редакторе |
| `ZENGINE_INCLUDE_TESTS` | В редакторе (для тестовых сборок) |
| `DEVELOPMENT_BUILD` | Development Build |
| `ZENGINE_SERVER` | Dedicated Server Build |

```csharp
using ZEngine;

public class Diagnostics : MonoBehaviour
{
    void Start()
    {
#if ZENGINE_EDITOR
        Debug.Log("запущено в редакторе");
#elif DEVELOPMENT_BUILD
        Debug.Log("development-сборка");
#endif
    }
}
```

## Шаблоны скриптов

**Project → Create → Scripting**: MonoBehaviour, пустой класс, интерфейс, тесты Edit/Play Mode, Assembly Definition,
ссылка на сборку, тестовая сборка. Свои шаблоны — файлы
`Assets/ScriptTemplates/<порядок>-<Пункт меню>-<ИмяПоУмолчанию>.cs.txt` с подстановками `#SCRIPTNAME#`,
`#SCRIPTNAME_LOWER#`, `#ROOTNAMESPACE#`.

## Горячая перезагрузка

Подробности режимов — в разделе [[Guide-Script-Lifecycle|«Жизненный цикл скрипта»]]. Коротко:

* В Edit mode сборки пересобираются в фоне; ошибки блокируют вход в Play.
* В Play по умолчанию «перекомпилировать и продолжить»: сериализуемые поля переносятся, вызываются
  `OnDisable` → `OnEnable`, корутины и несериализуемое состояние теряются.
* При ошибке компиляции продолжает работать старый код.
* Если нужно сохранить состояние статики — не полагайтесь на неё: используйте сериализуемые поля.
