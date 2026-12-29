using System;
using ZEngine;
using ZEngine.Testing;
using ZEngineEditor;

namespace ZEnginePackages.ModernGizmos;

public sealed class ModernGizmosTests
{
    static GizmoFrame Front(bool ortho = true) => new(float3.zero, quaternion.identity,
        new float3(0, 0, -10), math.forward(), math.right(), ortho, new float2(320, 245), 0.01f, 100);

    static void Near(float3 a, float3 b) => Assert.AreApproximatelyEqual(0, math.length(a - b), 0.0001f, $"{a} != {b}");

    [Test]
    public void HitRegionsMatchVisibleHandles()
    {
        var f = Front();
        Assert.AreEqual(Part.Center, f.Pick(Mode.Move, f.Center, out _));
        Assert.AreEqual(Part.X, f.Pick(Mode.Move, f.Center + new float2(77, 4), out _));
        Assert.AreEqual(Part.Y, f.Pick(Mode.Scale, f.Center + new float2(2, -94), out _));
        Assert.AreEqual(Part.XY, f.Pick(Mode.Move, f.Center + new float2(25, -25), out _));
        Assert.AreEqual(Part.None, f.Pick(Mode.Scale, f.Center + new float2(25, -25), out _));
        Assert.AreEqual(Part.None, f.Pick(Mode.Move, f.Center + new float2(45, -45), out _));
        Assert.IsFalse(f.VisibleAxis(2));
        Assert.IsFalse(f.VisiblePad(0));
    }

    [Test]
    public void ObliqueViewKeepsAllThreePadsPickable()
    {
        var forward = math.normalizesafe(new float3(-0.65f, -0.55f, 0.79f));
        var right = math.normalizesafe(math.cross(math.up(), forward));
        var f = new GizmoFrame(float3.zero, quaternion.identity, -forward * 10, forward, right,
            false, new float2(300, 240), 0.02f, 100);
        for (int i = 0; i < 3; i++)
        {
            var corner = f.Pad(i, out var u, out var v);
            float2 center = f.Screen(corner + (u + v) * (f.Size * 0.1f));
            Assert.AreEqual(Geometry.Plane(i), f.Pick(Mode.Move, center, out _));
        }
    }

    [Test]
    public void PerspectiveProjectionInvertsOffCenterPlane()
    {
        var f = new GizmoFrame(new float3(3, -1, 0), quaternion.identity, new float3(0, 0, -8),
            math.forward(), math.right(), false, new float2(645, 345), 0.0125f, 120);
        float3 offset = new(0.35f, 0.4f, -0.35f);
        Assert.IsTrue(f.PlanePoint(f.Screen(offset), math.normalizesafe(new float3(1, 0, 1)), out var hit));
        Near(offset, hit);
        Assert.IsFalse(Front().PlanePoint(new float2(25, 30), math.right(), out _));
    }

    [Test]
    public void AxisSnapUsesStartPoseAndRestoresOriginal()
    {
        var f = Front(false);
        var start = f.Center + new float2(71, 0);
        var d = new Drag(f, Mode.Move, Part.X, start, default);
        Assert.IsFalse(d.Update(start + new float2(12, 6), 0.5f));
        Assert.IsTrue(d.Update(start + new float2(-38, 40), 0.5f));
        Near(new float3(-0.5f, 0, 0), d.Movement);
        Assert.IsTrue(d.Update(start + new float2(-38, 40), 0));
        Near(new float3(-0.38f, 0, 0), d.Movement);
        Assert.IsTrue(d.Update(start, 0));
        Near(float3.zero, d.Movement);
    }

    [Test]
    public void PlanarDragKeepsThirdComponentFixed()
    {
        var f = Front();
        var d = new Drag(f, Mode.Move, Part.XY, f.Center, default);
        d.Update(f.Center + new float2(55, -34), 0.25f);
        Near(new float3(0.5f, 0.25f, 0), d.Movement);
    }

    [Test]
    public void LocalAxisUsesRotatedBasis()
    {
        var f = new GizmoFrame(float3.zero, quaternion.AxisAngle(math.forward(), MathF.PI / 2),
            new float3(0, 0, -10), math.forward(), math.right(), true, default, 0.01f, 100);
        var d = new Drag(f, Mode.Move, Part.X, default, default);
        d.Update(new float2(70, -45), 0);
        Near(new float3(0, 0.45f, 0), d.Movement);
    }

    [Test]
    public void SlowStartRetainsCaptureUntilCanvasStartsDragging()
    {
        var f = Front();
        var d = new Drag(f, Mode.Scale, Part.Center, f.Center, default);
        Assert.IsTrue(d.KeepCapture(EventType.MouseMove, f.Center + new float2(3, 0)));
        Assert.IsFalse(d.Started);
        Assert.IsTrue(d.KeepCapture(EventType.MouseDrag, f.Center + new float2(8, 0)));
        Assert.IsTrue(d.Started);
        Assert.IsFalse(d.KeepCapture(EventType.MouseMove, f.Center));
    }

    [Test]
    public void ScaleUsesInitialSignsAndPreservesOtherAxes()
    {
        var f = Front();
        float3 original = new(-2, 0.5f, 3);
        var d = new Drag(f, Mode.Scale, Part.X, f.Center, default);
        d.Update(f.Center + new float2(48, 80), 0.1f);
        Near(new float3(-3, 0.5f, 3), d.Scale(original));
        d.Update(f.Center + new float2(-140, 0), 0);
        Assert.Less(d.Scale(original).x, 0f);
        var uniform = new Drag(f, Mode.Scale, Part.Center, f.Center, default);
        uniform.Update(f.Center + new float2(35, -35), 0.1f);
        Near(original * 1.5f, uniform.Scale(original));
    }

    [Test]
    public void RotationPicksRollSeparatelyAndAccumulatesAcrossTurns()
    {
        var f = Front();
        Assert.AreEqual(Part.Z, f.Pick(Mode.Rotate, f.Center + new float2(58, -58), out _));
        Assert.AreEqual(Part.Center, f.Pick(Mode.Rotate, f.Center + new float2(100, 0), out var radial));
        var d = new Drag(f, Mode.Rotate, Part.Center, f.Center + new float2(100, 0), radial);
        for (int i = 1; i <= 5; i++)
            d.Update(f.Screen(Geometry.Rotate(math.right(), math.forward(), MathF.PI / 2 * i)), 15);
        Assert.AreApproximatelyEqual(450, d.Value);
        Near(math.up(), math.mul(d.Rotation, math.right()));
    }

    [Test]
    public void EdgeOnRingCanBeDraggedAlongItsTangent()
    {
        var f = Front();
        Assert.AreEqual(Part.X, f.Pick(Mode.Rotate, f.Center + new float2(0, -35), out var radial));
        var d = new Drag(f, Mode.Rotate, Part.X, f.Center + new float2(0, -35), radial);
        d.Update(f.Center + new float2(0, -78), 15);
        Assert.AreApproximatelyEqual(30, MathF.Abs(d.Value));
    }
}
