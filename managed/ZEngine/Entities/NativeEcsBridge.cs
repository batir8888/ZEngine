using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using ZEngine.Interop;

namespace ZEngine.Entities
{
    // Direct bridge from managed ZEngine.Entities to the native Rust `zengine-ecs` crate via `NativeApi.EcsOp`.
    internal static unsafe class NativeEcsBridge
    {
        internal const int OpWorldCreate = 0;
        internal const int OpWorldDestroy = 1;
        internal const int OpWorldEnsureDefault = 2;
        internal const int OpWorldEntityCount = 3;
        internal const int OpWorldStructuralVersion = 4;
        internal const int OpWorldGlobalVersion = 5;

        internal const int OpRegisterType = 10;
        internal const int OpBuiltinTypes = 11;

        internal const int OpCreateEntity = 20;
        internal const int OpDestroyEntity = 21;
        internal const int OpEntityExists = 22;
        internal const int OpAddComponent = 23;
        internal const int OpRemoveComponent = 24;
        internal const int OpHasComponent = 25;
        internal const int OpGetComponentPtr = 26;
        internal const int OpSetComponentRaw = 27;
        internal const int OpIsEnabled = 28;
        internal const int OpSetEnabled = 29;
        internal const int OpSetShared = 30;
        internal const int OpGetShared = 31;
        internal const int OpSetName = 32;
        internal const int OpGetName = 33;
        internal const int OpAppendBuffer = 34;

        internal const int OpQueryCreate = 40;
        internal const int OpQueryDestroy = 41;
        internal const int OpQueryEntityCount = 42;
        internal const int OpQueryChunks = 43;

        internal const int OpLinkGo = 50;
        internal const int OpUnlinkGo = 51;
        internal const int OpEntityOfGo = 52;
        internal const int OpGoOfEntity = 53;
        internal const int OpConvertGoToEntity = 54;
        internal const int OpHydrateEntityToGo = 55;
        internal const int OpSetRenderMesh = 56;
        internal const int OpUpdateTransforms = 57;
        internal const int OpSyncRenderBatches = 58;

        internal const int OpEventSend = 60;
        internal const int OpEventRead = 61;
        internal const int OpEventStepFrame = 62;

        internal static bool IsAvailable => Native.Api.Size != 0 && Native.Api.EcsOp != null;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static long Pack(Entity e) => (long)((uint)e.Index | ((ulong)(uint)e.Version << 32));

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static Entity Unpack(long v)
        {
            ulong u = (ulong)v;
            return new Entity { Index = (int)(uint)(u & 0xFFFF_FFFF), Version = (int)(uint)(u >> 32) };
        }

        internal static int CreateWorld(string name)
        {
            if (!IsAvailable) return -1;
            byte[] utf8 = Encoding.UTF8.GetBytes(name + "\0");
            fixed (byte* p = utf8)
                return (int)Native.Api.EcsOp(OpWorldCreate, -1, 0, 0, p, null, 0, null, 0);
        }

        internal static void DestroyWorld(int worldId)
        {
            if (!IsAvailable || worldId < 0) return;
            Native.Api.EcsOp(OpWorldDestroy, worldId, 0, 0, null, null, 0, null, 0);
        }

        internal static int EnsureDefaultWorld()
        {
            if (!IsAvailable) return -1;
            return (int)Native.Api.EcsOp(OpWorldEnsureDefault, -1, 0, 0, null, null, 0, null, 0);
        }

        internal static void SendEvent<T>(int worldId, int typeIndex, in T evt) where T : unmanaged
        {
            if (!IsAvailable || worldId < 0) return;
            fixed (T* p = &evt)
                Native.Api.EcsOp(OpEventSend, worldId, typeIndex, 0, null, (byte*)p, sizeof(T), null, 0);
        }

        [ThreadStatic] static byte[]? t_eventBuf;

        // Single-FFI zero-allocation read into a thread-local buffer (valid until the next ReadEvents* call on this thread).
        internal static ReadOnlySpan<T> ReadEventsSpan<T>(int worldId, int typeIndex, bool previousFrame) where T : unmanaged
        {
            if (!IsAvailable || worldId < 0) return ReadOnlySpan<T>.Empty;
            byte[] buf = t_eventBuf ??= new byte[4096];
            long bytes;
            fixed (byte* dst = buf)
                bytes = Native.Api.EcsOp(OpEventRead, worldId, typeIndex, previousFrame ? 1 : 0, null, null, 0, dst, buf.Length);
            if (bytes <= 0) return ReadOnlySpan<T>.Empty;
            if (bytes > buf.Length)
            {
                buf = t_eventBuf = new byte[(int)bytes];
                fixed (byte* dst = buf)
                    bytes = Native.Api.EcsOp(OpEventRead, worldId, typeIndex, previousFrame ? 1 : 0, null, null, 0, dst, buf.Length);
            }
            int count = (int)(bytes / sizeof(T));
            return count <= 0 ? ReadOnlySpan<T>.Empty : MemoryMarshal.Cast<byte, T>(buf.AsSpan(0, count * sizeof(T)));
        }

        internal static T[] ReadEvents<T>(int worldId, int typeIndex, bool previousFrame) where T : unmanaged
        {
            ReadOnlySpan<T> span = ReadEventsSpan<T>(worldId, typeIndex, previousFrame);
            return span.IsEmpty ? Array.Empty<T>() : span.ToArray();
        }

        internal static void StepEvents(int worldId)
        {
            if (!IsAvailable || worldId < 0) return;
            Native.Api.EcsOp(OpEventStepFrame, worldId, 0, 0, null, null, 0, null, 0);
        }
    }

    // In-process double-buffered fallback for `WorldEvents` when running standalone unit tests without native host.
    internal sealed unsafe class ManagedEventBus
    {
        sealed class Channel
        {
            public readonly List<byte> Current = new();
            public readonly List<byte> Previous = new();
            public readonly int ElemSize;
            public Channel(int elemSize) => ElemSize = elemSize;
        }

        readonly Dictionary<int, Channel> _channels = new();

        public void Send<T>(int typeIndex, in T evt) where T : unmanaged
        {
            if (!_channels.TryGetValue(typeIndex, out Channel? ch))
                _channels[typeIndex] = ch = new Channel(sizeof(T));
            fixed (T* p = &evt)
            {
                var span = new ReadOnlySpan<byte>(p, sizeof(T));
                for (int i = 0; i < span.Length; i++) ch.Current.Add(span[i]);
            }
        }

        public T[] Read<T>(int typeIndex, bool previous) where T : unmanaged
        {
            if (!_channels.TryGetValue(typeIndex, out Channel? ch)) return Array.Empty<T>();
            List<byte> src = previous ? ch.Previous : ch.Current;
            int count = src.Count / sizeof(T);
            if (count <= 0) return Array.Empty<T>();
            var arr = new T[count];
            var raw = CollectionsMarshal.AsSpan(src);
            fixed (byte* sp = raw)
            fixed (T* dp = arr)
                Buffer.MemoryCopy(sp, dp, (long)count * sizeof(T), (long)count * sizeof(T));
            return arr;
        }

        public void StepFrame()
        {
            foreach (Channel ch in _channels.Values)
            {
                ch.Previous.Clear();
                ch.Previous.AddRange(ch.Current);
                ch.Current.Clear();
            }
        }
    }
}
