---
name: zengine-scripting
description: "Пиши и отлаживай C# для игр и расширений редактора ZEngine. Применяй для MonoBehaviour, ввода, управления курсором, сериализации и Inspector, ScriptableObject, ECS, Jobs и команд редактора."
---

# C# в проекте ZEngine

**Взаимодействуй с ZEngine только через CLI `zengine` и публичный C# API движка.** Не управляй GUI, не вызывай RPC и внутренние функции напрямую, не читай и не изменяй файлы сцен, префабов, моделей `.zmodel`, метаданных и настроек в обход этих интерфейсов. Если оба интерфейса не поддерживают нужную операцию, сообщи об ограничении.

Скрипты игры лежат в `Assets/`. Проверь соседние `.asmdef` и пространство имён. Roslyn компилирует код проекта в контексте движка. Для точных сигнатур установленной версии выполни `zengine -p <проект> schema api --filter <тип> --json`. Добавь `--project-code` для типов игры. Математика в `ZEngine` использует `float3`, `quaternion` и `math`.

## От нового класса до работающего объекта

`zengine -p <проект> scripts new OrbMover --json` вернёт `data.path`. Пример перемещения без динамического тела для проверки ввода и привязки поля в инспекторе.

```csharp
using ZEngine;

public class OrbMover : MonoBehaviour
{
    public float speed = 3f;

    void Update()
    {
        if (Input.GetKey(KeyCode.D))
            transform.position += new float3(speed * Time.deltaTime, 0, 0);
    }
}
```

В PowerShell 7.3+ задай путь к CLI в `$z` и корень игры в `$project`. Пример предполагает объект Orb в стартовой сцене без этого компонента.

```powershell
& $z -p $project scripts compile --strict --json
& $z -p $project schema script OrbMover --json
& $z -p $project scene component add Orb OrbMover --props '{"speed":4}' --json
& $z -p $project scene get Orb --component OrbMover --json
```

При ошибках компиляции смотри `errors` и `data.diagnostics`. Для изолированной проверки в общем редакторе используй `--agent <id> scripts compile --check-only`. Она не обновляет загруженные типы. Сверяй имена и типы с `data.schema.properties` до записи. Проверь удержание и отпускание D на реально загруженной сцене. Смещение X за время движения должно соответствовать сериализованной скорости.

## Курсор, пауза и ввод

При входе в Play движок применяет `defaultCursorLocked` и `defaultCursorVisible` до `Awake`. По умолчанию это `true` и `false`. Пример для переходов между меню и обзором мышью внутри `MonoBehaviour` игры, начинающейся с меню.

```csharp
void Awake() => SetMouseLook(false);

static void SetMouseLook(bool enabled)
{
    Cursor.lockState = enabled ? CursorLockMode.Locked : CursorLockMode.None;
    Cursor.visible = !enabled;
}
```

При начале обзора вызови `SetMouseLook(true)`. При открытии меню вызови `SetMouseLook(false)` и приостанови команды героя и камеры. При возврате выбери режим по состоянию игры. В редакторе Escape может освободить курсор до обработки игрового меню. Не полагайся на считанный в этот момент `lockState` как на прежний режим.

- `Time.timeScale = 0f` оставляет `Update` и обработку ввода активными. Для UI используй `Time.unscaledDeltaTime`. При `LoadScene` переход выполняется в конце кадра. Явно восстанови масштаб времени и режим курсора при выходе из паузы и повторном старте сцены.
- `Input.GetAxis` возвращает 0 для неизвестного имени. Сглаживаются только `Horizontal` и `Vertical`. Для немедленного отклика есть `GetAxisRaw`. `Mouse X` и `Mouse Y` дают смещение мыши за кадр, `Look X` и `Look Y` читают правый стик. В `KeyCode` левые и правые Shift, Ctrl и Alt попарно совпадают.
- Для созданного из кода `InputAction` с движением по двум осям задай `expectedControlType = "Vector2"` до включения. По умолчанию тип действия — `"Button"`. Проверь `Enable()` и не обрабатывай ту же команду одновременно в action и классическом `Input`.

## Когда код собирается, но ничего не происходит

- **Поле сбрасывается.** Сериализуются публичные поля и закрытые с `[SerializeField]`, включая `[Serializable]` типы, массивы и `List<T>`. Проверь сохранённое значение у экземпляра и префаба до смены имени поля. Для общих данных подойдёт ассет `asset create scriptable-object Assets/Tuning --class Game.Tuning`.
- **Пропущен первый кадр.** Экземпляр скрипта возможен на неактивном объекте. `Awake` привязан к активации объекта, `OnEnable` и `Start` требуют также включённого скрипта. Проверь родителя, `active` и `enabled`. Парные подписки в `OnEnable` и `OnDisable` проверь повторным включением.
- **Неверный размер экрана при старте.** В плеере `Awake` и `Start` первой сцены могут получить исходные 1280×720. Пересчитай зависимые от экрана данные в первом `Update` и при изменении размеров.
- **Движение дёргается.** Считай разовое нажатие в `Update`, сохрани команду до `FixedUpdate` для динамического тела и погаси её после применения. Проверяй, не записывает ли другой компонент тот же Transform.
- **Поворот или интерполяция дают неожиданный результат.** `Transform.Rotate` и `eulerAngles` используют градусы, `quaternion.Euler` — радианы. Для композиции вращений используй `math.mul`. Для направления, которое может быть нулевым, бери `math.normalizesafe`. Функция `math.lerp` не ограничивает коэффициент интерполяции. Для диапазона 0…1 используй `math.saturate(t)`.
- **Повторное ожидание завершается сразу.** Создавай `new WaitForSeconds(...)` или `new WaitForSecondsRealtime(...)` на каждое ожидание. Объект хранит оставшееся время. В игровых корутинах `WaitForFixedUpdate` и `WaitForEndOfFrame` продолжаются при следующем продвижении корутины. Для работы на физическом шаге используй `FixedUpdate`.
- **После загрузки потеряна точность ID.** `PlayerPrefs.SetInt` передаёт значение через `float`. Для целых по модулю больше 16 777 216 с требованием точности используй строковое представление.
- **Работает только в редакторе.** Помести код `ZEngineEditor` в `Assets/Editor/` или editor-only сборку. Для статического метода с `[CliCommand]` проверь регистрацию через `cmd list`. `scripts eval` выполняет C# в редакторе, состояние плеера смотри через `scene get --game`.

## Данные и тесты

При работе с `ZEngine.Entities` проверь, кто создаёт и удаляет сущность и как она связана с `gameObject.entity`. Структурные изменения при обходе запроса отложи через `EntityCommandBuffer`. Для `ZEngine.Jobs` заверши зависимости до чтения и освобождения `NativeArray`. `[BurstCompile]` проверяет подмножество HPC#, в данном движке исполняется код RyuJIT. Измеряй горячий участок через `ProfilerMarker.Auto()`.

Для чистой логики есть `scripts new ScoreTests --template edit-mode-test`, для поведения по кадрам — `--template play-mode-test`. Запускай `test run --platform all --filter ScoreTests --json` и проверь, что выбраны нужные тесты.
