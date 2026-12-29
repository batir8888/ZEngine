using System;
using ZEngine.Interop;

// Navigation (FR-WLD-04): NavMeshSurface bakes walkable space, NavMeshAgent walks it, NavMesh answers path queries.
namespace ZEngine.AI
{
    public enum NavMeshPathStatus { PathComplete = 0, PathPartial = 1, PathInvalid = 2 }

    public sealed class NavMeshPath
    {
        public float3[] corners { get; internal set; } = Array.Empty<float3>();
        public NavMeshPathStatus status { get; internal set; } = NavMeshPathStatus.PathInvalid;
        public void ClearCorners() { corners = Array.Empty<float3>(); status = NavMeshPathStatus.PathInvalid; }
        public int GetCornersNonAlloc(float3[] results)
        {
            int n = Math.Min(results.Length, corners.Length);
            Array.Copy(corners, results, n);
            return n;
        }

        internal static unsafe void Fill(NavMeshPath path, int status, float* buf, int count)
        {
            path.status = (NavMeshPathStatus)status;
            if (count <= 0)
            {
                path.corners = Array.Empty<float3>();
                return;
            }
            var corners = new float3[count];
            for (int i = 0; i < count; i++)
                corners[i] = new float3(buf[i * 3], buf[i * 3 + 1], buf[i * 3 + 2]);
            path.corners = corners;
        }
    }

    public struct NavMeshHit
    {
        public float3 position, normal;
        public float distance;
        public int mask;
        public bool hit;
    }

    public static unsafe class NavMesh
    {
        public const int AllAreas = -1;
        internal const int StackCorners = 128;

        public static bool CalculatePath(float3 sourcePosition, float3 targetPosition, int areaMask, NavMeshPath path)
        {
            float* p0 = stackalloc float[3] { sourcePosition.x, sourcePosition.y, sourcePosition.z };
            float* p1 = stackalloc float[3] { targetPosition.x, targetPosition.y, targetPosition.z };
            float* buf = stackalloc float[StackCorners * 3];
            int status = (int)NavMeshPathStatus.PathInvalid;
            int n = Native.Api.NavQuery(2, p0, p1, 0f, areaMask, buf, StackCorners, &status);
            if (n <= StackCorners)
            {
                NavMeshPath.Fill(path, status, buf, n);
            }
            else
            {
                float[] raw = new float[n * 3];
                fixed (float* dst = raw)
                {
                    int actual = Native.Api.NavQuery(2, p0, p1, 0f, areaMask, dst, n, &status);
                    NavMeshPath.Fill(path, status, dst, Math.Min(actual, n));
                }
            }
            return path.status != NavMeshPathStatus.PathInvalid && path.corners.Length > 0;
        }

        static bool QueryHit(int kind, float3 p0, float3 p1, float maxDistance, int areaMask, out NavMeshHit hit)
        {
            float* a = stackalloc float[3] { p0.x, p0.y, p0.z };
            float* b = stackalloc float[3] { p1.x, p1.y, p1.z };
            float* o = stackalloc float[4];
            int area = 0;
            bool ok = Native.Api.NavQuery(kind, a, b, maxDistance, areaMask, o, 0, &area) != 0;
            hit = new NavMeshHit
            {
                hit = ok,
                position = new float3(o[0], o[1], o[2]),
                distance = o[3],
                mask = 1 << area,
                normal = math.up(),
            };
            return ok;
        }

        // Nearest point on the navmesh within maxDistance.
        public static bool SamplePosition(float3 sourcePosition, out NavMeshHit hit, float maxDistance, int areaMask)
            => QueryHit(0, sourcePosition, default, maxDistance, areaMask, out hit);

        // True when the straight line along the navmesh is blocked; hit.position is where it stops.
        public static bool Raycast(float3 sourcePosition, float3 targetPosition, out NavMeshHit hit, int areaMask)
            => QueryHit(1, sourcePosition, targetPosition, 0f, areaMask, out hit);

        public static int GetAreaFromName(string areaName)
        {
            fixed (byte* n = Native.Utf8(areaName ?? ""))
                return Native.Api.NavArea(0, 0, n, null);
        }

        public static float GetAreaCost(int areaIndex)
        {
            float cost = 1f;
            return Native.Api.NavArea(1, areaIndex, null, &cost) != 0 ? cost : 1f;
        }

        public static void SetAreaCost(int areaIndex, float cost)
            => Native.Api.NavArea(2, areaIndex, null, &cost);
    }

    public sealed unsafe class NavMeshAgent : Component
    {
        public float speed { get => Native.GetFloat(id, "speed", 3.5f); set => Native.SetFloat(id, "speed", value); }
        public float angularSpeed { get => Native.GetFloat(id, "angularSpeed", 120f); set => Native.SetFloat(id, "angularSpeed", value); }
        public float acceleration { get => Native.GetFloat(id, "acceleration", 8f); set => Native.SetFloat(id, "acceleration", value); }
        public float stoppingDistance { get => Native.GetFloat(id, "stoppingDistance"); set => Native.SetFloat(id, "stoppingDistance", value); }
        public bool autoBraking { get => Native.GetBool(id, "autoBraking", true); set => Native.SetBool(id, "autoBraking", value); }
        public float radius { get => Native.GetFloat(id, "radius", 0.5f); set => Native.SetFloat(id, "radius", value); }
        public float height { get => Native.GetFloat(id, "height", 2f); set => Native.SetFloat(id, "height", value); }
        public float baseOffset { get => Native.GetFloat(id, "baseOffset"); set => Native.SetFloat(id, "baseOffset", value); }
        public int avoidancePriority { get => Native.GetInt(id, "avoidancePriority", 50); set => Native.SetInt(id, "avoidancePriority", value); }
        public int areaMask { get => Native.GetInt(id, "areaMask", -1); set => Native.SetInt(id, "areaMask", value); }
        public bool updatePosition { get => Native.GetBool(id, "updatePosition", true); set => Native.SetBool(id, "updatePosition", value); }
        public bool updateRotation { get => Native.GetBool(id, "updateRotation", true); set => Native.SetBool(id, "updateRotation", value); }
        public bool updateUpAxis { get => Native.GetBool(id, "updateUpAxis", true); set => Native.SetBool(id, "updateUpAxis", value); }
        public bool autoTraverseOffMeshLink { get => Native.GetBool(id, "autoTraverseOffMeshLink", true); set => Native.SetBool(id, "autoTraverseOffMeshLink", value); }
        public bool autoRepath { get => Native.GetBool(id, "autoRepath", true); set => Native.SetBool(id, "autoRepath", value); }

        // NavAgentState: has path, remaining distance, is stopped, path status, velocity, on a link, on the navmesh,
        // destination, next position, steering target (zeros for a component that is not an agent).
        unsafe struct State
        {
            public fixed float f[18];
            public float At(int i) => f[i];
            public bool Flag(int i) => f[i] != 0f;
            public float3 Vec(int i) => new float3(f[i], f[i + 1], f[i + 2]);
        }
        unsafe State Read(int field = -1)
        {
            State s = default;
            Native.Api.NavAgentOp(id, 9, field, null, s.f, 18, null);
            return s;
        }

        public bool hasPath => Read().Flag(0);
        public bool pathPending => false;   // paths are computed immediately
        public float remainingDistance { get { float r = Read(1).At(1); return r >= 1e29f ? float.PositiveInfinity : r; } }
        public bool isStopped
        {
            get => Read().Flag(2);
            set => Native.Api.NavAgentOp(id, 5, value ? 1 : 0, null, null, 0, null);
        }
        public NavMeshPathStatus pathStatus => (NavMeshPathStatus)(int)Read().At(3);
        public float3 velocity => Read().Vec(4);
        public float3 desiredVelocity => velocity;
        public bool isOnOffMeshLink => Read().Flag(7);
        public bool isOnNavMesh => Read(8).Flag(8);
        public float3 destination
        {
            get => Read().Vec(9);
            set => SetDestination(value);
        }
        public float3 nextPosition => Read().Vec(12);
        public float3 steeringTarget => Read().Vec(15);

        public NavMeshPath path
        {
            get
            {
                var p = new NavMeshPath();
                float* buf = stackalloc float[NavMesh.StackCorners * 3];
                int status = (int)NavMeshPathStatus.PathInvalid;
                int n = Native.Api.NavAgentOp(id, 6, 0, null, buf, NavMesh.StackCorners, &status);
                if (n <= 0)
                {
                    if (n == 0) p.status = (NavMeshPathStatus)status;
                    return p;
                }
                if (n <= NavMesh.StackCorners)
                {
                    NavMeshPath.Fill(p, status, buf, n);
                }
                else
                {
                    float[] raw = new float[n * 3];
                    fixed (float* dst = raw)
                    {
                        int actual = Native.Api.NavAgentOp(id, 6, 0, null, dst, n, &status);
                        NavMeshPath.Fill(p, status, dst, Math.Min(actual, n));
                    }
                }
                return p;
            }
        }

        public bool SetDestination(float3 target)
        {
            float* v = stackalloc float[3] { target.x, target.y, target.z };
            return Native.Api.NavAgentOp(id, 0, 0, v, null, 0, null) != 0;
        }
        public bool CalculatePath(float3 targetPosition, NavMeshPath p) => NavMesh.CalculatePath(transform.position - new float3(0, baseOffset, 0), targetPosition, areaMask, p);
        public void ResetPath() => Native.Api.NavAgentOp(id, 1, 0, null, null, 0, null);
        public bool Warp(float3 newPosition)
        {
            float* v = stackalloc float[3] { newPosition.x, newPosition.y, newPosition.z };
            return Native.Api.NavAgentOp(id, 2, 0, v, null, 0, null) != 0;
        }
        public void Move(float3 offset)
        {
            float* v = stackalloc float[3] { offset.x, offset.y, offset.z };
            Native.Api.NavAgentOp(id, 3, 0, v, null, 0, null);
        }
        public void CompleteOffMeshLink() => Native.Api.NavAgentOp(id, 4, 0, null, null, 0, null);
        public void SetAreaCost(int areaIndex, float cost) => NavMesh.SetAreaCost(areaIndex, cost);
    }

    public enum NavMeshObstacleShape { Capsule = 0, Box = 1 }

    public sealed class NavMeshObstacle : Component
    {
        public NavMeshObstacleShape shape { get => (NavMeshObstacleShape)Native.GetInt(id, "shape", 1); set => Native.SetInt(id, "shape", (int)value); }
        public float3 center { get => Native.GetVec3(id, "center"); set => Native.SetVec3(id, "center", value); }
        public float3 size { get => Native.GetVec3(id, "size"); set => Native.SetVec3(id, "size", value); }
        public bool carving { get => Native.GetBool(id, "carve"); set => Native.SetBool(id, "carve", value); }
        public float carvingMoveThreshold { get => Native.GetFloat(id, "moveThreshold", 0.1f); set => Native.SetFloat(id, "moveThreshold", value); }
    }

    public sealed unsafe class NavMeshSurface : Component
    {
        public float agentRadius { get => Native.GetFloat(id, "agentRadius", 0.5f); set => Native.SetFloat(id, "agentRadius", value); }
        public float agentHeight { get => Native.GetFloat(id, "agentHeight", 2f); set => Native.SetFloat(id, "agentHeight", value); }
        public float maxSlope { get => Native.GetFloat(id, "maxSlope", 45f); set => Native.SetFloat(id, "maxSlope", value); }
        public float stepHeight { get => Native.GetFloat(id, "stepHeight", 0.4f); set => Native.SetFloat(id, "stepHeight", value); }
        public float cellSize { get => Native.GetFloat(id, "cellSize"); set => Native.SetFloat(id, "cellSize", value); }
        public bool is2D { get => Native.GetBool(id, "is2D"); set => Native.SetBool(id, "is2D", value); }
        public int defaultArea { get => Native.GetInt(id, "defaultArea"); set => Native.SetInt(id, "defaultArea", value); }
        public int layerMask { get => Native.GetInt(id, "layerMask", -1); set => Native.SetInt(id, "layerMask", value); }

        // Bakes the surface now (also while playing: dynamic rebuilds). Agents use the new data immediately.
        public bool BuildNavMesh() => Native.Api.NavAgentOp(id, 7, 0, null, null, 0, null) != 0;
        public void UpdateNavMesh() => BuildNavMesh();
        public void RemoveData() => Native.Api.NavAgentOp(id, 8, 0, null, null, 0, null);
    }

    public sealed class OffMeshLink : Component
    {
        public bool activated { get => Native.GetBool(id, "activated", true); set => Native.SetBool(id, "activated", value); }
        public bool biDirectional { get => Native.GetBool(id, "biDirectional", true); set => Native.SetBool(id, "biDirectional", value); }
        public float costOverride { get => Native.GetFloat(id, "costOverride", -1f); set => Native.SetFloat(id, "costOverride", value); }
        public int area { get => Native.GetInt(id, "area", 2); set => Native.SetInt(id, "area", value); }
    }
}
