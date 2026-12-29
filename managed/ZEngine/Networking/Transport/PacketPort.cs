using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;

namespace ZEngine.Networking;

public enum Delivery { Reliable, Unreliable }

/// <summary>Simulates outbound loss and delay, including for handshakes, ACKs and retransmissions.</summary>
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

// An opaque route belongs to exactly one transport. A new stream gets a new identity even
// when a client reconnects to the same URL and there are delayed packets in flight.
internal readonly record struct PacketAddress(PacketTransport Transport, object Id)
{
    internal ReadOnlySpan<byte> Magic => Transport.IsStream ? "ZNW1"u8 : "ZNE1"u8;
}

internal abstract class PacketTransport : IDisposable
{
    internal virtual bool IsStream => false;
    internal virtual void Poll() { }
    internal abstract bool TryRead(out PacketAddress source, out ReadOnlyMemory<byte> packet);
    internal abstract bool Write(object destination, ReadOnlySpan<byte> packet);
    internal virtual bool IsClosed(object destination) => false;
    internal virtual void Admit(object destination) { }
    internal virtual void Close(object destination) { }
    public abstract void Dispose();
}

// All transports share the clock, simulation, packet budget and callbacks of one Update.
internal sealed class PacketPort : IDisposable
{
    readonly System.Random random;
    readonly PriorityQueue<(PacketAddress Address, byte[] Packet), double> delayed = new();
    readonly long start = Stopwatch.GetTimestamp();
    readonly PacketTransport primary;
    PacketTransport? secondary;
    bool updating, disposed, alternate;
    internal readonly NetworkOptions Options;
    internal readonly NetworkStatistics Stats = new();
    internal double Now { get; private set; }
    internal double Elapsed => Stopwatch.GetElapsedTime(start).TotalSeconds;
    internal IPEndPoint Local => ((UdpPort)primary).Local;

    internal PacketPort(IPEndPoint? local, NetworkOptions? options, PacketTransport? transport = null)
    {
        Options = options ?? new();
        if (Options.MaxPeers is < 1 or > 4096 || Options.MaxDatagramsPerUpdate is < 1 or > 65536 ||
            Options.BytesPerSecondPerPeer < 4096 || !(Options.TimeoutSeconds is >= 1 and <= 300) ||
            !(Options.LatencySeconds is >= 0 and <= 60) || !(Options.JitterSeconds is >= 0 and <= 60) ||
            !(Options.PacketLoss is >= 0 and <= 1))
            throw new ArgumentOutOfRangeException(nameof(options));
        random = new System.Random(Options.RandomSeed);
        primary = transport ?? (local == null ? new WebSocketPort(Options) : new UdpPort(local));
    }

    internal PacketAddress Remote(IPEndPoint endpoint) => new(primary, endpoint);
    internal PacketAddress Connect(Uri uri) => ((WebSocketPort)primary).Connect(uri);
    internal void AttachRelay(RelayPort relay) => secondary = relay;
    internal UdpPort Udp => (UdpPort)primary;

    internal Uri ListenWebSocket(int port)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (secondary != null) throw new InvalidOperationException("Already listening for WebSocket connections.");
        var web = new WebSocketPort(Options);
        var uri = web.Listen(port);
        secondary = web;
        return uri;
    }

    internal void Send(PacketAddress address, ReadOnlySpan<byte> packet)
    {
        if (Options.PacketLoss > 0 && random.NextDouble() < Options.PacketLoss) { Stats.DroppedPackets++; return; }
        double delay = Options.LatencySeconds;
        if (Options.JitterSeconds > 0) delay += Options.JitterSeconds * (random.NextDouble() * 2 - 1);
        if (delay <= 0) Write(address, packet);
        else if (delayed.Count < 8192) delayed.Enqueue((address, packet.ToArray()), Now + delay);
        else Stats.DroppedPackets++;
    }

    void Write(PacketAddress address, ReadOnlySpan<byte> packet)
    {
        if (address.Transport.Write(address.Id, packet))
        {
            Stats.SentBytes += packet.Length;
            Stats.SentPackets++;
        }
        else Stats.DroppedPackets++;
    }

    internal void Pump(double now, Action<PacketAddress, ReadOnlySpan<byte>> handle)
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
            primary.Poll();
            secondary?.Poll();
            for (int i = 0; i < Options.MaxDatagramsPerUpdate && !disposed; i++)
            {
                // Even a budget of one packet must not starve either transport.
                var first = alternate && secondary != null ? secondary : primary;
                var second = first == primary ? secondary : primary;
                if (!first.TryRead(out var source, out var data) &&
                    (second == null || !second.TryRead(out source, out data))) break;
                alternate = source.Transport == primary;
                var packet = data.Span;
                Stats.ReceivedPackets++;
                Stats.ReceivedBytes += packet.Length;
                if (packet.Length is >= 5 and <= 1200 && packet[..4].SequenceEqual(source.Magic))
                    handle(source, packet);
                else Stats.DroppedPackets++;
            }
        }
        finally { updating = false; }
    }

    public void Dispose()
    {
        disposed = true;
        delayed.Clear();
        primary.Dispose();
        secondary?.Dispose();
    }
}
