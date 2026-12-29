using System;
using System.Collections.Generic;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

/// <summary>One ordered stream and independent datagrams. ACK bit i confirms fragment i of one message.</summary>
internal sealed class Peer : IDisposable
{
    const int Window = 64, FragmentSize = 1100, FragmentHeader = 11;
    internal const int MaxPayload = 60000;
    readonly Session? session;
    readonly PacketPort port;
    readonly Action<uint, ReadOnlyMemory<byte>> dispatch;
    internal readonly PacketAddress Address;
    internal readonly ulong Credential;
    internal readonly byte[] ClientNonce;
    internal uint Id;
    internal double LastReceived, Rtt, ClockOffset;
    internal bool Closed { get; private set; }
    double nextPing, lastBudgetTime, budget = 65536;
    bool waitingForBudget;
    ulong nextReliable = 1, nextUnreliable = 1, expected = 1;
    readonly Dictionary<ulong, Message> pending = new(), ordered = new(), partial = new();
    readonly List<ulong> expired = new();

    sealed class Message(byte[] data, double now)
    {
        internal readonly byte[] Data = data;
        internal readonly int Count = (data.Length + FragmentSize - 1) / FragmentSize;
        internal ulong Mask => (1UL << Count) - 1;
        internal ulong Acknowledged;
        internal readonly double Created = now;
        internal double Retry = now;
        internal double? LastProgress;
        internal int Cursor, Attempts;
    }

    internal Peer(PacketPort port, PacketAddress address, ReadOnlySpan<byte> key, ReadOnlySpan<byte> transcript,
                  uint id, Action<uint, ReadOnlyMemory<byte>> dispatch)
    {
        this.port = port;
        Address = address;
        Credential = ReadUInt64LittleEndian(transcript[5..]);
        ClientNonce = transcript[13..29].ToArray();
        Id = id;
        this.dispatch = dispatch;
        // WSS authenticates and protects the stream. UDP requires per-datagram AEAD.
        if (!address.Transport.IsStream) session = new Session(key, transcript, server: id != 0);
        LastReceived = lastBudgetTime = port.Now;
    }

    internal void Welcome()
    {
        Span<byte> data = stackalloc byte[12];
        WriteUInt32LittleEndian(data, Id);
        WriteDoubleLittleEndian(data[4..], port.Now);
        Send(Packet.Welcome, data);
    }

    internal void Send(Packet type, ReadOnlySpan<byte> data)
    {
        if (Closed) return;
        Span<byte> packet = stackalloc byte[1200];
        int size;
        if (session != null) size = session.Seal(type, data, packet);
        else
        {
            Address.Magic.CopyTo(packet);
            packet[4] = (byte)type;
            data.CopyTo(packet[5..]);
            size = 5 + data.Length;
        }
        port.Send(Address, packet[..size]);
    }

    internal bool Queue(ushort method, ReadOnlySpan<byte> payload, Delivery delivery, uint revision = 0)
    {
        int size = payload.Length + (method == 0 ? 6 : 2);
        if (size > MaxPayload + 2) throw new ArgumentOutOfRangeException(nameof(payload));
        if (Closed || Id == 0) return false;
        bool reliable = delivery == Delivery.Reliable;
        if (reliable)
        {
            foreach (ulong oldest in pending.Keys)
                if (nextReliable - oldest >= Window) return false;
        }
        else if (waitingForBudget || budget < size + 40 * ((size - 1) / FragmentSize + 1)) return false;
        byte[] data = new byte[size];
        WriteUInt16LittleEndian(data, method);
        if (method == 0) WriteUInt32LittleEndian(data.AsSpan(2), revision);
        payload.CopyTo(data.AsSpan(size - payload.Length));
        var message = new Message(data, port.Now);
        if (reliable) pending.Add(nextReliable++, message);
        else Transmit(nextUnreliable++, message, Packet.Unreliable);
        return true;
    }

    void Transmit(ulong id, Message message, Packet type)
    {
        Span<byte> frame = stackalloc byte[FragmentHeader + FragmentSize];
        WriteUInt64LittleEndian(frame, id);
        WriteUInt16LittleEndian(frame[8..], (ushort)message.Data.Length);
        for (; message.Cursor < message.Count; message.Cursor++)
        {
            int index = message.Cursor;
            if ((message.Acknowledged & (1UL << index)) != 0) continue;
            int offset = index * FragmentSize, length = Math.Min(FragmentSize, message.Data.Length - offset);
            if (budget < length + 40)
            {
                waitingForBudget = true;
                return;
            }
            message.LastProgress ??= port.Now;
            budget -= length + 40;
            frame[10] = (byte)index;
            message.Data.AsSpan(offset, length).CopyTo(frame[FragmentHeader..]);
            if (message.Attempts != 0) port.Stats.Retransmissions++;
            Send(type, frame[..(FragmentHeader + length)]);
        }
        message.Cursor = 0;
        double retry = Rtt == 0 ? 0.2 : Math.Clamp(2 * Rtt, 0.06, 1);
        message.Retry = port.Now + retry * (1 << Math.Min(3, message.Attempts++));
    }

    internal bool Tick()
    {
        if (Closed || Address.Transport.IsClosed(Address.Id) || port.Now - LastReceived >= port.Options.TimeoutSeconds) return false;
        budget = Math.Min(65536, budget + (port.Now - lastBudgetTime) * port.Options.BytesPerSecondPerPeer);
        lastBudgetTime = port.Now;
        waitingForBudget = false;
        foreach (var (id, message) in pending)
        {
            // Time spent waiting behind another message is not a network timeout. Reserve the next
            // fragment's budget before accepting more best-effort traffic on a slow link.
            if (message.LastProgress is double progress && port.Now - progress >= port.Options.TimeoutSeconds) return false;
            if (!waitingForBudget && message.Retry <= port.Now) Transmit(id, message, Packet.Reliable);
        }
        foreach (var (id, message) in partial)
            if (port.Now - message.Created > 1) expired.Add(id);
        foreach (var id in expired) partial.Remove(id);
        expired.Clear();
        if (port.Now >= nextPing)
        {
            Span<byte> data = stackalloc byte[8];
            WriteDoubleLittleEndian(data, port.Now);
            Send(Packet.Ping, data);
            nextPing = port.Now + 0.25;
        }
        return true;
    }

    internal bool Receive(ReadOnlySpan<byte> packet)
    {
        Span<byte> decoded = stackalloc byte[1200];
        int size;
        if (session == null)
        {
            packet[5..].CopyTo(decoded);
            size = packet.Length - 5;
        }
        else if (!session.Open(packet, decoded, out size)) { port.Stats.DroppedPackets++; return true; }
        var type = (Packet)packet[4];
        var data = decoded[..size];
        if (Id == 0)
        {
            if (type == Packet.Welcome && size == 12)
            {
                Id = ReadUInt32LittleEndian(data);
                ClockOffset = ReadDoubleLittleEndian(data[4..]) - port.Now;
                LastReceived = port.Now;
            }
            return true;
        }
        LastReceived = port.Now;
        switch (type)
        {
            case Packet.Close: return false;
            case Packet.Ping when size == 8:
                WriteDoubleLittleEndian(decoded[8..], port.Now);
                Send(Packet.Pong, decoded[..16]);
                break;
            case Packet.Pong when size == 16:
                double sample = port.Now - ReadDoubleLittleEndian(data);
                double offset = ReadDoubleLittleEndian(data[8..]) + sample * 0.5 - port.Now;
                if (sample >= 0 && sample <= port.Options.TimeoutSeconds && double.IsFinite(offset))
                {
                    ClockOffset = Rtt == 0 ? offset : ClockOffset + (offset - ClockOffset) * 0.125;
                    Rtt = Rtt == 0 ? sample : Rtt + (sample - Rtt) * 0.125;
                }
                break;
            case Packet.Ack when size == 16:
                ulong id = ReadUInt64LittleEndian(data);
                if (pending.TryGetValue(id, out var message))
                {
                    ulong added = ReadUInt64LittleEndian(data[8..]) & message.Mask & ~message.Acknowledged;
                    if (added != 0) message.LastProgress = port.Now;
                    message.Acknowledged |= added;
                    if (message.Acknowledged == message.Mask) pending.Remove(id);
                }
                break;
            case Packet.Reliable or Packet.Unreliable when size >= FragmentHeader:
                Fragment(data, type == Packet.Reliable);
                break;
        }
        return true;
    }

    void Ack(ulong id, ulong mask)
    {
        Span<byte> data = stackalloc byte[16];
        WriteUInt64LittleEndian(data, id);
        WriteUInt64LittleEndian(data[8..], mask);
        Send(Packet.Ack, data);
    }

    void Fragment(ReadOnlySpan<byte> data, bool reliable)
    {
        ulong id = ReadUInt64LittleEndian(data);
        int size = ReadUInt16LittleEndian(data[8..]), index = data[10], offset = index * FragmentSize;
        if (id == 0 || size is < 2 or > MaxPayload + 2 || offset >= size ||
            data.Length - FragmentHeader != Math.Min(FragmentSize, size - offset)) return;
        if (reliable && id < expected) { Ack(id, ulong.MaxValue); return; }
        if (reliable && id - expected >= Window) return;
        var store = reliable ? ordered : partial;
        if (!store.TryGetValue(id, out var message))
        {
            if (store.Count >= Window) return;
            store.Add(id, message = new Message(new byte[size], port.Now));
        }
        if (message.Data.Length != size) return;
        ulong bit = 1UL << index;
        if ((message.Acknowledged & bit) == 0)
        {
            data[FragmentHeader..].CopyTo(message.Data.AsSpan(offset));
            message.Acknowledged |= bit;
        }
        if (reliable)
        {
            Ack(id, message.Acknowledged);
            while (!Closed && ordered.TryGetValue(expected, out var next) && next.Acknowledged == next.Mask)
            {
                ordered.Remove(expected++);
                dispatch(Id, next.Data);
            }
        }
        else if (message.Acknowledged == message.Mask)
        {
            store.Remove(id);
            dispatch(Id, message.Data);
        }
    }

    public void Dispose()
    {
        Closed = true;
        session?.Dispose();
        pending.Clear();
        ordered.Clear();
        partial.Clear();
    }
}
