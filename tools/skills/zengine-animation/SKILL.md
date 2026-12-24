---
name: zengine-animation
description: "Создавай и отлаживай анимацию в игре ZEngine. Применяй для клипов .anim, переходов Animator, слоёв, морфов, Playables и кат-сцен Timeline."
---

# Анимация ZEngine

## Отдели клип от контроллера

Через `zengine -p <проект> scene get <объект> --json` найди корень с `Animator`. Проверь поля `clip`, `controller` и `speed`. Уточни типы через `schema component Animator`. Для новых ассетов есть `asset create animation Assets/Walk` и `asset create controller Assets/Hero`.

1. Воспроизведи один клип. В `.anim` путь цели считается относительно корня. После переименования кости проверь путь, имя компонента и числовое свойство через `schema component`. Для переключения активности используй ступенчатые ключи Constant. Для непрерывного движения сравни Linear и Smooth на стыке цикла.
2. Проверь состояние напрямую через `anim.Play("Walk", 0, 0f)` и возвращаемый `bool`. После обновления прочитай `anim.currentStateName`, `anim.normalizedTime` и `anim.isInTransition`. До первого обновления имя может быть пустым.
3. Восстанови штатный переход. Тип параметра должен совпадать с вызовом `SetFloat`, `SetInteger`, `SetBool` или `SetTrigger`. Для зависшего перехода проверь условия Any State, exit time и длительность смешивания. Если требуется движение героя по миру, задай его игровым кодом с учётом отсутствия root motion.
4. Для удара на ходу проверь `GetCurrentStateName(layer)` и `GetLayerWeight(layer)`, пути в маске и режим Override или Additive. Проверь ноги в середине удара и возврат в обычную походку. Событие удара должно сработать один раз даже при переходе.

## Деформация и кат-сцены

В игровом кадре после `Update` движок продвигает Playables, навигацию и анимацию, вызывает `LateUpdate` и затем обновляет ткань. Если кость возвращается в исходную позу, проверь, кто записывает Transform последним. Для графа, который должен идти при `Time.timeScale = 0`, предусмотрен `DirectorUpdateMode.UnscaledGameTime`.

- Для `SkinnedMeshRenderer` сопоставь кости и имена морфов через `GetBlendShapeName` и `GetBlendShapeIndex` перед записью весов. Сравни нейтральную и предельную позы. При дефекте проверь отдельно вклад Cloth и `VertexDeformer`.
- Для `.zmodel` до импорта проверь пример позы в PowerShell 7.3+ через `zengine -p $project model sheet Assets/Hero.zmodel "$project/Temp/walk.png" --opts '{"clip":"Walk","time":0.3}' --json`. Здесь время задано в секундах. Для `Animator.Play` время нормализовано.
- Если поза застывает при подключении `AnimationPlayableOutput`, учти, что граф приостанавливает собственный контроллер Animator. Проверь режим времени графа и `Evaluate` при ручном продвижении. События клипа из графа не доставляются. Для Timeline используй сигналы.
- У `PlayableDirector` проверь привязки дорожек, `playOnAwake` и поведение конца Hold, Loop или None. Посмотри кадры до наложения, во время смешивания и после остановки. Проверь повторный запуск и возврат управления игроку.

Для проверки в игре используй `player step` и `player screenshot` в своей сессии `run --remote`. Сопоставь видимую позу и данные Animator из диагностического скрипта или Play Mode теста.
