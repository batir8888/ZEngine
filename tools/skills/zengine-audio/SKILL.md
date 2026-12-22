---
name: zengine-audio
description: Звуковая подсистема ZEngine (cpal + symphonia): AudioSource, AudioListener, 2D/3D пространственный звук, затухание, эффект Доплера, приоритеты и виртуальные голоса, зоны реверберации AudioReverbZone, ассеты микшера .mixer (группы, эффекты, снапшоты, экспортируемые параметры) и настройки импорта аудио. Применяй при добавлении звуков, музыки и микширования.
---

# Звук в ZEngine

Аудиосистема (`zengine-audio`) работает поверх `cpal` и `symphonia` (WAV, MP3, FLAC, OGG Vorbis и Opus).

## `AudioSource` и `AudioListener`

- На главной камере держи один `AudioListener`: `AudioListener.volume` (мастер-громкость 0..1), `AudioListener.pause` (глобальная пауза всех источников, кроме `ignoreListenerPause`).
- На `AudioSource`:
  - назначение клипа: `clipAsset` (`AudioClip`);
  - управление: `Play()`, `Pause()`, `UnPause()`, `Stop()`, `time`, `isPlaying`, `mute`, `ignoreListenerPause`;
  - одноразовые эффекты: `PlayOneShot(clip, volumeScale)`, `AudioSource.PlayClipAtPoint(clip, position, volume)`;
  - 3D-пространство: `rolloffMode` (`AudioRolloffMode`: `Logarithmic`, `Linear`, `Custom`), `dopplerLevel`, `priority` (0 — самый важный; источники сверх лимита реальных голосов становятся виртуальными).
- `AudioReverbZone`: добавляет реверберацию, когда `AudioListener` находится внутри зоны.

## Микшер (`.mixer`, `AudioMixer`)

- Создаётся через **Create → Audio Mixer** или `zengine asset create`, назначается в **Project Settings → Audio** и на источниках.
- Иерархия групп с громкостью (дБ), эффектами (НЧ/ВЧ-фильтры, эхо, реверберация, дисторшн, параметрический эквалайзер), снапшотами и экспортируемыми параметрами.
- Из C#:
  - `AudioMixer.TransitionToSnapshot("Paused", 0.5f)` — плавный переход между снапшотами;
  - `AudioMixer.SetFloat("MusicCutoff", 800f)` — изменение экспортированного параметра или ключа вида `"Music.volume"` / `"Music.0.cutoff"`.
- Ограничение: посылов/возвратов (sends/returns) между группами нет.

## Импорт и особенности запуска

- Настройки импорта `.meta`: режим загрузки (`Decompress On Load`, `Compressed In Memory`, `Streaming`) и `Force To Mono` (меняются в Inspector или через `zengine asset import-settings set`).
- В headless-прогонах (`zengine run --headless`, `bench run`) звук по умолчанию выключен (`--no-audio`); для проверки со звуком передай `--audio`.
- В веб-сборках браузер разрешает запуск звука только после первого клика или нажатия клавиши пользователя.
- Подробности: `tools/apidocs/guides/Guide-Graphics.md` (раздел «Звук») и `docs/COVERAGE.md` (раздел 4.11).
