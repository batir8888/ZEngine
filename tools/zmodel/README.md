# ZModel

Самостоятельный headless-инструмент 3D-моделирования и PBR-текстурирования на языке **Blood**, вынесенный из движка ZEngine.

- **Исходный формат:** `.zmodel` (JSON с полигональными частями, слоями материалов, встроенными PNG-текстурами и опциональным рецептом).
- **Декларативные рецепты:** JSON-рецепты воспроизводимого моделирования и текстурирования.
- **Обмен с движком:** стандартный бинарный glTF 2.0 (`.glb`) с преобразованием систем координат (левосторонняя Y-up ZModel/ZEngine ↔ правосторонняя Y-up glTF) и встроенными PBR-текстурами.
- **Осмотр без GPU:** встроенный CPU-рендер многоракурсных контакт-листов (`clay`, `color`, `wireframe`, `normals`, `uv_checker`, `roughness`, `height`) и автоматические топологические проверки (`check`, `describe`).

## Сборка и запуск

```powershell
blood check
blood lint
blood test
blood build -o zmodel.exe
```

## Команды CLI

```powershell
zmodel new <out.zmodel> [--primitive cube|quadsphere|uv_sphere|cylinder|cone|torus|plane] [--name NAME]
zmodel build <recipe.json> <out.zmodel> [--export-glb out.glb] [--sheet sheet.png] [--check] [--json]
zmodel op <model.zmodel> <step.json | @file.json> [--json]
zmodel validate-recipe <recipe.json> [--json]
zmodel describe <model.zmodel> [--json]
zmodel check <model.zmodel> [--max-tris N] [--open] [--json]
zmodel uv <model.zmodel> [--method box|planar_x|planar_y|planar_z|cylindrical|spherical|lscm] [--margin N] [--size N] [--json]
zmodel tex <model.zmodel> <proc|photo-normal> [options] [--json]
zmodel bake <model.zmodel> --low PART --high PART --maps normal,ao,curvature,height,thickness [--size N] [--embed] [--json]
zmodel paint <model.zmodel> <stroke.json | @file.json> [--json]
zmodel sheet <model.zmodel> <out.png> [--mode clay|color|wireframe|normals|uv_checker|roughness|height] [--tile-size N] [--no-wireframe] [--json]
zmodel export <model.zmodel> <out.glb> [--json]
zmodel import <src.glb> <out.zmodel> [--json]
zmodel schema [--json]
```

## Структура проекта

- `geom/` — математика, `BMesh`, примитивы, селекторы, полигональные операции, `TriBvh`, UV-развёртка и упаковка островов.
- `tex/` — PBR-буферы и сэмплирование, бесшовные процедурные текстуры (`noise`), генерация карт нормалей 1:1 по изображению (`photo_normal`), проекции (triplanar/planar/box/cylindrical), запекание карт (`bake`), 3D/2D покраска кистью (`paint`) и стек слоёв материалов (`material_stack`).
- `doc.blood` — документ `.zmodel` (сериализация/десериализация JSON, base64 PNG-текстуры).
- `glb.blood` — экспорт и импорт glTF 2.0 Binary (`.glb`).
- `check.blood` — топологические и геометрические проверки меша и модели.
- `sheet.blood` — CPU-растеризатор и генератор многоракурсных контакт-листов PNG.
- `recipe.blood` — валидатор и исполнитель декларативных JSON-рецептов.
- `main.blood` — CLI-интерфейс `zmodel`.

Этапы дальнейшего полного переноса модулей из исходного Rust-стека описаны в [ROADMAP.md](ROADMAP.md).
