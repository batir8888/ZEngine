using System;
using System.Collections.Generic;
using System.Security.Cryptography;
using System.Text;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEnginePackages.Voice
{
    public enum VoiceChannelKind : byte
    {
        Global = 0,
        Positional = 1,
        Team = 2,
        Radio = 3,
    }

    public enum VoiceCodecId : byte
    {
        ImaAdpcm = 1,
        Pcm16 = 2,
    }

    public enum VoiceParticipantEventKind : byte
    {
        Joined = 1,
        Left = 2,
        Muted = 3,
        Unmuted = 4,
    }

    [Flags]
    public enum VoicePermissions : uint
    {
        None = 0,
        Join = 1,
        Speak = 2,
        Moderate = 4,
        All = Join | Speak | Moderate,
    }

    public readonly struct VoiceParticipantInfo
    {
        public readonly uint SessionId;
        public readonly string UserId;
        public readonly string DisplayName;

        public VoiceParticipantInfo(uint sessionId, string userId, string displayName)
        {
            SessionId = sessionId;
            UserId = userId;
            DisplayName = displayName;
        }
    }

    /// <summary>
    /// Vivox-style signed access token generator and verifier (`v1.&lt;payload_b64url&gt;.&lt;hmac_sha256_b64url&gt;`),
    /// byte-for-byte compatible with the Blood voice service (`services/zengine-voice/auth.blood`).
    /// </summary>
    public static class VoiceToken
    {
        public static string Create(
            string secret,
            string userId,
            string channelPattern = "*",
            long ttlSeconds = 3600,
            VoicePermissions permissions = VoicePermissions.All,
            long? nowUnixSeconds = null)
        {
            if (string.IsNullOrEmpty(secret)) throw new ArgumentException("Secret is required.", nameof(secret));
            if (string.IsNullOrEmpty(userId)) throw new ArgumentException("UserId is required.", nameof(userId));
            string pattern = string.IsNullOrEmpty(channelPattern) ? "*" : channelPattern;
            long now = nowUnixSeconds ?? DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            long expires = ttlSeconds <= 0 ? 0 : now + ttlSeconds;
            string payload = $"{userId}|{pattern}|{expires}|{(uint)permissions}";
            string payloadB64 = Base64UrlEncode(Encoding.UTF8.GetBytes(payload));
            byte[] signingInput = Encoding.UTF8.GetBytes($"ZV01-TOKEN:{payloadB64}");
            byte[] sig = HMACSHA256.HashData(Encoding.UTF8.GetBytes(secret), signingInput);
            return $"v1.{payloadB64}.{Base64UrlEncode(sig)}";
        }

        public static bool Verify(
            string secret,
            string token,
            string expectedUserId,
            long? nowUnixSeconds = null)
        {
            if (string.IsNullOrEmpty(secret) || string.IsNullOrEmpty(token) || !token.StartsWith("v1.", StringComparison.Ordinal))
                return false;
            string[] parts = token.Split('.');
            if (parts.Length != 3) return false;
            byte[] sig;
            try { sig = Base64UrlDecode(parts[2]); }
            catch { return false; }
            byte[] signingInput = Encoding.UTF8.GetBytes($"ZV01-TOKEN:{parts[1]}");
            byte[] expectedSig = HMACSHA256.HashData(Encoding.UTF8.GetBytes(secret), signingInput);
            if (!CryptographicOperations.FixedTimeEquals(sig, expectedSig)) return false;
            string payload;
            try { payload = Encoding.UTF8.GetString(Base64UrlDecode(parts[1])); }
            catch { return false; }
            string[] fields = payload.Split('|');
            if (fields.Length != 4) return false;
            if (fields[0] != "*" && !string.Equals(fields[0], expectedUserId, StringComparison.Ordinal)) return false;
            if (!long.TryParse(fields[2], out long exp)) return false;
            long now = nowUnixSeconds ?? DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            if (exp != 0 && now > exp) return false;
            return uint.TryParse(fields[3], out _);
        }

        static string Base64UrlEncode(byte[] bytes)
        {
            return Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');
        }

        static byte[] Base64UrlDecode(string s)
        {
            string b64 = s.Replace('-', '+').Replace('_', '/');
            int rem = b64.Length % 4;
            if (rem == 2) b64 += "==";
            else if (rem == 3) b64 += "=";
            return Convert.FromBase64String(b64);
        }
    }

    public enum VoiceServerMsgType : byte
    {
        None = 0,
        Welcome = 129,
        Pong = 130,
        ChannelJoined = 131,
        ChannelLeft = 132,
        ParticipantEvent = 133,
        AudioDown = 134,
        Error = 135,
    }

    public struct VoiceServerMessage
    {
        public VoiceServerMsgType Type;
        public uint SessionId;
        public ushort HeartbeatMs;
        public uint ClientTimeMs;
        public uint ServerTimeMs;
        public bool IsEncrypted;
        public byte[]? ServerPublicKey;
        public byte[]? HandshakeMac;
        public uint ChannelId;
        public VoiceChannelKind ChannelKind;
        public float MaxDistance;
        public string ChannelName;
        public List<VoiceParticipantInfo>? Participants;
        public VoiceParticipantEventKind ParticipantEvent;
        public uint PeerSessionId;
        public string UserId;
        public string DisplayName;
        public uint Sequence;
        public VoiceCodecId Codec;
        public ushort SampleRate;
        public ushort FrameSamples;
        public bool HasPosition;
        public float PosX, PosY, PosZ;
        public ReadOnlyMemory<byte> AudioPayload;
        public ushort ErrorCode;
        public string ErrorMessage;
    }

    /// <summary>Binary ZV01 wire protocol shared between UDP datagrams and WebSocket binary frames.</summary>
    public static class VoiceProtocol
    {
        public const byte Magic0 = (byte)'Z';
        public const byte Magic1 = (byte)'V';
        public const byte Magic2 = (byte)'0';
        public const byte Magic3 = (byte)'1';
        public const int HeaderLength = 6;
        public const int MaxPacketBytes = 1400;

        public const byte FlagEncrypted = 1;
        public const byte MsgEncrypted = 255;

        public const byte MsgHello = 1;
        public const byte MsgHeartbeat = 2;
        public const byte MsgJoinChannel = 3;
        public const byte MsgLeaveChannel = 4;
        public const byte MsgPosUpdate = 5;
        public const byte MsgAudioUp = 6;
        public const byte MsgGoodbye = 7;
        public const byte MsgSetMute = 8;

        static int WriteHeader(Span<byte> dst, byte msgType, byte flags = 0)
        {
            dst[0] = Magic0;
            dst[1] = Magic1;
            dst[2] = Magic2;
            dst[3] = Magic3;
            dst[4] = msgType;
            dst[5] = flags;
            return HeaderLength;
        }

        static int WriteString(Span<byte> dst, int offset, string value)
        {
            byte[] utf8 = string.IsNullOrEmpty(value) ? Array.Empty<byte>() : Encoding.UTF8.GetBytes(value);
            int len = Math.Min(utf8.Length, ushort.MaxValue);
            WriteUInt16LittleEndian(dst.Slice(offset, 2), (ushort)len);
            if (len > 0) utf8.AsSpan(0, len).CopyTo(dst.Slice(offset + 2, len));
            return offset + 2 + len;
        }

        public static int WriteHello(Span<byte> dst, string token, string userId, string displayName, ReadOnlySpan<byte> clientPublicKey = default)
        {
            bool encrypt = clientPublicKey.Length == 32;
            int o = WriteHeader(dst, MsgHello, encrypt ? FlagEncrypted : (byte)0);
            o = WriteString(dst, o, token);
            o = WriteString(dst, o, userId);
            o = WriteString(dst, o, displayName);
            if (encrypt)
            {
                clientPublicKey.CopyTo(dst.Slice(o, 32));
                o += 32;
            }
            return o;
        }

        public static int WriteHeartbeat(Span<byte> dst, uint sessionId, uint clientTimeMs)
        {
            int o = WriteHeader(dst, MsgHeartbeat);
            WriteUInt32LittleEndian(dst.Slice(o, 4), sessionId);
            WriteUInt32LittleEndian(dst.Slice(o + 4, 4), clientTimeMs);
            return o + 8;
        }

        public static int WriteJoinChannel(Span<byte> dst, uint sessionId, VoiceChannelKind kind, float maxDistance, string channelName)
        {
            int o = WriteHeader(dst, MsgJoinChannel);
            WriteUInt32LittleEndian(dst.Slice(o, 4), sessionId);
            dst[o + 4] = (byte)kind;
            WriteSingleLittleEndian(dst.Slice(o + 5, 4), maxDistance);
            return WriteString(dst, o + 9, channelName);
        }

        public static int WriteLeaveChannel(Span<byte> dst, uint sessionId, uint channelId)
        {
            int o = WriteHeader(dst, MsgLeaveChannel);
            WriteUInt32LittleEndian(dst.Slice(o, 4), sessionId);
            WriteUInt32LittleEndian(dst.Slice(o + 4, 4), channelId);
            return o + 8;
        }

        public static int WritePosUpdate(Span<byte> dst, uint sessionId, float x, float y, float z)
        {
            int o = WriteHeader(dst, MsgPosUpdate);
            WriteUInt32LittleEndian(dst.Slice(o, 4), sessionId);
            WriteSingleLittleEndian(dst.Slice(o + 4, 4), x);
            WriteSingleLittleEndian(dst.Slice(o + 8, 4), y);
            WriteSingleLittleEndian(dst.Slice(o + 12, 4), z);
            return o + 16;
        }

        public static int WriteAudioUp(
            Span<byte> dst,
            uint sessionId,
            uint channelId,
            uint sequence,
            VoiceCodecId codec,
            ushort sampleRate,
            ushort frameSamples,
            ReadOnlySpan<byte> payload)
        {
            int o = WriteHeader(dst, MsgAudioUp);
            WriteUInt32LittleEndian(dst.Slice(o, 4), sessionId);
            WriteUInt32LittleEndian(dst.Slice(o + 4, 4), channelId);
            WriteUInt32LittleEndian(dst.Slice(o + 8, 4), sequence);
            dst[o + 12] = (byte)codec;
            WriteUInt16LittleEndian(dst.Slice(o + 13, 2), sampleRate);
            WriteUInt16LittleEndian(dst.Slice(o + 15, 2), frameSamples);
            WriteUInt16LittleEndian(dst.Slice(o + 17, 2), (ushort)payload.Length);
            payload.CopyTo(dst.Slice(o + 19, payload.Length));
            return o + 19 + payload.Length;
        }

        public static int WriteGoodbye(Span<byte> dst, uint sessionId)
        {
            int o = WriteHeader(dst, MsgGoodbye);
            WriteUInt32LittleEndian(dst.Slice(o, 4), sessionId);
            return o + 4;
        }

        public static int WriteSetMute(Span<byte> dst, uint sessionId, uint channelId, bool muted)
        {
            int o = WriteHeader(dst, MsgSetMute);
            WriteUInt32LittleEndian(dst.Slice(o, 4), sessionId);
            WriteUInt32LittleEndian(dst.Slice(o + 4, 4), channelId);
            dst[o + 8] = muted ? (byte)1 : (byte)0;
            return o + 9;
        }

        static bool TryReadString(ReadOnlySpan<byte> data, ref int offset, out string value)
        {
            value = string.Empty;
            if (offset + 2 > data.Length) return false;
            int len = ReadUInt16LittleEndian(data.Slice(offset, 2));
            offset += 2;
            if (offset + len > data.Length) return false;
            value = len == 0 ? string.Empty : Encoding.UTF8.GetString(data.Slice(offset, len));
            offset += len;
            return true;
        }

        public static bool TryParseServerMessage(ReadOnlyMemory<byte> packet, out VoiceServerMessage msg)
        {
            msg = default;
            var s = packet.Span;
            if (s.Length < HeaderLength || s[0] != Magic0 || s[1] != Magic1 || s[2] != Magic2 || s[3] != Magic3)
                return false;
            var type = (VoiceServerMsgType)s[4];
            byte flags = s[5];
            int o = HeaderLength;
            msg.Type = type;

            switch (type)
            {
                case VoiceServerMsgType.Welcome:
                    if (o + 10 > s.Length) return false;
                    msg.SessionId = ReadUInt32LittleEndian(s.Slice(o, 4));
                    msg.HeartbeatMs = ReadUInt16LittleEndian(s.Slice(o + 4, 2));
                    msg.ServerTimeMs = ReadUInt32LittleEndian(s.Slice(o + 6, 4));
                    if ((flags & FlagEncrypted) != 0)
                    {
                        if (o + 74 > s.Length) return false;
                        msg.IsEncrypted = true;
                        msg.ServerPublicKey = s.Slice(o + 10, 32).ToArray();
                        msg.HandshakeMac = s.Slice(o + 42, 32).ToArray();
                    }
                    return true;

                case VoiceServerMsgType.Pong:
                    if (o + 8 > s.Length) return false;
                    msg.ClientTimeMs = ReadUInt32LittleEndian(s.Slice(o, 4));
                    msg.ServerTimeMs = ReadUInt32LittleEndian(s.Slice(o + 4, 4));
                    return true;

                case VoiceServerMsgType.ChannelJoined:
                {
                    if (o + 9 > s.Length) return false;
                    msg.ChannelId = ReadUInt32LittleEndian(s.Slice(o, 4));
                    msg.ChannelKind = (VoiceChannelKind)s[o + 4];
                    msg.MaxDistance = ReadSingleLittleEndian(s.Slice(o + 5, 4));
                    o += 9;
                    if (!TryReadString(s, ref o, out msg.ChannelName)) return false;
                    if (o + 2 > s.Length) return false;
                    int count = ReadUInt16LittleEndian(s.Slice(o, 2));
                    o += 2;
                    var list = new List<VoiceParticipantInfo>(count);
                    for (int i = 0; i < count; i++)
                    {
                        if (o + 4 > s.Length) return false;
                        uint pid = ReadUInt32LittleEndian(s.Slice(o, 4));
                        o += 4;
                        if (!TryReadString(s, ref o, out string uid)) return false;
                        if (!TryReadString(s, ref o, out string name)) return false;
                        list.Add(new VoiceParticipantInfo(pid, uid, name));
                    }
                    msg.Participants = list;
                    return true;
                }

                case VoiceServerMsgType.ChannelLeft:
                    if (o + 4 > s.Length) return false;
                    msg.ChannelId = ReadUInt32LittleEndian(s.Slice(o, 4));
                    return true;

                case VoiceServerMsgType.ParticipantEvent:
                    if (o + 9 > s.Length) return false;
                    msg.ChannelId = ReadUInt32LittleEndian(s.Slice(o, 4));
                    msg.ParticipantEvent = (VoiceParticipantEventKind)s[o + 4];
                    msg.PeerSessionId = ReadUInt32LittleEndian(s.Slice(o + 5, 4));
                    o += 9;
                    if (!TryReadString(s, ref o, out msg.UserId)) return false;
                    if (!TryReadString(s, ref o, out msg.DisplayName)) return false;
                    return true;

                case VoiceServerMsgType.AudioDown:
                {
                    if (o + 32 > s.Length) return false;
                    msg.ChannelId = ReadUInt32LittleEndian(s.Slice(o, 4));
                    msg.PeerSessionId = ReadUInt32LittleEndian(s.Slice(o + 4, 4));
                    msg.Sequence = ReadUInt32LittleEndian(s.Slice(o + 8, 4));
                    msg.Codec = (VoiceCodecId)s[o + 12];
                    msg.SampleRate = ReadUInt16LittleEndian(s.Slice(o + 13, 2));
                    msg.FrameSamples = ReadUInt16LittleEndian(s.Slice(o + 15, 2));
                    msg.HasPosition = s[o + 17] != 0;
                    msg.PosX = ReadSingleLittleEndian(s.Slice(o + 18, 4));
                    msg.PosY = ReadSingleLittleEndian(s.Slice(o + 22, 4));
                    msg.PosZ = ReadSingleLittleEndian(s.Slice(o + 26, 4));
                    int plen = ReadUInt16LittleEndian(s.Slice(o + 30, 2));
                    o += 32;
                    if (o + plen > s.Length) return false;
                    msg.AudioPayload = packet.Slice(o, plen);
                    return true;
                }

                case VoiceServerMsgType.Error:
                    if (o + 2 > s.Length) return false;
                    msg.ErrorCode = ReadUInt16LittleEndian(s.Slice(o, 2));
                    o += 2;
                    if (!TryReadString(s, ref o, out msg.ErrorMessage)) return false;
                    return true;

                default:
                    return false;
            }
        }
    }
}
