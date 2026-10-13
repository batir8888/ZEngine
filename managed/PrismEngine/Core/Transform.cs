using System;
using System.Collections;
using PrismEngine.Interop;

namespace PrismEngine
{
    public sealed unsafe class Transform : Component, IEnumerable
    {
        internal override bool Exists => id != 0 && Native.Api.CompGetGameObject(id) != 0;

        public Vector3 position
        {
            get { float* v = stackalloc float[3]; Native.Api.TfGetPosition(goId, v); return new Vector3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.TfSetPosition(goId, v); }
        }

        public Vector3 localPosition
        {
            get { float* v = stackalloc float[3]; Native.Api.TfGetLocalPosition(goId, v); return new Vector3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.TfSetLocalPosition(goId, v); }
        }

        public Quaternion rotation
        {
            get { float* v = stackalloc float[4]; Native.Api.TfGetRotation(goId, v); return new Quaternion(v[0], v[1], v[2], v[3]); }
            set { float* v = stackalloc float[4] { value.x, value.y, value.z, value.w }; Native.Api.TfSetRotation(goId, v); }
        }

        public Quaternion localRotation
        {
            get { float* v = stackalloc float[4]; Native.Api.TfGetLocalRotation(goId, v); return new Quaternion(v[0], v[1], v[2], v[3]); }
            set { float* v = stackalloc float[4] { value.x, value.y, value.z, value.w }; Native.Api.TfSetLocalRotation(goId, v); }
        }

        public Vector3 localScale
        {
            get { float* v = stackalloc float[3]; Native.Api.TfGetLocalScale(goId, v); return new Vector3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.TfSetLocalScale(goId, v); }
        }

        public Vector3 lossyScale
        {
            get { float* v = stackalloc float[3]; Native.Api.TfGetLossyScale(goId, v); return new Vector3(v[0], v[1], v[2]); }
        }

        public Vector3 eulerAngles { get => rotation.eulerAngles; set => rotation = Quaternion.Euler(value); }
        public Vector3 localEulerAngles { get => localRotation.eulerAngles; set => localRotation = Quaternion.Euler(value); }

        public Vector3 forward { get => rotation * Vector3.forward; set => rotation = Quaternion.LookRotation(value); }
        public Vector3 right => rotation * Vector3.right;
        public Vector3 up => rotation * Vector3.up;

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

        public Transform? Find(string childName)
        {
            for (int i = 0; i < childCount; i++)
            {
                Transform c = GetChild(i);
                if (c.gameObject.name == childName) return c;
            }
            return null;
        }

        public void SetParent(Transform? p, bool worldPositionStays = true)
            => Native.Api.TfSetParent(goId, p != null ? p.goId : 0, worldPositionStays ? 1 : 0);

        public void Translate(Vector3 translation, Space relativeTo = Space.Self)
        {
            if (relativeTo == Space.Self) position += rotation * translation;
            else position += translation;
        }

        public void Translate(float x, float y, float z, Space relativeTo = Space.Self) => Translate(new Vector3(x, y, z), relativeTo);

        public void Rotate(Vector3 eulers, Space relativeTo = Space.Self)
        {
            Quaternion q = Quaternion.Euler(eulers);
            if (relativeTo == Space.Self) localRotation = localRotation * q;
            else rotation = q * rotation;
        }

        public void Rotate(float x, float y, float z, Space relativeTo = Space.Self) => Rotate(new Vector3(x, y, z), relativeTo);

        public void Rotate(Vector3 axis, float angle, Space relativeTo = Space.Self)
        {
            Quaternion q = Quaternion.AngleAxis(angle, axis);
            if (relativeTo == Space.Self) localRotation = localRotation * q;
            else rotation = q * rotation;
        }

        public void RotateAround(Vector3 point, Vector3 axis, float angle)
        {
            Quaternion q = Quaternion.AngleAxis(angle, axis);
            Vector3 d = position - point;
            position = point + q * d;
            rotation = q * rotation;
        }

        public void LookAt(Vector3 worldPosition, Vector3 worldUp)
        {
            Vector3 dir = worldPosition - position;
            if (dir.sqrMagnitude < 1e-10f) return;
            rotation = Quaternion.LookRotation(dir, worldUp);
        }
        public void LookAt(Vector3 worldPosition) => LookAt(worldPosition, Vector3.up);
        public void LookAt(Transform target) => LookAt(target.position, Vector3.up);

        public Vector3 TransformDirection(Vector3 d) => rotation * d;
        public Vector3 InverseTransformDirection(Vector3 d) => Quaternion.Inverse(rotation) * d;

        public Vector3 TransformPoint(Vector3 p) => position + rotation * Vector3.Scale(lossyScale, p);
        public Vector3 TransformVector(Vector3 v) => rotation * Vector3.Scale(lossyScale, v);
        public Vector3 InverseTransformVector(Vector3 v)
        {
            Vector3 l = Quaternion.Inverse(rotation) * v, s = lossyScale;
            return new Vector3(s.x != 0 ? l.x / s.x : 0, s.y != 0 ? l.y / s.y : 0, s.z != 0 ? l.z / s.z : 0);
        }
        public Vector3 InverseTransformPoint(Vector3 p)
        {
            Vector3 s = lossyScale;
            Vector3 d = Quaternion.Inverse(rotation) * (p - position);
            return new Vector3(s.x != 0f ? d.x / s.x : 0f, s.y != 0f ? d.y / s.y : 0f, s.z != 0f ? d.z / s.z : 0f);
        }

        public IEnumerator GetEnumerator()
        {
            int n = childCount;
            for (int i = 0; i < n; i++) yield return GetChild(i);
        }
    }
}
