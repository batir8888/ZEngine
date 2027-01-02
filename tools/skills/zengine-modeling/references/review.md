# Проверка, диагностика и тестирование `zmodel`

## 1. Проверка рецепта и топологии

```powershell
& $zmodel validate-recipe recipe.json
& $zmodel describe model.zmodel
& $zmodel check model.zmodel --max-tris 5000
& $zmodel check open_shell.zmodel --open
```

`zmodel check` возвращает JSON с полями `passed`, `summary`, `uv` и `issues` (код возврата `0` при `passed: true`, `2` при наличии ошибок уровня `fail`):

- `empty_mesh` (fail) — в модели нет граней.
- `non_manifold` (fail) — рёбра, разделяемые более чем двумя гранями (`locations` содержат координаты проблемных рёбер).
- `open_boundary` (fail, если не указан `--open`) — незамкнутые граничные рёбра.
- `degenerate_faces` (fail) — грани с нулевой площадью.
- `over_budget` (fail) — `estimated_tris` превышает `--max-tris`.
- `island_count` (warn) — число связных компонент отличается от ожидаемого.
- `uv_out_of_bounds` / `uv_zero_area` (warn) — UV выходят за `[0, 1]` или имеют нулевую площадь.

## 2. Контакт-листы `sheet`

```powershell
& $zmodel sheet model.zmodel Temp/clay.png --mode clay --tile-size 256 --json
& $zmodel sheet model.zmodel Temp/color.png --mode color --tile-size 256 --no-wireframe --json
& $zmodel sheet model.zmodel Temp/uv.png --mode uv_checker --tile-size 256 --no-wireframe --json
& $zmodel sheet model.zmodel Temp/normals.png --mode normals --tile-size 256 --no-wireframe --json
```

Доступные режимы `--mode`: `clay`, `color`, `wireframe`, `normals`, `uv_checker`, `roughness`, `height`. По умолчанию рендерится сетка 2×2 (`front`, `side`, `top`, `persp`) с чистым полигональным каркасом (только рёбра `BMesh` без диагоналей триангуляции; отключается флагом `--no-wireframe`).

Скрипт [scripts/review.py](../scripts/review.py) автоматизирует вызов `describe`, `check`, `sheet --mode clay` и `sheet --mode color` в новый каталог вывода.

## 3. Проверка самого инструмента `zmodel`

Из каталога `tools/zmodel/`:

```powershell
blood check
blood lint
blood test
blood build -o Temp\zmodel.exe
```
