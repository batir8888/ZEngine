---
name: zengine-audio
description: "Подключай существующие аудиоассеты и диагностируй воспроизведение в игре ZEngine. Применяй для AudioSource, AudioListener, пространственного звука, AudioMixer, паузы и снапшотов."
---

# Звук в ZEngine

## Проследи путь от клипа до слушателя

Для каждого проблемного источника проверь `zengine -p <проект> scene get <объект> --component AudioSource --json`. Изучи `schema component AudioSource` для сериализованных полей и `schema api --filter AudioSource` для C#.

- В сцене ссылка на клип называется `clip`. Пример для существующего файла и компонента — `zengine -p $project scene component set Door AudioSource clip Assets/Audio/Door.wav --json`. Проверь GUID через повторный `scene get`. В C# типизированная ссылка — `clipAsset`.
- Движок выбирает первый включённый `AudioListener` на активном объекте. Если такого нет, он ищет камеру на активном объекте, отдавая предпочтение тегу `MainCamera`. При смене камеры проверь, где фактически остался слушатель.
- Проверь `AudioListener.volume`, `AudioListener.pause`, затем `mute`, `volume`, `playOnAwake` и `loop` источника. Установи, кто вызывает `Play()` или `PlayOneShot(clip, volumeScale)`. При частых звуках проверь лимит `maxRealVoices` (по умолчанию 32) и `priority`, где 0 — самый высокий приоритет.
- Для 3D проверь `spatialBlend`, `minDistance`, `maxDistance`, `rolloffMode` и `dopplerLevel` на одном маршруте слушателя. У `AudioReverbZone` имеет значение положение слушателя. Для UI проверь, сохраняется ли уровень при движении камеры.

## Различай уровни микшера

Создай `.mixer` через **Create → Audio Mixer** в редакторе и назначь в **Project Settings → Audio**, если проекту нужен новый микшер. CLI `asset create` не содержит типа mixer. Поле `AudioSource.group` должно совпасть с именем группы.

```csharp
AudioMixer.SetVolume("SFX", 0.5f);
bool changed = AudioMixer.SetFloat("SFX.volume", -6f);
bool started = AudioMixer.TransitionToSnapshot("Paused", 0.25f);
```

Это независимые операции. `SetVolume` задаёт линейный множитель поверх микшера. `SetFloat` для ключа `Group.volume` принимает дБ. Используй один регулятор на одну пользовательскую настройку. Для параметра эффекта проверь экспортированное имя или ключ вида `Music.0.cutoff` через `GetFloat`. При `false` проверь регистрацию параметра или снапшота.

## Подтверди результат

Проверь запуск, паузу и возобновление. Обнуление `Time.timeScale` само по себе не ставит звук на паузу. Если звук мира должен замолчать, управляй `AudioListener.pause` и проверь `ignoreListenerPause` у источников меню. При возврате восстанови прежнее состояние слушателя, пользовательский уровень и снапшот.

В `run --headless --frames 180` звук по умолчанию выключен. Для проверки аудиотракта добавь `--audio`. В браузере начни с пользовательского клика или клавиши. Отдельно укажи, что удалось установить по журналу и состоянию `isPlaying`, а что проверено прослушиванием.
