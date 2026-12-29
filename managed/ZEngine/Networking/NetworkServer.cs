using System;
using System.Collections.Generic;
using System.Net;
using System.Security.Cryptography;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

/// <summary>One simulation for native UDP and optional WebSocket connections. Call Update on the simulation thread, then step the world and publish.</summary>
public sealed class NetworkServer : IDisposable
{
    readonly PacketPort port;
    readonly bool lobbyIds;
    readonly byte[]? groupKey;
    readonly Func<ulong, byte[]?>? resolve;
    readonly Dictionary<PacketAddress, (byte[] Challenge, double Expires)> challenges = new();
    readonly Dictionary<PacketAddress, Peer> endpoints = new();
    readonly Dictionary<uint, Peer> peers = new();
    readonly Dictionary<ushort, (int Limit, Action<uint, ReadOnlyMemory<byte>> Handler)> handlers = new();
    readonly List<uint> expired = new();
    uint nextId;
    bool disposed;
    uint sceneRevision;
    int sceneIndex;
    readonly HashSet<uint> ready = new(), pendingScene = new();

    public IPEndPoint LocalEndPoint => port.Local;
    public IReadOnlyCollection<uint> Peers => peers.Keys;
    public NetworkStatistics Statistics => port.Stats;
    public double Time => port.Now;
    public event Action<uint>? Connected, Disconnected, SceneReady;
    internal event Action? SceneChanging;
    internal event Action<uint, ReadOnlyMemory<byte>>? ReplicaReceived;

    /// <summary>A group key authorizes any holder. For distinct player identities use the credential resolver.</summary>
    public NetworkServer(IPEndPoint local, ReadOnlySpan<byte> key, NetworkOptions? options = null)
    {
        groupKey = Handshake.CopyKey(key);
        port = new PacketPort(local ?? throw new ArgumentNullException(nameof(local)), options);
    }

    /// <summary>Resolve a credential id from a local cache to a unique 32-byte key, or null to deny admission.</summary>
    public NetworkServer(IPEndPoint local, Func<ulong, byte[]?> resolveCredential, NetworkOptions? options = null)
    {
        resolve = resolveCredential ?? throw new ArgumentNullException(nameof(resolveCredential));
        port = new PacketPort(local ?? throw new ArgumentNullException(nameof(local)), options);
    }

    /// <summary>Listen on loopback TCP (0 selects a free port). Terminate public WSS at a local TLS proxy.</summary>
    public Uri ListenWebSocket(int port = 0) => this.port.ListenWebSocket(port);

    internal NetworkServer(RelayPort relay, IPEndPoint local, Func<ulong, byte[]?> resolveCredential, NetworkOptions options)
        : this(local, resolveCredential, options)
    {
        lobbyIds = true;
        port.AttachRelay(relay);
    }

    internal UdpPort Udp => port.Udp;
    internal (uint Revision, int Index) Scene => (sceneRevision, sceneIndex);
    internal void RestoreScene(uint revision, int index) => (sceneRevision, sceneIndex) = (revision, index);

    public ulong CredentialId(uint peer) => peers[peer].Credential;
    public double RoundTripSeconds(uint peer) => peers[peer].Rtt;

    /// <summary>Only registered methods can be invoked. Validate ownership, input and game rules in the handler.</summary>
    public void OnRpc(ushort method, Action<uint, ReadOnlyMemory<byte>> handler, int maxBytes)
    {
        CheckMethod(method, maxBytes);
        ArgumentNullException.ThrowIfNull(handler);
        handlers.Add(method, (maxBytes, handler));
    }

    internal static void CheckMethod(ushort method, int maxBytes)
    {
        if (method is 0 or ushort.MaxValue) throw new ArgumentOutOfRangeException(nameof(method));
        if (maxBytes is < 0 or > Peer.MaxPayload) throw new ArgumentOutOfRangeException(nameof(maxBytes));
    }

    public bool SendRpc(uint peer, ushort method, ReadOnlySpan<byte> payload, Delivery delivery = Delivery.Reliable)
    {
        CheckMethod(method, payload.Length);
        return peers.TryGetValue(peer, out var link) && link.Queue(method, payload, delivery);
    }

    internal bool SendReplica(uint peer, ReadOnlySpan<byte> payload, Delivery delivery)
        => peers.TryGetValue(peer, out var link) && link.Queue(0, payload, delivery, sceneRevision);

    /// <summary>Announce the build index to all current and future clients. Load the server's own scene separately.</summary>
    public void ChangeScene(int buildIndex)
    {
        if (buildIndex < 0) throw new ArgumentOutOfRangeException(nameof(buildIndex));
        sceneIndex = buildIndex;
        sceneRevision = checked(sceneRevision + 1);
        ready.Clear();
        SceneChanging?.Invoke();
        foreach (var peer in peers.Values) SendScene(peer);
    }

    public bool IsSceneReady(uint peer) => peers.ContainsKey(peer) && (sceneRevision == 0 || ready.Contains(peer));

    void SendScene(Peer peer)
    {
        Span<byte> data = stackalloc byte[8];
        WriteUInt32LittleEndian(data, sceneRevision);
        WriteInt32LittleEndian(data[4..], sceneIndex);
        if (!peer.Queue(ushort.MaxValue, data, Delivery.Reliable)) pendingScene.Add(peer.Id);
        else pendingScene.Remove(peer.Id);
    }

    void Dispatch(uint peer, ReadOnlyMemory<byte> data)
    {
        ushort method = ReadUInt16LittleEndian(data.Span);
        data = data[2..];
        if (method == 0)
        {
            if (data.Length >= 4 && ReadUInt32LittleEndian(data.Span) == sceneRevision) ReplicaReceived?.Invoke(peer, data[4..]);
        }
        else if (method == ushort.MaxValue && sceneRevision != 0 && data.Length == 4 &&
                 ReadUInt32LittleEndian(data.Span) == sceneRevision)
        {
            if (ready.Add(peer)) SceneReady?.Invoke(peer);
        }
        else if (handlers.TryGetValue(method, out var rpc) && data.Length <= rpc.Limit) rpc.Handler(peer, data);
        else port.Stats.RejectedCalls++;
    }

    public void Update() => Update(port.Elapsed);

    /// <summary>Use a monotonic clock in seconds. Do not mix explicit simulation time and wall time.</summary>
    public void Update(double nowSeconds)
    {
        port.Pump(nowSeconds, Receive);
        if (disposed) return;
        foreach (var (address, entry) in challenges)
            if (entry.Expires <= port.Now || address.Transport.IsClosed(address.Id)) challenges.Remove(address);
        foreach (var peer in peers.Values)
        {
            if (pendingScene.Contains(peer.Id)) SendScene(peer);
            if (!peer.Tick()) expired.Add(peer.Id);
        }
        foreach (uint id in expired) Disconnect(id);
        expired.Clear();
    }

    void Receive(PacketAddress address, ReadOnlySpan<byte> data)
    {
        var type = (Packet)data[4];
        endpoints.TryGetValue(address, out var current);
        if (type is not (Packet.Hello or Packet.Proof))
        {
            if (current != null && !current.Receive(data)) Disconnect(current.Id, false);
            return;
        }
        if (data.Length != Handshake.Length) return;
        ulong credential = ReadUInt64LittleEndian(data[5..]);
        if (lobbyIds && (credential is 0 or > uint.MaxValue ||
            (address.Transport is RelayPort && (uint)address.Id != credential))) return;
        if (groupKey != null && credential != 0) return;
        byte[]? key = groupKey ?? resolve!(credential);
        if (key == null || !Handshake.Verify(data, key)) return;
        if (current != null && current.Credential == credential && data[13..29].SequenceEqual(current.ClientNonce))
        {
            current.Welcome();
            return;
        }
        // A stream has one handshake. A new login must open a new socket.
        if (current != null && address.Transport is WebSocketPort) return;
        bool pending = challenges.TryGetValue(address, out var entry) && entry.Expires > port.Now;
        if (type == Packet.Hello)
        {
            if (!pending || !data[5..29].SequenceEqual(entry.Challenge.AsSpan(5, 24)))
            {
                if (challenges.Count >= port.Options.MaxPeers * 2) return;
                entry = (Handshake.Sign(Packet.Challenge, data.ToArray(), key), port.Now + port.Options.TimeoutSeconds);
                challenges[address] = entry;
            }
            port.Send(address, entry.Challenge);
            return;
        }
        if (!pending || !data[5..45].SequenceEqual(entry.Challenge.AsSpan(5, 40))) return;
        challenges.Remove(address);
        // Only a fresh proof from this address can replace a live connection.
        if (current != null) Disconnect(current.Id);
        if (resolve != null)
            foreach (var peer in peers.Values)
                if (peer.Credential == credential) { Disconnect(peer.Id); break; }
        if (disposed || peers.Count >= port.Options.MaxPeers)
        {
            address.Transport.Close(address.Id);
            return;
        }
        var link = new Peer(port, address, key, data, lobbyIds ? (uint)credential : checked(++nextId), Dispatch);
        address.Transport.Admit(address.Id);
        peers.Add(link.Id, link);
        endpoints.Add(address, link);
        link.Welcome();
        if (sceneRevision != 0) SendScene(link);
        Connected?.Invoke(link.Id);
    }

    public void Disconnect(uint peer) => Disconnect(peer, true);

    void Disconnect(uint id, bool notify)
    {
        if (!peers.Remove(id, out var link)) return;
        endpoints.Remove(link.Address);
        ready.Remove(id);
        pendingScene.Remove(id);
        if (notify) link.Send(Packet.Close, default);
        link.Address.Transport.Close(link.Address.Id);
        link.Dispose();
        Disconnected?.Invoke(id);
    }

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        try
        {
            foreach (uint id in peers.Keys) Disconnect(id);
        }
        finally
        {
            foreach (var peer in peers.Values) peer.Dispose();
            peers.Clear();
            endpoints.Clear();
            challenges.Clear();
            port.Dispose();
            if (groupKey != null) CryptographicOperations.ZeroMemory(groupKey);
        }
    }
}
