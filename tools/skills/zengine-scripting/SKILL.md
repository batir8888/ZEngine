---
name: zengine-scripting
description: "Пиши и отлаживай C# для игр и расширений редактора ZEngine. Применяй для MonoBehaviour, сериализации и Inspector, ScriptableObject, ECS, Jobs, asmdef и команд редактора."
---

# C# в проекте ZEngine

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

## Когда код собирается, но ничего не происходит

- **Поле сбрасывается.** Сериализуются публичные поля и закрытые с `[SerializeField]`, включая `[Serializable]` типы, массивы и `List<T>`. Проверь сохранённое значение у экземпляра и префаба до смены имени поля. Для общих данных подойдёт ассет `asset create scriptable-object Assets/Tuning --class Game.Tuning`.
- **Пропущен первый кадр.** Экземпляр скрипта возможен на неактивном объекте. `Awake` привязан к активации объекта, `OnEnable` и `Start` требуют также включённого скрипта. Проверь родителя, `active` и `enabled`. Парные подписки в `OnEnable` и `OnDisable` проверь повторным включением.
- **Движение дёргается.** Считай разовое нажатие в `Update`, сохрани команду до `FixedUpdate` для динамического тела и погаси её после применения. Проверяй, не записывает ли другой компонент тот же Transform.
- **Работает только в редакторе.** Помести код `ZEngineEditor` в `Assets/Editor/` или editor-only сборку. Для статического метода с `[CliCommand]` проверь регистрацию через `cmd list`. `scripts eval` выполняет C# в редакторе, состояние плеера смотри через `scene get --game`.

## Данные и тесты

При работе с `ZEngine.Entities` проверь, кто создаёт и удаляет сущность и как она связана с `gameObject.entity`. Структурные изменения при обходе запроса отложи через `EntityCommandBuffer`. Для `ZEngine.Jobs` заверши зависимости до чтения и освобождения `NativeArray`. `[BurstCompile]` проверяет подмножество HPC#, в данном движке исполняется код RyuJIT. Измеряй горячий участок через `ProfilerMarker.Auto()`.

Для чистой логики есть `scripts new ScoreTests --template edit-mode-test`, для поведения по кадрам — `--template play-mode-test`. Запускай `test run --platform all --filter ScoreTests --json` и проверь, что выбраны нужные тесты.
