using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;

namespace ZEngine.Jobs
{
    // Where the fields of the engine's generic native containers are, for the job helpers without dynamic code
    // (NativeAOT players: reflection there has no field metadata for NativeArray<float> and the other instantiations,
    // and no field access). The containers hold pointers, ints and safety handles only, so the layout measured on one
    // instantiation (T = byte) holds for every T; Dispose runs on that instantiation over the job's bytes.
    internal sealed unsafe class ContainerLayout
    {
        internal delegate void DisposeFn(ref byte container);

        public int Size;
        public int Safety;
        public int MinIndex = -1, MaxIndex = -1, Length = -1, Buffer = -1;
        public DisposeFn? Dispose;

        static readonly Dictionary<Type, ContainerLayout> s_byDefinition = Build();
        static readonly HashSet<Type> s_warned = new();

        // The layout of `t`, an instantiation of a generic engine container; null for any other type.
        internal static ContainerLayout? Of(Type t)
        {
            if (!t.IsConstructedGenericType || !s_byDefinition.TryGetValue(t.GetGenericTypeDefinition(), out ContainerLayout? l)) return null;
            int size;
            try { size = RuntimeHelpers.SizeOf(t.TypeHandle); }
            catch (Exception) { return l; }
            return size == l.Size ? l : null;
        }

        // A generic [NativeContainer] the table does not know: its safety handle is not tracked in this player.
        internal static void WarnUnknown(Type t, string path)
        {
            lock (s_warned)
                if (!s_warned.Add(t.IsConstructedGenericType ? t.GetGenericTypeDefinition() : t)) return;
            Debug.LogWarning($"{path}: the native container {t.Name} is generic, and its safety handle is not tracked in a NativeAOT player");
        }

        static int At(void* container, void* field) => (int)((byte*)field - (byte*)container);

        static ContainerLayout SafetyOnly<C>(in C c, in AtomicSafetyHandle safety) where C : unmanaged
            => new() { Size = sizeof(C), Safety = At(Unsafe.AsPointer(ref Unsafe.AsRef(in c)), Unsafe.AsPointer(ref Unsafe.AsRef(in safety))) };

        static Dictionary<Type, ContainerLayout> Build()
        {
            var d = new Dictionary<Type, ContainerLayout>();

            NativeArray<byte> array = default;
            d[typeof(NativeArray<>)] = new ContainerLayout
            {
                Size = sizeof(NativeArray<byte>),
                Safety = At(&array, &array.m_Safety),
                MinIndex = At(&array, &array.m_MinIndex),
                MaxIndex = At(&array, &array.m_MaxIndex),
                Length = At(&array, &array.m_Length),
                Buffer = At(&array, &array.m_Buffer),
                Dispose = (ref byte c) => Unsafe.As<byte, NativeArray<byte>>(ref c).Dispose(),
            };
            NativeArray<byte>.ReadOnly arrayRead = default;
            d[typeof(NativeArray<>.ReadOnly)] = SafetyOnly(arrayRead, arrayRead.m_Safety);

            NativeSlice<byte> slice = default;
            d[typeof(NativeSlice<>)] = new ContainerLayout
            {
                Size = sizeof(NativeSlice<byte>),
                Safety = At(&slice, &slice.m_Safety),
                MinIndex = At(&slice, &slice.m_MinIndex),
                MaxIndex = At(&slice, &slice.m_MaxIndex),
                Length = At(&slice, &slice.m_Length),
            };

            NativeList<byte> list = default;
            d[typeof(NativeList<>)] = SafetyOnly(list, list.m_Safety);
            NativeList<byte>.ParallelWriter listWriter = default;
            d[typeof(NativeList<>.ParallelWriter)] = SafetyOnly(listWriter, listWriter.m_Safety);

            NativeQueue<byte> queue = default;
            d[typeof(NativeQueue<>)] = SafetyOnly(queue, queue.m_Safety);
            NativeQueue<byte>.ParallelWriter queueWriter = default;
            d[typeof(NativeQueue<>.ParallelWriter)] = SafetyOnly(queueWriter, queueWriter.m_Safety);
            NativeQueue<byte>.ReadOnly queueRead = default;
            d[typeof(NativeQueue<>.ReadOnly)] = SafetyOnly(queueRead, queueRead.m_Safety);

            NativeReference<byte> reference = default;
            ContainerLayout r = SafetyOnly(reference, reference.m_Safety);
            r.Dispose = (ref byte c) => Unsafe.As<byte, NativeReference<byte>>(ref c).Dispose();
            d[typeof(NativeReference<>)] = r;
            NativeReference<byte>.ReadOnly referenceRead = default;
            d[typeof(NativeReference<>.ReadOnly)] = SafetyOnly(referenceRead, referenceRead.m_Safety);

            NativeHashMap<byte, byte> map = default;
            d[typeof(NativeHashMap<,>)] = SafetyOnly(map, map.m_Safety);
            NativeHashMap<byte, byte>.ReadOnly mapRead = default;
            d[typeof(NativeHashMap<,>.ReadOnly)] = SafetyOnly(mapRead, mapRead.m_Safety);
            NativeHashMap<byte, byte>.ParallelWriter mapWriter = default;
            d[typeof(NativeHashMap<,>.ParallelWriter)] = SafetyOnly(mapWriter, mapWriter.m_Safety);

            NativeHashSet<byte> set = default;
            d[typeof(NativeHashSet<>)] = SafetyOnly(set, set.m_Safety);
            NativeHashSet<byte>.ParallelWriter setWriter = default;
            d[typeof(NativeHashSet<>.ParallelWriter)] = SafetyOnly(setWriter, setWriter.m_Safety);

            NativeParallelMultiHashMap<byte, byte> multi = default;
            d[typeof(NativeParallelMultiHashMap<,>)] = SafetyOnly(multi, multi.m_Safety);
            NativeParallelMultiHashMap<byte, byte>.ParallelWriter multiWriter = default;
            d[typeof(NativeParallelMultiHashMap<,>.ParallelWriter)] = SafetyOnly(multiWriter, multiWriter.m_Safety);
            return d;
        }
    }
}
