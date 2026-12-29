#nullable enable
using System;
using System.Net;
using ZEngine;
using ZEngine.Entities;
using ZEngine.Networking;
using static System.Buffers.Binary.BinaryPrimitives;

namespace Arena;

public struct Runner : IComponentData
{
    public float2 Position;
    public ulong Ack;
    public int Score;

    // Both sides use one fixed simulation step for each input. A diagonal move has the same speed.
    public static Runner Step(Runner runner, byte buttons)
    {
        int right = (buttons & 1) - (buttons >> 1 & 1);
        int up = (buttons >> 2 & 1) - (buttons >> 3 & 1);
        float2 delta = 0.075f * math.normalizesafe(new float2(right, up));
        runner.Position = math.clamp(runner.Position + delta, new float2(-6, -4), new float2(6, 4));
        return runner;
    }
}

public static class Protocol
{
    public const ushort Move = 1;
    public const int CommandBytes = 11; // newest input tick followed by one to three button masks
    // The browser's first frame with meshes can block network polling during shader compilation.
    public const double BrowserTimeout = 90;
    public const uint Version = 2;
    public static bool PeerHosted => MultiplayerPlayMode.Active ? MultiplayerPlayMode.PeerHosted :
        Setting("ZENGINE_SAMPLE_MODE") == "peer";
    public static IPEndPoint Address => MultiplayerPlayMode.Active ? MultiplayerPlayMode.Address :
        new(IPAddress.Parse(Setting("ZENGINE_SAMPLE_IP") ?? "127.0.0.1"), int.Parse(Setting("ZENGINE_SAMPLE_PORT") ?? "7777"));
    // Keep temporary credentials out of build artifacts, HTTP requests and browser history.
    public static string? Setting(string name)
    {
#if ZENGINE_WEBGL
        using var storage = System.Runtime.InteropServices.JavaScript.JSHost.GlobalThis.GetPropertyAsJSObject("sessionStorage");
        return storage?.GetPropertyAsString(name);
#else
        return Environment.GetEnvironmentVariable(name);
#endif
    }

    public static byte[] Key => MultiplayerPlayMode.Active ? MultiplayerPlayMode.Key : Convert.FromBase64String(Setting("ZENGINE_SAMPLE_KEY")
        ?? throw new InvalidOperationException("Set ZENGINE_SAMPLE_KEY to 32 random bytes encoded in Base64."));

    public static ReplicationSchema Schema() => new ReplicationSchema(Version).Register<Runner>(1, 20, (data, runner) =>
    {
        WriteSingleLittleEndian(data, runner.Position.x);
        WriteSingleLittleEndian(data[4..], runner.Position.y);
        WriteUInt64LittleEndian(data[8..], runner.Ack);
        WriteInt32LittleEndian(data[16..], runner.Score);
    }, data => new Runner
    {
        Position = new float2(ReadSingleLittleEndian(data), ReadSingleLittleEndian(data[4..])),
        Ack = ReadUInt64LittleEndian(data[8..]),
        Score = ReadInt32LittleEndian(data[16..])
    });
}
