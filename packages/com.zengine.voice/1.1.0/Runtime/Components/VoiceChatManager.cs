using System;
using System.Net;
using ZEngine;

namespace ZEnginePackages.Voice
{
    /// <summary>
    /// Drop-in scene manager for ZEngine Voice (Vivox-style client connected to the Blood voice service).
    /// Handles connection, 3D listener position updates, Push-to-Talk / VAD and channel switching.
    /// </summary>
    public sealed class VoiceChatManager : MonoBehaviour
    {
        public static VoiceChatManager? Instance { get; private set; }

        public string serverHost = "127.0.0.1";
        public int udpPort = 7878;
        public string webSocketUrl = "ws://127.0.0.1:7879/voice";
        public bool preferWebSocket = false;
        public bool encryptUdp = true;
        public bool autoReconnect = true;
        public string authToken = "zengine-dev-voice-secret";
        public string userId = "player-1";
        public string displayName = "Player 1";

        public string proximityChannel = "world";
        public float proximityMaxDistance = 35f;
        public string radioChannel = "";
        public string voiceMixerGroup = "Voice";
        public string radioMixerGroup = "Radio";

        public VoiceTransmissionMode transmissionMode = VoiceTransmissionMode.PushToTalk;
        public KeyCode pushToTalkKey = KeyCode.V;
        public KeyCode radioPushToTalkKey = KeyCode.B;
        public float vadThresholdDb = -42f;
        public bool connectOnStart = true;

        public VoiceClient Client { get; private set; } = new();

        void Awake()
        {
            Instance = this;
        }

        void Start()
        {
            if (connectOnStart) ConnectNow();
        }

        public void ConnectNow()
        {
            Client.TransmissionMode = transmissionMode;
            Client.Vad.ThresholdDb = vadThresholdDb;

            IPEndPoint? udp = IPAddress.TryParse(serverHost, out var ip) ? new IPEndPoint(ip, udpPort) : null;
            Uri? ws = Uri.TryCreate(webSocketUrl, UriKind.Absolute, out var parsed) ? parsed : null;

            Client.Connect(new VoiceConnectionConfig
            {
                UdpEndPoint = udp,
                WebSocketUri = ws,
                PreferWebSocket = preferWebSocket,
                EncryptUdp = encryptUdp,
                AutoReconnect = autoReconnect,
                Token = authToken,
                UserId = userId,
                DisplayName = displayName,
                VoiceMixerGroup = voiceMixerGroup,
                RadioMixerGroup = radioMixerGroup,
            });

            if (!string.IsNullOrEmpty(proximityChannel))
            {
                Client.JoinChannel(proximityChannel, VoiceChannelKind.Positional, proximityMaxDistance);
                Client.ActiveTransmitChannel = proximityChannel;
            }
            if (!string.IsNullOrEmpty(radioChannel))
                Client.JoinChannel(radioChannel, VoiceChannelKind.Radio, 0f);
        }

        void Update()
        {
            Client.TransmissionMode = transmissionMode;
            Client.Vad.ThresholdDb = vadThresholdDb;

            bool radioHeld = !string.IsNullOrEmpty(radioChannel) && Input.GetKey(radioPushToTalkKey);
            bool pttHeld = Input.GetKey(pushToTalkKey);
            if (radioHeld)
            {
                Client.ActiveTransmitChannel = radioChannel;
                Client.PushToTalkActive = true;
            }
            else
            {
                if (!string.IsNullOrEmpty(proximityChannel))
                    Client.ActiveTransmitChannel = proximityChannel;
                Client.PushToTalkActive = pttHeld;
            }

            Client.UpdateListenerPosition(transform.position);
            Client.Update();
        }

        void OnDestroy()
        {
            Client.Dispose();
            if (Instance == this) Instance = null;
        }
    }

    /// <summary>
    /// Attach alongside an <see cref="AudioSource"/> on a remote player's GameObject to play their 3D proximity voice.
    /// </summary>
    public sealed class VoiceSpeaker : MonoBehaviour
    {
        public string userId = "";
        public float minDistance = 1.5f;
        public float maxDistance = 35f;

        AudioSource? _source;
        string _boundUserId = "";

        void Start()
        {
            _source = GetComponent<AudioSource>();
            if (_source != null)
            {
                _source.playOnAwake = false;
                _source.spatialBlend = 1f;
                _source.minDistance = minDistance;
                _source.maxDistance = maxDistance;
            }
            BindIfReady();
        }

        void Update()
        {
            if (!string.Equals(_boundUserId, userId, StringComparison.Ordinal))
                BindIfReady();
        }

        void BindIfReady()
        {
            if (_source == null || VoiceChatManager.Instance == null) return;
            if (!string.IsNullOrEmpty(_boundUserId))
                VoiceChatManager.Instance.Client.UnbindParticipantAudioSource(_boundUserId);
            _boundUserId = userId;
            if (!string.IsNullOrEmpty(_boundUserId))
                VoiceChatManager.Instance.Client.BindParticipantAudioSource(_boundUserId, _source);
        }

        void OnDestroy()
        {
            if (!string.IsNullOrEmpty(_boundUserId) && VoiceChatManager.Instance != null)
                VoiceChatManager.Instance.Client.UnbindParticipantAudioSource(_boundUserId);
        }
    }
}
