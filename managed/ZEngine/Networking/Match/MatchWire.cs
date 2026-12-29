using System;
using System.Collections.Generic;
using System.Net;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

public enum MatchError : byte { None, VersionMismatch, AccessDenied, LobbyNotFound, Full, Expired, ConnectionLost }
public enum MatchRoute { None, Punching, Direct, Relay }
public readonly record struct LobbyMember(uint Id, bool CanHost, bool Accepted, bool Connected);

internal enum MatchOp : byte
{
    Find = 1, Create, Join, Accept, Leave, Pulse, Error, Roster, Probe, Candidate, ToHost, ToPlayer,
    Connected, Checkpoint, Committed, Promote, Disconnected
}

// WSS is the authenticated, ordered control channel. Relayed packets are still game packets,
// carried in separate logical streams for the two directions (including the host's own client).
internal static class MatchWire
{
    internal const int MaxState = 60000, Header = 9, MaxMessage = MaxState + Header + 8;
    internal static byte[] Frame(MatchOp op, uint epoch = 0, uint id = 0, int size = 0)
    {
        byte[] frame = new byte[Header + size];
        frame[0] = (byte)op;
        WriteUInt32LittleEndian(frame.AsSpan(1), epoch);
        WriteUInt32LittleEndian(frame.AsSpan(5), id);
        return frame;
    }

    internal static byte[] Candidate(uint epoch, uint id, IPEndPoint endpoint)
    {
        byte[] ip = endpoint.Address.GetAddressBytes();
        byte[] frame = Frame(MatchOp.Candidate, epoch, id, ip.Length + 2);
        WriteUInt16LittleEndian(frame.AsSpan(Header), (ushort)endpoint.Port);
        ip.CopyTo(frame, Header + 2);
        return frame;
    }
}

internal sealed class RelayPort(Func<uint, ReadOnlySpan<byte>, bool> send) : PacketTransport
{
    readonly Queue<(uint Id, ReadOnlyMemory<byte> Packet)> queue = new();
    internal override bool IsStream => true;

    internal void Deliver(uint sender, ReadOnlyMemory<byte> data)
    {
        if (queue.Count < 256 && data.Length is >= 5 and <= 1200) queue.Enqueue((sender, data));
    }

    internal override bool TryRead(out PacketAddress source, out ReadOnlyMemory<byte> packet)
    {
        if (queue.TryDequeue(out var p))
        {
            source = new PacketAddress(this, p.Id);
            packet = p.Packet;
            return true;
        }
        source = default;
        packet = default;
        return false;
    }

    internal override bool Write(object destination, ReadOnlySpan<byte> packet) => send((uint)destination, packet);
    public override void Dispose() => queue.Clear();
}
