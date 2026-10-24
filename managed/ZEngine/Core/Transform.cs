using System;
using System.Collections;
using ZEngine.Interop;

namespace ZEngine
{
    public sealed unsafe class Transform : Component, IEnumerable
    {
        internal override bool Exists => id != 0 && Native.Api.CompGetGameObject(id) != 0;

        public float3 position
        {
            get { float* v = stackalloc float[3]; Native.Api.TfGetPosition(goId, v); return new float3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.TfSetPosition(goId, v); }
        }

        public float3 localPosition
        {
            get { float* v = stackalloc float[3]; Native.Api.TfGetLocalPosition(goId, v); return new float3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.TfSetLocalPosition(goId, v); }
        }

        public quaternion rotation
        {
            get { float* v = stackalloc float[4]; Native.Api.TfGetRotation(goId, v); return new quaternion(v[0], v[1], v[2], v[3]); }
            set { float* v = stackalloc float[4] { value.value.x, value.value.y, value.value.z, value.value.w }; Native.Api.TfSetRotation(goId, v); }
        }

        public quaternion localRotation
        {
            get { float* v = stackalloc float[4]; Native.Api.TfGetLocalRotation(goId, v); return new quaternion(v[0], v[1], v[2], v[3]); }
            set { float* v = stackalloc float[4] { value.value.x, value.value.y, value.value.z, value.value.w }; Native.Api.TfSetLocalRotation(goId, v); }
        }

        public float3 localScale
        {
            get { float* v = stackalloc float[3]; Native.Api.TfGetLocalScale(goId, v); return new float3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.TfSetLocalScale(goId, v); }
        }

        public float3 lossyScale
        {
            get { float* v = stackalloc float[3]; Native.Api.TfGetLossyScale(goId, v); return new float3(v[0], v[1], v[2]); }
        }

        // Transform angles stay in degrees (the engine API); math and quaternion work in radians.
        public float3 eulerAngles { get => EulerDegrees(rotation); set => rotation = quaternion.Euler(math.radians(value)); }
        public float3 localEulerAngles { get => EulerDegrees(localRotation); set => localRotation = quaternion.Euler(math.radians(value)); }

        // Euler angles of the engine's Z, X, Y order in degrees, each in 0..360.
        internal static float3 EulerDegrees(quaternion q)
        {
            float3 e = math.degrees(math.EulerZXY(q));
            return e - 360f * math.floor(e / 360f);
        }

        public float3 forward { get => math.mul(rotation, math.forward()); set => rotation = quaternion.LookRotationSafe(value, math.up()); }
        public float3 right => math.mul(rotation, math.right());
        public float3 up => math.mul(rotation, math.up());

        public Transform? parent
        {
            get
            {
                uint p = Native.Api.TfGetParent(goId);
                return p == 0 ? null : GameObject.FromId(p)?.transform;
            }
            set => SetParent(value, true);
        }

        public Transform root
        {
            get
            {
                Transform t = this;
                while (true)
                {
                    Transform? p = t.parent;
                    if (p == null) return t;
                    t = p;
                }
            }
        }

        public int childCount => Native.Api.TfChildCount(goId);
        public Transform GetChild(int index) => GameObject.FromId(Native.Api.TfGetChild(goId, index))!.transform;
        public int GetSiblingIndex() => Native.Api.TfSiblingIndex(goId);

        // Child by name; "a/b/c" walks down a path of names.
        public Transform? Find(string childName)
        {
            if (childName.Contains('/'))
            {
                Transform? t = this;
                foreach (string part in childName.Split('/'))
                {
                    if (part.Length == 0) continue;
                    t = t?.Find(part);
                    if (t == null) return null;
                }
                return t;
            }
            for (int i = 0; i < childCount; i++)
            {
                Transform c = GetChild(i);
                if (c.gameObject.name == childName) return c;
            }
            return null;
        }

        public bool IsChildOf(Transform? parent)
        {
            if (parent == null) return false;
            for (Transform? t = this; t != null; t = t.parent)
                if (t == parent) return true;
            return false;
        }

        public void SetSiblingIndex(int index)
            => Native.Service("tf.setSibling", goId.ToString(System.Globalization.CultureInfo.InvariantCulture), "", index);
        public void SetAsFirstSibling() => SetSiblingIndex(0);
        public void SetAsLastSibling() => SetSiblingIndex(int.MaxValue / 2);

        // Unparents every child (they keep their world pose).
        public void DetachChildren()
        {
            while (childCount > 0) GetChild(childCount - 1).SetParent(null, true);
        }

        public void SetPositionAndRotation(float3 position, quaternion rotation) { this.position = position; this.rotation = rotation; }
        public void GetPositionAndRotation(out float3 position, out quaternion rotation) { position = this.position; rotation = this.rotation; }
        public void SetLocalPositionAndRotation(float3 localPosition, quaternion localRotation)
        {
            this.localPosition = localPosition;
            this.localRotation = localRotation;
        }
        public void GetLocalPositionAndRotation(out float3 localPosition, out quaternion localRotation)
        {
            localPosition = this.localPosition;
            localRotation = this.localRotation;
        }

        public float4x4 localToWorldMatrix => float4x4.TRS(position, rotation, lossyScale);
        public float4x4 worldToLocalMatrix => math.inverse(localToWorldMatrix);

        public float3 TransformDirection(float x, float y, float z) => TransformDirection(new float3(x, y, z));
        public float3 TransformPoint(float x, float y, float z) => TransformPoint(new float3(x, y, z));
        public float3 InverseTransformDirection(float x, float y, float z) => InverseTransformDirection(new float3(x, y, z));
        public float3 InverseTransformPoint(float x, float y, float z) => InverseTransformPoint(new float3(x, y, z));

        // Batch conversions: one matrix for the whole span; the destination may alias the source.
        public void TransformPoints(ReadOnlySpan<float3> positions, Span<float3> transformedPositions)
            => Points(localToWorldMatrix, positions, transformedPositions);
        public void InverseTransformPoints(ReadOnlySpan<float3> positions, Span<float3> transformedPositions)
            => Points(worldToLocalMatrix, positions, transformedPositions);
        public void TransformVectors(ReadOnlySpan<float3> vectors, Span<float3> transformedVectors)
            => Vectors(localToWorldMatrix, vectors, transformedVectors);
        public void InverseTransformVectors(ReadOnlySpan<float3> vectors, Span<float3> transformedVectors)
            => Vectors(worldToLocalMatrix, vectors, transformedVectors);
        public void TransformDirections(ReadOnlySpan<float3> directions, Span<float3> transformedDirections)
            => Vectors(new float4x4(rotation, float3.zero), directions, transformedDirections);
        public void InverseTransformDirections(ReadOnlySpan<float3> directions, Span<float3> transformedDirections)
            => Vectors(new float4x4(math.inverse(rotation), float3.zero), directions, transformedDirections);

        static void Points(float4x4 m, ReadOnlySpan<float3> src, Span<float3> dst)
        {
            if (dst.Length < src.Length) throw new ArgumentException("The destination is shorter than the source");
            for (int i = 0; i < src.Length; i++) dst[i] = math.transform(m, src[i]);
        }

        static void Vectors(float4x4 m, ReadOnlySpan<float3> src, Span<float3> dst)
        {
            if (dst.Length < src.Length) throw new ArgumentException("The destination is shorter than the source");
            for (int i = 0; i < src.Length; i++) dst[i] = math.rotate(m, src[i]);
        }

        public void SetParent(Transform? p, bool worldPositionStays = true)
            => Native.Api.TfSetParent(goId, p != null ? p.goId : 0, worldPositionStays ? 1 : 0);

        public void Translate(float3 translation, Space relativeTo = Space.Self)
        {
            if (relativeTo == Space.Self) position += math.mul(rotation, translation);
            else position += translation;
        }

        public void Translate(float x, float y, float z, Space relativeTo = Space.Self) => Translate(new float3(x, y, z), relativeTo);

        public void Rotate(float3 eulers, Space relativeTo = Space.Self)
        {
            quaternion q = quaternion.Euler(math.radians(eulers));
            if (relativeTo == Space.Self) localRotation = math.mul(localRotation, q);
            else rotation = math.mul(q, rotation);
        }

        public void Rotate(float x, float y, float z, Space relativeTo = Space.Self) => Rotate(new float3(x, y, z), relativeTo);

        public void Rotate(float3 axis, float angle, Space relativeTo = Space.Self)
        {
            quaternion q = quaternion.AxisAngle(math.normalizesafe(axis), math.radians(angle));
            if (relativeTo == Space.Self) localRotation = math.mul(localRotation, q);
            else rotation = math.mul(q, rotation);
        }

        public void RotateAround(float3 point, float3 axis, float angle)
        {
            quaternion q = quaternion.AxisAngle(math.normalizesafe(axis), math.radians(angle));
            float3 d = position - point;
            position = point + math.mul(q, d);
            rotation = math.mul(q, rotation);
        }

        public void LookAt(float3 worldPosition, float3 worldUp)
        {
            float3 dir = worldPosition - position;
            if (math.lengthsq(dir) < 1e-10f) return;
            rotation = quaternion.LookRotationSafe(dir, worldUp);
        }
        public void LookAt(float3 worldPosition) => LookAt(worldPosition, math.up());
        public void LookAt(Transform target) => LookAt(target.position, math.up());

        public float3 TransformDirection(float3 d) => math.mul(rotation, d);
        public float3 InverseTransformDirection(float3 d) => math.mul(math.inverse(rotation), d);

        public float3 TransformPoint(float3 p) => position + math.mul(rotation, lossyScale * p);
        public float3 TransformVector(float3 v) => math.mul(rotation, lossyScale * v);
        public float3 InverseTransformVector(float3 v)
        {
            float3 l = math.mul(math.inverse(rotation), v), s = lossyScale;
            return new float3(s.x != 0 ? l.x / s.x : 0, s.y != 0 ? l.y / s.y : 0, s.z != 0 ? l.z / s.z : 0);
        }
        public float3 InverseTransformPoint(float3 p)
        {
            float3 s = lossyScale;
            float3 d = math.mul(math.inverse(rotation), p - position);
            return new float3(s.x != 0f ? d.x / s.x : 0f, s.y != 0f ? d.y / s.y : 0f, s.z != 0f ? d.z / s.z : 0f);
        }

        public IEnumerator GetEnumerator()
        {
            int n = childCount;
            for (int i = 0; i < n; i++) yield return GetChild(i);
        }
    }
}
