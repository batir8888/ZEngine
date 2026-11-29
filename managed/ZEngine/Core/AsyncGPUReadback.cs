using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using ZEngine.Collections;
using ZEngine.Interop;

namespace ZEngine.Rendering
{
    // Reads of compute buffers that do not stall the frame: the copy goes to the GPU now and the bytes come back a frame
    // or more later. It is the only way to read a compute buffer in a web build: a browser cannot wait for the GPU, so
    // ComputeBuffer.GetData throws there.
    public static unsafe class AsyncGPUReadback
    {
        static readonly List<AsyncGPUReadbackRequest> s_pending = new();

        public static AsyncGPUReadbackRequest Request(ComputeBuffer src, Action<AsyncGPUReadbackRequest>? callback = null)
            => Request(src, src.count * src.stride, 0, callback);

        // `size` bytes from `offset` bytes into the buffer.
        public static AsyncGPUReadbackRequest Request(ComputeBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest>? callback = null)
        {
            if (src == null) throw new ArgumentNullException(nameof(src));
            if (!src.IsValid()) throw new ObjectDisposedException(nameof(ComputeBuffer));
            if (size <= 0 || offset < 0 || (long)offset + size > (long)src.count * src.stride)
                throw new ArgumentException($"AsyncGPUReadback: {size} bytes at {offset} are outside the buffer ({src.count * src.stride} bytes)");
            int* a = stackalloc int[3] { src.handle, offset, size };
            int id = Native.Api.ComputeCall != null ? Native.Api.ComputeCall(20, null, null, a, 3, null, 0, null, 0, null) : 0;
            var r = new AsyncGPUReadbackRequest(id, size, callback);
            if (id > 0) s_pending.Add(r);
            else r.Finish(false);
            return r;
        }

        // Once a frame before Update (Lifecycle.FrameUpdate): takes the reads the GPU is done with and calls back.
        internal static void Update()
        {
            for (int i = 0; i < s_pending.Count; i++)
                if (s_pending[i].Poll(false)) s_pending.RemoveAt(i--);
        }

        internal static void Forget(AsyncGPUReadbackRequest r) => s_pending.Remove(r);

        // Play mode ended: reads still on their way end with an error, without callbacks (their ids belong to the
        // renderer of that Play session).
        internal static void Abandon()
        {
            foreach (var r in s_pending) r.Abandon();
            s_pending.Clear();
        }
    }

    public sealed unsafe class AsyncGPUReadbackRequest
    {
        readonly int _id;
        readonly byte[] _data;
        readonly Action<AsyncGPUReadbackRequest>? _callback;

        internal AsyncGPUReadbackRequest(int id, int size, Action<AsyncGPUReadbackRequest>? callback)
        {
            _id = id;
            _data = new byte[size];
            _callback = callback;
        }

        public bool done { get; private set; }
        public bool hasError { get; private set; }
        public int layerCount => 1;
        public int layerDataSize => _data.Length;
        public int width => _data.Length;
        public int height => 1;
        public int depth => 1;

        // The bytes as elements of T, valid for this frame (Allocator.Temp).
        public NativeArray<T> GetData<T>(int layer = 0) where T : unmanaged
        {
            if (!done) throw new InvalidOperationException("AsyncGPUReadbackRequest.GetData: the read is not done yet");
            if (hasError) throw new InvalidOperationException("AsyncGPUReadbackRequest.GetData: the read failed");
            if (layer != 0) throw new ArgumentOutOfRangeException(nameof(layer));
            return new NativeArray<T>(MemoryMarshal.Cast<byte, T>(_data), Allocator.Temp);
        }

        // Checks for the bytes now instead of at the next frame.
        public void Update()
        {
            if (!done && Poll(false)) AsyncGPUReadback.Forget(this);
        }

        // Waits for the GPU. A browser cannot: there it throws unless the read is already done.
        public void WaitForCompletion()
        {
            if (done) return;
            if (Poll(true)) { AsyncGPUReadback.Forget(this); return; }
            throw new InvalidOperationException("AsyncGPUReadbackRequest.WaitForCompletion: this platform cannot wait for the GPU " +
                "(web builds); check done or pass a callback instead");
        }

        // True once the read is over (done, with or without an error).
        internal bool Poll(bool wait)
        {
            if (done) return true;
            int* a = stackalloc int[2] { _id, wait ? 1 : 0 };
            int r;
            fixed (byte* p = _data) r = Native.Api.ComputeCall(21, null, null, a, 2, null, 0, p, _data.Length, null);
            if (r == 0) return false;
            Finish(r == 1);
            return true;
        }

        internal void Abandon()
        {
            done = true;
            hasError = true;
        }

        internal void Finish(bool ok)
        {
            done = true;
            hasError = !ok;
            try { _callback?.Invoke(this); }
            catch (Exception e) { Debug.LogException(e); }
        }
    }
}
