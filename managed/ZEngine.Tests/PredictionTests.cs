using System;
using Xunit;
using ZEngine.Networking;
using ZEngine.Transforms;

namespace ZEngine.Tests;

public sealed class PredictionTests
{
    [Fact]
    public void MissingInputIsConsumedOnceAndOwnerReplaysOnlyUnconfirmedCommands()
    {
        static LocalTransform Step(LocalTransform t, int dx) => t.Translate(new float3(dx, 0, 0));
        var client = new PredictionBuffer<LocalTransform, int>(LocalTransform.Identity, Step);
        var server = new InputBuffer<int>(capacity: 3);

        client.Predict(1, 1);
        client.Predict(2, 2);
        Assert.Equal(7, client.Predict(3, 4).Position.x);
        Assert.True(client.TryGetInput(1, out int redundantInput));
        Assert.True(server.Push(3, 4));
        Assert.False(server.Push(3, 400));
        Assert.True(server.Push(1, redundantInput));
        Assert.False(server.Push(ulong.MaxValue, 1000));

        Assert.True(server.Consume(out int first));
        var position = Step(LocalTransform.Identity, first);
        Assert.False(server.Consume(out int missing));
        position = Step(position, missing);
        Assert.False(server.Push(2, 2));
        Assert.Equal(1, server.Count);
        Assert.True(client.Reconcile(server.AcknowledgedTick, position));
        Assert.Equal(5, client.State.Position.x);
        Assert.False(client.TryGetInput(2, out _));
        Assert.Equal(1, client.PendingCount);

        Assert.True(server.Consume(out int last));
        position = Step(position, last);
        Assert.Equal(client.State.Position, position.Position);
        Assert.True(client.Reconcile(3, position));
        Assert.False(client.Reconcile(1, LocalTransform.Identity));
        Assert.Equal(0, client.PendingCount);
        Assert.Equal(5, client.State.Position.x);
        Assert.True(server.Push(4, 1));
        server.Reset();
        Assert.Equal(0, server.Count);
        Assert.False(server.Consume(out _));
    }

    [Fact]
    public void EvictedCommandsNeverProduceAPartialReplayAndNewerAuthorityCatchesUp()
    {
        var client = new PredictionBuffer<int, int>(0, (a, b) => 10 * a + b, capacity: 2);
        client.Predict(1, 1);
        client.Predict(2, 2);
        client.Predict(3, 3);
        client.Predict(4, 4);
        Assert.Throws<ArgumentOutOfRangeException>(() => client.Predict(4, 8));
        Assert.False(client.Reconcile(1, 9));
        Assert.Equal(1234, client.State);
        Assert.True(client.Reconcile(2, 9));
        Assert.Equal(934, client.State);
        Assert.True(client.Reconcile(8, 6));
        Assert.Equal(8UL, client.LatestTick);
        Assert.Equal(0, client.PendingCount);
        Assert.Equal(67, client.Predict(9, 7));
        client.Reset(10);
        Assert.False(client.TryGetInput(9, out _));
        Assert.Equal(101, client.Predict(1, 1));
    }

    [Fact]
    public void RemoteTransformInterpolatesPositionScaleAndRotationAfterReordering()
    {
        var remote = new InterpolationBuffer<LocalTransform>(NetworkInterpolation.LerpTransform, 3, delayTicks: 2);
        Assert.False(remote.TrySample(0, out _));
        Assert.True(remote.Push(3, LocalTransform.Identity));
        Assert.True(remote.Push(8, LocalTransform.FromPositionRotationScale(
            new float3(6, 0, 0), quaternion.RotateY(math.PI / 2), 3)));
        Assert.True(remote.Push(4, LocalTransform.Identity));
        Assert.False(remote.Push(4, LocalTransform.FromScale(100)));
        Assert.False(remote.Push(1, LocalTransform.Identity));
        Assert.True(remote.Push(6, LocalTransform.FromPosition(2, 0, 0)));
        Assert.Equal(3, remote.Count);
        Assert.True(remote.TrySample(9, out var current));
        Assert.Equal(4, current.Position.x);
        Assert.Equal(2, current.Scale);
        Assert.Equal(math.PI / 4, math.angle(quaternion.identity, current.Rotation), 5);
        Assert.True(remote.TrySample(100, out var stalled));
        Assert.Equal(6, stalled.Position.x);
        remote.Clear();
        Assert.False(remote.TrySample(101, out _));
    }

    [Fact]
    public void AdaptiveDelayIsBoundedAndDoesNotRewindThePresentationClock()
    {
        var remote = new InterpolationBuffer<float>(math.lerp, delayTicks: 1, maxDelayTicks: 3);
        remote.Push(0, 0, 200);
        remote.Push(10, 10, 210);
        Assert.True(remote.TrySample(10, out float first));
        Assert.Equal(9, first);
        remote.Push(12, 12, 244);
        remote.Push(11, 11, 245);
        Assert.Equal(2, remote.JitterTicks);
        Assert.Equal(3, remote.DelayTicks);
        Assert.True(remote.TrySample(11, out float next));
        Assert.Equal(first, next);
        Assert.False(remote.TrySample(double.NaN, out _));
        remote.Clear();
        Assert.Equal(1, remote.DelayTicks);
        Assert.True(remote.Push(1, 100));
        Assert.True(remote.TrySample(1, out float respawn));
        Assert.Equal(100, respawn);
    }

    [Fact]
    public void ServerRewindRequiresBothRetainedHistoryAndAnAllowedShotTime()
    {
        var history = new LagHistory<float>(math.lerp, capacity: 3);
        for (ulong tick = 0; tick <= 20; tick += 2) history.Record(tick, 2 * tick);
        Assert.True(history.TryRewind(17.25, 20, 3, out float hitbox));
        Assert.Equal(34.5f, hitbox);
        Assert.False(history.TryRewind(16, 20, 3, out _));
        Assert.False(history.TryRewind(15, 20, 10, out _));
        Assert.False(history.TryRewind(21, 20, 3, out _));
        Assert.False(history.TryRewind(21, 22, 3, out _));
        Assert.False(history.TryRewind(double.NaN, 20, 3, out _));
        Assert.Throws<ArgumentOutOfRangeException>(() => history.Record(20, 0));
        history.Clear();
        Assert.False(history.TryRewind(20, 20, 0, out _));
    }
}
