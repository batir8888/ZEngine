using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;

namespace ZEngine.Networking;

public enum Delivery { Reliable, Unreliable }

/// <summary>Outgoing simulation runs after encryption, including for handshakes, ACKs and retransmissions.</summary>
public sealed record NetworkOptions
{
    public int MaxPeers { get; init; } = 32;
    public double TimeoutSeconds { get; init; } = 10;
    public double LatencySeconds { get; init; }
    public double JitterSeconds { get; init; }
    public double PacketLoss { get; init; }
    public int RandomSeed { get; init; } = 1;
    public int BytesPerSecondPerPeer { get; init; } = 512 * 1024;
    public int MaxDatagramsPerUpdate { get; init; } = 1024;
}

public sealed class NetworkStatistics
{
    public long SentPackets { get; internal set; }
    public long SentBytes { get; internal set; }
    public long ReceivedPackets { get; internal set; }
    public long ReceivedBytes { get; internal set; }
    public long DroppedPackets { get; internal set; }
    public long Retransmissions { get; internal set; }
    public long RejectedCalls { get; internal set; }
}

internal sealed class UdpPort : IDisposable
{
    readonly Socket socket;
    readonly System.Random random;
    readonly PriorityQueue<(IPEndPoint Address, byte[] Packet), double> delayed = new();
    readonly byte[] receive = new byte[1201];
    readonly long start = Stopwatch.GetTimestamp();
    bool updating, disposed;
    internal readonly NetworkOptions Options;
    internal readonly NetworkStatistics Stats = new();
    internal double Now { get; private set; }
    internal double Elapsed => Stopwatch.GetElapsedTime(start).TotalSeconds;
    internal IPEndPoint Local => (IPEndPoint)socket.LocalEndPoint!;

    internal UdpPort(IPEndPoint local, NetworkOptions? options)
    {
        Options = options ?? new();
        if (Options.MaxPeers is < 1 or > 4096 || Options.MaxDatagramsPerUpdate is < 1 or > 65536 ||
            Options.BytesPerSecondPerPeer < 4096 || !(Options.TimeoutSeconds is >= 1 and <= 300) ||
            !(Options.LatencySeconds is >= 0 and <= 60) || !(Options.JitterSeconds is >= 0 and <= 60) ||
            !(Options.PacketLoss is >= 0 and <= 1))
            throw new ArgumentOutOfRangeException(nameof(options));
        if (OperatingSystem.IsBrowser() || !System.Security.Cryptography.AesGcm.IsSupported)
            throw new PlatformNotSupportedException("ZEngine UDP multiplayer needs a native player with AES-GCM.");
        random = new System.Random(Options.RandomSeed);
        socket = new Socket(local.AddressFamily, SocketType.Dgram, ProtocolType.Udp);
        try
        {
            socket.Blocking = false;
            socket.ReceiveBufferSize = 1024 * 1024;
            socket.Bind(local);
        }
        catch { socket.Dispose(); throw; }
    }

    internal void Send(IPEndPoint address, ReadOnlySpan<byte> packet)
    {
        if (Options.PacketLoss > 0 && random.NextDouble() < Options.PacketLoss) { Stats.DroppedPackets++; return; }
        double delay = Options.LatencySeconds;
        if (Options.JitterSeconds > 0) delay += Options.JitterSeconds * (random.NextDouble() * 2 - 1);
        if (delay <= 0) Write(address, packet);
        else if (delayed.Count < 8192) delayed.Enqueue((address, packet.ToArray()), Now + delay);
        else Stats.DroppedPackets++;
    }

    static bool Transient(SocketException e) => e.SocketErrorCode is SocketError.WouldBlock or SocketError.MessageSize
        or SocketError.ConnectionReset or SocketError.ConnectionRefused or SocketError.NoBufferSpaceAvailable
        or SocketError.HostUnreachable or SocketError.NetworkUnreachable or SocketError.NetworkReset;

    void Write(IPEndPoint address, ReadOnlySpan<byte> packet)
    {
        try
        {
            Stats.SentBytes += socket.SendTo(packet, SocketFlags.None, address);
            Stats.SentPackets++;
        }
        catch (SocketException e) when (Transient(e)) { Stats.DroppedPackets++; }
    }

    internal void Pump(double now, Action<IPEndPoint, ReadOnlySpan<byte>> handle)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (updating) throw new InvalidOperationException("Network updates cannot be nested.");
        if (!double.IsFinite(now) || now < Now) throw new ArgumentOutOfRangeException(nameof(now));
        updating = true;
        try
        {
            Now = now;
            while (delayed.TryPeek(out var item, out double time) && time <= now)
            {
                delayed.Dequeue();
                Write(item.Address, item.Packet);
            }
            EndPoint source = Local;
            for (int i = 0; i < Options.MaxDatagramsPerUpdate && !disposed; i++)
            {
                int size;
                try { size = socket.ReceiveFrom(receive, SocketFlags.None, ref source); }
                catch (SocketException e) when (Transient(e))
                {
                    if (e.SocketErrorCode == SocketError.WouldBlock) break;
                    Stats.DroppedPackets++;
                    continue;
                }
                Stats.ReceivedPackets++;
                Stats.ReceivedBytes += size;
                var packet = receive.AsSpan(0, size);
                if (size is >= 5 and <= 1200 && packet[..4].SequenceEqual("ZNE1"u8))
                    handle((IPEndPoint)source, packet);
                else Stats.DroppedPackets++;
            }
        }
        finally { updating = false; }
    }

    public void Dispose()
    {
        disposed = true;
        delayed.Clear();
        socket.Dispose();
    }
}
