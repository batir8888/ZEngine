using System;
using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Threading;
using System.Threading.Tasks;

namespace ZEnginePackages.Voice
{
    public interface IVoiceTransport : IDisposable
    {
        bool IsReady { get; }
        bool IsClosed { get; }
        void Send(ReadOnlySpan<byte> packet);
        bool TryReceive(out byte[] packet);
    }

    /// <summary>Non-blocking UDP transport for Windows and Linux players (minimum voice latency).</summary>
    public sealed class UdpVoiceTransport : IVoiceTransport
    {
        readonly UdpClient _udp;
        readonly IPEndPoint _remote;
        bool _disposed;

        public bool IsReady => !_disposed;
        public bool IsClosed => _disposed;

        public UdpVoiceTransport(IPEndPoint remote)
        {
            _remote = remote ?? throw new ArgumentNullException(nameof(remote));
            _udp = new UdpClient(remote.AddressFamily);
            _udp.Client.Blocking = false;
            try
            {
                // Disable Windows ICMP Port Unreachable SIO_UDP_CONNRESET exception on unconnected sockets.
                if (OperatingSystem.IsWindows())
                    _udp.Client.IOControl((IOControlCode)(-1744830452), new byte[] { 0, 0, 0, 0 }, null);
            }
            catch { }
            _udp.Connect(_remote);
        }

        public void Send(ReadOnlySpan<byte> packet)
        {
            if (_disposed || packet.IsEmpty) return;
            try
            {
                _udp.Client.Send(packet);
            }
            catch (SocketException) { }
            catch (ObjectDisposedException) { }
        }

        public bool TryReceive(out byte[] packet)
        {
            packet = Array.Empty<byte>();
            if (_disposed) return false;
            try
            {
                if (_udp.Available <= 0) return false;
                IPEndPoint any = new IPEndPoint(_remote.AddressFamily == AddressFamily.InterNetworkV6 ? IPAddress.IPv6Any : IPAddress.Any, 0);
                packet = _udp.Receive(ref any);
                return packet.Length > 0;
            }
            catch (SocketException)
            {
                return false;
            }
            catch (ObjectDisposedException)
            {
                return false;
            }
        }

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            try { _udp.Dispose(); } catch { }
        }
    }

    /// <summary>
    /// Binary WebSocket transport backed by <see cref="ClientWebSocket"/>.
    /// Works identically in Web builds (Mono browser-wasm) and native desktop builds (Windows/Linux).
    /// </summary>
    public sealed class WebSocketVoiceTransport : IVoiceTransport
    {
        readonly ClientWebSocket _ws = new();
        readonly CancellationTokenSource _cts = new();
        readonly ConcurrentQueue<byte[]> _rx = new();
        readonly ConcurrentQueue<byte[]> _tx = new();
        readonly SemaphoreSlim _txSignal = new(0);
        volatile bool _ready;
        volatile bool _closed;
        bool _disposed;

        public bool IsReady => _ready && !_closed && !_disposed;
        public bool IsClosed => _closed || _disposed;

        public WebSocketVoiceTransport(Uri uri)
        {
            if (uri == null) throw new ArgumentNullException(nameof(uri));
            _ = RunAsync(uri);
        }

        async Task RunAsync(Uri uri)
        {
            try
            {
                await _ws.ConnectAsync(uri, _cts.Token).ConfigureAwait(false);
                _ready = true;
                Task sendTask = SendLoopAsync();
                Task recvTask = RecvLoopAsync();
                await Task.WhenAny(sendTask, recvTask).ConfigureAwait(false);
            }
            catch
            {
                // Handled by closed flag.
            }
            finally
            {
                _ready = false;
                _closed = true;
            }
        }

        async Task SendLoopAsync()
        {
            while (!_cts.IsCancellationRequested && _ws.State == WebSocketState.Open)
            {
                await _txSignal.WaitAsync(_cts.Token).ConfigureAwait(false);
                while (_tx.TryDequeue(out byte[]? frame))
                {
                    if (_ws.State != WebSocketState.Open) return;
                    await _ws.SendAsync(frame, WebSocketMessageType.Binary, endOfMessage: true, _cts.Token).ConfigureAwait(false);
                }
            }
        }

        async Task RecvLoopAsync()
        {
            byte[] buf = new byte[4096];
            while (!_cts.IsCancellationRequested && _ws.State == WebSocketState.Open)
            {
                int total = 0;
                WebSocketReceiveResult res;
                do
                {
                    if (total == buf.Length) Array.Resize(ref buf, buf.Length * 2);
                    res = await _ws.ReceiveAsync(new ArraySegment<byte>(buf, total, buf.Length - total), _cts.Token).ConfigureAwait(false);
                    if (res.MessageType == WebSocketMessageType.Close) return;
                    total += res.Count;
                } while (!res.EndOfMessage && total < 65536);

                if (res.MessageType == WebSocketMessageType.Binary && total > 0)
                {
                    if (_rx.Count < 256)
                    {
                        byte[] copy = new byte[total];
                        Buffer.BlockCopy(buf, 0, copy, 0, total);
                        _rx.Enqueue(copy);
                    }
                }
            }
        }

        public void Send(ReadOnlySpan<byte> packet)
        {
            if (_disposed || _closed || packet.IsEmpty) return;
            if (_tx.Count >= 128) return;
            _tx.Enqueue(packet.ToArray());
            try { _txSignal.Release(); } catch { }
        }

        public bool TryReceive(out byte[] packet)
        {
            if (_rx.TryDequeue(out byte[]? item) && item != null)
            {
                packet = item;
                return true;
            }
            packet = Array.Empty<byte>();
            return false;
        }

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            _closed = true;
            _ready = false;
            try { _cts.Cancel(); } catch { }
            try { _ws.Dispose(); } catch { }
            try { _cts.Dispose(); } catch { }
            try { _txSignal.Dispose(); } catch { }
        }
    }
}
