using System;
using System.IO;
using System.Linq;
using System.Net;
using System.Security.Cryptography;
using System.Threading;
using Xunit;
using ZEngine.Entities;
using ZEngine.Networking;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Tests;

public sealed class MatchTests
{
    static IPEndPoint Local => new(IPAddress.Loopback, 0);
    static readonly byte[] Key = RandomNumberGenerator.GetBytes(32);

    sealed class Clock(MatchService service)
    {
        public double Now;
        public void Until(Func<bool> done, params MatchClient[] clients)
        {
            double deadline = Now + 12;
            do
            {
                service.Update(Now);
                foreach (var c in clients) c.Update(Now);
                if (done()) return;
                Thread.Sleep(1);
                Now += 0.005;
            } while (Now < deadline);
            Assert.Fail("Match timed out: " + string.Join(", ", clients.Select(c =>
                $"player={c.PlayerId} host={c.HostId} route={c.Route} error={c.Error} connected={c.Client?.IsConnected}")));
        }
    }

    [Fact]
    public void PrivateLobbyVersionCapacityCancellationAndReservationDeadline()
    {
        using var service = new MatchService(Local, 7, Key, new() { Capacity = 2, ReservationSeconds = 3 });
        var time = new Clock(service);
        using var owner = new MatchClient(service.WebSocketUri, 7, Key);
        owner.CreateLobby();
        time.Until(() => owner.Client?.IsConnected == true, owner);
        using var wrong = new MatchClient(service.WebSocketUri, 6, Key);
        wrong.JoinLobby(owner.LobbyCode);
        time.Until(() => wrong.Error == MatchError.VersionMismatch, owner, wrong);
        using var denied = new MatchClient(service.WebSocketUri, 7, new byte[32]);
        denied.FindMatch();
        time.Until(() => denied.Error == MatchError.AccessDenied, owner, denied);
        using var other = new MatchClient(service.WebSocketUri, 7, Key);
        other.FindMatch();
        time.Until(() => other.LobbyCode != 0, owner, other);
        Assert.NotEqual(owner.LobbyCode, other.LobbyCode);
        other.Leave();
        using var reserved = new MatchClient(service.WebSocketUri, 7, Key, new() { AutoAccept = false });
        reserved.JoinLobby(owner.LobbyCode);
        time.Until(() => owner.Members.Count == 2 && reserved.PlayerId != 0, owner, reserved);
        Assert.False(reserved.Accepted);
        using var full = new MatchClient(service.WebSocketUri, 7, Key);
        full.JoinLobby(owner.LobbyCode);
        time.Until(() => full.Error == MatchError.Full, owner, reserved, full);
        reserved.Leave();
        time.Until(() => owner.Members.Count == 1 && service.PlayerCount == 1, owner);
        using var expired = new MatchClient(service.WebSocketUri, 7, Key, new() { AutoAccept = false });
        expired.JoinLobby(owner.LobbyCode);
        time.Until(() => expired.Error == MatchError.Expired && owner.Members.Count == 1, owner, expired);
        Assert.Equal(1, service.LobbyCount);
    }

    struct Stats : IComponentData { public int Score; public ulong Ack; }
    static ReplicationSchema Schema() => new ReplicationSchema(1).Register<Stats>(1, 12, (span, value) =>
    {
        WriteInt32LittleEndian(span, value.Score);
        WriteUInt64LittleEndian(span[4..], value.Ack);
    }, span => new Stats { Score = ReadInt32LittleEndian(span), Ack = ReadUInt64LittleEndian(span[4..]) });

    [Fact]
    public void SearchesAreIsolatedByPoolAndAnUnstartedSearchCanBeCancelled()
    {
        using var service = new MatchService(Local, 1, Key);
        var time = new Clock(service);
        using var cancelled = new MatchClient(service.WebSocketUri, 1, Key);
        cancelled.FindMatch();
        cancelled.Leave();
        using var a = new MatchClient(service.WebSocketUri, 1, Key);
        using var b = new MatchClient(service.WebSocketUri, 1, Key);
        a.FindMatch(1);
        b.FindMatch(2);
        time.Until(() => a.Client?.IsConnected == true && b.Client?.IsConnected == true, a, b);
        Assert.NotEqual(a.LobbyCode, b.LobbyCode);
        Assert.Equal(2, service.PlayerCount);
        Assert.True(a.IsHost && b.IsHost);
        using var player = new MatchClient(service.WebSocketUri, 1, Key, new() { AutoAccept = false });
        player.FindMatch(1);
        time.Until(() => player.PlayerId != 0, player, a, b);
        Assert.Equal(a.LobbyCode, player.LobbyCode);
        Assert.True(player.Accept());
        time.Until(() => a.Members.All(m => m.Connected), player, a, b);
        Assert.False(player.IsHost);
    }

    [Fact]
    public void MixedDirectAndRelayedClientsShareAuthorityAndCanReconnect()
    {
        using var service = new MatchService(Local, 1, Key);
        var time = new Clock(service);
        var native = new MatchClientOptions { Rendezvous = service.LocalEndPoint };
        using var host = new MatchClient(service.WebSocketUri, 1, Key, native);
        using var direct = new MatchClient(service.WebSocketUri, 1, Key, native);
        using var browser = new MatchClient(service.WebSocketUri, 1, Key, new() { CanHost = false });
        browser.FindMatch();
        time.Until(() => browser.Accepted, browser);
        Assert.False(browser.IsHost);
        host.FindMatch();
        time.Until(() => host.Client?.IsConnected == true, host, browser);
        direct.FindMatch();
        MatchClient[] clients = [host, direct, browser];
        time.Until(() => host.Server?.Peers.Count == 3 && clients.All(c => c.Client?.IsConnected == true), clients);
        Assert.Equal(MatchRoute.Direct, direct.Route);
        Assert.Equal(MatchRoute.Relay, browser.Route);
        Assert.True(service.RelayedPackets > 0);
        using var world = new World("authority");
        using var first = new World("direct");
        using var second = new World("relayed");
        using var replicas = new ReplicationServer(host.Server!, world, Schema());
        using var a = new ReplicationClient(direct.Client!, first, Schema());
        using var b = new ReplicationClient(browser.Client!, second, Schema());
        var e = world.EntityManager.CreateEntity(typeof(Stats));
        var id = replicas.Spawn(e, browser.PlayerId);
        int calls = 0;
        host.Server!.OnRpc(1, (peer, data) =>
        {
            calls++;
            if (replicas.IsOwner(peer, id)) world.EntityManager.SetComponentData(e, new Stats { Score = data.Span[0] });
        }, 1);
        Assert.True(browser.Client!.SendRpc(1, [7]));
        Assert.True(direct.Client!.SendRpc(1, [99]));
        time.Until(() => calls == 2, clients);
        replicas.Publish(1);
        time.Until(() => a.Count == 1 && b.Count == 1, clients);
        Assert.True(a.TryGetEntity(id, out var ea));
        Assert.True(b.TryGetEntity(id, out var eb));
        Assert.Equal(7, first.EntityManager.GetComponentData<Stats>(ea).Score);
        Assert.Equal(7, second.EntityManager.GetComponentData<Stats>(eb).Score);
        Assert.Equal(browser.PlayerId, first.EntityManager.GetComponentData<NetworkIdentity>(ea).Owner);
        browser.Client.Reconnect();
        time.Until(() => browser.Client.IsConnected && b.Count == 0, clients);
        Assert.Equal(browser.PlayerId, browser.Client.PeerId);
        replicas.TransferOwnership(id, browser.PlayerId);
        replicas.Publish(2);
        time.Until(() => b.Count == 1, clients);
    }

    [Fact]
    public void BlockedRendezvousFallsBackWithoutLosingTheReservation()
    {
        using var service = new MatchService(Local, 1, Key);
        var time = new Clock(service);
        using var host = new MatchClient(service.WebSocketUri, 1, Key);
        host.FindMatch();
        time.Until(() => host.IsHost, host);
        using var guest = new MatchClient(service.WebSocketUri, 1, Key,
            new() { Rendezvous = service.LocalEndPoint, DirectSeconds = 0.4 });
        guest.FindMatch();
        time.Until(() => guest.Route == MatchRoute.Punching, host, guest);
        double start = time.Now;
        time.Until(() => guest.Client?.IsConnected == true, host, guest);
        Assert.True(time.Now - start >= 0.4);
        Assert.Equal(MatchRoute.Relay, guest.Route);
        Assert.Equal(guest.PlayerId, guest.Client!.PeerId);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void OneSuccessorRestoresTheCommittedWorldAndInputWatermark(bool graceful)
    {
        using var service = new MatchService(Local, 1, Key, new() { TimeoutSeconds = 2 });
        var time = new Clock(service);
        using var host = new MatchClient(service.WebSocketUri, 1, Key);
        using var next = new MatchClient(service.WebSocketUri, 1, Key);
        using var last = new MatchClient(service.WebSocketUri, 1, Key);
        host.FindMatch();
        time.Until(() => host.IsHost, host);
        next.FindMatch();
        time.Until(() => next.Client?.IsConnected == true, host, next);
        last.FindMatch();
        time.Until(() => host.Members.Count == 3 && host.Members.All(m => m.Connected), host, next, last);
        uint epoch = host.Epoch;
        using var oldWorld = new World("old");
        using var newWorld = new World("new");
        using var oldReplicas = new ReplicationServer(host.Server!, oldWorld, Schema());
        var e = oldWorld.EntityManager.CreateEntity(typeof(Stats));
        oldWorld.EntityManager.SetComponentData(e, new Stats { Score = 29, Ack = 70 });
        uint id = oldReplicas.Spawn(e, last.PlayerId);
        uint deleted = oldReplicas.Spawn(oldWorld.EntityManager.CreateEntity());
        oldReplicas.Despawn(deleted);
        byte[] checkpoint = oldReplicas.SaveCheckpoint(90, [42]);
        Assert.True(host.Checkpoint(90, checkpoint));
        Assert.False(host.Checkpoint(89, checkpoint));
        Assert.False(last.Checkpoint(91, [0]));
        time.Until(() => host.CommittedTick == 90, host, next, last);
        ReplicationServer? restored = null;
        int promotions = 0;
        next.HostStarted += (server, state) =>
        {
            promotions++;
            restored = new ReplicationServer(server, newWorld, Schema());
            Assert.Throws<InvalidDataException>(() => restored.LoadCheckpoint(state.Span[..^2]));
            Assert.Equal(new byte[] { 42 }, restored.LoadCheckpoint(state.Span));
        };
        last.HostStarted += (_, _) => promotions++;
        if (graceful) host.Leave();
        // Otherwise stop pumping the host while leaving its TCP socket open.
        time.Until(() => next.IsHost && last.HostId == next.PlayerId && last.Client?.IsConnected == true &&
            next.Server!.Peers.Count == 2, next, last);
        using var replicas = Assert.IsType<ReplicationServer>(restored);
        Assert.Equal(1, promotions);
        Assert.Equal(epoch + 1, next.Epoch);
        Assert.Equal(90UL, replicas.LastTick);
        Assert.True(replicas.IsOwner(last.Client!.PeerId, id));
        Assert.True(replicas.TryGetEntity(id, out var resumed));
        var stats = newWorld.EntityManager.GetComponentData<Stats>(resumed);
        Assert.Equal(29, stats.Score);
        var inputs = new InputBuffer<byte>(initialTick: stats.Ack);
        Assert.False(inputs.Push(70, 1));
        Assert.True(inputs.Push(71, 1));
        Assert.True(replicas.Spawn(newWorld.EntityManager.CreateEntity()) > deleted);
        replicas.Publish(91);
        time.Until(() => host.Server == null, host, next, last);
    }
}
