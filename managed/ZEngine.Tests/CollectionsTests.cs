using System;
using Xunit;
using ZEngine.Collections;

namespace ZEngine.Tests;

public sealed class CollectionsTests
{
    [Fact]
    public void NativeArrayReadWriteAndDispose()
    {
        var arr = new NativeArray<int>(16, Allocator.Temp);
        try
        {
            Assert.True(arr.IsCreated);
            Assert.Equal(16, arr.Length);
            for (int i = 0; i < arr.Length; i++) arr[i] = i * 3;
            for (int i = 0; i < arr.Length; i++) Assert.Equal(i * 3, arr[i]);
        }
        finally
        {
            arr.Dispose();
        }
    }

    [Fact]
    public void NativeListGrowsRemovesAndClears()
    {
        using var list = new NativeList<int>(4, Allocator.Temp);
        for (int i = 0; i < 100; i++) list.Add(i);
        Assert.Equal(100, list.Length);
        Assert.Equal(42, list[42]);

        list.RemoveAtSwapBack(10);
        Assert.Equal(99, list.Length);
        Assert.Equal(99, list[10]);

        list.Clear();
        Assert.True(list.IsEmpty);
    }

    [Fact]
    public void NativeHashMapInsertUpdateRemove()
    {
        var map = new NativeHashMap<int, int>(8, Allocator.Temp);
        try
        {
            for (int i = 0; i < 128; i++)
            {
                Assert.True(map.TryAdd(i, i * 10));
            }
            Assert.False(map.TryAdd(5, 999));
            Assert.Equal(128, map.Count);
            Assert.True(map.TryGetValue(77, out int v));
            Assert.Equal(770, v);

            map[77] = 1234;
            Assert.Equal(1234, map[77]);

            Assert.True(map.Remove(77));
            Assert.False(map.ContainsKey(77));
            Assert.Equal(127, map.Count);
        }
        finally
        {
            map.Dispose();
        }
    }

    [Fact]
    public void NativeQueueFifoOrder()
    {
        using var q = new NativeQueue<int>(Allocator.Temp);
        for (int i = 0; i < 64; i++) q.Enqueue(i);
        Assert.Equal(64, q.Count);
        for (int i = 0; i < 64; i++)
        {
            Assert.True(q.TryDequeue(out int x));
            Assert.Equal(i, x);
        }
        Assert.False(q.TryDequeue(out _));
    }

    [Fact]
    public void FixedStringHandlesUtf8AndOverflow()
    {
        FixedString64Bytes s = "Привет, ZEngine!";
        Assert.Equal("Привет, ZEngine!", s.ToString());
        Assert.False(s.IsEmpty);

        var small = new FixedString32Bytes();
        Assert.Equal(FormatError.None, small.Append("hello"));
        Assert.Equal("hello", small.ToString());
        Assert.Equal(FormatError.Overflow, small.Append(new string('x', 64)));
        Assert.True(small.Length <= small.Capacity);
    }
}
