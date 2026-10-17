# Сборка игры

**File → Build Settings** (`Ctrl+Shift+B`): список сцен (порядок = индекс для `SceneManager.LoadScene(int)`),
Development Build (символ `DEVELOPMENT_BUILD`), папка вывода. Повторная сборка копирует только изменённые файлы.
Отчёт показывает размер по категориям и файлам и время этапов; **Build And Run** (`Ctrl+B`) запускает плеер.

* Платформа одна — Windows x64; скрипты исполняются на CoreCLR (JIT).
* **Dedicated Server Build** — плеер без окна, графики и звука; в скриптах доступны `ZENGINE_SERVER` и
  `Application.isBatchMode`.
* Сцены с тегом `EditorOnly` и editor-only сборки в игру не попадают.

## Хуки сборки

Классы с интерфейсами из `ZEngine.Build` вызываются до и после сборки; `callbackOrder` задаёт порядок.

```csharp
using ZEngine.Build;

class StampVersion : IPreprocessBuildWithReport, IPostprocessBuildWithReport
{
    public int callbackOrder => 0;

    public void OnPreprocessBuild(BuildReport report)
    {
        if (report.summary.scenes.Length == 0)
            throw new BuildFailedException("no scenes");     // остановить сборку
    }

    public void OnPostprocessBuild(BuildReport report)
        => report.messages.Add($"{report.summary.totalSize} bytes");
}
```

| Тип | Назначение |
|---|---|
| [[Build-IPreprocessBuildWithReport\|IPreprocessBuildWithReport]] | Перед сборкой |
| [[Build-IPostprocessBuildWithReport\|IPostprocessBuildWithReport]] | После сборки |
| [[Build-BuildReport\|BuildReport]] | Сводка, файлы, этапы, сообщения |
| [[Build-BuildFailedException\|BuildFailedException]] | Остановить сборку с ошибкой |

## Командная строка

| Команда | Что делает |
|---|---|
| `zengine-editor --project <папка> --build` | Сборка без окна |
| `zengine-editor --project <папка> --execute-method Namespace.Class.Method` | Вызвать статический метод; код выхода — из `EditorApplication.Exit` |
| `zengine-editor --project <папка> --run-tests` | Тесты ([[Guide-Testing\|руководство]]) |
| `zengine-editor --create-project <папка>` | Создать проект |
| `zengine-player --headless` | Плеер без окна |

В пакетном режиме диалоги отвечают «OK». Код выхода: `0` — успех, `1` — ошибка, `2` — падение тестов или занятый проект.
