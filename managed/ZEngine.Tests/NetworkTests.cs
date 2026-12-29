using System;
using System.Collections.Generic;
using System.Linq;
using System.Net;
using System.Security.Cryptography;
using System.Threading;
using Xunit;
using ZEngine.Networking;

namespace ZEngine.Tests;

public sealed class NetworkTests
{
    static IPEndPoint Local => new(IPAddress.Loopback, 0);
    static readonly byte[] Key = RandomNumberGenerator.GetBytes(32);

    sealed class Clock(NetworkServer server, params NetworkClient[] clients)
    {
        public double Now;

        public void Step()
        {
            server.Update(Now);
            foreach (var client in clients) client.Update(Now);
            Now += 0.005;
            Thread.Yield();
        }

        public void Until(Func<bool> done, double seconds = 15)
        {
            double deadline = Now + seconds;
            while (!done() && Now < deadline) Step();
            Assert.True(done(), $"Condition did not hold after {seconds}s of simulated time");
        }
    }

    [Fact]
    public void EightPlayersReceiveOrderedFragmentsThroughLossAndJitter()
    {
        var options = new NetworkOptions { MaxPeers = 8, PacketLoss = 0.14, LatencySeconds = 0.04, JitterSeconds = 0.03, TimeoutSeconds = 30 };
        using var server = new NetworkServer(Local, Key, options);
        var clients = Enumerable.Range(0, 8).Select(i => new NetworkClient(server.LocalEndPoint, Key, options with { RandomSeed = i + 17 })).ToArray();
        try
        {
            var clock = new Clock(server, clients);
            clock.Until(() => clients.All(c => c.IsConnected));
            Assert.Equal(8, server.Peers.Count);
            var received = new Dictionary<uint, List<byte>>();
            var payload = RandomNumberGenerator.GetBytes(60000);
            server.OnRpc(1, (peer, bytes) =>
            {
                if (!received.TryGetValue(peer, out var messages)) received.Add(peer, messages = new());
                messages.Add(bytes.Span[0]);
                Assert.True(bytes.Span[1..].SequenceEqual(payload.AsSpan(1, bytes.Length - 1)));
                Assert.True(server.SendRpc(peer, 2, bytes.Span[..1]));
            }, 60000);
            var replies = new Dictionary<NetworkClient, List<byte>>();
            foreach (var client in clients)
            {
                replies.Add(client, new());
                client.OnRpc(2, bytes => replies[client].Add(bytes.Span[0]), 1);
                for (byte i = 1; i <= 3; i++)
                {
                    payload[0] = i;
                    Assert.True(client.SendRpc(1, payload.AsSpan(0, i == 2 ? 60000 : 8)));
                }
            }
            clock.Until(() => replies.Values.All(r => r.Count == 3), 28);
            foreach (var client in clients)
            {
                Assert.Equal(new byte[] { 1, 2, 3 }, received[client.PeerId]);
                Assert.Equal(received[client.PeerId], replies[client]);
                Assert.True(client.RoundTripSeconds > 0);
                Assert.InRange(client.ServerTime, clock.Now - 0.2, clock.Now + 0.2);
            }
            Assert.True(clients.Sum(c => c.Statistics.Retransmissions) > 0);
        }
        finally { foreach (var client in clients) client.Dispose(); }
    }

    [Fact]
    public void AdmissionIsPerCredentialAndReplacingASessionInvalidatesOldPackets()
    {
        var options = new NetworkOptions { TimeoutSeconds = 2, MaxPeers = 1 };
        using var server = new NetworkServer(Local, id => id == 42 ? Key : null, options);
        using var bad = new NetworkClient(server.LocalEndPoint, new byte[32], options, 42);
        using var unknown = new NetworkClient(server.LocalEndPoint, Key, options, 43);
        var clock = new Clock(server, bad, unknown);
        bool failed = false;
        bad.ConnectionFailed += () => failed = true;
        clock.Until(() => failed && !unknown.IsConnecting);
        Assert.Empty(server.Peers);
        using var first = new NetworkClient(server.LocalEndPoint, Key, options, 42);
        using var second = new NetworkClient(server.LocalEndPoint, Key, options, 42);
        var one = new Clock(server, first) { Now = clock.Now };
        one.Until(() => first.IsConnected);
        uint old = first.PeerId;
        var both = new Clock(server, first, second) { Now = one.Now };
        both.Until(() => second.IsConnected && !first.IsConnected);
        Assert.NotEqual(old, second.PeerId);
        Assert.Equal(42UL, server.CredentialId(second.PeerId));
        Assert.False(server.SendRpc(old, 1, default));
        Assert.Single(server.Peers);
        // The last client update sent a heartbeat. Stop polling the client and drain it before the idle interval.
        server.Update(both.Now);
        server.Update(both.Now + 3);
        Assert.Empty(server.Peers);
    }

    [Fact]
    public void WebSocketAdmissionUsesTheSharedCredentialTableAndPeerLimit()
    {
        var options = new NetworkOptions { MaxPeers = 1 };
        using var server = new NetworkServer(Local, id => id is 1 or 2 ? Key : null, options);
        var address = server.ListenWebSocket();
        Assert.Throws<InvalidOperationException>(() => server.ListenWebSocket());
        Assert.Throws<ArgumentException>(() => new NetworkClient(new Uri("ws://example.org/"), Key));
        using var udp = new NetworkClient(server.LocalEndPoint, Key, credentialId: 1);
        var clock = new Clock(server, udp);
        clock.Until(() => udp.IsConnected);
        uint oldId = udp.PeerId;
        using var other = new NetworkClient(address, Key, credentialId: 2);
        using var wrong = new NetworkClient(address, new byte[32], credentialId: 1);
        void Until(Func<bool> done, params NetworkClient[] clients)
        {
            long start = Environment.TickCount64;
            while (!done() && Environment.TickCount64 - start < 15000)
            {
                server.Update(clock.Now);
                udp.Update(clock.Now);
                foreach (var client in clients) client.Update(clock.Now);
                clock.Now += 0.01;
                Thread.Sleep(1);
            }
            Assert.True(done());
        }
        Until(() => !other.IsConnecting && wrong.Statistics.SentPackets > 0, wrong, other);
        Assert.True(other.Statistics.ReceivedPackets > 0);
        Assert.Equal(oldId, Assert.Single(server.Peers));
        Assert.False(other.IsConnected || wrong.IsConnected);
        other.Disconnect();
        wrong.Disconnect();
        using var web = new NetworkClient(address, Key, credentialId: 1);
        Until(() => web.IsConnected && !udp.IsConnected, web);
        Assert.Equal(web.PeerId, Assert.Single(server.Peers));
        Assert.Equal(1UL, server.CredentialId(web.PeerId));
        Assert.NotEqual(oldId, web.PeerId);
        var data = RandomNumberGenerator.GetBytes(60000);
        bool received = false;
        server.OnRpc(9, (id, payload) =>
        {
            Assert.Equal(web.PeerId, id);
            Assert.True(data.AsSpan().SequenceEqual(payload.Span));
            received = true;
        }, data.Length);
        Assert.True(web.SendRpc(9, data));
        Until(() => received, web);
        server.Disconnect(web.PeerId);
        Until(() => !web.IsConnected, web);
        Assert.Empty(server.Peers);
    }

    [Fact]
    public void ReplayTamperingAndCrossDirectionAreRejected()
    {
        var challenge = Handshake.Sign(Packet.Challenge, Handshake.Hello(7, Key), Key);
        using var sender = new Session(Key, challenge, false);
        using var receiver = new Session(Key, challenge, true);
        byte[] packet = new byte[1200], plaintext = new byte[1200];
        int length = sender.Seal(Packet.Reliable, "game data"u8, packet);
        var frame = packet.AsSpan(0, length);
        Assert.False(sender.Open(frame, plaintext, out _));
        foreach (int i in new[] { 4, 9, 15, length - 1 })
        {
            frame[i] ^= 1;
            Assert.False(receiver.Open(frame, plaintext, out _));
            frame[i] ^= 1;
        }
        Assert.True(receiver.Open(frame, plaintext, out int decoded));
        Assert.True(plaintext.AsSpan(0, decoded).SequenceEqual("game data"u8));
        Assert.False(receiver.Open(frame, plaintext, out _));
    }

    [Fact]
    public void SceneBarrierWorksOnLateJoinAndReconnectAndRpcLimitsApply()
    {
        using var server = new NetworkServer(Local, Key);
        server.ChangeScene(5);
        using var client = new NetworkClient(server.LocalEndPoint, Key);
        int scene = -1, ready = 0, calls = 0;
        uint token = 0;
        client.SceneRequested += (index, revision) => (scene, token) = (index, revision);
        server.SceneReady += _ => ready++;
        server.OnRpc(7, (peer, data) =>
        {
            Assert.Equal(client.PeerId, peer);
            Assert.Equal(1, data.Length);
            calls++;
        }, 1);
        var clock = new Clock(server, client);
        clock.Until(() => scene == 5);
        Assert.False(server.IsSceneReady(client.PeerId));
        uint previous = token;
        server.ChangeScene(6);
        clock.Until(() => scene == 6);
        Assert.False(client.ConfirmScene(previous));
        Assert.True(client.ConfirmScene(token));
        Assert.True(client.SendRpc(7, "x"u8, Delivery.Unreliable));
        Assert.True(client.SendRpc(7, "too big"u8));
        Assert.True(client.SendRpc(41, default));
        clock.Until(() => ready == 1 && server.Statistics.RejectedCalls == 2 && calls == 1);
        Assert.True(server.IsSceneReady(client.PeerId));
        uint old = client.PeerId;
        scene = -1;
        client.Reconnect();
        clock.Until(() => scene == 6);
        Assert.NotEqual(old, client.PeerId);
        Assert.False(server.IsSceneReady(client.PeerId));
        Assert.Equal(client.PeerId, Assert.Single(server.Peers));
        Assert.Throws<ArgumentOutOfRangeException>(() => client.SendRpc(0, default));
        Assert.Throws<ArgumentOutOfRangeException>(() => client.SendRpc(1, new byte[60001]));
        Assert.Throws<ArgumentOutOfRangeException>(() => client.Update(-1));
    }

    [Fact]
    public void SlowLinkMakesProgressEvenWithCompetingDatagrams()
    {
        var options = new NetworkOptions { BytesPerSecondPerPeer = 4096, TimeoutSeconds = 3 };
        using var server = new NetworkServer(Local, Key, options);
        using var client = new NetworkClient(server.LocalEndPoint, Key, options);
        var clock = new Clock(server, client);
        int count = 0;
        server.OnRpc(1, (_, data) => count += data.Length, 60000);
        server.OnRpc(2, (_, _) => { }, 0);
        clock.Until(() => client.IsConnected);
        Assert.True(client.SendRpc(1, new byte[60000]));
        Assert.True(client.SendRpc(1, new byte[60000]));
        for (int i = 0; i < 4000 && count < 120000 && client.IsConnected; i++)
        {
            clock.Step();
            client.SendRpc(2, default, Delivery.Unreliable);
        }
        Assert.True(client.IsConnected);
        Assert.Equal(120000, count);
    }

    [Fact]
    public void HandshakeUsesTheConfiguredDeadline()
    {
        var options = new NetworkOptions { LatencySeconds = 1.6, TimeoutSeconds = 12 };
        using var server = new NetworkServer(Local, Key, options);
        using var client = new NetworkClient(server.LocalEndPoint, Key, options);
        var clock = new Clock(server, client);
        clock.Until(() => client.IsConnected);
        Assert.Equal(client.PeerId, Assert.Single(server.Peers));
    }

    [Fact]
    public void BackpressureBoundsTheReliableQueueAndReleasesItOnAck()
    {
        using var server = new NetworkServer(Local, Key);
        using var client = new NetworkClient(server.LocalEndPoint, Key);
        var clock = new Clock(server, client);
        int count = 0;
        server.OnRpc(3, (_, _) => count++, 0);
        clock.Until(() => client.IsConnected);
        for (int i = 0; i < 64; i++) Assert.True(client.SendRpc(3, default));
        Assert.False(client.SendRpc(3, default));
        clock.Until(() => count == 64);
        clock.Step();
        Assert.True(client.SendRpc(3, default));
        clock.Until(() => count == 65);
    }
}
