using System;
using System.Collections.Generic;
using System.IO;
using System.Net.WebSockets;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

namespace ZEngine.Networking;

// A single loopback HTTP/1.1 endpoint, without an HTTP.sys URL reservation or an ASP.NET runtime.
// The front-end proxy terminates TLS and forwards upgrades to GET /. No HTTP bodies or pipelining.
internal static class WebSocketUpgrade
{
    internal static async Task<WebSocket> Accept(Stream stream, CancellationToken token)
    {
        var buffer = new byte[8192];
        int length = 0;
        while (!buffer.AsSpan(0, length).EndsWith("\r\n\r\n"u8))
        {
            if (length == buffer.Length) throw new IOException("Oversized WebSocket upgrade.");
            int n = await stream.ReadAsync(buffer.AsMemory(length), token).ConfigureAwait(false);
            if (n == 0) throw new EndOfStreamException();
            length += n;
        }
        string[] lines = Encoding.ASCII.GetString(buffer, 0, length - 4).Split("\r\n");
        var headers = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (string line in lines.AsSpan(1))
        {
            int colon = line.IndexOf(':');
            if (colon < 1 || !headers.TryAdd(line[..colon], line[(colon + 1)..].Trim()))
                throw new IOException("Malformed WebSocket header.");
        }
        if (lines[0] != "GET / HTTP/1.1" || !headers.ContainsKey("Host") ||
            headers.ContainsKey("Transfer-Encoding") || headers.GetValueOrDefault("Content-Length", "0") != "0" ||
            !string.Equals(headers.GetValueOrDefault("Upgrade"), "websocket", StringComparison.OrdinalIgnoreCase) ||
            !headers.TryGetValue("Connection", out string? connection) ||
            !Array.Exists(connection.Split(','), t => t.Trim().Equals("upgrade", StringComparison.OrdinalIgnoreCase)) ||
            headers.GetValueOrDefault("Sec-WebSocket-Version") != "13" ||
            !headers.TryGetValue("Sec-WebSocket-Key", out string? key) || key.Length != 24 ||
            !Convert.TryFromBase64String(key, new byte[16], out int size) || size != 16)
            throw new IOException("Expected a WebSocket upgrade on /.");

        // RFC 6455 section 4.2.2. This public handshake value is independent of the game credential.
        string accept = Convert.ToBase64String(SHA1.HashData(Encoding.ASCII.GetBytes(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")));
        string reply = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
                       $"Sec-WebSocket-Accept: {accept}\r\n\r\n";
        await stream.WriteAsync(Encoding.ASCII.GetBytes(reply), token).ConfigureAwait(false);
        return WebSocket.CreateFromStream(stream, isServer: true, subProtocol: null, keepAliveInterval: Timeout.InfiniteTimeSpan);
    }
}
