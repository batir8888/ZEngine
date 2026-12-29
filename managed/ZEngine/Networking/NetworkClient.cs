using System;
using System.Collections.Generic;
using System.Net;
using System.Security.Cryptography;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

/// <summary>One remote server. Events and RPC handlers run synchronously on the caller's simulation thread.</summary>
public sealed class NetworkClient : IDisposable
{
    readonly PacketPort port;
    PacketAddress remote;
    readonly Uri? webUri;
    readonly byte[] key;
    readonly ulong credential;
    readonly Dictionary<ushort, (int Limit, Action<ReadOnlyMemory<byte>> Handler)> handlers = new();
    byte[] hello;
    Peer? link;
    double nextHello, started = -1;
    bool connecting = true, disposed;
    uint sceneRevision;

    public uint PeerId => link?.Id ?? 0;
    public bool IsConnected => PeerId != 0;
    public bool IsConnecting => connecting;
    public double RoundTripSeconds => link?.Rtt ?? 0;
    public double ServerTime => port.Now + (link?.ClockOffset ?? 0);
    public NetworkStatistics Statistics => port.Stats;
    public event Action? Connected, Disconnected, ConnectionFailed;
    public event Action<int, uint>? SceneRequested;
    internal event Action? SceneChanging;
    internal event Action<ReadOnlyMemory<byte>>? ReplicaReceived;

    public NetworkClient(IPEndPoint remote, ReadOnlySpan<byte> key, NetworkOptions? options = null, ulong credentialId = 0)
        : this(remote, key, options, credentialId, null) { }

    internal NetworkClient(IPEndPoint remote, ReadOnlySpan<byte> key, NetworkOptions? options, ulong credentialId, UdpPort? udp)
    {
        if (remote.Port == 0) throw new ArgumentOutOfRangeException(nameof(remote));
        this.key = Handshake.CopyKey(key);
        credential = credentialId;
        hello = Handshake.Hello(credential, this.key);
        port = new PacketPort(new IPEndPoint(remote.AddressFamily == System.Net.Sockets.AddressFamily.InterNetwork
            ? IPAddress.Any : IPAddress.IPv6Any, 0), options, udp);
        this.remote = port.Remote(new IPEndPoint(remote.Address, remote.Port));
    }

    internal NetworkClient(RelayPort relay, uint host, byte[] key, NetworkOptions options, uint id)
    {
        this.key = Handshake.CopyKey(key);
        credential = id;
        hello = Handshake.Hello(id, this.key, web: true);
        port = new PacketPort(null, options, relay);
        remote = new PacketAddress(relay, host);
    }

    internal static void ValidateUri(Uri remote)
    {
        ArgumentNullException.ThrowIfNull(remote);
        if (!remote.IsAbsoluteUri || !(remote.Scheme == "wss" || remote.Scheme == "ws" && remote.IsLoopback)
            || remote.UserInfo.Length != 0 || remote.Fragment.Length != 0 || remote.Port == 0)
            throw new ArgumentException("Expected a wss:// URL or a loopback ws:// URL.", nameof(remote));
    }

    /// <summary>Connect asynchronously with WSS. Plain WS is only available on loopback.</summary>
    public NetworkClient(Uri remote, ReadOnlySpan<byte> key, NetworkOptions? options = null, ulong credentialId = 0)
    {
        ValidateUri(remote);
        webUri = remote;
        this.key = Handshake.CopyKey(key);
        credential = credentialId;
        hello = Handshake.Hello(credential, this.key, web: true);
        port = new PacketPort(null, options);
        this.remote = port.Connect(remote);
    }

    public void OnRpc(ushort method, Action<ReadOnlyMemory<byte>> handler, int maxBytes)
    {
        NetworkServer.CheckMethod(method, maxBytes);
        ArgumentNullException.ThrowIfNull(handler);
        handlers.Add(method, (maxBytes, handler));
    }

    public bool SendRpc(ushort method, ReadOnlySpan<byte> payload, Delivery delivery = Delivery.Reliable)
    {
        NetworkServer.CheckMethod(method, payload.Length);
        return link?.Queue(method, payload, delivery) == true;
    }

    internal bool SendReplica(ReadOnlySpan<byte> payload, Delivery delivery) => link?.Queue(0, payload, delivery, sceneRevision) == true;

    /// <summary>Call once the scene requested by the server has loaded locally. A stale completion is ignored.</summary>
    public bool ConfirmScene(uint revision)
    {
        if (revision == 0 || revision != sceneRevision) return false;
        Span<byte> data = stackalloc byte[4];
        WriteUInt32LittleEndian(data, revision);
        return link?.Queue(ushort.MaxValue, data, Delivery.Reliable) == true;
    }

    void Dispatch(uint _, ReadOnlyMemory<byte> data)
    {
        ushort method = ReadUInt16LittleEndian(data.Span);
        data = data[2..];
        if (method == 0)
        {
            if (data.Length >= 4 && ReadUInt32LittleEndian(data.Span) == sceneRevision) ReplicaReceived?.Invoke(data[4..]);
        }
        else if (method == ushort.MaxValue && data.Length == 8)
        {
            sceneRevision = ReadUInt32LittleEndian(data.Span);
            SceneChanging?.Invoke();
            SceneRequested?.Invoke(ReadInt32LittleEndian(data.Span[4..]), sceneRevision);
        }
        else if (handlers.TryGetValue(method, out var rpc) && data.Length <= rpc.Limit) rpc.Handler(data);
        else port.Stats.RejectedCalls++;
    }

    public void Update() => Update(port.Elapsed);

    public void Update(double nowSeconds)
    {
        port.Pump(nowSeconds, Receive);
        if (disposed) return;
        if (connecting)
        {
            if (started < 0) started = port.Now;
            if (remote.Transport.IsClosed(remote.Id) || port.Now - started >= port.Options.TimeoutSeconds)
            {
                Close(false);
                ConnectionFailed?.Invoke();
            }
            else if (port.Now >= nextHello)
            {
                port.Send(remote, hello);
                nextHello = port.Now + 0.25;
            }
        }
        else if (link != null && !link.Tick()) Disconnect();
    }

    void Receive(PacketAddress address, ReadOnlySpan<byte> data)
    {
        if (!address.Equals(remote)) return;
        if ((Packet)data[4] == Packet.Challenge)
        {
            if (!connecting || !Handshake.Verify(data, key) || !data[5..29].SequenceEqual(hello.AsSpan(5, 24))) return;
            link?.Dispose();
            link = new Peer(port, remote, key, data, 0, Dispatch);
            port.Send(remote, Handshake.Sign(Packet.Proof, data.ToArray(), key));
            return;
        }
        if (link == null) return;
        if (!link.Receive(data)) Close(false);
        else if (connecting && IsConnected)
        {
            remote.Transport.Admit(remote.Id);
            connecting = false;
            Connected?.Invoke();
        }
    }

    public void Reconnect()
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        Disconnect();
        hello = Handshake.Hello(credential, key, remote.Transport.IsStream);
        if (webUri != null) remote = port.Connect(webUri);
        started = -1;
        nextHello = 0;
        connecting = true;
    }

    public void Disconnect() => Close(true);

    void Close(bool notify)
    {
        connecting = false;
        bool active = IsConnected;
        if (active && notify) link!.Send(Packet.Close, default);
        remote.Transport.Close(remote.Id);
        link?.Dispose();
        link = null;
        sceneRevision = 0;
        if (active) Disconnected?.Invoke();
    }

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        try { Disconnect(); }
        finally
        {
            port.Dispose();
            CryptographicOperations.ZeroMemory(key);
        }
    }
}
