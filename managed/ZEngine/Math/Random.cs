using System;
using System.Runtime.CompilerServices;

namespace ZEngine
{
    // Random numbers, two ways:
    //  - the static members (Unity's Random API) draw from one shared generator: Random.value, Random.Range, ...,
    //    reseeded by Random.InitState(int);
    //  - an instance is the xorshift32 generator of Unity.Mathematics.Random: a struct holding only `state`, so it
    //    allocates nothing and fits in jobs and native containers. Instances are independent: give each thread its
    //    own. The same seed gives the same sequence on every platform.
    public struct Random
    {
        static System.Random s_rng = new();
        public static void InitState(int seed) => s_rng = new System.Random(seed);
        public static float value => (float)s_rng.NextDouble();
        public static float Range(float min, float max) => min + (max - min) * (float)s_rng.NextDouble();
        public static int Range(int minInclusive, int maxExclusive) => s_rng.Next(minInclusive, maxExclusive);
        public static float3 insideUnitSphere
        {
            get
            {
                while (true)
                {
                    var v = new float3(Range(-1f, 1f), Range(-1f, 1f), Range(-1f, 1f));
                    if (math.lengthsq(v) <= 1f) return v;
                }
            }
        }
        public static float3 onUnitSphere
        {
            get
            {
                float3 v = insideUnitSphere;
                float sqr = math.lengthsq(v);
                return sqr > 1e-10f ? v / MathF.Sqrt(sqr) : float3.zero;
            }
        }

        public static float2 insideUnitCircle
        {
            get
            {
                while (true)
                {
                    var v = new float2(Range(-1f, 1f), Range(-1f, 1f));
                    if (math.lengthsq(v) <= 1f) return v;
                }
            }
        }

        public static float2 onUnitCircle
        {
            get
            {
                float a = Range(0f, 2f * math.PI);
                return new float2(MathF.Cos(a), MathF.Sin(a));
            }
        }

        // Uniformly distributed random rotation (Shoemake's method).
        public static quaternion rotationUniform
        {
            get
            {
                float u1 = value, u2 = value * 2f * math.PI, u3 = value * 2f * math.PI;
                float a = MathF.Sqrt(1f - u1), b = MathF.Sqrt(u1);
                return new quaternion(a * MathF.Sin(u2), a * MathF.Cos(u2), b * MathF.Sin(u3), b * MathF.Cos(u3));
            }
        }
        public static quaternion rotation => rotationUniform;

        public static Color ColorHSV() => ColorHSV(0f, 1f, 0f, 1f, 0f, 1f, 1f, 1f);
        public static Color ColorHSV(float hueMin, float hueMax) => ColorHSV(hueMin, hueMax, 0f, 1f, 0f, 1f, 1f, 1f);
        public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax)
            => ColorHSV(hueMin, hueMax, saturationMin, saturationMax, 0f, 1f, 1f, 1f);
        public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax, float valueMin, float valueMax)
            => ColorHSV(hueMin, hueMax, saturationMin, saturationMax, valueMin, valueMax, 1f, 1f);
        public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax, float valueMin, float valueMax,
                                     float alphaMin, float alphaMax)
        {
            Color c = Color.HSVToRGB(Range(hueMin, hueMax), Range(saturationMin, saturationMax), Range(valueMin, valueMax));
            c.a = Range(alphaMin, alphaMax);
            return c;
        }

        // ------------------------------------------------------------ instance generator (Unity.Mathematics.Random)

        // The xorshift32 state; never zero in a seeded generator (default(Random) is unseeded and throws when used).
        public uint state;

        // A generator seeded with a nonzero value.
        public Random(uint seed = 0x6E624EB7u)
        {
            state = seed;
            CheckInitState();
            NextState();
        }

        // A generator for the index-th item of a parallel job: the index is hashed, so neighbouring indices give
        // unrelated sequences. Any index except uint.MaxValue.
        public static Random CreateFromIndex(uint index)
        {
            if (index == uint.MaxValue) throw new ArgumentException("Index must not be uint.MaxValue", nameof(index));
            // The Wang hash maps 61 to zero; the offset moves that onto uint.MaxValue.
            return new Random(WangHash(index + 62u));
        }

        // Reseeds this generator (seed nonzero).
        public void InitState(uint seed = 0x6E624EB7u)
        {
            state = seed;
            CheckInitState();
            NextState();
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public bool NextBool() => (NextState() & 1u) == 1u;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public bool2 NextBool2() { uint v = NextState(); return (new uint2(v) & new uint2(1, 2)) == 0u; }
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public bool3 NextBool3() { uint v = NextState(); return (new uint3(v) & new uint3(1, 2, 4)) == 0u; }
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public bool4 NextBool4() { uint v = NextState(); return (new uint4(v) & new uint4(1, 2, 4, 8)) == 0u; }

        // Uniform in int.MinValue..int.MaxValue.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public int NextInt() => (int)NextState() ^ int.MinValue;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public int2 NextInt2() => new int2((int)NextState(), (int)NextState()) ^ int.MinValue;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public int3 NextInt3() => new int3((int)NextState(), (int)NextState(), (int)NextState()) ^ int.MinValue;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int4 NextInt4() => new int4((int)NextState(), (int)NextState(), (int)NextState(), (int)NextState()) ^ int.MinValue;

        // Uniform in 0..max-1 (max >= 0).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public int NextInt(int max) => (int)((NextState() * (ulong)max) >> 32);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int2 NextInt2(int2 max) => new int2((int)((NextState() * (ulong)max.x) >> 32), (int)((NextState() * (ulong)max.y) >> 32));
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int3 NextInt3(int3 max) => new int3((int)((NextState() * (ulong)max.x) >> 32), (int)((NextState() * (ulong)max.y) >> 32), (int)((NextState() * (ulong)max.z) >> 32));
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int4 NextInt4(int4 max) => new int4((int)((NextState() * (ulong)max.x) >> 32), (int)((NextState() * (ulong)max.y) >> 32),
                                                   (int)((NextState() * (ulong)max.z) >> 32), (int)((NextState() * (ulong)max.w) >> 32));

        // Uniform in min..max-1 (min <= max).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int NextInt(int min, int max)
        {
            uint range = (uint)(max - min);
            return (int)((NextState() * (ulong)range) >> 32) + min;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int2 NextInt2(int2 min, int2 max)
        {
            uint2 range = (uint2)(max - min);
            return new int2((int)((NextState() * (ulong)range.x) >> 32), (int)((NextState() * (ulong)range.y) >> 32)) + min;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int3 NextInt3(int3 min, int3 max)
        {
            uint3 range = (uint3)(max - min);
            return new int3((int)((NextState() * (ulong)range.x) >> 32), (int)((NextState() * (ulong)range.y) >> 32), (int)((NextState() * (ulong)range.z) >> 32)) + min;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int4 NextInt4(int4 min, int4 max)
        {
            uint4 range = (uint4)(max - min);
            return new int4((int)((NextState() * (ulong)range.x) >> 32), (int)((NextState() * (ulong)range.y) >> 32),
                            (int)((NextState() * (ulong)range.z) >> 32), (int)((NextState() * (ulong)range.w) >> 32)) + min;
        }

        // Uniform in 0..uint.MaxValue - 1.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public uint NextUInt() => NextState() - 1u;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public uint2 NextUInt2() => new uint2(NextState(), NextState()) - 1u;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public uint3 NextUInt3() => new uint3(NextState(), NextState(), NextState()) - 1u;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public uint4 NextUInt4() => new uint4(NextState(), NextState(), NextState(), NextState()) - 1u;

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public uint NextUInt(uint max) => (uint)(((NextState() - 1u) * (ulong)max) >> 32);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public uint2 NextUInt2(uint2 max) => new uint2((uint)(((NextState() - 1u) * (ulong)max.x) >> 32), (uint)(((NextState() - 1u) * (ulong)max.y) >> 32));
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public uint3 NextUInt3(uint3 max) => new uint3((uint)(((NextState() - 1u) * (ulong)max.x) >> 32), (uint)(((NextState() - 1u) * (ulong)max.y) >> 32),
                                                       (uint)(((NextState() - 1u) * (ulong)max.z) >> 32));
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public uint4 NextUInt4(uint4 max) => new uint4((uint)(((NextState() - 1u) * (ulong)max.x) >> 32), (uint)(((NextState() - 1u) * (ulong)max.y) >> 32),
                                                       (uint)(((NextState() - 1u) * (ulong)max.z) >> 32), (uint)(((NextState() - 1u) * (ulong)max.w) >> 32));

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public uint NextUInt(uint min, uint max)
        {
            uint range = max - min;
            return (uint)(((NextState() - 1u) * (ulong)range) >> 32) + min;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public uint2 NextUInt2(uint2 min, uint2 max)
        {
            uint2 range = max - min;
            return new uint2((uint)(((NextState() - 1u) * (ulong)range.x) >> 32), (uint)(((NextState() - 1u) * (ulong)range.y) >> 32)) + min;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public uint3 NextUInt3(uint3 min, uint3 max)
        {
            uint3 range = max - min;
            return new uint3((uint)(((NextState() - 1u) * (ulong)range.x) >> 32), (uint)(((NextState() - 1u) * (ulong)range.y) >> 32),
                             (uint)(((NextState() - 1u) * (ulong)range.z) >> 32)) + min;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public uint4 NextUInt4(uint4 min, uint4 max)
        {
            uint4 range = max - min;
            return new uint4((uint)(((NextState() - 1u) * (ulong)range.x) >> 32), (uint)(((NextState() - 1u) * (ulong)range.y) >> 32),
                             (uint)(((NextState() - 1u) * (ulong)range.z) >> 32), (uint)(((NextState() - 1u) * (ulong)range.w) >> 32)) + min;
        }

        // Uniform in [0, 1).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float NextFloat() => math.asfloat(0x3f800000u | (NextState() >> 9)) - 1.0f;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public float2 NextFloat2() => math.asfloat(0x3f800000u | (new uint2(NextState(), NextState()) >> 9)) - 1.0f;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public float3 NextFloat3() => math.asfloat(0x3f800000u | (new uint3(NextState(), NextState(), NextState()) >> 9)) - 1.0f;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public float4 NextFloat4() => math.asfloat(0x3f800000u | (new uint4(NextState(), NextState(), NextState(), NextState()) >> 9)) - 1.0f;

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float NextFloat(float max) => NextFloat() * max;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float2 NextFloat2(float2 max) => NextFloat2() * max;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float3 NextFloat3(float3 max) => NextFloat3() * max;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float4 NextFloat4(float4 max) => NextFloat4() * max;

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float NextFloat(float min, float max) => NextFloat() * (max - min) + min;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float2 NextFloat2(float2 min, float2 max) => NextFloat2() * (max - min) + min;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float3 NextFloat3(float3 min, float3 max) => NextFloat3() * (max - min) + min;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float4 NextFloat4(float4 min, float4 max) => NextFloat4() * (max - min) + min;

        // Uniform in [0, 1).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public double NextDouble()
        {
            ulong sx = ((ulong)NextState() << 20) ^ NextState();
            return math.asdouble(0x3ff0000000000000ul | sx) - 1.0;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public double2 NextDouble2()
        {
            ulong sx = ((ulong)NextState() << 20) ^ NextState();
            ulong sy = ((ulong)NextState() << 20) ^ NextState();
            return new double2(math.asdouble(0x3ff0000000000000ul | sx), math.asdouble(0x3ff0000000000000ul | sy)) - 1.0;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public double3 NextDouble3()
        {
            ulong sx = ((ulong)NextState() << 20) ^ NextState();
            ulong sy = ((ulong)NextState() << 20) ^ NextState();
            ulong sz = ((ulong)NextState() << 20) ^ NextState();
            return new double3(math.asdouble(0x3ff0000000000000ul | sx), math.asdouble(0x3ff0000000000000ul | sy), math.asdouble(0x3ff0000000000000ul | sz)) - 1.0;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public double4 NextDouble4()
        {
            ulong sx = ((ulong)NextState() << 20) ^ NextState();
            ulong sy = ((ulong)NextState() << 20) ^ NextState();
            ulong sz = ((ulong)NextState() << 20) ^ NextState();
            ulong sw = ((ulong)NextState() << 20) ^ NextState();
            return new double4(math.asdouble(0x3ff0000000000000ul | sx), math.asdouble(0x3ff0000000000000ul | sy),
                               math.asdouble(0x3ff0000000000000ul | sz), math.asdouble(0x3ff0000000000000ul | sw)) - 1.0;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double NextDouble(double max) => NextDouble() * max;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double2 NextDouble2(double2 max) => NextDouble2() * max;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double3 NextDouble3(double3 max) => NextDouble3() * max;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double4 NextDouble4(double4 max) => NextDouble4() * max;

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double NextDouble(double min, double max) => NextDouble() * (max - min) + min;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double2 NextDouble2(double2 min, double2 max) => NextDouble2() * (max - min) + min;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double3 NextDouble3(double3 min, double3 max) => NextDouble3() * (max - min) + min;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double4 NextDouble4(double4 min, double4 max) => NextDouble4() * (max - min) + min;

        // Uniformly distributed unit vectors.
        public float2 NextFloat2Direction()
        {
            float angle = NextFloat() * math.PI * 2.0f;
            math.sincos(angle, out float s, out float c);
            return new float2(c, s);
        }

        public double2 NextDouble2Direction()
        {
            double angle = NextDouble() * math.PI_DBL * 2.0;
            math.sincos(angle, out double s, out double c);
            return new double2(c, s);
        }

        public float3 NextFloat3Direction()
        {
            float2 rnd = NextFloat2();
            float z = rnd.x * 2.0f - 1.0f;
            float r = math.sqrt(math.max(1.0f - z * z, 0.0f));
            float angle = rnd.y * math.PI * 2.0f;
            math.sincos(angle, out float s, out float c);
            return new float3(c * r, s * r, z);
        }

        public double3 NextDouble3Direction()
        {
            double2 rnd = NextDouble2();
            double z = rnd.x * 2.0 - 1.0;
            double r = math.sqrt(math.max(1.0 - z * z, 0.0));
            double angle = rnd.y * math.PI_DBL * 2.0;
            math.sincos(angle, out double s, out double c);
            return new double3(c * r, s * r, z);
        }

        // Uniformly distributed rotation (w >= 0).
        public quaternion NextQuaternionRotation()
        {
            float3 rnd = NextFloat3(new float3(2.0f * math.PI, 2.0f * math.PI, 1.0f));
            float u1 = rnd.z;
            float2 thetaRho = rnd.xy;
            float i = math.sqrt(1.0f - u1), j = math.sqrt(u1);
            math.sincos(thetaRho, out float2 sinThetaRho, out float2 cosThetaRho);
            var q = new quaternion(i * sinThetaRho.x, i * cosThetaRho.x, j * sinThetaRho.y, j * cosThetaRho.y);
            return new quaternion(q.value.w < 0.0f ? -q.value : q.value);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        uint NextState()
        {
            uint t = state;
            if (t == 0u) ThrowUnseeded();
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            return t;
        }

        readonly void CheckInitState()
        {
            if (state == 0u) throw new ArgumentException("Seed must be nonzero");
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ThrowUnseeded() => throw new InvalidOperationException("Random is not seeded: create it with new Random(seed) or Random.CreateFromIndex");

        static uint WangHash(uint n)
        {
            n = (n ^ 61u) ^ (n >> 16);
            n *= 9u;
            n ^= n >> 4;
            n *= 0x27d4eb2du;
            n ^= n >> 15;
            return n;
        }
    }
}
