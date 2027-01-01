# Голосовой чат ZEngine (Vivox-архитектура)

Голосовой чат ZEngine состоит из трёх слоёв:

1. **Нативный аудиослой движка** (`zengine-audio`, мост `zengine-engine`, `ZEngine.dll`, `ZEngine.Web`):
   - Захват микрофона `ZEngine.Microphone` (`cpal` на Windows/Linux, Web Audio `getUserMedia` + `AudioWorkletNode` с откатом на `ScriptProcessorNode` в Web, детерминированная инъекция сэмплов в headless-режиме).
   - Потоковые live-источники PCM на `AudioSource` (`StartStream`, `PushStreamSamples`, `StopStream`, `StreamBufferedFrames`, `IsStreamActive`) с нулевыми аллокациями на аудио-колбэке, плавным затуханием при underrun и полной поддержкой 3D-пространственного звука, затухания, эффекта Доплера, зон реверберации и групп `AudioMixer`.
2. **Отдельный голосовой сервис на языке Blood** (`services/zengine-voice`):
   - Работает независимо от игрового сервера (модель Vivox SFU).
   - Одновременно принимает **UDP** (нативные игроки Windows/Linux) и **WebSocket RFC 6455** (веб-плеер и нативные клиенты за строгим NAT/прокси) в едином неблокирующем цикле: игроки в браузере и на десктопе общаются в одних и тех же комнатах.
   - Проверяет подписанные `HMAC-SHA256` токены доступа (`v1.<payload>.<sig>`), ограничивает права (`join`/`speak`/`moderate`) и шаблоны каналов (`*`, `arena:*`).
   - Выполняет серверное пространственное отсечение для `Positional` (3D) каналов по `maxDistance`, поддерживает одновременное участие в нескольких каналах (`Global`, `Positional`, `Team`, `Radio`) и отдаёт HTTP-эндпоинты `GET /health` и `GET /stats`.
3. **Подключаемый пакет `com.zengine.voice`** (`packages/com.zengine.voice/1.1.0/`):
   - Бинарный протокол `ZV01`, генератор токенов `VoiceToken` (`HMAC-SHA256`, доступен и на сервере игры через `role: "shared"`) и эфемерное **X25519 + HKDF-SHA256 + AES-256-GCM** шифрование UDP с 64-пакетным anti-replay окном и проверкой подлинности обмена ключами (Perfect Forward Secrecy).
   - **Автопереподключение** с экспоненциальной задержкой, контролем таймаута heartbeat и автоматическим восстановлением всех каналов, mute-флагов и 3D-позиции.
   - Встроенные кодеки без C-зависимостей: `ImaAdpcmCodec` (16/24 кГц, 20 мс фреймы, ~65–98 кбит/с) и `Pcm16Codec` за общим интерфейсом `IVoiceCodec`.
   - `VoiceInputPreprocessor` (80 Гц high-pass + мягкий лимитер), `VoiceActivityDetector` (VAD в dBFS с шумовым гейтом и hangover), `VoiceJitterBuffer` (переупорядочивание по `seq` и PLC при потере пакетов), Push-to-Talk, выбор микрофона, mute, deafen, индивидуальная громкость и локальный mute участников.
   - Готовые компоненты сцены `VoiceChatManager` и `VoiceSpeaker` + пример `Samples~/Voice Demo`.

## Запуск и хостинг голосового сервиса (Blood)

### Локальный запуск

Требуется компилятор [Blood](https://github.com/anomalyco/blood) (`blood 0.0.29+`):

```powershell
cd services/zengine-voice
blood test
blood build -o ..\..\Temp\zengine-voice.exe
..\..\Temp\zengine-voice.exe --bind 127.0.0.1 --udp-port 7878 --ws-port 7879 --secret dev-secret
```

Для production-режима включайте `--require-tokens --require-udp-encryption` (отключает вход по голому секрету и отклоняет незашифрованные UDP-сессии) и выпускайте токены на игровом сервере через `VoiceToken.Create(secret, userId, "match:*", ttlSeconds: 3600)` или через CLI сервиса:

```powershell
.\Temp\zengine-voice.exe --mint-token --user alice --channel "match:*" --ttl 3600 --secret my-secret
```

### Продакшен-хостинг (Docker + Caddy / Nginx / systemd)

В каталоге [services/zengine-voice/deploy](../services/zengine-voice/deploy) лежат готовые конфиги деплоя:

- **Docker Compose + автоматический HTTPS/WSS через Caddy**:
  ```bash
  cd services/zengine-voice/deploy
  cp .env.example .env   # задайте VOICE_DOMAIN и стойкий ZENGINE_VOICE_SECRET
  docker compose up -d --build
  ```
  Наружу открываются только `7878/udp` (шифрованный X25519 + AES-256-GCM UDP для Windows/Linux) и `443/tcp` (`wss://voice.example.com/voice` для Web и клиентов за NAT). Эндпоинт `/stats` закрыт на уровне Caddy/Nginx.
- **Linux VPS без Docker**: `deploy/zengine-voice.service` (`systemd`) + `deploy/nginx.voice.conf` (или `deploy/Caddyfile`).

## Подключение в игре (пакет `com.zengine.voice`)

Добавьте пакет в `Packages/manifest.json` вашего проекта:

```json
{
  "dependencies": {
    "com.zengine.voice": "1.1.0"
  }
}
```

### Быстрый способ (компоненты сцены)

1. На объект менеджера или игрока-слушателя добавьте `VoiceChatManager`, укажите `serverHost`, `udpPort`, `webSocketUrl`, `authToken`, `userId`, `proximityChannel = "world"` и при необходимости `radioChannel = "squad-radio"`.
2. На префаб удалённого игрока добавьте `AudioSource` и `VoiceSpeaker` с его `userId`.
3. В микшере проекта (`Project Settings > Audio`) при желании заведите группы `"Voice"` и `"Radio"` (например, `Highpass` + `Lowpass` + лёгкий `Distortion` на `"Radio"`).

### Программный API (`VoiceClient`)

```csharp
using System;
using System.Net;
using ZEngine;
using ZEnginePackages.Voice;

var voice = new VoiceClient();
voice.Connect(new VoiceConnectionConfig
{
    UdpEndPoint = new IPEndPoint(IPAddress.Loopback, 7878),
    WebSocketUri = new Uri("ws://127.0.0.1:7879/voice"),
    Token = VoiceToken.Create(secret, myUserId, "*"),
    UserId = myUserId,
    DisplayName = "Alice",
    VoiceMixerGroup = "Voice",
    RadioMixerGroup = "Radio",
});

voice.JoinChannel("world", VoiceChannelKind.Positional, maxDistance: 35f);
voice.JoinChannel("squad-radio", VoiceChannelKind.Radio);
voice.ActiveTransmitChannel = "world";
voice.TransmissionMode = VoiceTransmissionMode.PushToTalk;

// Привязка 3D-звука игрока к AudioSource на его персонаже:
voice.BindParticipantAudioSource("bob", bobAudioSource);

// Каждый кадр:
voice.PushToTalkActive = Input.GetKey(KeyCode.V);
voice.UpdateListenerPosition(playerTransform.position);
voice.Update();
```

## Бинарный протокол `ZV01`

Заголовок каждого пакета (UDP-датаграммы или бинарного WebSocket-фрейма) — 6 байт: `"ZV01"` + `msg_type: u8` + `flags: u8`, все числа little-endian.

| Направление | Код | Сообщение | Назначение |
|---|---|---|---|
| C → S | `0x01` | `HELLO` | Авторизация (`token`, `user_id`, `display_name`) |
| C → S | `0x02` | `HEARTBEAT` | Поддержание сессии |
| C → S | `0x03` | `JOIN_CHANNEL` | Вход в канал (`Global`/`Positional`/`Team`/`Radio`, `max_distance`, имя) |
| C → S | `0x04` | `LEAVE_CHANNEL` | Выход из канала |
| C → S | `0x05` | `POS_UPDATE` | Обновление 3D-координат игрока (`x, y, z`) |
| C → S | `0x06` | `AUDIO_UP` | Закодированный речевой фрейм (`IMA-ADPCM` или `PCM16`) |
| C → S | `0x07` | `GOODBYE` | Корректное завершение сессии |
| C → S | `0x08` | `SET_MUTE` | Серверный mute в канале |
| S → C | `0x81` | `WELCOME` | Выдача `session_id` и интервала heartbeat |
| S → C | `0x82` | `PONG` | Ответ на heartbeat |
| S → C | `0x83` | `CHANNEL_JOINED` | Подтверждение входа и текущий состав канала |
| S → C | `0x84` | `CHANNEL_LEFT` | Подтверждение выхода |
| S → C | `0x85` | `PARTICIPANT_EVENT` | Вход, выход, mute/unmute участника |
| S → C | `0x86` | `AUDIO_DOWN` | Пересланный фрейм речи с `sender_session_id` и 3D-позицией |
| S → C | `0x87` | `ERROR` | Код и текст ошибки |
| C ↔ S | `0xFF` | `ENCRYPTED` | Зашифрованный конверт `AES-256-GCM` (`dir`, `session_id`, `counter`, ciphertext + 16 B tag) |
