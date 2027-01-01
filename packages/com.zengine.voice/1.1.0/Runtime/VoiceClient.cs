using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;
using System.Security.Cryptography;
using ZEngine;

namespace ZEnginePackages.Voice
{
    public enum VoiceTransmissionMode
    {
        PushToTalk = 0,
        VoiceActivity = 1,
        AlwaysOn = 2,
        Muted = 3,
    }

    public sealed class VoiceConnectionConfig
    {
        /// <summary>Native UDP endpoint of the Blood voice service (used on Windows/Linux unless PreferWebSocket is true).</summary>
        public IPEndPoint? UdpEndPoint { get; set; } = new IPEndPoint(IPAddress.Loopback, 7878);
        /// <summary>WebSocket URI of the Blood voice service (automatically used on Web builds and when PreferWebSocket is true).</summary>
        public Uri? WebSocketUri { get; set; } = new Uri("ws://127.0.0.1:7879/voice");
        /// <summary>Forces WebSocket even on desktop platforms.</summary>
        public bool PreferWebSocket { get; set; }
        /// <summary>Enables ephemeral X25519 + HKDF-SHA256 + AES-256-GCM encryption on UDP sessions (default true).</summary>
        public bool EncryptUdp { get; set; } = true;
        /// <summary>Automatically reconnects and rejoins all channels after network drops or server restarts.</summary>
        public bool AutoReconnect { get; set; } = true;
        public double ReconnectInitialDelaySeconds { get; set; } = 1.0;
        public double ReconnectMaxDelaySeconds { get; set; } = 15.0;
        public double ConnectionTimeoutSeconds { get; set; } = 10.0;
        /// <summary>Applies an 80 Hz high-pass filter and soft limiter to microphone input.</summary>
        public bool EnableInputHighPass { get; set; } = true;
        /// <summary>Vivox-style signed access token (`VoiceToken.Create(...)`) or development shared secret.</summary>
        public string Token { get; set; } = "zengine-dev-voice-secret";
        public string UserId { get; set; } = "player";
        public string DisplayName { get; set; } = "Player";
        /// <summary>Capture &amp; transmit mono sample rate (16000 or 24000 recommended).</summary>
        public int SampleRate { get; set; } = 24000;
        /// <summary>Frame size in milliseconds (20 ms recommended -> 480 samples at 24 kHz).</summary>
        public int FrameMs { get; set; } = 20;
        /// <summary>Codec used for outgoing speech frames (defaults to IMA-ADPCM).</summary>
        public IVoiceCodec? Codec { get; set; }
        /// <summary>Optional device name from <see cref="Microphone.devices"/> (null = system default).</summary>
        public string? InputDevice { get; set; }
        /// <summary>Optional mixer group applied to non-radio AudioSources (e.g. "Voice").</summary>
        public string VoiceMixerGroup { get; set; } = "";
        /// <summary>Optional mixer group applied when speaking on a Radio channel (e.g. "Radio").</summary>
        public string RadioMixerGroup { get; set; } = "";
    }

    public sealed class VoiceChannelState
    {
        public uint ChannelId { get; internal set; }
        public string Name { get; internal set; } = "";
        public VoiceChannelKind Kind { get; internal set; }
        public float MaxDistance { get; internal set; }
        public bool Muted { get; internal set; }
        readonly Dictionary<uint, VoiceParticipantState> _participants = new();
        public IReadOnlyCollection<VoiceParticipantState> Participants => _participants.Values;
        internal Dictionary<uint, VoiceParticipantState> Map => _participants;
    }

    public sealed class VoiceParticipantState
    {
        public uint SessionId { get; internal set; }
        public string UserId { get; internal set; } = "";
        public string DisplayName { get; internal set; } = "";
        public bool IsMuted { get; internal set; }
        public bool IsSpeaking { get; internal set; }
        public float SpeakingLevel { get; internal set; }
        public float3 LastPosition { get; internal set; }
        public bool HasPosition { get; internal set; }
    }

    /// <summary>Abstraction over Microphone and AudioSource streaming so VoiceClient is testable without a native window.</summary>
    public interface IVoiceAudioBackend
    {
        string[] GetInputDevices();
        int StartMicrophone(string? deviceName, int sampleRate);
        void StopMicrophone();
        int ReadMicrophone(Span<float> destination);
        bool StartSpeakerStream(AudioSource source, int sampleRate);
        int PushSpeakerSamples(AudioSource source, ReadOnlySpan<float> samples);
        void StopSpeakerStream(AudioSource source);
        void ConfigureSpeaker(AudioSource source, VoiceChannelKind kind, float maxDistance, string mixerGroup);
    }

    /// <summary>Default audio backend wired directly into ZEngine's Microphone and 3D AudioSource live streams.</summary>
    public sealed class EngineVoiceAudioBackend : IVoiceAudioBackend
    {
        public string[] GetInputDevices() => Microphone.devices;
        public int StartMicrophone(string? deviceName, int sampleRate) => Microphone.Start(deviceName, sampleRate);
        public void StopMicrophone() => Microphone.Stop();
        public int ReadMicrophone(Span<float> destination) => Microphone.ReadSamples(destination);
        public bool StartSpeakerStream(AudioSource source, int sampleRate) => source.StartStream(sampleRate, 1);
        public int PushSpeakerSamples(AudioSource source, ReadOnlySpan<float> samples) => source.PushStreamSamples(samples);
        public void StopSpeakerStream(AudioSource source) => source.StopStream();

        public void ConfigureSpeaker(AudioSource source, VoiceChannelKind kind, float maxDistance, string mixerGroup)
        {
            source.spatialBlend = kind == VoiceChannelKind.Positional ? 1f : 0f;
            if (kind == VoiceChannelKind.Positional && maxDistance > 0f)
                source.maxDistance = maxDistance;
            if (!string.IsNullOrEmpty(mixerGroup))
                source.group = mixerGroup;
        }
    }

    /// <summary>
    /// Vivox-style voice client connecting ZEngine games to the Blood voice service.
    /// Supports ephemeral X25519 + AES-256-GCM UDP encryption, automatic reconnect with channel restoration,
    /// multi-channel routing, 3D proximity AudioSources, PTT and VAD.
    /// </summary>
    public sealed class VoiceClient : IDisposable
    {
        sealed class PeerPlayback
        {
            public readonly VoiceJitterBuffer Jitter;
            public AudioSource? BoundSource;
            public bool StreamStarted;
            public int StreamRate;
            public VoiceChannelKind LastChannelKind;
            public double LastPacketTime;
            public bool WasSpeaking;
            public float Level;
            public string UserId = "";

            public PeerPlayback(int maxFrameSamples)
            {
                Jitter = new VoiceJitterBuffer(capacityFrames: 16, targetDelayFrames: 3, maxFrameSamples: maxFrameSamples);
            }
        }

        sealed class DesiredChannel
        {
            public VoiceChannelKind Kind;
            public float MaxDistance;
            public bool Muted;
        }

        readonly IVoiceAudioBackend _audio;
        readonly Func<VoiceConnectionConfig, IVoiceTransport> _transportFactory;
        readonly Stopwatch _clock = Stopwatch.StartNew();
        readonly Dictionary<uint, VoiceChannelState> _channelsById = new();
        readonly Dictionary<string, VoiceChannelState> _channelsByName = new(StringComparer.Ordinal);
        readonly Dictionary<string, DesiredChannel> _desiredChannels = new(StringComparer.Ordinal);
        readonly Dictionary<uint, PeerPlayback> _peerPlayback = new();
        readonly Dictionary<string, AudioSource> _boundSourcesByUser = new(StringComparer.Ordinal);
        readonly Dictionary<string, float> _userVolumes = new(StringComparer.Ordinal);
        readonly HashSet<string> _locallyMutedUsers = new(StringComparer.Ordinal);

        readonly ImaAdpcmCodec _adpcmDecoder = new();
        readonly Pcm16Codec _pcmDecoder = new();
        readonly VoiceInputPreprocessor _inputDsp = new();
        IVoiceCodec _txCodec = new ImaAdpcmCodec();

        IVoiceTransport? _transport;
        VoiceConnectionConfig? _config;
        VoiceCryptoSession? _crypto;
        byte[]? _handshakePriv;
        byte[]? _handshakePub;
        bool _expectingEncryption;
        bool _disposed;
        bool _userDisconnected;
        bool _everConnected;
        bool _helloSent;
        double _connectStartTime;
        double _lastHelloTime;
        double _lastHeartbeatTime;
        double _lastServerActivityTime;
        double _lastPosSendTime;
        float3 _lastSentPos;
        bool _hasPendingPos;
        float3 _pendingPos;

        bool _reconnectScheduled;
        int _reconnectAttempt;
        double _nextReconnectTime;

        int _sampleRate = 24000;
        int _frameSamples = 480;
        float[] _micAccum = new float[4096];
        int _micAccumCount;
        float[] _micReadScratch = new float[2048];
        float[] _decodeScratch = new float[2880];
        float[] _playoutScratch = new float[2880];
        byte[] _txEncodeBuf = new byte[1200];
        byte[] _txPacketBuf = new byte[VoiceProtocol.MaxPacketBytes];
        byte[] _txSealedBuf = new byte[VoiceProtocol.MaxPacketBytes + 64];
        byte[] _rxOpenedBuf = new byte[VoiceProtocol.MaxPacketBytes];
        uint _txSeq;
        int _heartbeatIntervalMs = 3000;
        bool _micActive;

        public VoiceActivityDetector Vad { get; } = new();
        public VoiceTransmissionMode TransmissionMode { get; set; } = VoiceTransmissionMode.PushToTalk;
        public bool PushToTalkActive { get; set; }
        public bool InputMuted { get; set; }
        public bool Deafened { get; set; }
        public float InputGain { get; set; } = 1f;
        public float MasterOutputVolume { get; set; } = 1f;
        public string? ActiveTransmitChannel { get; set; }

        public uint SessionId { get; private set; }
        public bool IsConnected => SessionId != 0 && _transport is { IsClosed: false };
        public bool IsEncrypted => _crypto != null;
        public bool IsReconnecting => _reconnectScheduled;
        public bool IsTransmitting { get; private set; }
        public float LocalSpeakingLevel => Vad.Level;
        public IReadOnlyCollection<VoiceChannelState> Channels => _channelsById.Values;

        public event Action<uint>? Connected;
        public event Action? Disconnected;
        public event Action<int, double>? Reconnecting;
        public event Action<uint>? Reconnected;
        public event Action<VoiceChannelState>? ChannelJoined;
        public event Action<uint>? ChannelLeft;
        public event Action<uint, VoiceParticipantState>? ParticipantJoined;
        public event Action<uint, VoiceParticipantState>? ParticipantLeft;
        public event Action<string, bool>? ParticipantSpeakingChanged;
        public event Action<ushort, string>? ErrorReceived;
        /// <summary>Raised for every decoded audio frame (useful for custom mixing, lip-sync, or headless tests).</summary>
        public event Action<string, uint, ReadOnlyMemory<float>, float3, bool>? DecodedAudioReceived;

        public VoiceClient(
            IVoiceAudioBackend? audioBackend = null,
            Func<VoiceConnectionConfig, IVoiceTransport>? transportFactory = null)
        {
            _audio = audioBackend ?? new EngineVoiceAudioBackend();
            _transportFactory = transportFactory ?? CreateDefaultTransport;
        }

        static bool WillUseWebSocket(VoiceConnectionConfig cfg)
            => OperatingSystem.IsBrowser() || cfg.PreferWebSocket || cfg.UdpEndPoint == null;

        static IVoiceTransport CreateDefaultTransport(VoiceConnectionConfig cfg)
        {
            if (WillUseWebSocket(cfg))
            {
                if (cfg.WebSocketUri == null)
                    throw new InvalidOperationException("WebSocketUri is required for WebSocket voice transport.");
                return new WebSocketVoiceTransport(cfg.WebSocketUri);
            }
            return new UdpVoiceTransport(cfg.UdpEndPoint!);
        }

        public string[] GetInputDevices() => _audio.GetInputDevices();

        public void Connect(VoiceConnectionConfig config)
        {
            if (_disposed) throw new ObjectDisposedException(nameof(VoiceClient));
            Disconnect();

            _config = config ?? throw new ArgumentNullException(nameof(config));
            _userDisconnected = false;
            _everConnected = false;
            _reconnectScheduled = false;
            _reconnectAttempt = 0;
            _txCodec = config.Codec ?? new ImaAdpcmCodec();
            _sampleRate = Math.Clamp(config.SampleRate, 8000, 48000);
            int frameMs = Math.Clamp(config.FrameMs, 10, 60);
            _frameSamples = (_sampleRate * frameMs) / 1000;
            if (_frameSamples % 2 != 0) _frameSamples++;
            if (_micAccum.Length < _frameSamples * 8) _micAccum = new float[_frameSamples * 8];

            int actualSr = _audio.StartMicrophone(config.InputDevice, _sampleRate);
            if (actualSr > 0)
            {
                _sampleRate = actualSr;
                _frameSamples = (_sampleRate * frameMs) / 1000;
                if (_frameSamples % 2 != 0) _frameSamples++;
                _micActive = true;
            }
            _inputDsp.Configure(_sampleRate);
            _inputDsp.Reset();

            OpenTransportAttempt();
        }

        void OpenTransportAttempt()
        {
            if (_config == null) return;
            DisposeTransportAndCrypto();
            _transport = _transportFactory(_config);
            _helloSent = false;
            double now = _clock.Elapsed.TotalSeconds;
            _connectStartTime = now;
            _lastHelloTime = now - 10.0;
            _lastServerActivityTime = now;
            _micAccumCount = 0;
            _txSeq = 0;

            bool useWs = WillUseWebSocket(_config);
            _expectingEncryption = _config.EncryptUdp && !useWs;
            if (_expectingEncryption)
            {
                (_handshakePriv, _handshakePub) = VoiceX25519.GenerateKeyPair();
            }
            else
            {
                _handshakePriv = null;
                _handshakePub = null;
            }
        }

        public bool SetInputDevice(string? deviceName)
        {
            if (_config != null) _config.InputDevice = deviceName;
            _audio.StopMicrophone();
            int actual = _audio.StartMicrophone(deviceName, _sampleRate);
            _micActive = actual > 0;
            if (_micActive)
            {
                _sampleRate = actual;
                _inputDsp.Configure(_sampleRate);
            }
            return _micActive;
        }

        public void JoinChannel(string channelName, VoiceChannelKind kind = VoiceChannelKind.Positional, float maxDistance = 35f)
        {
            if (string.IsNullOrEmpty(channelName)) throw new ArgumentException("Channel name is required.", nameof(channelName));
            if (string.IsNullOrEmpty(ActiveTransmitChannel))
                ActiveTransmitChannel = channelName;

            if (!_desiredChannels.TryGetValue(channelName, out var desired))
            {
                desired = new DesiredChannel { Kind = kind, MaxDistance = maxDistance };
                _desiredChannels[channelName] = desired;
            }
            else
            {
                desired.Kind = kind;
                desired.MaxDistance = maxDistance;
            }

            if (IsConnected)
            {
                int len = VoiceProtocol.WriteJoinChannel(_txPacketBuf, SessionId, kind, maxDistance, channelName);
                SendSessionPacket(_txPacketBuf.AsSpan(0, len));
            }
        }

        public void LeaveChannel(string channelName)
        {
            _desiredChannels.Remove(channelName);
            if (_channelsByName.TryGetValue(channelName, out var ch) && IsConnected)
            {
                int len = VoiceProtocol.WriteLeaveChannel(_txPacketBuf, SessionId, ch.ChannelId);
                SendSessionPacket(_txPacketBuf.AsSpan(0, len));
            }
            if (string.Equals(ActiveTransmitChannel, channelName, StringComparison.Ordinal))
                ActiveTransmitChannel = null;
        }

        public void SetChannelMuted(string channelName, bool muted)
        {
            if (_desiredChannels.TryGetValue(channelName, out var desired))
                desired.Muted = muted;
            if (!_channelsByName.TryGetValue(channelName, out var ch)) return;
            ch.Muted = muted;
            if (IsConnected)
            {
                int len = VoiceProtocol.WriteSetMute(_txPacketBuf, SessionId, ch.ChannelId, muted);
                SendSessionPacket(_txPacketBuf.AsSpan(0, len));
            }
        }

        public void SetParticipantVolume(string userId, float volume)
        {
            if (string.IsNullOrEmpty(userId)) return;
            _userVolumes[userId] = Math.Clamp(volume, 0f, 2f);
        }

        public float GetParticipantVolume(string userId)
            => _userVolumes.TryGetValue(userId, out float v) ? v : 1f;

        public void SetParticipantMuted(string userId, bool muted)
        {
            if (string.IsNullOrEmpty(userId)) return;
            if (muted) _locallyMutedUsers.Add(userId);
            else _locallyMutedUsers.Remove(userId);
        }

        public bool IsParticipantMuted(string userId) => _locallyMutedUsers.Contains(userId);

        /// <summary>Binds a remote participant's speech to a 3D <see cref="AudioSource"/> on their player GameObject.</summary>
        public void BindParticipantAudioSource(string userId, AudioSource source)
        {
            if (string.IsNullOrEmpty(userId) || source == null) return;
            _boundSourcesByUser[userId] = source;
            foreach (var pb in _peerPlayback.Values)
            {
                if (string.Equals(pb.UserId, userId, StringComparison.Ordinal))
                {
                    if (pb.BoundSource != null && pb.StreamStarted && pb.BoundSource != source)
                        _audio.StopSpeakerStream(pb.BoundSource);
                    pb.BoundSource = source;
                    pb.StreamStarted = false;
                }
            }
        }

        public void UnbindParticipantAudioSource(string userId)
        {
            if (string.IsNullOrEmpty(userId)) return;
            if (_boundSourcesByUser.Remove(userId, out var src))
                _audio.StopSpeakerStream(src);
            foreach (var pb in _peerPlayback.Values)
            {
                if (string.Equals(pb.UserId, userId, StringComparison.Ordinal))
                {
                    pb.BoundSource = null;
                    pb.StreamStarted = false;
                }
            }
        }

        public void UpdateListenerPosition(float3 position)
        {
            _pendingPos = position;
            _hasPendingPos = true;
        }

        void SendSessionPacket(ReadOnlySpan<byte> plaintext)
        {
            if (_transport == null) return;
            if (_crypto != null)
            {
                int sealedLen = _crypto.Seal(plaintext, _txSealedBuf);
                _transport.Send(_txSealedBuf.AsSpan(0, sealedLen));
            }
            else
            {
                _transport.Send(plaintext);
            }
        }

        void TriggerDropAndScheduleReconnect(double now)
        {
            bool wasConnected = SessionId != 0;
            DisposeTransportAndCrypto();
            ResetSessionState();
            if (wasConnected) Disconnected?.Invoke();

            if (_config == null || !_config.AutoReconnect || _userDisconnected)
                return;

            _reconnectAttempt++;
            double baseDelay = Math.Max(0.1, _config.ReconnectInitialDelaySeconds);
            double maxDelay = Math.Max(baseDelay, _config.ReconnectMaxDelaySeconds);
            double exp = baseDelay * Math.Pow(2.0, Math.Min(_reconnectAttempt - 1, 8));
            double delay = Math.Min(maxDelay, exp);
            _reconnectScheduled = true;
            _nextReconnectTime = now + delay;
            Reconnecting?.Invoke(_reconnectAttempt, delay);
        }

        public void Update()
        {
            if (_disposed || _config == null || _userDisconnected) return;
            double now = _clock.Elapsed.TotalSeconds;

            if (_reconnectScheduled)
            {
                if (now < _nextReconnectTime) return;
                _reconnectScheduled = false;
                OpenTransportAttempt();
            }

            if (_transport == null) return;

            if (_transport.IsClosed)
            {
                TriggerDropAndScheduleReconnect(now);
                return;
            }

            // Detect silent UDP/NAT timeout or unresponsive server.
            double timeout = Math.Max(2.0, _config.ConnectionTimeoutSeconds);
            if (SessionId != 0 && now - _lastServerActivityTime > timeout)
            {
                TriggerDropAndScheduleReconnect(now);
                return;
            }
            if (SessionId == 0 && now - _connectStartTime > timeout)
            {
                TriggerDropAndScheduleReconnect(now);
                return;
            }

            // 1. Handshake (HELLO retry until WELCOME).
            if (SessionId == 0 && _transport.IsReady && (!_helloSent || now - _lastHelloTime >= 0.5))
            {
                ReadOnlySpan<byte> pub = _expectingEncryption && _handshakePub != null
                    ? _handshakePub.AsSpan()
                    : ReadOnlySpan<byte>.Empty;
                int len = VoiceProtocol.WriteHello(_txPacketBuf, _config.Token, _config.UserId, _config.DisplayName, pub);
                _transport.Send(_txPacketBuf.AsSpan(0, len));
                _helloSent = true;
                _lastHelloTime = now;
            }

            // 2. Drain incoming network packets.
            for (int i = 0; i < 128 && _transport.TryReceive(out byte[] pkt); i++)
            {
                ReadOnlyMemory<byte> plainMem;
                if (_crypto != null)
                {
                    // Anti-downgrade: once encrypted, reject any non-encrypted packet.
                    if (!_crypto.TryOpen(pkt, _rxOpenedBuf, out int plainLen))
                        continue;
                    byte[] copy = new byte[plainLen];
                    Buffer.BlockCopy(_rxOpenedBuf, 0, copy, 0, plainLen);
                    plainMem = copy;
                }
                else
                {
                    plainMem = pkt;
                }

                if (VoiceProtocol.TryParseServerMessage(plainMem, out var msg))
                {
                    _lastServerActivityTime = now;
                    HandleServerMessage(msg, now);
                }
            }

            if (SessionId == 0) return;

            // 3. Periodic heartbeat.
            if (now - _lastHeartbeatTime >= _heartbeatIntervalMs * 0.001)
            {
                uint ts = unchecked((uint)_clock.ElapsedMilliseconds);
                int len = VoiceProtocol.WriteHeartbeat(_txPacketBuf, SessionId, ts);
                SendSessionPacket(_txPacketBuf.AsSpan(0, len));
                _lastHeartbeatTime = now;
            }

            // 4. Throttled 3D position updates (~15 Hz or on meaningful movement).
            if (_hasPendingPos && now - _lastPosSendTime >= 0.066)
            {
                float dx = _pendingPos.x - _lastSentPos.x;
                float dy = _pendingPos.y - _lastSentPos.y;
                float dz = _pendingPos.z - _lastSentPos.z;
                if (dx * dx + dy * dy + dz * dz > 0.0004f || now - _lastPosSendTime >= 1.0)
                {
                    int len = VoiceProtocol.WritePosUpdate(_txPacketBuf, SessionId, _pendingPos.x, _pendingPos.y, _pendingPos.z);
                    SendSessionPacket(_txPacketBuf.AsSpan(0, len));
                    _lastSentPos = _pendingPos;
                    _lastPosSendTime = now;
                }
                _hasPendingPos = false;
            }

            // 5. Capture microphone -> DSP -> VAD/PTT -> Codec -> Encrypted/WS Send.
            ProcessOutgoingAudio();

            // 6. Drain jitter buffers into bound 3D AudioSources and update speaking indicators.
            ProcessIncomingPlayout(now);
        }

        void ProcessOutgoingAudio()
        {
            if (!_micActive || _config == null)
            {
                IsTransmitting = false;
                return;
            }

            while (true)
            {
                int space = _micAccum.Length - _micAccumCount;
                if (space <= 0) break;
                int want = Math.Min(space, _micReadScratch.Length);
                int got = _audio.ReadMicrophone(_micReadScratch.AsSpan(0, want));
                if (got <= 0) break;
                _micReadScratch.AsSpan(0, got).CopyTo(_micAccum.AsSpan(_micAccumCount, got));
                _micAccumCount += got;
            }

            VoiceChannelState? txChannel = null;
            if (!string.IsNullOrEmpty(ActiveTransmitChannel))
                _channelsByName.TryGetValue(ActiveTransmitChannel, out txChannel);
            if (txChannel == null)
            {
                foreach (var ch in _channelsById.Values) { txChannel = ch; break; }
            }

            float frameSec = (float)_frameSamples / _sampleRate;
            bool transmittedThisTick = false;

            while (_micAccumCount >= _frameSamples)
            {
                Span<float> frame = _micAccum.AsSpan(0, _frameSamples);
                _inputDsp.ProcessInPlace(frame, InputGain, _config.EnableInputHighPass);

                bool vadOpen = Vad.ProcessFrame(frame, frameSec);
                bool shouldSend = !InputMuted && txChannel != null && !txChannel.Muted && TransmissionMode switch
                {
                    VoiceTransmissionMode.PushToTalk => PushToTalkActive,
                    VoiceTransmissionMode.VoiceActivity => vadOpen,
                    VoiceTransmissionMode.AlwaysOn => true,
                    _ => false,
                };

                if (shouldSend && txChannel != null)
                {
                    int encodedLen = _txCodec.Encode(frame, _txEncodeBuf);
                    int pktLen = VoiceProtocol.WriteAudioUp(
                        _txPacketBuf,
                        SessionId,
                        txChannel.ChannelId,
                        unchecked(++_txSeq),
                        _txCodec.CodecId,
                        (ushort)_sampleRate,
                        (ushort)_frameSamples,
                        _txEncodeBuf.AsSpan(0, encodedLen));
                    SendSessionPacket(_txPacketBuf.AsSpan(0, pktLen));
                    transmittedThisTick = true;
                }

                int remain = _micAccumCount - _frameSamples;
                if (remain > 0)
                    Array.Copy(_micAccum, _frameSamples, _micAccum, 0, remain);
                _micAccumCount = remain;
            }

            IsTransmitting = transmittedThisTick;
        }

        void ProcessIncomingPlayout(double now)
        {
            foreach (var (peerId, pb) in _peerPlayback)
            {
                while (true)
                {
                    int count = pb.Jitter.Pop(_playoutScratch);
                    if (count <= 0) break;

                    if (Deafened || _locallyMutedUsers.Contains(pb.UserId))
                        continue;

                    float gain = MasterOutputVolume * GetParticipantVolume(pb.UserId);
                    if (MathF.Abs(gain - 1f) > 1e-4f)
                    {
                        for (int i = 0; i < count; i++)
                            _playoutScratch[i] = Math.Clamp(_playoutScratch[i] * gain, -1f, 1f);
                    }

                    if (pb.BoundSource == null && _boundSourcesByUser.TryGetValue(pb.UserId, out var bound))
                        pb.BoundSource = bound;

                    if (pb.BoundSource != null)
                    {
                        if (!pb.StreamStarted || pb.StreamRate != _sampleRate)
                        {
                            pb.StreamStarted = _audio.StartSpeakerStream(pb.BoundSource, pb.StreamRate > 0 ? pb.StreamRate : _sampleRate);
                        }
                        if (pb.StreamStarted)
                            _audio.PushSpeakerSamples(pb.BoundSource, _playoutScratch.AsSpan(0, count));
                    }
                }

                bool speaking = (now - pb.LastPacketTime) < 0.25 && !Deafened && !_locallyMutedUsers.Contains(pb.UserId);
                if (speaking != pb.WasSpeaking)
                {
                    pb.WasSpeaking = speaking;
                    UpdateParticipantSpeakingFlag(peerId, speaking, speaking ? pb.Level : 0f);
                    if (!string.IsNullOrEmpty(pb.UserId))
                        ParticipantSpeakingChanged?.Invoke(pb.UserId, speaking);
                }
            }
        }

        void UpdateParticipantSpeakingFlag(uint peerSessionId, bool speaking, float level)
        {
            foreach (var ch in _channelsById.Values)
            {
                if (ch.Map.TryGetValue(peerSessionId, out var p))
                {
                    p.IsSpeaking = speaking;
                    p.SpeakingLevel = level;
                }
            }
        }

        void HandleServerMessage(VoiceServerMessage msg, double now)
        {
            switch (msg.Type)
            {
                case VoiceServerMsgType.Welcome:
                {
                    if (_expectingEncryption)
                    {
                        if (!msg.IsEncrypted || msg.ServerPublicKey == null || msg.HandshakeMac == null ||
                            _handshakePriv == null || _handshakePub == null || _config == null)
                        {
                            ErrorReceived?.Invoke(2, "server did not complete UDP encryption handshake");
                            TriggerDropAndScheduleReconnect(now);
                            return;
                        }
                        var cs = VoiceCryptoSession.CompleteClientHandshake(
                            _config.Token,
                            msg.SessionId,
                            _handshakePriv,
                            _handshakePub,
                            msg.ServerPublicKey,
                            msg.HandshakeMac);
                        CryptographicOperations.ZeroMemory(_handshakePriv);
                        _handshakePriv = null;
                        _handshakePub = null;
                        if (cs == null)
                        {
                            ErrorReceived?.Invoke(2, "UDP handshake MAC or X25519 verification failed");
                            TriggerDropAndScheduleReconnect(now);
                            return;
                        }
                        _crypto?.Dispose();
                        _crypto = cs;
                    }

                    bool isReconnect = _everConnected;
                    _everConnected = true;
                    _reconnectAttempt = 0;
                    SessionId = msg.SessionId;
                    _heartbeatIntervalMs = Math.Max(500, (int)msg.HeartbeatMs);
                    _lastHeartbeatTime = now;
                    _lastServerActivityTime = now;
                    _lastPosSendTime = 0; // Force immediate position resend after connect/reconnect.

                    Connected?.Invoke(SessionId);
                    if (isReconnect) Reconnected?.Invoke(SessionId);

                    // Join (or automatically rejoin on reconnect) every desired channel.
                    foreach (var (name, desired) in _desiredChannels)
                    {
                        int len = VoiceProtocol.WriteJoinChannel(_txPacketBuf, SessionId, desired.Kind, desired.MaxDistance, name);
                        SendSessionPacket(_txPacketBuf.AsSpan(0, len));
                    }
                    break;
                }

                case VoiceServerMsgType.ChannelJoined:
                {
                    if (!_channelsById.TryGetValue(msg.ChannelId, out var ch))
                    {
                        ch = new VoiceChannelState();
                        _channelsById[msg.ChannelId] = ch;
                    }
                    ch.ChannelId = msg.ChannelId;
                    ch.Name = msg.ChannelName;
                    ch.Kind = msg.ChannelKind;
                    ch.MaxDistance = msg.MaxDistance;
                    _channelsByName[ch.Name] = ch;
                    ch.Map.Clear();
                    if (msg.Participants != null)
                    {
                        foreach (var p in msg.Participants)
                        {
                            ch.Map[p.SessionId] = new VoiceParticipantState
                            {
                                SessionId = p.SessionId,
                                UserId = p.UserId,
                                DisplayName = p.DisplayName,
                            };
                        }
                    }
                    if (_desiredChannels.TryGetValue(ch.Name, out var desired) && desired.Muted)
                    {
                        ch.Muted = true;
                        int len = VoiceProtocol.WriteSetMute(_txPacketBuf, SessionId, ch.ChannelId, true);
                        SendSessionPacket(_txPacketBuf.AsSpan(0, len));
                    }
                    ChannelJoined?.Invoke(ch);
                    break;
                }

                case VoiceServerMsgType.ChannelLeft:
                    if (_channelsById.Remove(msg.ChannelId, out var left))
                        _channelsByName.Remove(left.Name);
                    ChannelLeft?.Invoke(msg.ChannelId);
                    break;

                case VoiceServerMsgType.ParticipantEvent:
                    if (_channelsById.TryGetValue(msg.ChannelId, out var target))
                    {
                        if (msg.ParticipantEvent == VoiceParticipantEventKind.Joined)
                        {
                            var ps = new VoiceParticipantState
                            {
                                SessionId = msg.PeerSessionId,
                                UserId = msg.UserId,
                                DisplayName = msg.DisplayName,
                            };
                            target.Map[msg.PeerSessionId] = ps;
                            ParticipantJoined?.Invoke(msg.ChannelId, ps);
                        }
                        else if (msg.ParticipantEvent == VoiceParticipantEventKind.Left)
                        {
                            if (target.Map.Remove(msg.PeerSessionId, out var ps))
                                ParticipantLeft?.Invoke(msg.ChannelId, ps);
                            if (_peerPlayback.Remove(msg.PeerSessionId, out var pb) && pb.BoundSource != null && pb.StreamStarted)
                                _audio.StopSpeakerStream(pb.BoundSource);
                        }
                        else if (target.Map.TryGetValue(msg.PeerSessionId, out var ps))
                        {
                            ps.IsMuted = msg.ParticipantEvent == VoiceParticipantEventKind.Muted;
                        }
                    }
                    break;

                case VoiceServerMsgType.AudioDown:
                    HandleAudioDown(msg, now);
                    break;

                case VoiceServerMsgType.Error:
                    ErrorReceived?.Invoke(msg.ErrorCode, msg.ErrorMessage);
                    break;
            }
        }

        void HandleAudioDown(VoiceServerMessage msg, double now)
        {
            if (msg.FrameSamples == 0 || msg.FrameSamples > _decodeScratch.Length) return;
            IVoiceCodec decoder = msg.Codec == VoiceCodecId.Pcm16 ? _pcmDecoder : _adpcmDecoder;
            int decoded = decoder.Decode(msg.AudioPayload.Span, msg.FrameSamples, _decodeScratch);
            if (decoded <= 0) return;

            string userId = ResolveUserId(msg.ChannelId, msg.PeerSessionId);
            if (!_peerPlayback.TryGetValue(msg.PeerSessionId, out var pb))
            {
                pb = new PeerPlayback(Math.Max(960, (int)msg.FrameSamples)) { UserId = userId };
                _peerPlayback[msg.PeerSessionId] = pb;
            }
            if (!string.IsNullOrEmpty(userId)) pb.UserId = userId;
            pb.StreamRate = msg.SampleRate;
            pb.LastPacketTime = now;

            float sumSq = 0f;
            for (int i = 0; i < decoded; i++) sumSq += _decodeScratch[i] * _decodeScratch[i];
            pb.Level = Math.Clamp(MathF.Sqrt(sumSq / decoded) * 4f, 0f, 1f);

            var pos = new float3(msg.PosX, msg.PosY, msg.PosZ);
            if (_channelsById.TryGetValue(msg.ChannelId, out var ch))
            {
                if (ch.Map.TryGetValue(msg.PeerSessionId, out var p))
                {
                    p.HasPosition = msg.HasPosition;
                    p.LastPosition = pos;
                    p.SpeakingLevel = pb.Level;
                }
                if (pb.BoundSource == null && _boundSourcesByUser.TryGetValue(pb.UserId, out var bound))
                    pb.BoundSource = bound;
                if (pb.BoundSource != null && (!pb.StreamStarted || pb.LastChannelKind != ch.Kind))
                {
                    string mixerGroup = ch.Kind == VoiceChannelKind.Radio
                        ? (_config?.RadioMixerGroup ?? "")
                        : (_config?.VoiceMixerGroup ?? "");
                    _audio.ConfigureSpeaker(pb.BoundSource, ch.Kind, ch.MaxDistance, mixerGroup);
                    pb.LastChannelKind = ch.Kind;
                }
            }

            pb.Jitter.Push(msg.Sequence, _decodeScratch.AsSpan(0, decoded));

            if (DecodedAudioReceived != null)
            {
                float[] copy = new float[decoded];
                Array.Copy(_decodeScratch, copy, decoded);
                DecodedAudioReceived.Invoke(pb.UserId, msg.ChannelId, copy, pos, msg.HasPosition);
            }
        }

        string ResolveUserId(uint channelId, uint peerSessionId)
        {
            if (_channelsById.TryGetValue(channelId, out var ch) && ch.Map.TryGetValue(peerSessionId, out var p))
                return p.UserId;
            return $"session-{peerSessionId}";
        }

        void DisposeTransportAndCrypto()
        {
            _transport?.Dispose();
            _transport = null;
            _crypto?.Dispose();
            _crypto = null;
            if (_handshakePriv != null)
            {
                CryptographicOperations.ZeroMemory(_handshakePriv);
                _handshakePriv = null;
            }
            _handshakePub = null;
        }

        void ResetSessionState()
        {
            SessionId = 0;
            IsTransmitting = false;
            foreach (var pb in _peerPlayback.Values)
            {
                if (pb.BoundSource != null && pb.StreamStarted)
                    _audio.StopSpeakerStream(pb.BoundSource);
            }
            _peerPlayback.Clear();
            _channelsById.Clear();
            _channelsByName.Clear();
        }

        public void Disconnect()
        {
            _userDisconnected = true;
            _reconnectScheduled = false;
            _desiredChannels.Clear();
            if (_transport != null && SessionId != 0)
            {
                int len = VoiceProtocol.WriteGoodbye(_txPacketBuf, SessionId);
                SendSessionPacket(_txPacketBuf.AsSpan(0, len));
            }
            DisposeTransportAndCrypto();
            if (_micActive)
            {
                _audio.StopMicrophone();
                _micActive = false;
            }
            ResetSessionState();
        }

        public void Dispose()
        {
            if (_disposed) return;
            Disconnect();
            _disposed = true;
        }
    }
}
