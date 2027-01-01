# ZEngine Voice (`com.zengine.voice`)

Подключаемый пакет голосового чата для ZEngine в духе Vivox: отдельный голосовой сервис на языке Blood (`services/zengine-voice`) и клиентский SDK для игр на Windows, Linux и Web.

## Возможности

- **3D proximity voice через `AudioSource`**: речь игроков воспроизводится через потоковый live-источник `AudioSource` со всем 3D-позиционированием, затуханием, панорамированием, зонами реверберации и группами `AudioMixer` (например, `"Voice"` и `"Radio"`).
- **Многоканальная маршрутизация**: одновременное участие в каналах `Global`, `Positional` (3D с серверным отсечением по `maxDistance`), `Team` и `Radio`.
- **Управление вводом и выводом**: Push-to-Talk, VAD (активация по голосу с шумовым гейтом и hangover), выбор микрофона (`Microphone.devices`), mute, deafen, индивидуальная громкость и локальный mute участников.
- **Кодек без C-зависимостей**: встроенный `IMA-ADPCM` (16 / 24 кГц, ~65–98 кбит/с) и `PCM16` с интерфейсом `IVoiceCodec`.
- **Кроссплатформенный транспорт**: UDP на Windows/Linux и WebSocket в веб-плеере (и нативных сборках) — игроки в браузере и на десктопе слышат друг друга в одних и тех же комнатах.

## Быстрый старт

1. Запустите голосовой сервис на Blood:
   ```powershell
   cd services/zengine-voice
   blood run -- --udp-port 7878 --ws-port 7879 --secret dev-secret
   ```
2. Подключите пакет `com.zengine.voice` в `Packages/manifest.json` проекта.
3. Добавьте `VoiceChatManager` на объект менеджера в сцене и `VoiceSpeaker` (+ `AudioSource`) на префабы игроков.
