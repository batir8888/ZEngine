using System;
using System.Security.Cryptography;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

internal enum Packet : byte { Hello = 1, Challenge, Proof, Welcome, Close, Ping, Pong, Reliable, Unreliable, Ack }

/// <summary>Both random nonces and the credential id are bound to each handshake step and both traffic keys.</summary>
internal static class Handshake
{
    internal const int Length = 77;

    internal static byte[] CopyKey(ReadOnlySpan<byte> key) => key.Length == 32 ? key.ToArray() :
        throw new ArgumentException("Supply a random 32-byte session credential.", nameof(key));

    internal static byte[] Hello(ulong credential, ReadOnlySpan<byte> key, bool web = false)
    {
        byte[] data = new byte[Length];
        (web ? "ZNW1"u8 : "ZNE1"u8).CopyTo(data);
        WriteUInt64LittleEndian(data.AsSpan(5), credential);
        RandomNumberGenerator.Fill(data.AsSpan(13, 16));
        return Sign(Packet.Hello, data, key);
    }

    internal static byte[] Sign(Packet step, byte[] data, ReadOnlySpan<byte> key)
    {
        data[4] = (byte)step;
        if (step == Packet.Challenge) RandomNumberGenerator.Fill(data.AsSpan(29, 16));
        HMACSHA256.HashData(key, data.AsSpan(0, 45), data.AsSpan(45));
        return data;
    }

    internal static bool Verify(ReadOnlySpan<byte> data, ReadOnlySpan<byte> key)
    {
        if (data.Length != Length || key.Length != 32) return false;
        Span<byte> expected = stackalloc byte[32];
        HMACSHA256.HashData(key, data[..45], expected);
        return CryptographicOperations.FixedTimeEquals(expected, data[45..]);
    }
}

internal sealed class Session : IDisposable
{
    const int Header = 13, Tag = 16;
    readonly AesGcm encrypt, decrypt;
    ulong sent, highest;
    UInt128 seen;

    internal Session(ReadOnlySpan<byte> key, ReadOnlySpan<byte> transcript, bool server)
    {
        if (OperatingSystem.IsBrowser()) throw new PlatformNotSupportedException();
        Span<byte> keys = stackalloc byte[64];
        HKDF.DeriveKey(HashAlgorithmName.SHA256, key, keys, transcript[5..45], "ZNE1 client/server"u8);
        encrypt = new AesGcm(server ? keys[32..] : keys[..32], Tag);
        decrypt = new AesGcm(server ? keys[..32] : keys[32..], Tag);
        CryptographicOperations.ZeroMemory(keys);
    }

    internal int Seal(Packet type, ReadOnlySpan<byte> data, Span<byte> packet)
    {
        "ZNE1"u8.CopyTo(packet);
        packet[4] = (byte)type;
        WriteUInt64LittleEndian(packet[5..], checked(++sent));
        encrypt.Encrypt(packet[1..Header], data, packet.Slice(Header, data.Length), packet.Slice(Header + data.Length, Tag), packet[..Header]);
        return Header + data.Length + Tag;
    }

    internal bool Open(ReadOnlySpan<byte> packet, Span<byte> plaintext, out int size)
    {
        size = packet.Length - Header - Tag;
        if (size < 0 || size > plaintext.Length) return false;
        ulong seq = ReadUInt64LittleEndian(packet[5..]);
        if (seq == 0 || (seq <= highest && (highest - seq >= 128 || (seen & (UInt128.One << (int)(highest - seq))) != 0)))
            return false;
        try
        {
            decrypt.Decrypt(packet[1..Header], packet.Slice(Header, size), packet[^Tag..], plaintext[..size], packet[..Header]);
        }
        catch (AuthenticationTagMismatchException) { return false; }
        // Never advance the replay window on unauthenticated input.
        if (seq > highest)
        {
            seen = seq - highest >= 128 ? 0 : seen << (int)(seq - highest);
            highest = seq;
        }
        seen |= UInt128.One << (int)(highest - seq);
        return true;
    }

    public void Dispose()
    {
        encrypt.Dispose();
        decrypt.Dispose();
    }
}
