using System;
using System.Numerics;
using System.Security.Cryptography;
using System.Text;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEnginePackages.Voice
{
    /// <summary>
    /// Pure-C# RFC 7748 X25519 scalar multiplication for ephemeral Perfect Forward Secrecy UDP key agreement
    /// (compatible with Blood's <c>std.crypto.x25519_public</c> and <c>std.crypto.x25519_shared</c>).
    /// </summary>
    public static class VoiceX25519
    {
        static readonly BigInteger P = (BigInteger.One << 255) - 19;
        static readonly BigInteger A24 = new BigInteger(121665);
        static readonly byte[] BasePoint = CreateBasePoint();

        static byte[] CreateBasePoint()
        {
            byte[] b = new byte[32];
            b[0] = 9;
            return b;
        }

        public static (byte[] PrivateKey, byte[] PublicKey) GenerateKeyPair()
        {
            byte[] priv = RandomNumberGenerator.GetBytes(32);
            byte[] pub = ComputePublicKey(priv);
            return (priv, pub);
        }

        public static byte[] ComputePublicKey(ReadOnlySpan<byte> privateKey)
            => ScalarMult(privateKey, BasePoint);

        public static bool TryComputeSharedSecret(ReadOnlySpan<byte> privateKey, ReadOnlySpan<byte> peerPublicKey, out byte[] shared)
        {
            shared = ScalarMult(privateKey, peerPublicKey);
            byte acc = 0;
            for (int i = 0; i < 32; i++) acc |= shared[i];
            return acc != 0;
        }

        public static byte[] ScalarMult(ReadOnlySpan<byte> scalar, ReadOnlySpan<byte> uCoord)
        {
            if (scalar.Length != 32) throw new ArgumentException("X25519 scalar must be 32 bytes.", nameof(scalar));
            if (uCoord.Length != 32) throw new ArgumentException("X25519 coordinate must be 32 bytes.", nameof(uCoord));

            Span<byte> k = stackalloc byte[32];
            scalar.CopyTo(k);
            k[0] &= 248;
            k[31] &= 127;
            k[31] |= 64;

            Span<byte> uBytes = stackalloc byte[32];
            uCoord.CopyTo(uBytes);
            uBytes[31] &= 127;
            BigInteger x1 = new BigInteger(uBytes, isUnsigned: true, isBigEndian: false) % P;

            BigInteger x2 = BigInteger.One;
            BigInteger z2 = BigInteger.Zero;
            BigInteger x3 = x1;
            BigInteger z3 = BigInteger.One;
            int swap = 0;

            for (int t = 254; t >= 0; t--)
            {
                int kt = (k[t >> 3] >> (t & 7)) & 1;
                swap ^= kt;
                if (swap != 0)
                {
                    (x2, x3) = (x3, x2);
                    (z2, z3) = (z3, z2);
                }
                swap = kt;

                BigInteger a = ModAdd(x2, z2);
                BigInteger aa = ModMul(a, a);
                BigInteger b = ModSub(x2, z2);
                BigInteger bb = ModMul(b, b);
                BigInteger e = ModSub(aa, bb);
                BigInteger c = ModAdd(x3, z3);
                BigInteger d = ModSub(x3, z3);
                BigInteger da = ModMul(d, a);
                BigInteger cb = ModMul(c, b);
                BigInteger x3Next = ModAdd(da, cb);
                x3 = ModMul(x3Next, x3Next);
                BigInteger z3Diff = ModSub(da, cb);
                z3 = ModMul(x1, ModMul(z3Diff, z3Diff));
                x2 = ModMul(aa, bb);
                z2 = ModMul(e, ModAdd(aa, ModMul(A24, e)));
            }

            if (swap != 0)
            {
                (x2, x3) = (x3, x2);
                (z2, z3) = (z3, z2);
            }

            BigInteger zInv = BigInteger.ModPow(z2, P - 2, P);
            BigInteger result = ModMul(x2, zInv);
            byte[] raw = result.ToByteArray(isUnsigned: true, isBigEndian: false);
            byte[] outBytes = new byte[32];
            Buffer.BlockCopy(raw, 0, outBytes, 0, Math.Min(raw.Length, 32));
            return outBytes;
        }

        static BigInteger ModAdd(BigInteger a, BigInteger b)
        {
            BigInteger r = a + b;
            return r >= P ? r - P : r;
        }

        static BigInteger ModSub(BigInteger a, BigInteger b)
        {
            BigInteger r = a - b;
            return r.Sign < 0 ? r + P : r;
        }

        static BigInteger ModMul(BigInteger a, BigInteger b) => (a * b) % P;
    }

    /// <summary>
    /// Authenticated AES-256-GCM session for encrypted UDP voice datagrams (`ZV01` type `0xFF`) with
    /// directional HKDF-SHA256 keys and a 64-packet sliding anti-replay window.
    /// </summary>
    public sealed class VoiceCryptoSession : IDisposable
    {
        public const int EncryptedHeaderLength = 18;
        public const int TagLength = 16;
        public const byte DirC2S = 0;
        public const byte DirS2C = 1;

        static readonly byte[] InfoC2S = Encoding.UTF8.GetBytes("ZV01-C2S-AES256GCM");
        static readonly byte[] InfoS2C = Encoding.UTF8.GetBytes("ZV01-S2C-AES256GCM");

        readonly uint _sessionId;
        readonly AesGcm _txAes;
        readonly AesGcm _rxAes;
        ulong _txCounter = 1;
        ulong _rxMax;
        ulong _rxWindow;
        bool _disposed;

        VoiceCryptoSession(uint sessionId, byte[] txKey, byte[] rxKey)
        {
            _sessionId = sessionId;
            _txAes = new AesGcm(txKey, TagLength);
            _rxAes = new AesGcm(rxKey, TagLength);
        }

        public static byte[] ComputeHandshakeMac(string token, uint sessionId, ReadOnlySpan<byte> clientPub, ReadOnlySpan<byte> serverPub)
        {
            Span<byte> data = stackalloc byte[8 + 4 + 32 + 32];
            Encoding.UTF8.GetBytes("ZV01-HS|", data.Slice(0, 8));
            WriteUInt32LittleEndian(data.Slice(8, 4), sessionId);
            clientPub.CopyTo(data.Slice(12, 32));
            serverPub.CopyTo(data.Slice(44, 32));
            return HMACSHA256.HashData(Encoding.UTF8.GetBytes(token), data);
        }

        public static VoiceCryptoSession? CompleteClientHandshake(
            string token,
            uint sessionId,
            ReadOnlySpan<byte> clientPriv,
            ReadOnlySpan<byte> clientPub,
            ReadOnlySpan<byte> serverPub,
            ReadOnlySpan<byte> serverMac)
        {
            if (clientPriv.Length != 32 || clientPub.Length != 32 || serverPub.Length != 32 || serverMac.Length != 32)
                return null;

            byte[] expectedMac = ComputeHandshakeMac(token, sessionId, clientPub, serverPub);
            if (!CryptographicOperations.FixedTimeEquals(expectedMac, serverMac))
                return null;

            if (!VoiceX25519.TryComputeSharedSecret(clientPriv, serverPub, out byte[] shared))
                return null;

            byte[] salt = new byte[68];
            WriteUInt32LittleEndian(salt.AsSpan(0, 4), sessionId);
            clientPub.CopyTo(salt.AsSpan(4, 32));
            serverPub.CopyTo(salt.AsSpan(36, 32));

            byte[] prk = HKDF.Extract(HashAlgorithmName.SHA256, shared, salt);
            byte[] c2sKey = HKDF.Expand(HashAlgorithmName.SHA256, prk, 32, InfoC2S);
            byte[] s2cKey = HKDF.Expand(HashAlgorithmName.SHA256, prk, 32, InfoS2C);
            CryptographicOperations.ZeroMemory(shared);
            CryptographicOperations.ZeroMemory(prk);
            return new VoiceCryptoSession(sessionId, txKey: c2sKey, rxKey: s2cKey);
        }

        public int Seal(ReadOnlySpan<byte> plaintext, Span<byte> destination)
        {
            if (_disposed) throw new ObjectDisposedException(nameof(VoiceCryptoSession));
            int total = EncryptedHeaderLength + plaintext.Length + TagLength;
            if (destination.Length < total)
                throw new ArgumentException("Encrypted output buffer too small.", nameof(destination));

            ulong ctr = _txCounter++;
            destination[0] = VoiceProtocol.Magic0;
            destination[1] = VoiceProtocol.Magic1;
            destination[2] = VoiceProtocol.Magic2;
            destination[3] = VoiceProtocol.Magic3;
            destination[4] = VoiceProtocol.MsgEncrypted;
            destination[5] = DirC2S;
            WriteUInt32LittleEndian(destination.Slice(6, 4), _sessionId);
            WriteUInt64LittleEndian(destination.Slice(10, 8), ctr);

            Span<byte> nonce = stackalloc byte[12];
            MakeNonce(DirC2S, ctr, nonce);
            var aad = destination.Slice(0, EncryptedHeaderLength);
            var cipher = destination.Slice(EncryptedHeaderLength, plaintext.Length);
            var tag = destination.Slice(EncryptedHeaderLength + plaintext.Length, TagLength);
            _txAes.Encrypt(nonce, plaintext, cipher, tag, aad);
            return total;
        }

        public bool TryOpen(ReadOnlySpan<byte> packet, Span<byte> plaintextDst, out int plaintextLength)
        {
            plaintextLength = 0;
            if (_disposed || packet.Length < EncryptedHeaderLength + TagLength)
                return false;
            if (packet[0] != VoiceProtocol.Magic0 || packet[1] != VoiceProtocol.Magic1 ||
                packet[2] != VoiceProtocol.Magic2 || packet[3] != VoiceProtocol.Magic3 ||
                packet[4] != VoiceProtocol.MsgEncrypted)
                return false;

            byte dir = packet[5];
            uint sid = ReadUInt32LittleEndian(packet.Slice(6, 4));
            ulong ctr = ReadUInt64LittleEndian(packet.Slice(10, 8));
            if (dir != DirS2C || sid != _sessionId) return false;
            if (!ReplayCheck(ctr)) return false;

            int plainLen = packet.Length - EncryptedHeaderLength - TagLength;
            if (plaintextDst.Length < plainLen) return false;

            Span<byte> nonce = stackalloc byte[12];
            MakeNonce(DirS2C, ctr, nonce);
            var aad = packet.Slice(0, EncryptedHeaderLength);
            var cipher = packet.Slice(EncryptedHeaderLength, plainLen);
            var tag = packet.Slice(EncryptedHeaderLength + plainLen, TagLength);
            try
            {
                _rxAes.Decrypt(nonce, cipher, tag, plaintextDst.Slice(0, plainLen), aad);
            }
            catch (CryptographicException)
            {
                return false;
            }

            ReplayAccept(ctr);
            plaintextLength = plainLen;
            return true;
        }

        bool ReplayCheck(ulong counter)
        {
            if (counter == 0) return false;
            if (counter > _rxMax) return true;
            ulong diff = _rxMax - counter;
            if (diff >= 64) return false;
            return ((_rxWindow >> (int)diff) & 1UL) == 0;
        }

        void ReplayAccept(ulong counter)
        {
            if (counter > _rxMax)
            {
                ulong shift = counter - _rxMax;
                _rxWindow = shift >= 64 ? 1UL : (_rxWindow << (int)shift) | 1UL;
                _rxMax = counter;
            }
            else
            {
                ulong diff = _rxMax - counter;
                if (diff < 64) _rxWindow |= 1UL << (int)diff;
            }
        }

        static void MakeNonce(byte dir, ulong counter, Span<byte> nonce)
        {
            nonce.Clear();
            nonce[0] = dir;
            WriteUInt64LittleEndian(nonce.Slice(4, 8), counter);
        }

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            _txAes.Dispose();
            _rxAes.Dispose();
        }
    }
}
