# Changelog

## 1.1.0

- Ephemeral X25519 + HKDF-SHA256 + AES-256-GCM UDP encryption (`EncryptUdp = true` by default) with 64-packet anti-replay window and handshake MAC authentication.
- Automatic reconnect with exponential backoff, heartbeat timeout detection, and full channel/mute/position restoration (`AutoReconnect`, `Reconnecting`, `Reconnected`).
- Zero-allocation microphone input DSP preprocessor (`VoiceInputPreprocessor`: 80 Hz high-pass filter + soft limiter).

## 1.0.0

- Initial release of `com.zengine.voice` for ZEngine 0.6.0.
- Vivox-style signed access tokens (`HMAC-SHA256`) compatible with `services/zengine-voice` (Blood).
- Binary `ZV01` protocol over UDP (Windows/Linux) and WebSocket (Web player and native).
- Pure C# `IMA-ADPCM` (16/24 kHz) and `PCM16` codecs with extensible `IVoiceCodec`.
- Voice Activity Detection (VAD), Push-to-Talk (PTT), microphone device selection, mute, deafen, and per-participant volume/mute.
- Adaptive jitter buffer with sequence reordering and packet loss concealment.
- 3D proximity voice via `AudioSource` live streams (spatialization, rolloff, Doppler, reverb zones, mixer groups) plus Global, Team, and Radio channels.
