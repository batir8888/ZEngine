# Скиллы ZEngine для работы над играми

Выберите скилл по задаче. В Codex можно описать задачу своими словами с указанием ZEngine или вызвать скилл по имени, например `$zengine-playtest Проверь, что после закрытия инвентаря персонаж снова двигается`.

| Задача | Скилл |
|---|---|
| Сделать игру от создания проекта до повторного старта | [zengine-game](zengine-game/SKILL.md) |
| Изменить сцену, собрать префаб, сохранить ссылки и работать с открытым редактором | [zengine-cli](zengine-cli/SKILL.md) |
| Написать C#-компонент, связать поля с Inspector, проверить скрипт или расширение редактора | [zengine-scripting](zengine-scripting/SKILL.md) |
| Разделить сервер и клиент, синхронизировать ECS и проверить сетевую игру | [zengine-multiplayer](zengine-multiplayer/SKILL.md) |
| Воспроизвести нажатие или клик в плеере и сравнить кадры и координаты | [zengine-playtest](zengine-playtest/SKILL.md) |
| Собрать и проверить HUD, меню или окно редактора | [zengine-ui](zengine-ui/SKILL.md) |
| Настроить движение тела, столкновения, триггеры или ткань | [zengine-physics](zengine-physics/SKILL.md) |
| Проверить навигацию, настроить Terrain, тайлмап или подгрузку мира | [zengine-world](zengine-world/SKILL.md) |
| Сделать или изменить 3D-модель и PBR-текстуры через Blood CLI `zmodel` (`tools/zmodel/`) и экспортировать GLB | [zengine-modeling](zengine-modeling/SKILL.md) |
| Проверить позу, переходы Animator, морфы или Timeline | [zengine-animation](zengine-animation/SKILL.md) |
| Настроить геометрию в `.rpipeline`, свет, материалы, шейдеры и постобработку | [zengine-graphics](zengine-graphics/SKILL.md) |
| Привязать клип, настроить микшер, проверить пространственный звук и паузу | [zengine-audio](zengine-audio/SKILL.md) |
| Собрать игру, запустить тесты, сравнить GPU-режимы и производительность | [zengine-build](zengine-build/SKILL.md) |

## Установка в Codex

Скопируйте нужные папки `zengine-*` целиком в `$CODEX_HOME/skills` (по умолчанию `~/.codex/skills`). Для первичной установки всего набора из корня репозитория в PowerShell используйте следующий пример. Он пропустит уже установленные версии.

```powershell
$homeDir = if ($env:CODEX_HOME) { $env:CODEX_HOME } else { Join-Path $HOME '.codex' }
$skills = Join-Path $homeDir 'skills'
New-Item -ItemType Directory -Force -Path $skills | Out-Null
Get-ChildItem tools/skills -Directory -Filter 'zengine-*' | ForEach-Object {
    $target = Join-Path $skills $_.Name
    if (!(Test-Path -LiteralPath $target)) {
        Copy-Item -LiteralPath $_.FullName -Destination $target -Recurse
    }
}
```

В каждом каталоге лежат инструкции `SKILL.md` и описание для Codex `agents/openai.yaml`. Скрипты [проверки ввода](zengine-playtest/scripts/probe.py), [проверки сетевой игры Arena](zengine-multiplayer/scripts/verify_arena.py) и [просмотра модели](zengine-modeling/scripts/review.py) работают на Python 3.9+ без внешних библиотек. Для работы с игрой нужен CLI `zengine` из совместимой поставки ZEngine, а для моделирования — самостоятельный Blood CLI `zmodel` из `tools/zmodel/`.

Команда `zengine skill install` отдельно устанавливает встроенную памятку CLI в `.claude/skills/zengine/SKILL.md` или в раздел `AGENTS.md` проекта.
