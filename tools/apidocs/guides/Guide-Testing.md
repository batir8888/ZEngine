# Тестирование

Тесты пишутся с атрибутами из `PrismEngine.Testing` и запускаются из окна **Window → Test Runner** или командной
строкой:

```bash
prism-editor --project <путь> --run-tests [--test-platform editmode|playmode|all] [--test-filter текст] [--test-results файл.xml]
```

Код выхода: `0` — всё прошло, `2` — есть падения, `3` — запуск невозможен. Отчёт — NUnit 3 XML.

## Режимы

| Режим | Откуда тесты | Как выполняются |
|---|---|---|
| **Edit Mode** | editor-only сборки (`"includePlatforms": ["Editor"]`) | Без входа в Play |
| **Play Mode** | остальные сборки | В Play-режиме в пустой сцене; созданные тестом объекты уничтожаются после него; открытая сцена после прогона восстанавливается |

Чтобы тестовые сборки не попадали в игру, добавьте им `"defineConstraints": ["PRISM_INCLUDE_TESTS"]`.
Шаблоны: **Create → Scripting → Test (Edit/Play Mode)** и **Test Assembly**.

## Пример

```csharp
using System.Collections;
using System.Threading.Tasks;
using PrismEngine;
using PrismEngine.Testing;

public class PlayerTests
{
    [SetUp] public void Before() { /* перед каждым тестом */ }

    [Test] public void Adds() => Assert.AreEqual(4, 2 + 2);

    [TestCase(2, 3, ExpectedResult = 5)]
    public int Sum(int a, int b) => a + b;

    [Test] public async Task Loads() { await Task.Delay(10); Assert.Pass(); }

    [Test] public void Logs() { LogAssert.Expect(LogType.Error, "boom"); Debug.LogError("boom"); }

    [PrismTest]
    public IEnumerator Moves()            // кадры игры: yield return null / WaitForSeconds
    {
        var go = new GameObject("Hero");
        yield return new WaitForSeconds(0.5f);
        Assert.IsNotNull(go);
    }

    [Test, Performance]
    public void Fast() => Measure.Method(() => Physics.Raycast(Vector3.zero, Vector3.down), 3, 20);
}
```

## Атрибуты

| Атрибут | Назначение |
|---|---|
| [[Testing-TestAttribute\|`[Test]`]] | Обычный тест (в том числе `async Task`) |
| [[Testing-TestCaseAttribute\|`[TestCase(...)]`]] | Параметризованный тест, `ExpectedResult` |
| [[Testing-TestCaseSourceAttribute\|`[TestCaseSource]`]] | Источник данных |
| [[Testing-PrismTestAttribute\|`[PrismTest]`]] | Тест-корутина, идёт по кадрам игры |
| [[Testing-SetUpAttribute\|`[SetUp]`]] / [[Testing-TearDownAttribute\|`[TearDown]`]] | До и после каждого теста |
| [[Testing-OneTimeSetUpAttribute\|`[OneTimeSetUp]`]] / [[Testing-OneTimeTearDownAttribute\|`[OneTimeTearDown]`]] | Один раз на класс |
| [[Testing-IgnoreAttribute\|`[Ignore]`]], [[Testing-CategoryAttribute\|`[Category]`]] | Пропуск и категории |
| [[Testing-TimeoutAttribute\|`[Timeout(мс)]`]] | Ограничение реального времени (по умолчанию 30 с) |
| [[Testing-PerformanceAttribute\|`[Performance]`]] | Тест производительности с [[Testing-Measure\|Measure]] |

Ошибки и исключения, записанные в лог во время теста, проваливают его, если не ожидались через
[[Testing-LogAssert|LogAssert.Expect]]. Проверки — [[Testing-Assert|Assert]].
