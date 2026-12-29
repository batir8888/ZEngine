using System;
using System.Net;
using System.Net.Sockets;

namespace ZEngine.Networking;

internal sealed class UdpPort : PacketTransport
{
    readonly Socket socket;
    EndPoint sender;
    readonly byte[] receive = new byte[1201];
    internal IPEndPoint Local => (IPEndPoint)socket.LocalEndPoint!;
    internal Action<IPEndPoint, ReadOnlySpan<byte>>? OnProbe;

    internal UdpPort(IPEndPoint local)
    {
        if (OperatingSystem.IsBrowser() || !System.Security.Cryptography.AesGcm.IsSupported)
            throw new PlatformNotSupportedException("ZEngine UDP multiplayer needs a native player with AES-GCM.");
        socket = new Socket(local.AddressFamily, SocketType.Dgram, ProtocolType.Udp);
        try
        {
            socket.Blocking = false;
            socket.ReceiveBufferSize = 1024 * 1024;
            socket.Bind(local);
            sender = Local;
        }
        catch { socket.Dispose(); throw; }
    }

    static bool Transient(SocketException e) => e.SocketErrorCode is SocketError.WouldBlock or SocketError.MessageSize
        or SocketError.ConnectionReset or SocketError.ConnectionRefused or SocketError.NoBufferSpaceAvailable
        or SocketError.HostUnreachable or SocketError.NetworkUnreachable or SocketError.NetworkReset;

    internal override bool Write(object destination, ReadOnlySpan<byte> packet)
    {
        try { return socket.SendTo(packet, SocketFlags.None, (IPEndPoint)destination) == packet.Length; }
        catch (SocketException e) when (Transient(e)) { return false; }
    }

    internal override bool TryRead(out PacketAddress source, out ReadOnlyMemory<byte> packet)
    {
        try
        {
            int size = socket.ReceiveFrom(receive, SocketFlags.None, ref sender);
            if (size == 20 && OnProbe != null && receive.AsSpan(0, 4).SequenceEqual("ZNP1"u8))
                OnProbe((IPEndPoint)sender, receive.AsSpan(4, 16));
            source = new PacketAddress(this, sender);
            packet = receive.AsMemory(0, size);
            return true;
        }
        catch (SocketException e) when (Transient(e))
        {
            source = new PacketAddress(this, sender);
            packet = default;
            return e.SocketErrorCode != SocketError.WouldBlock;
        }
    }

    public override void Dispose() => socket.Dispose();
}
