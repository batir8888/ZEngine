using System;
using System.Collections.Generic;
using PrismEngine.Interop;

namespace PrismEngine
{
    // Projection, screen-space conversions and picking rays of a camera. Screen coordinates are pixels with the origin
    // at the bottom-left of the game screen (the same space as Input.mousePosition); z is the distance from the camera
    // plane along its forward axis. Viewport coordinates run 0..1 over the same area.
    public sealed partial class Camera
    {
        float? m_Aspect;

        public int cullingMask { get => Native.GetInt(id, "cullingMask", -1); set => Native.SetInt(id, "cullingMask", value); }

        public int pixelWidth => Screen.width;
        public int pixelHeight => Screen.height;
        public Rect pixelRect => new(0f, 0f, pixelWidth, pixelHeight);

        // Width over height of the game screen unless it was set explicitly.
        public float aspect
        {
            get
            {
                if (m_Aspect.HasValue) return m_Aspect.Value;
                int h = pixelHeight;
                return h > 0 ? (float)pixelWidth / h : 1f;
            }
            set => m_Aspect = value;
        }
        public void ResetAspect() { m_Aspect = null; }

        float TanHalfFov => MathF.Tan(fieldOfView * Mathf.Deg2Rad * 0.5f);

        // Camera-space offset (x right, y up, z forward) of normalized device coordinates at depth z.
        Vector3 LocalFromNdc(float nx, float ny, float z)
        {
            float a = aspect;
            if (orthographic)
            {
                float s = orthographicSize;
                return new Vector3(nx * s * a, ny * s, z);
            }
            float t = TanHalfFov;
            return new Vector3(nx * t * a * z, ny * t * z, z);
        }

        static float Safe(float v) => MathF.Abs(v) < 1e-8f ? (v < 0f ? -1e-8f : 1e-8f) : v;

        // ---- screen / viewport -> world ---------------------------------------------------------------------
        public Vector3 ScreenToWorldPoint(Vector3 position)
        {
            float nx = position.x / Safe(pixelWidth) * 2f - 1f, ny = position.y / Safe(pixelHeight) * 2f - 1f;
            Transform tr = transform;
            return tr.position + tr.rotation * LocalFromNdc(nx, ny, position.z);
        }

        public Vector3 ViewportToWorldPoint(Vector3 position)
        {
            Transform tr = transform;
            return tr.position + tr.rotation * LocalFromNdc(position.x * 2f - 1f, position.y * 2f - 1f, position.z);
        }

        public Vector3 ScreenToViewportPoint(Vector3 position) => new(position.x / Safe(pixelWidth), position.y / Safe(pixelHeight), position.z);
        public Vector3 ViewportToScreenPoint(Vector3 position) => new(position.x * pixelWidth, position.y * pixelHeight, position.z);

        // ---- world -> screen / viewport ---------------------------------------------------------------------
        // Points behind the camera get a negative z.
        public Vector3 WorldToViewportPoint(Vector3 position)
        {
            Transform tr = transform;
            Vector3 local = Quaternion.Inverse(tr.rotation) * (position - tr.position);
            float a = aspect, nx, ny;
            if (orthographic)
            {
                float s = Safe(orthographicSize);
                nx = local.x / (s * a);
                ny = local.y / s;
            }
            else
            {
                float t = Safe(TanHalfFov), z = Safe(local.z);
                nx = local.x / (z * t * a);
                ny = local.y / (z * t);
            }
            return new Vector3(nx * 0.5f + 0.5f, ny * 0.5f + 0.5f, local.z);
        }

        public Vector3 WorldToScreenPoint(Vector3 position)
        {
            Vector3 v = WorldToViewportPoint(position);
            return new Vector3(v.x * pixelWidth, v.y * pixelHeight, v.z);
        }

        // ---- rays ------------------------------------------------------------------------------------------
        // The ray starts on the near clip plane and goes through the point.
        public Ray ScreenPointToRay(Vector3 pos)
            => ViewportPointToRay(new Vector3(pos.x / Safe(pixelWidth), pos.y / Safe(pixelHeight), 0f));

        public Ray ViewportPointToRay(Vector3 pos)
        {
            float nx = pos.x * 2f - 1f, ny = pos.y * 2f - 1f;
            Transform tr = transform;
            Quaternion q = tr.rotation;
            float near = nearClipPlane;
            if (orthographic)
                return new Ray(tr.position + q * LocalFromNdc(nx, ny, near), q * Vector3.forward);
            return new Ray(tr.position + q * LocalFromNdc(nx, ny, near), q * LocalFromNdc(nx, ny, 1f));
        }

        // ---- matrices (OpenGL conventions, like Matrix4x4.Perspective / Ortho) -------------------------------
        public Matrix4x4 worldToCameraMatrix
        {
            get
            {
                Transform tr = transform;
                Matrix4x4 view = Matrix4x4.TRS(tr.position, tr.rotation, Vector3.one).inverse;
                return Matrix4x4.Scale(new Vector3(1f, 1f, -1f)) * view;
            }
        }

        public Matrix4x4 cameraToWorldMatrix => worldToCameraMatrix.inverse;

        public Matrix4x4 projectionMatrix
        {
            get
            {
                if (orthographic)
                {
                    float s = orthographicSize, a = aspect;
                    return Matrix4x4.Ortho(-s * a, s * a, -s, s, nearClipPlane, farClipPlane);
                }
                return Matrix4x4.Perspective(fieldOfView, aspect, nearClipPlane, farClipPlane);
            }
        }

        public Matrix4x4 cameraToClipMatrix => projectionMatrix * worldToCameraMatrix;

        // ---- enumeration -----------------------------------------------------------------------------------
        // Enabled cameras of active objects, lowest depth first.
        public static Camera[] allCameras
        {
            get
            {
                var list = new List<Camera>();
                foreach (GameObject go in GameObject.All())
                {
                    if (!go.activeInHierarchy) continue;
                    Camera? c = go.GetComponent<Camera>();
                    if (c != null && c.enabled) list.Add(c);
                }
                list.Sort((x, y) => x.depth.CompareTo(y.depth));
                return list.ToArray();
            }
        }

        public static int allCamerasCount => allCameras.Length;

        public static int GetAllCameras(Camera[] cameras)
        {
            Camera[] all = allCameras;
            int n = Math.Min(all.Length, cameras.Length);
            Array.Copy(all, cameras, n);
            return n;
        }

        // The camera that renders the game view.
        public static Camera? current => main;
    }
}
