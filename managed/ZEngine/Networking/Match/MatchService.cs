using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;
using System.Security.Cryptography;
using static System.Buffers.Binary.BinaryPrimitives;
using static ZEngine.Networking.MatchWire;

namespace ZEngine.Networking;

public sealed record MatchServiceOptions
{
    public int Capacity { get; init; } = 8;
    public int MaxConnections { get; init; } = 128;
    public double ReservationSeconds { get; init; } = 15;
    public double TimeoutSeconds { get; init; } = 10;
}

/// <summary>One coordinator for a game version. Run independently of all player hosts.
/// Expose the loopback WebSocket through a TLS proxy, and the UDP endpoint for rendezvous.</summary>
public sealed class MatchService : IDisposable
{
    sealed class Lobby(uint code, uint pool, bool listed)
    {
        internal readonly uint Code = code, Pool = pool;
        internal readonly bool Listed = listed;
        internal readonly List<Seat> Seats = new();
        internal Seat? Host;
        internal uint Epoch;
        internal byte[] State = [];
        internal ulong Tick;
    }

    sealed class Seat(uint id, object socket, Lobby lobby, bool canHost)
    {
        internal readonly uint Id = id;
        internal readonly object Socket = socket;
        internal readonly Lobby Room = lobby;
        internal readonly bool CanHost = canHost;
        internal readonly byte[] Key = new byte[32];
        internal readonly Guid Token = Guid.NewGuid();
        internal bool Accepted, Connected;
        internal double Deadline, LastSeen;
        internal IPEndPoint? Observed, Pending;
        internal Guid Challenge;
        internal double ProbeExpires;
    }

    readonly Dictionary<object, Seat> seats = new();
    readonly Dictionary<uint, Lobby> rooms = new();
    readonly Dictionary<Guid, Seat> tokens = new();
    readonly WebSocketPort web;
    readonly UdpPort udp;
    readonly MatchServiceOptions settings;
    readonly byte[] key;
    readonly uint version;
    readonly long start = Stopwatch.GetTimestamp();
    uint nextId;
    double now;
    bool disposed;

    public Uri WebSocketUri { get; }
    public IPEndPoint LocalEndPoint => udp.Local;
    public int LobbyCount => rooms.Count;
    public int PlayerCount => seats.Count;
    public long RelayedPackets { get; private set; }

    public MatchService(IPEndPoint local, uint version, ReadOnlySpan<byte> accessKey, MatchServiceOptions? options = null,
                        int? webSocketPort = null)
    {
        settings = options ?? new();
        if (settings.Capacity is < 1 or > 32 || settings.MaxConnections is < 1 or > 4096 ||
            !(settings.ReservationSeconds is >= 1 and <= 300) || !(settings.TimeoutSeconds is >= 1 and <= 300))
            throw new ArgumentOutOfRangeException(nameof(options));
        this.version = version;
        key = Handshake.CopyKey(accessKey);
        web = new WebSocketPort(new NetworkOptions { MaxPeers = settings.MaxConnections, TimeoutSeconds = settings.TimeoutSeconds }, MaxMessage);
        udp = new UdpPort(local);
        // Port zero asks the OS for a free port per transport. A free UDP port can be reserved for TCP.
        try { WebSocketUri = web.Listen(webSocketPort ?? local.Port); }
        catch { udp.Dispose(); web.Dispose(); throw; }
    }

    public void Update() => Update(Stopwatch.GetElapsedTime(start).TotalSeconds);

    public void Update(double nowSeconds)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (!double.IsFinite(nowSeconds) || nowSeconds < now) throw new ArgumentOutOfRangeException(nameof(nowSeconds));
        now = nowSeconds;
        web.Poll();
        // A delayed heartbeat must not revive an expired host or accept an expired offer.
        foreach (var s in seats.Values)
            if (now - s.LastSeen >= settings.TimeoutSeconds || (!s.Connected && now >= s.Deadline))
                Remove(s, MatchError.Expired);
        for (int i = 0; i < 2048 && web.TryRead(out var source, out var message); i++)
        {
            if (message.Length < Header) continue;
            var data = message.Span;
            if (seats.TryGetValue(source.Id, out var seat)) Handle(seat, data);
            else Reserve(source.Id, data);
        }
        for (int i = 0; i < 256 && udp.TryRead(out var source, out var packet); i++)
            Probe((IPEndPoint)source.Id, packet.Span);
        foreach (var s in seats.Values)
            if (web.IsClosed(s.Socket)) Remove(s, MatchError.ConnectionLost);
    }

    void Reject(object socket, MatchError reason)
    {
        web.Admit(socket);
        web.Write(socket, Frame(MatchOp.Error, id: (uint)reason));
        web.Close(socket);
    }

    void Reserve(object socket, ReadOnlySpan<byte> data)
    {
        var op = (MatchOp)data[0];
        if (op is not (MatchOp.Find or MatchOp.Create or MatchOp.Join) || data.Length != Header + 37 ||
            !CryptographicOperations.FixedTimeEquals(key, data[^32..]))
        {
            Reject(socket, MatchError.AccessDenied);
            return;
        }
        if (ReadUInt32LittleEndian(data[1..]) != version) { Reject(socket, MatchError.VersionMismatch); return; }
        if (seats.Count >= settings.MaxConnections) { Reject(socket, MatchError.Full); return; }
        uint pool = ReadUInt32LittleEndian(data[Header..]);
        bool canHost = data[Header + 4] != 0;
        bool Fits(Lobby r) => r.Seats.Count < settings.Capacity &&
            (canHost || r.Seats.Count + 1 < settings.Capacity || r.Seats.Exists(p => p.CanHost));
        Lobby? room = null;
        if (op == MatchOp.Join)
        {
            if (!rooms.TryGetValue(ReadUInt32LittleEndian(data[5..]), out room) || room.Pool != pool)
            {
                Reject(socket, MatchError.LobbyNotFound);
                return;
            }
        }
        else if (op == MatchOp.Find)
        {
            foreach (var r in rooms.Values)
                if (r.Listed && r.Pool == pool && Fits(r)) { room = r; break; }
        }
        if (room == null)
        {
            if (!canHost && settings.Capacity == 1) { Reject(socket, MatchError.Full); return; }
            uint code;
            do { code = (uint)RandomNumberGenerator.GetInt32(10000000, 100000000); } while (rooms.ContainsKey(code));
            room = new Lobby(code, pool, op == MatchOp.Find);
            rooms.Add(code, room);
        }
        if (!Fits(room)) { Reject(socket, MatchError.Full); return; }
        var seat = new Seat(checked(++nextId), socket, room, canHost)
        {
            Deadline = now + settings.ReservationSeconds, LastSeen = now
        };
        web.Admit(socket);
        seats.Add(socket, seat);
        tokens.Add(seat.Token, seat);
        room.Seats.Add(seat);
        RandomNumberGenerator.Fill(seat.Key);
        Publish(room);
    }

    void Handle(Seat s, ReadOnlySpan<byte> data)
    {
        Lobby room = s.Room;
        var op = (MatchOp)data[0];
        if (op == MatchOp.Leave) { Remove(s, MatchError.None); return; }
        if (op == MatchOp.Pulse) { s.LastSeen = now; Send(s, Frame(MatchOp.Pulse, room.Epoch)); return; }
        if (op == MatchOp.Accept && !s.Accepted)
        {
            s.Accepted = true;
            Elect(room);
            return;
        }
        if (!s.Accepted || room.Host == null || ReadUInt32LittleEndian(data[1..]) != room.Epoch) return;
        uint id = ReadUInt32LittleEndian(data[5..]);
        var payload = data[Header..];
        bool host = s == room.Host;
        switch (op)
        {
            case MatchOp.Probe when payload.Length == 16 && s.Pending != null && now < s.ProbeExpires:
                if (new Guid(payload) == s.Challenge)
                {
                    bool changed = !s.Pending.Equals(s.Observed);
                    s.Observed = s.Pending;
                    s.Pending = null;
                    if (changed) Pair(s);
                }
                break;
            case MatchOp.Connected when host:
            case MatchOp.Disconnected when host:
                var member = room.Seats.Find(p => p.Id == id && p.Accepted);
                bool connected = op == MatchOp.Connected;
                if (member != null && member.Connected != connected)
                {
                    member.Connected = connected;
                    if (!connected) member.Deadline = now + settings.ReservationSeconds;
                    Publish(room);
                }
                break;
            case MatchOp.ToHost when id == s.Id:
                Forward(room.Host, data);
                break;
            case MatchOp.ToPlayer when host:
                if (room.Seats.Find(p => p.Id == id && p.Accepted) is { } recipient) Forward(recipient, data);
                break;
            case MatchOp.Checkpoint when host && payload.Length is > 8 and <= MaxState + 8:
                ulong tick = ReadUInt64LittleEndian(payload);
                if (tick <= room.Tick) break;
                room.State = payload[8..].ToArray();
                room.Tick = tick;
                var ack = Frame(MatchOp.Committed, room.Epoch, size: 8);
                WriteUInt64LittleEndian(ack.AsSpan(Header), tick);
                Send(s, ack);
                break;
        }
    }

    void Forward(Seat target, ReadOnlySpan<byte> frame)
    {
        if (frame.Length is >= Header + 5 and <= Header + 1200 &&
            frame.Slice(Header, 4).SequenceEqual("ZNW1"u8) && web.Write(target.Socket, frame)) RelayedPackets++;
    }

    void Remove(Seat s, MatchError error)
    {
        var room = s.Room;
        seats.Remove(s.Socket);
        tokens.Remove(s.Token);
        room.Seats.Remove(s);
        CryptographicOperations.ZeroMemory(s.Key);
        if (error == MatchError.None) web.Close(s.Socket);
        else Reject(s.Socket, error);
        if (room.Seats.Count == 0) rooms.Remove(room.Code);
        else if (s == room.Host) { room.Host = null; Elect(room); }
        else Publish(room);
    }

    void Elect(Lobby room)
    {
        if (room.Host != null) { Publish(room); return; }
        room.Host = room.Seats.Find(p => p.CanHost && p.Accepted && !web.IsClosed(p.Socket) &&
            now - p.LastSeen < settings.TimeoutSeconds && (p.Connected || now < p.Deadline));
        room.Epoch = checked(room.Epoch + 1);
        foreach (var s in room.Seats)
        {
            RandomNumberGenerator.Fill(s.Key);
            s.Observed = s.Pending = null;
            if (s.Connected)
            {
                s.Connected = false;
                s.Deadline = now + settings.ReservationSeconds;
            }
        }
        Publish(room);
        if (room.Host == null) return;
        var promote = Frame(MatchOp.Promote, room.Epoch, room.Host.Id, 8 + room.State.Length);
        WriteUInt64LittleEndian(promote.AsSpan(Header), room.Tick);
        room.State.CopyTo(promote, Header + 8);
        Send(room.Host, promote);
    }

    void Send(Seat seat, byte[] bytes)
    {
        // A lost control message could leave two different membership views. Fail the stream instead.
        if (!web.Write(seat.Socket, bytes)) web.Close(seat.Socket);
    }

    void Publish(Lobby room)
    {
        foreach (var target in room.Seats)
        {
            byte[] frame = Frame(MatchOp.Roster, room.Epoch, target.Id, 24 + room.Seats.Count * 37);
            var body = frame.AsSpan(Header);
            WriteUInt32LittleEndian(body, room.Code);
            WriteUInt32LittleEndian(body[4..], room.Host?.Id ?? 0);
            target.Token.TryWriteBytes(body[8..24]);
            body = body[24..];
            foreach (var member in room.Seats)
            {
                WriteUInt32LittleEndian(body, member.Id);
                body[4] = (byte)((member.CanHost ? 1 : 0) | (member.Accepted ? 2 : 0) | (member.Connected ? 4 : 0));
                if (member.Accepted && (member == target || target == room.Host)) member.Key.CopyTo(body[5..37]);
                body = body[37..];
            }
            Send(target, frame);
        }
    }

    // Only advertise an endpoint that returned a fresh UDP challenge over its own control stream.
    void Probe(IPEndPoint endpoint, ReadOnlySpan<byte> data)
    {
        if (data.Length != 20 || !data[..4].SequenceEqual("ZNP0"u8) ||
            !tokens.TryGetValue(new Guid(data[4..]), out var s) || !s.Accepted || s.Room.Host == null) return;
        if (now >= s.ProbeExpires || s.Pending == null || !s.Pending.Equals(endpoint))
        {
            s.Pending = endpoint;
            s.Challenge = Guid.NewGuid();
            s.ProbeExpires = now + 3;
        }
        Span<byte> reply = stackalloc byte[20];
        "ZNP1"u8.CopyTo(reply);
        s.Challenge.TryWriteBytes(reply[4..]);
        udp.Write(endpoint, reply);
    }

    void Pair(Seat seat)
    {
        var host = seat.Room.Host!;
        if (host.Observed == null) return;
        foreach (var peer in seat.Room.Seats)
        {
            if (peer == host || peer.Observed == null || (seat != host && seat != peer)) continue;
            Send(host, Candidate(seat.Room.Epoch, peer.Id, peer.Observed));
            Send(peer, Candidate(seat.Room.Epoch, host.Id, host.Observed));
        }
    }

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        foreach (var s in seats.Values) CryptographicOperations.ZeroMemory(s.Key);
        CryptographicOperations.ZeroMemory(key);
        web.Dispose();
        udp.Dispose();
        seats.Clear();
        tokens.Clear();
        rooms.Clear();
    }
}
