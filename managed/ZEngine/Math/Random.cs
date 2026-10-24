using System;
using System.Runtime.CompilerServices;

namespace ZEngine
{
    // Random numbers, two ways:
    //  - the static members draw from one shared generator (Random.value, Random.Range, ...; reseeded by InitState);
    //  - an instance is a small xorshift32 generator (the algorithm of Unity.Mathematics.Random): a struct holding only
    //    `state`, so it allocates nothing and fits in jobs and native containers. Instances are independent: give each
    //    thread its own. The same seed gives the same sequence on every platform.
    public struct Random
    {
        static System.Random s_rng = new();
        public static void InitState(int seed) => s_rng = new System.Random(seed);
        public static float value => (float)s_rng.NextDouble();
        public static float Range(float min, float max) => min + (max - min) * (float)s_rng.NextDouble();
        public static int Range(int minInclusive, int maxExclusive) => s_rng.Next(minInclusive, maxExclusive);
        public static Vector3 insideUnitSphere
        {
            get
            {
                while (true)
                {
                    var v = new Vector3(Range(-1f, 1f), Range(-1f, 1f), Range(-1f, 1f));
                    if (v.sqrMagnitude <= 1f) return v;
                }
            }
        }
        public static Vector3 onUnitSphere => insideUnitSphere.normalized;

        public static Vector2 insideUnitCircle
        {
            get
            {
                while (true)
                {
                    var v = new Vector2(Range(-1f, 1f), Range(-1f, 1f));
                    if (v.sqrMagnitude <= 1f) return v;
                }
            }
        }

        public static Vector2 onUnitCircle
        {
            get
            {
                float a = Range(0f, 2f * Mathf.PI);
                return new Vector2(MathF.Cos(a), MathF.Sin(a));
            }
        }

        // Uniformly distributed random rotation (Shoemake's method).
        public static Quaternion rotationUniform
        {
            get
            {
                float u1 = value, u2 = value * 2f * Mathf.PI, u3 = value * 2f * Mathf.PI;
                float a = MathF.Sqrt(1f - u1), b = MathF.Sqrt(u1);
                return new Quaternion(a * MathF.Sin(u2), a * MathF.Cos(u2), b * MathF.Sin(u3), b * MathF.Cos(u3));
            }
        }
        public static Quaternion rotation => rotationUniform;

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

        // ------------------------------------------------------------ instance generator

        // The xorshift32 state; never zero in a seeded generator (default(Random) is unseeded and throws when used).
        public uint state;

        // A generator seeded with a nonzero value.
        public Random(uint seed)
        {
            state = seed;
            if (seed == 0u) throw new ArgumentException("Seed must be nonzero", nameof(seed));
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

        // Reseeds this generator (seed nonzero); the instance counterpart of the static InitState.
        public void SetState(uint seed)
        {
            if (seed == 0u) throw new ArgumentException("Seed must be nonzero", nameof(seed));
            state = seed;
            NextState();
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public bool NextBool() => (NextState() & 1u) == 1u;

        // Uniform in int.MinValue..int.MaxValue.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public int NextInt() => (int)NextState() ^ int.MinValue;
        // Uniform in 0..max-1 (max >= 0).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public int NextInt(int max) => (int)((NextState() * (ulong)max) >> 32);
        // Uniform in min..max-1 (min <= max).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public int NextInt(int min, int max)
        {
            uint range = (uint)(max - min);
            return (int)((NextState() * (ulong)range) >> 32) + min;
        }

        // Uniform in 0..uint.MaxValue - 1.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public uint NextUInt() => NextState() - 1u;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public uint NextUInt(uint max) => (uint)(((NextState() - 1u) * (ulong)max) >> 32);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public uint NextUInt(uint min, uint max)
        {
            uint range = max - min;
            return (uint)(((NextState() - 1u) * (ulong)range) >> 32) + min;
        }

        // Uniform in [0, 1).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public float NextFloat() => BitConverter.UInt32BitsToSingle(0x3f800000u | (NextState() >> 9)) - 1f;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float NextFloat(float max) => NextFloat() * max;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public float NextFloat(float min, float max) => NextFloat() * (max - min) + min;

        // Uniform in [0, 1).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public double NextDouble()
        {
            ulong sx = ((ulong)NextState() << 20) ^ NextState();
            return BitConverter.UInt64BitsToDouble(0x3ff0000000000000ul | sx) - 1.0;
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double NextDouble(double max) => NextDouble() * max;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public double NextDouble(double min, double max) => NextDouble() * (max - min) + min;

        // Componentwise uniform vectors in [0, 1), [0, max) or [min, max).
        public Vector2 NextVector2() => new(NextFloat(), NextFloat());
        public Vector2 NextVector2(Vector2 max) => NextVector2() * max;
        public Vector2 NextVector2(Vector2 min, Vector2 max) => NextVector2() * (max - min) + min;
        public Vector3 NextVector3() => new(NextFloat(), NextFloat(), NextFloat());
        public Vector3 NextVector3(Vector3 max) => NextVector3() * max;
        public Vector3 NextVector3(Vector3 min, Vector3 max) => NextVector3() * (max - min) + min;
        public Vector4 NextVector4() => new(NextFloat(), NextFloat(), NextFloat(), NextFloat());
        public Vector4 NextVector4(Vector4 max) => NextVector4() * max;
        public Vector4 NextVector4(Vector4 min, Vector4 max) => NextVector4() * (max - min) + min;

        // Componentwise uniform integer vectors in 0..max-1 or min..max-1.
        public Vector2Int NextVector2Int(Vector2Int max) => new(NextInt(max.x), NextInt(max.y));
        public Vector2Int NextVector2Int(Vector2Int min, Vector2Int max) => new(NextInt(min.x, max.x), NextInt(min.y, max.y));
        public Vector3Int NextVector3Int(Vector3Int max) => new(NextInt(max.x), NextInt(max.y), NextInt(max.z));
        public Vector3Int NextVector3Int(Vector3Int min, Vector3Int max) => new(NextInt(min.x, max.x), NextInt(min.y, max.y), NextInt(min.z, max.z));
        public Vector4Int NextVector4Int(Vector4Int max) => new(NextInt(max.x), NextInt(max.y), NextInt(max.z), NextInt(max.w));
        public Vector4Int NextVector4Int(Vector4Int min, Vector4Int max)
            => new(NextInt(min.x, max.x), NextInt(min.y, max.y), NextInt(min.z, max.z), NextInt(min.w, max.w));

        // Uniformly distributed unit vector in the plane.
        public Vector2 NextDirection2()
        {
            (float s, float c) = MathF.SinCos(NextFloat() * Mathf.Tau);
            return new Vector2(c, s);
        }

        // Uniformly distributed unit vector in space.
        public Vector3 NextDirection3()
        {
            Vector2 rnd = NextVector2();
            float z = rnd.x * 2f - 1f;
            float r = MathF.Sqrt(MathF.Max(1f - z * z, 0f));
            (float s, float c) = MathF.SinCos(rnd.y * Mathf.Tau);
            return new Vector3(c * r, s * r, z);
        }

        // Uniformly distributed rotation (w >= 0).
        public Quaternion NextRotation()
        {
            Vector3 rnd = NextVector3(new Vector3(Mathf.Tau, Mathf.Tau, 1f));
            float i = MathF.Sqrt(1f - rnd.z), j = MathF.Sqrt(rnd.z);
            (float s0, float c0) = MathF.SinCos(rnd.x);
            (float s1, float c1) = MathF.SinCos(rnd.y);
            var q = new Quaternion(i * s0, i * c0, j * s1, j * c1);
            return q.w < 0f ? new Quaternion(-q.x, -q.y, -q.z, -q.w) : q;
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
