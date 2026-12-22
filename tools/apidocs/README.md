# Генератор вики «C# Scripting API»

Собирает страницы вики (`zengine.wiki.git`) из публичного API `ZEngine.dll`.

* `apidump/` — консольная утилита: выгружает публичное API `ZEngine.dll` в `api.json`. Сам дамп живёт в `ZEngine.dll`
  (`ZEngine.ApiDump`), его же выдаёт `zengine schema api` — форматы совпадают.
* `desc/*.md` — описания типов и членов, примеры (источник правды для текстов справочника).
* `guides/*.md` — руководства и главная страница (`[[Тип]]`, `[[Страница|Текст]]` — ссылки на страницы вики).
* `gen_wiki.py` — собирает все страницы в указанную папку.
* `check_examples.py`, `check_md.py` — компилируют примеры кода из `desc/` и `guides/` против `ZEngine.dll`.
* `chk_links.py` — проверяет внутренние ссылки готовой вики.

## Пересборка

```bash
# 1. свежая сборка движка и выгрузка API
dotnet build managed/ZEngine -c Release -o tools/apidocs/zenginedll
dotnet build tools/apidocs/apidump -c Release -o tools/apidocs/apidump/out
dotnet tools/apidocs/apidump/out/apidump.dll tools/apidocs/zenginedll/ZEngine.dll tools/apidocs/api.json

# 2. проверка примеров (по одной группе: core math physics render modules uielements editor)
python -I tools/apidocs/check_examples.py tools/apidocs/desc/core.md
python -I tools/apidocs/check_md.py

# 3. генерация страниц и проверка ссылок
python -I tools/apidocs/gen_wiki.py ../repos/zengine.wiki
python -I tools/apidocs/chk_links.py ../repos/zengine.wiki
```

По умолчанию ссылки используют формат GitFlic `https://gitflic.ru/project/batir2006/zengine/wiki/page?file=<Page>.md` (GitFlic не поддерживает относительные и корневые пути со страницы `/wiki` без слэша на конце); для другой вики переопределите `ZENGINE_WIKI_PREFIX` (например, пустую строку) и `ZENGINE_WIKI_EXT` (например, пустую строку или `.md`).

Формат файлов `desc/*.md`: `@@ Namespace.Type`, затем `summary:`, `remarks:`, `example:` (с блоком ```` ```csharp ````)
и `members:` со строками `Имя: описание`. Строки `#` — комментарии с сигнатурами; `mkskel.py` создаёт заготовки
для новых типов (пишет в `desc_new/`, чтобы не затереть заполненные файлы). Если у типа появились новые члены, генератор в конце напишет, сколько членов осталось без описания.
