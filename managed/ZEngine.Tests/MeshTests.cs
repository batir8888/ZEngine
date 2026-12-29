using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Xunit;
using ZEngine.Interop;

namespace ZEngine.Tests;

[CollectionDefinition("Mesh upload", DisableParallelization = true)]
public sealed class MeshUploadCollection { }

[Collection("Mesh upload")]
public sealed class MeshTests
{
    [Fact]
    public void ReservedMeshChannelsPreserveContentsAndGrowWithoutAllocationsDuringEmission()
    {
        const int max = 600;
        var mesh = new Mesh();
        var vertices = new List<float3>(24 * max) { new(1, 0, 0) };
        var normals = new List<float3>(24 * max);
        var uv = new List<float2>(24 * max);
        var triangles = new List<int>(36 * max);
        mesh.SetVertices(vertices);
        mesh.Reserve(24 * max, 36 * max);
        Assert.Equal(1, mesh.vertexCount);
        Assert.Equal(1, mesh.vertices[0].x);
        vertices.Clear();
        mesh.Clear();
        mesh.SetVertices(vertices);
        mesh.SetNormals(normals);
        mesh.SetUVs(0, uv);
        mesh.SetTriangles(triangles, 0);
        long start = GC.GetAllocatedBytesForCurrentThread();
        for (int n = 0; n < max; n += 20)
        {
            for (int i = 0; i < 24 * 20; i++)
            {
                vertices.Add(new float3(i, 0, 0));
                normals.Add(new float3(0, 1, 0));
                uv.Add(default);
            }
            for (int i = 0; i < 36 * 20; i++) triangles.Add(i % 24);
            mesh.Clear();
            mesh.SetVertices(vertices);
            mesh.SetNormals(normals);
            mesh.SetUVs(0, uv);
            mesh.SetTriangles(triangles, 0);
        }
        long bytes = GC.GetAllocatedBytesForCurrentThread() - start;
        Assert.Equal(0, bytes);
        Assert.Equal(24 * max, mesh.vertexCount);
        Assert.Equal(36 * max, mesh.triangles.Length);
        Assert.Throws<ArgumentOutOfRangeException>(() => mesh.Reserve(-1, 1));
    }

    [Fact]
    public void FirstSmallTerrainEditFitsTheReservedChannelSpace()
    {
        var m = new Mesh();
        var points = new List<float3>(8192);
        for (int i = 0; i < 2048; i++) points.Add(new float3(i, 0, 0));
        m.SetVertices(points);
        points.Add(new float3(0, 10, 0));
        long start = GC.GetAllocatedBytesForCurrentThread();
        m.Clear();
        m.SetVertices(points);
        m.RecalculateBounds();
        long bytes = GC.GetAllocatedBytesForCurrentThread() - start;
        Assert.Equal(0, bytes);
        Assert.Equal(2049, m.vertexCount);
        Assert.Equal(10, m.bounds.size.y);
    }

    [Fact]
    public void PropertyBlockBytesRemainIndependentAndReuseCapacity()
    {
        var a = new MaterialPropertyBlock();
        var b = new MaterialPropertyBlock();
        a.SetFloat("_Flow", 1);
        a.SetTexture("_Tex", "камень");
        var first = a.Utf8Block().ToArray();
        b.SetFloat("_Flow", 2);
        Assert.Equal(0, b.Utf8Block()[^1]);
        Assert.True(a.Utf8Block().SequenceEqual(first));
        using var doc = System.Text.Json.JsonDocument.Parse(a.ToJson());
        Assert.Equal("камень", doc.RootElement.GetProperty("_Tex").GetString());
        long start = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 64; i++)
        {
            b.SetFloat("_Flow", i);
            _ = b.Utf8Block();
        }
        long bytes = GC.GetAllocatedBytesForCurrentThread() - start;
        Assert.Equal(0, bytes);
        Assert.Equal("{\"_Flow\":63}", b.ToJson());
        b.Clear();
        Assert.True(b.Utf8Block().SequenceEqual("{}\0"u8));
    }

    [Fact]
    public void ListUpdatesSnapshotInputsAndKeepExposedArraysIndependent()
    {
        var m = new Mesh();
        List<float3> points = [new(1, 0, 0), new(0, 2, 0), new(0, 0, 3)];
        m.SetVertices(points);
        m.SetTriangles(new List<int> { 0, 1, 2 }, 0);
        points.Clear();
        Assert.Equal(3, m.vertexCount);
        m.RecalculateNormals();
        Assert.Equal(3, m.normals.Length);
        var old = m.vertices;
        old[1].y = 7;
        m.RecalculateBounds();
        Assert.Equal(7, m.bounds.size.y);
        m.Clear();
        Assert.Empty(m.vertices);
        Assert.Empty(m.triangles);
        points.Add(new float3(4, 5, 6));
        m.SetVertices(points);
        Assert.Single(m.vertices);
        Assert.Equal(1, old[0].x);
        int[] indices = [1, 2, 3];
        m.SetTriangles(indices, 0);
        Assert.Same(indices, m.triangles);
        m.SetTriangles(new List<int> { 2, 1, 0 }, 0);
        Assert.Equal(1, indices[0]);
    }

    static int uploads;

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    static unsafe int Upload(int op, byte* key, byte* name, byte* input, int length, byte* output, int capacity)
    {
        var data = new ReadOnlySpan<byte>(input, length);
        int n = BitConverter.ToInt32(data);
        if (op == 1 && n == 3 + (uploads & 1) && BitConverter.ToInt32(data[4..]) == 3 &&
            BitConverter.ToInt32(data[8..]) == 7 && length == 12 + n * 40 + 12 &&
            BitConverter.ToSingle(data[12..]) == 5 && BitConverter.ToInt32(data[^4..]) == 2)
            uploads++;
        "mesh:42"u8.CopyTo(new Span<byte>(output, capacity));
        return 7;
    }

    [Fact]
    public unsafe void VariableSizeUploadsUseOnlyActiveRangesAndAllocateNothingAfterWarmup()
    {
        var m = new Mesh();
        List<float3> points = new(4) { new(5, 0, 0), default, default };
        List<float2> uv = new(4) { default, default, default };
        List<int> indices = [0, 1, 2];
        var previous = Native.Api.BinaryOp;
        try
        {
            Native.Api.BinaryOp = &Upload;
            uploads = 0;
            long start = 0;
            for (int i = 0; i < 128; i++)
            {
                if (i == 32) start = GC.GetAllocatedBytesForCurrentThread();
                m.Clear();
                m.SetVertices(points);
                m.SetNormals(points);
                m.SetUVs(0, uv);
                m.SetUVs(1, uv);
                m.SetTriangles(indices, 0);
                m.UploadMeshData();
                if (points.Count == 3) { points.Add(default); uv.Add(default); }
                else { points.RemoveAt(3); uv.RemoveAt(3); }
            }
            long allocated = GC.GetAllocatedBytesForCurrentThread() - start;
            Assert.Equal(128, uploads);
            Assert.Equal("mesh:42", m.reference);
            Assert.Equal(0, allocated);
        }
        finally { Native.Api.BinaryOp = previous; }
    }
}
