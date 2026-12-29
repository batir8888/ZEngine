using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Threading;
using System.Threading.Channels;
using System.Threading.Tasks;

namespace ZEngine.Networking;

// Each binary WebSocket message carries one complete game packet. I/O never calls game code.
// Only Poll/TryRead touch the routing table and dispatch messages on the simulation thread.
internal sealed class WebSocketPort(NetworkOptions options, int maxBytes = 1200) : PacketTransport
{
    readonly Queue<Connection> connections = new();
    TcpListener? listener;
    Task previousClose = Task.CompletedTask;
    internal override bool IsStream => true;

    internal Uri Listen(int port)
    {
        if (OperatingSystem.IsBrowser()) throw new PlatformNotSupportedException();
        listener = new TcpListener(IPAddress.Loopback, port);
        listener.Start();
        listener.Server.Blocking = false;
        return new Uri($"ws://{listener.LocalEndpoint}/");
    }

    internal PacketAddress Connect(Uri uri)
    {
        var connection = new Connection(maxBytes);
        connections.Enqueue(connection);
        connection.Start(uri, null, previousClose);
        return new PacketAddress(this, connection);
    }

    internal override void Poll()
    {
        for (int i = connections.Count; i > 0; i--)
        {
            var link = connections.Dequeue();
            if ((link.Closed && (link.Closing || !link.Incoming.Reader.TryPeek(out _))) ||
                (!link.Admitted && Stopwatch.GetElapsedTime(link.Started).TotalSeconds >= options.TimeoutSeconds))
                link.Dispose();
            else connections.Enqueue(link);
        }
        if (listener == null) return;
        // Reserve room for handshakes even at capacity (a credential can replace an existing session).
        for (int i = 0; i < 16 && connections.Count < 2 * options.MaxPeers && listener.Pending(); i++)
        {
            TcpClient client;
            try { client = listener.AcceptTcpClient(); }
            catch (SocketException e) when (e.SocketErrorCode is SocketError.WouldBlock or SocketError.ConnectionReset) { break; }
            var link = new Connection(maxBytes);
            connections.Enqueue(link);
            link.Start(null, client, Task.CompletedTask);
        }
    }

    internal override bool TryRead(out PacketAddress source, out ReadOnlyMemory<byte> packet)
    {
        for (int i = connections.Count; i > 0; i--)
        {
            var link = connections.Dequeue();
            connections.Enqueue(link);
            if (link.Closing || !link.Incoming.Reader.TryRead(out var bytes)) continue;
            source = new PacketAddress(this, link);
            packet = bytes;
            return true;
        }
        source = default;
        packet = default;
        return false;
    }

    internal override bool Write(object destination, ReadOnlySpan<byte> packet)
        => destination is Connection link && !link.Closed && !link.Closing && link.Outgoing.Writer.TryWrite(packet.ToArray());

    internal override bool IsClosed(object destination) => ((Connection)destination).Closed;
    internal override void Admit(object destination) => ((Connection)destination).Admitted = true;
    internal override void Close(object destination)
    {
        var link = (Connection)destination;
        if (link.Closed || link.Closing) return;
        if (!link.Admitted) { link.Dispose(); return; }
        // A browser may keep a cancelled WebSocket alive for several seconds. Drain Close and
        // wait for the other end before reconnecting, so a full match has a slot for this player.
        link.Finish();
        if (listener == null) previousClose = link.Completion;
    }

    public override void Dispose()
    {
        listener?.Stop();
        while (connections.TryDequeue(out var link)) link.Dispose();
    }

    sealed class Connection(int limit) : IDisposable
    {
        internal readonly long Started = Stopwatch.GetTimestamp();
        internal bool Admitted;
        internal bool Closing { get; private set; }
        internal Task Completion { get; private set; } = Task.CompletedTask;
        internal readonly Channel<byte[]> Incoming = Channel.CreateBounded<byte[]>(256);
        internal readonly Channel<byte[]> Outgoing = Channel.CreateBounded<byte[]>(256);
        readonly CancellationTokenSource stop = new();
        internal bool Closed => stop.IsCancellationRequested;

        internal void Start(Uri? uri, TcpClient? client, Task previous) => Completion = Run(uri, client, previous);

        internal void Finish()
        {
            Closing = true;
            stop.CancelAfter(TimeSpan.FromSeconds(1));
            Outgoing.Writer.TryComplete();
        }

        async Task Run(Uri? uri, TcpClient? client, Task previous)
        {
            WebSocket? socket = null;
            try
            {
                if (client == null)
                {
                    await previous.ConfigureAwait(false);
                    stop.Token.ThrowIfCancellationRequested();
                    var ws = new ClientWebSocket();
                    socket = ws;
                    await ws.ConnectAsync(uri!, stop.Token).ConfigureAwait(false);
                }
                else
                {
                    client.Client.Blocking = true;
                    client.NoDelay = true;
                    socket = await WebSocketUpgrade.Accept(client.GetStream(), stop.Token).ConfigureAwait(false);
                }
                Task receive = Receive(socket), send = Send(socket);
                var first = await Task.WhenAny(receive, send).ConfigureAwait(false);
                if (first == send && send.IsCompletedSuccessfully)
                    await receive.ConfigureAwait(false);
                Dispose();
                await Task.WhenAll(receive, send).ConfigureAwait(false);
            }
            catch (Exception e) when (e is IOException or OperationCanceledException or WebSocketException
                or SocketException or InvalidOperationException) { }
            finally
            {
                Dispose();
                socket?.Dispose();
                client?.Dispose();
            }
        }

        async Task Send(WebSocket socket)
        {
            await foreach (byte[] bytes in Outgoing.Reader.ReadAllAsync(stop.Token).ConfigureAwait(false))
                await socket.SendAsync(bytes.AsMemory(), WebSocketMessageType.Binary, true, stop.Token).ConfigureAwait(false);
            if (!Closed)
                await socket.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, "", stop.Token).ConfigureAwait(false);
        }

        async Task Receive(WebSocket socket)
        {
            var buffer = new byte[limit + 1];
            int used = 0;
            while (!Closed)
            {
                var part = await socket.ReceiveAsync(buffer.AsMemory(used), stop.Token).ConfigureAwait(false);
                used += part.Count;
                if (part.MessageType != WebSocketMessageType.Binary || used > limit) return;
                if (!part.EndOfMessage) continue;
                await Incoming.Writer.WriteAsync(buffer[..used], stop.Token).ConfigureAwait(false);
                used = 0;
            }
        }

        public void Dispose()
        {
            stop.Cancel();
            Outgoing.Writer.TryComplete();
            Incoming.Writer.TryComplete();
        }
    }
}
