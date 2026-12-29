using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using static System.Buffers.Binary.BinaryPrimitives;
using static ZEngine.Networking.MatchWire;

namespace ZEngine.Networking;

public sealed record MatchClientOptions
{
    /// <summary>Public UDP endpoint of the coordinator. Omit for a relay-only connection.</summary>
    public IPEndPoint? Rendezvous { get; init; }
    public double DirectSeconds { get; init; } = 2;
    public bool CanHost { get; init; } = true;
    public bool AutoAccept { get; init; } = true;
    public NetworkOptions Network { get; init; } = new();
}

/// <summary>One lobby membership. Call Update on the simulation thread. It also pumps the current
/// game client and, for the elected native player only, the authoritative game server.</summary>
public sealed class MatchClient : IDisposable
{
    readonly WebSocketPort web;
    readonly Uri coordinator;
    object socket = null!;
    byte[]? request;
    readonly MatchClientOptions settings;
    readonly byte[] key;
    readonly uint version;
    readonly long start = Stopwatch.GetTimestamp();
    readonly Dictionary<uint, byte[]> keys = new();
    readonly List<LobbyMember> roster = new();
    readonly Dictionary<uint, (IPEndPoint Address, double Until)> punches = new();
    readonly byte[] probe = new byte[20];
    RelayPort? upstream, downstream;
    UdpPort? pending;
    bool requested, accepted, accepting, closed, disposed;
    double now, nextPulse, lastPulse = -1, nextProbe, nextPunch, deadline;
    ulong sentTick;

    public uint LobbyCode { get; private set; }
    public uint PlayerId { get; private set; }
    public uint HostId { get; private set; }
    public uint Epoch { get; private set; }
    public bool IsHost => Server != null;
    public bool Accepted => accepted;
    public IReadOnlyList<LobbyMember> Members => roster;
    public MatchError Error { get; private set; }
    public MatchRoute Route { get; private set; }
    public ulong CommittedTick { get; private set; }
    public NetworkClient? Client { get; private set; }
    public NetworkServer? Server { get; private set; }
    public event Action? LobbyChanged, HostStopped;
    public event Action<NetworkServer, ReadOnlyMemory<byte>>? HostStarted;
    public event Action<NetworkClient>? ClientStarted;
    public event Action<MatchError>? Failed;

    public MatchClient(Uri coordinator, uint version, ReadOnlySpan<byte> accessKey, MatchClientOptions? options = null)
    {
        NetworkClient.ValidateUri(coordinator);
        settings = options ?? new();
        if (!(settings.DirectSeconds is >= 0 and <= 30) || settings.Rendezvous?.Port == 0)
            throw new ArgumentOutOfRangeException(nameof(options));
        this.version = version;
        key = Handshake.CopyKey(accessKey);
        web = new WebSocketPort(settings.Network, MaxMessage);
        this.coordinator = coordinator;
        "ZNP0"u8.CopyTo(probe);
    }

    /// <summary>Fill the oldest compatible public lobby, or open a new one.</summary>
    public void FindMatch(uint pool = 0) => Request(MatchOp.Find, pool, 0);
    public void CreateLobby(uint pool = 0) => Request(MatchOp.Create, pool, 0);
    public void JoinLobby(uint code, uint pool = 0) => Request(MatchOp.Join, pool, code);

    void Request(MatchOp op, uint pool, uint code)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (requested || closed) throw new InvalidOperationException("Create a new MatchClient for each search.");
        request = Frame(op, version, code, 37);
        WriteUInt32LittleEndian(request.AsSpan(Header), pool);
        request[Header + 4] = (byte)(settings.CanHost && !OperatingSystem.IsBrowser() ? 1 : 0);
        key.CopyTo(request, Header + 5);
        requested = true;
    }

    public bool Accept()
    {
        if (closed || PlayerId == 0 || accepted || accepting) return false;
        accepting = true;
        return Send(Frame(MatchOp.Accept));
    }

    /// <summary>Submit a full replacement state. Only acknowledge actions once CommittedTick reaches their tick.</summary>
    public bool Checkpoint(ulong tick, ReadOnlySpan<byte> state)
    {
        if (!IsHost || closed || tick <= sentTick) return false;
        if (state.Length is 0 or > MaxState) throw new ArgumentOutOfRangeException(nameof(state));
        var packet = Frame(MatchOp.Checkpoint, Epoch, size: 8 + state.Length);
        WriteUInt64LittleEndian(packet.AsSpan(Header), tick);
        state.CopyTo(packet.AsSpan(Header + 8));
        if (!web.Write(socket, packet)) return false;
        sentTick = tick;
        return true;
    }

    public void Update() => Update(Stopwatch.GetElapsedTime(start).TotalSeconds);

    public void Update(double nowSeconds)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (closed || !requested) return;
        if (!double.IsFinite(nowSeconds) || nowSeconds < now) throw new ArgumentOutOfRangeException(nameof(nowSeconds));
        now = nowSeconds;
        // Delay reservation until the first simulation step. Loading assets or compiling shaders
        // between scene creation and this frame must not consume the admission deadline.
        if (request != null)
        {
            socket = web.Connect(coordinator).Id;
            bool sent = Send(request);
            CryptographicOperations.ZeroMemory(request);
            request = null;
            if (!sent) return;
        }
        if (lastPulse < 0) lastPulse = now;
        web.Poll();
        for (int i = 0; i < 512 && !closed && web.TryRead(out _, out var packet); i++) Receive(packet);
        if (closed) return;
        if (web.IsClosed(socket) || now - lastPulse >= settings.Network.TimeoutSeconds)
        {
            Close(MatchError.ConnectionLost);
            return;
        }
        if (now >= nextPulse)
        {
            nextPulse = now + 0.25;
            if (!Send(Frame(MatchOp.Pulse))) return;
        }
        if (HostId == 0 || !accepted) return;
        if (Route == MatchRoute.None)
        {
            if (HostId != PlayerId && settings.Rendezvous != null && settings.DirectSeconds > 0 && !OperatingSystem.IsBrowser())
            {
                Route = MatchRoute.Punching;
                deadline = now + settings.DirectSeconds;
                pending = new UdpPort(Local());
                pending.OnProbe = Answer;
            }
            else UseRelay();
        }
        Traverse();
        Server?.Update(now);
        Client?.Update(now);
        if (closed || Client == null) return;
        if (!Client.IsConnected && !Client.IsConnecting)
        {
            if (Route == MatchRoute.Relay) Client.Reconnect();
            else UseRelay();
        }
    }

    IPEndPoint Local() => new(settings.Rendezvous?.AddressFamily == AddressFamily.InterNetworkV6
        ? IPAddress.IPv6Any : IPAddress.Any, 0);

    void Traverse()
    {
        if (Route == MatchRoute.Punching && now >= deadline) { UseRelay(); return; }
        if (settings.Rendezvous == null || OperatingSystem.IsBrowser()) return;
        var udp = Server?.Udp ?? pending;
        if (udp != null && now >= nextProbe)
        {
            udp.Write(settings.Rendezvous, probe);
            nextProbe = now + (Server != null ? 1 : 0.2);
        }
        if (pending != null)
            for (int i = 0; i < 32 && pending.TryRead(out _, out _); ++i) { }
        if (Server != null && now >= nextPunch)
        {
            nextPunch = now + 0.1;
            foreach (var (id, p) in punches)
            {
                if (now >= p.Until || Server.IsSceneReady(id)) punches.Remove(id);
                else Server.Udp.Write(p.Address, "ZNP2"u8);
            }
        }
    }

    void Answer(IPEndPoint source, ReadOnlySpan<byte> nonce)
    {
        if (!source.Equals(settings.Rendezvous)) return;
        var frame = Frame(MatchOp.Probe, Epoch, size: 16);
        nonce.CopyTo(frame.AsSpan(Header));
        web.Write(socket, frame);
    }

    void UseRelay()
    {
        pending?.Dispose();
        pending = null;
        Client?.Dispose();
        Route = MatchRoute.Relay;
        upstream = new RelayPort((_, packet) => Forward(MatchOp.ToHost, PlayerId, packet));
        Client = new NetworkClient(upstream, HostId, keys[PlayerId], settings.Network, PlayerId);
        ClientStarted?.Invoke(Client);
    }

    bool Forward(MatchOp op, uint id, ReadOnlySpan<byte> data)
    {
        if (closed) return false;
        var frame = Frame(op, Epoch, id, data.Length);
        data.CopyTo(frame.AsSpan(Header));
        return web.Write(socket, frame);
    }

    bool Send(byte[] packet)
    {
        if (web.Write(socket, packet)) return true;
        Close(MatchError.ConnectionLost);
        return false;
    }

    void Receive(ReadOnlyMemory<byte> packet)
    {
        if (packet.Length < Header) return;
        var op = (MatchOp)packet.Span[0];
        uint epoch = ReadUInt32LittleEndian(packet.Span[1..]), id = ReadUInt32LittleEndian(packet.Span[5..]);
        packet = packet[Header..];
        var data = packet.Span;
        if (op == MatchOp.Error) { Close((MatchError)id); return; }
        if (op == MatchOp.Pulse) { lastPulse = now; return; }
        if (op == MatchOp.Roster && data.Length >= 24 && (data.Length - 24) % 37 == 0)
        {
            web.Admit(socket);
            if (epoch != Epoch) ResetRoutes();
            Epoch = epoch;
            PlayerId = id;
            LobbyCode = ReadUInt32LittleEndian(data);
            HostId = ReadUInt32LittleEndian(data[4..]);
            data[8..24].CopyTo(probe.AsSpan(4));
            ClearKeys();
            roster.Clear();
            for (data = data[24..]; !data.IsEmpty; data = data[37..])
            {
                uint member = ReadUInt32LittleEndian(data);
                byte flags = data[4];
                bool joined = (flags & 2) != 0;
                roster.Add(new(member, (flags & 1) != 0, joined, (flags & 4) != 0));
                if (joined && (HostId == PlayerId || member == PlayerId)) keys[member] = data[5..37].ToArray();
            }
            if (Server != null)
                foreach (uint peer in Server.Peers)
                    if (!keys.ContainsKey(peer)) Server.Disconnect(peer);
            accepted = keys.ContainsKey(PlayerId);
            if (!accepted && settings.AutoAccept) Accept();
            LobbyChanged?.Invoke();
            return;
        }
        if (!accepted || epoch != Epoch || HostId == 0) return;
        switch (op)
        {
            case MatchOp.Promote when id == PlayerId && HostId == id && Server == null && data.Length >= 8:
                sentTick = CommittedTick = ReadUInt64LittleEndian(data);
                downstream = new RelayPort((peer, bytes) => Forward(MatchOp.ToPlayer, peer, bytes));
                Server = new NetworkServer(downstream, Local(), credential => keys.GetValueOrDefault((uint)credential), settings.Network);
                Server.Udp.OnProbe = Answer;
                Server.Connected += peer => Send(Frame(MatchOp.Connected, Epoch, peer));
                Server.Disconnected += peer =>
                {
                    if (!closed && keys.ContainsKey(peer)) Send(Frame(MatchOp.Disconnected, Epoch, peer));
                };
                HostStarted?.Invoke(Server, packet[8..]);
                break;
            case MatchOp.Candidate when data.Length is 6 or 18:
                var endpoint = new IPEndPoint(new IPAddress(data[2..]), ReadUInt16LittleEndian(data));
                if (Server != null && keys.ContainsKey(id)) punches[id] = (endpoint, now + 3);
                else if (pending != null && id == HostId && now < deadline)
                {
                    pending.OnProbe = null;
                    Client = new NetworkClient(endpoint, keys[PlayerId], settings.Network, PlayerId, pending);
                    Client.Connected += () => Route = MatchRoute.Direct;
                    pending = null;
                    ClientStarted?.Invoke(Client);
                }
                break;
            case MatchOp.ToHost when keys.ContainsKey(id):
                downstream?.Deliver(id, packet);
                break;
            case MatchOp.ToPlayer when id == PlayerId:
                upstream?.Deliver(HostId, packet);
                break;
            case MatchOp.Committed when IsHost && data.Length == 8:
                CommittedTick = ReadUInt64LittleEndian(data);
                break;
        }
    }

    void ClearKeys()
    {
        foreach (var bytes in keys.Values) CryptographicOperations.ZeroMemory(bytes);
        keys.Clear();
    }

    void ResetRoutes()
    {
        Client?.Dispose();
        Client = null;
        if (Server != null)
        {
            HostStopped?.Invoke();
            Server.Dispose();
            Server = null;
        }
        pending?.Dispose();
        pending = null;
        upstream = downstream = null;
        punches.Clear();
        nextProbe = nextPunch = 0;
        sentTick = CommittedTick = 0;
        Route = MatchRoute.None;
    }

    /// <summary>Cancel a reservation or leave a running match, initiating election if necessary.</summary>
    public void Leave() => Close(MatchError.None);

    void Close(MatchError error)
    {
        if (closed) return;
        closed = true;
        Error = error;
        if (socket != null)
        {
            if (error == MatchError.None) web.Write(socket, Frame(MatchOp.Leave));
            web.Close(socket);
        }
        if (request != null) CryptographicOperations.ZeroMemory(request);
        ResetRoutes();
        ClearKeys();
        roster.Clear();
        accepted = false;
        HostId = PlayerId = LobbyCode = 0;
        if (error != MatchError.None) Failed?.Invoke(error);
    }

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        try { Leave(); }
        finally
        {
            web.Dispose();
            CryptographicOperations.ZeroMemory(key);
        }
    }
}
