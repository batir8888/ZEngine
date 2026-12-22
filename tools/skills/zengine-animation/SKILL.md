---
name: zengine-animation
description: Анимация в ZEngine: клипы .anim, Animator и контроллеры .controller (параметры, слои Override/Additive, деревья смешивания 1D/2D Freeform, события), SkinnedMeshRenderer (кости, блендшейпы/морфы, субмеши), Playables (ZEngine.Playables / ZEngine.Animations) и Timeline (.timeline, PlayableDirector, дорожки, маркеры). Применяй при настройке персонажей, кат-сцен и процедурной анимации свойств.
---

# Анимация, Playables и Timeline в ZEngine

Система анимации (`zengine-anim`) работает поверх `describe`-архива компонентов: клипом `.anim` можно анимировать `Transform`, `GameObject.active` и любое числовое свойство любого компонента.

## Клипы и `Animator`

- `.anim`: кривые свойств (`Smooth`, `Linear`, `Constant`) с путём объекта относительно корня, именем компонента и свойством, плюс события анимации (вызывают метод скрипта с `AnimationEvent`, `string`, `float`, `int` или без аргументов).
- `.controller`: состояния, параметры (`Float`, `Int`, `Bool`, `Trigger`), переходы (условия, exit time, затухание, `Any State`), дополнительные слои (вес, маска по путям, `Override`/`Additive`) и деревья смешивания 1D / 2D Freeform.
- Из C#: `anim.SetFloat/SetInt/SetBool/SetTrigger`, `anim.SetLayerWeight(layer, w)`, `anim.Play(state, layer, normalizedTime)`.
- В редакторе: окна **Animation** (dope sheet, кривые, предпросмотр с восстановлением сцены) и **Animator** (граф состояний).
- Ограничения: без подавтоматов, root motion, гуманоидного ретаргетинга и редактирования касательных в окне Animation.

## Скелетные меши и морфы (`SkinnedMeshRenderer`)

- Импорт glTF 2.0 / GLB, FBX (`ufbx`) и `.zmodel`: иерархия костей, GPU-скиннинг в вершинном шейдере, GPU-морфинг (до 64 blend shapes через compute-шейдер `CSMorph`; CPU-путь для `VertexDeformer`/`Cloth` и WebGL 2).
- C# API на `SkinnedMeshRenderer`:
  - `bones`, `subMeshCount`, `Get/SetSubMeshVisible`, `Get/SetSubMeshMaterial`, `Get/SetSubMeshColor`;
  - `blendShapeCount`, `GetBlendShapeName/Index`, `Get/SetBlendShapeWeight(s)`;
  - вершинный деформер: `SetDeformer`, `SetDeformerOffsets`, `ClearDeformer`, `deformerNodeCount`, `GetVertices/Normals/Triangles`.
- С симуляцией ткани `Cloth` деформеры складываются автоматически (см. `$zengine-physics`).

## Playables и Timeline

- `ZEngine.Playables` + `ZEngine.Animations` + `ZEngine.Audio`: `PlayableGraph` (`GameTime`/`Unscaled`/`Manual`, `Play`/`Stop`/`Evaluate`, `Connect`/`Disconnect`), `AnimationClipPlayable`, `AnimationMixerPlayable`, `AnimationLayerMixerPlayable`, `AnimationPlayableOutput` (приостанавливает собственный контроллер `Animator`), `AudioClipPlayable`, `ScriptPlayable<T>` / `PlayableBehaviour`.
- `ZEngine.Timeline`: ассет `.timeline` и компонент `PlayableDirector` (`playOnAwake`, режимы `Hold`/`Loop`/`None`, привязки, `Play`/`Pause`/`Resume`/`Stop`/`Evaluate`).
- Дорожки: `Animation` (clip in, скорость, ease in/out, автоматический кросс-фейд при наложении), `Audio`, `Activation`, `Control` (объекты, частицы, вложенные директоры), `Signal` (маркеры), а также свои дорожки из C# (`TrackAsset` + `[TrackClipType]` / `[TrackBindingType]`).
- Ограничения: без записи анимации прямо в Timeline, вложенных под-таймлайнов и событий анимации из `PlayableGraph`.

## Проверка

- Осматривай позы и клипы `.zmodel` до экспорта через `zengine model sheet Model.zmodel pose.png --opts '{"clip":"Walk","time":0.3}'` (в живом редакторе `--mode pbr`).
- В рантайме проверяй переходы `Animator` и `PlayableDirector` через `zengine run --remote` + `player step` / `player screenshot` или Play Mode тесты.
- Подробности: `docs/SCRIPTING.md`, `tools/apidocs/guides/Guide-Graphics.md` и `docs/COVERAGE.md` (раздел 4.9).
