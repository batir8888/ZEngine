using System;
using System.Collections.Generic;
using System.Globalization;
using PrismEngine.Interop;

// Navigation (FR-WLD-04): NavMeshSurface bakes walkable space, NavMeshAgent walks it, NavMesh answers path queries.
namespace PrismEngine.AI
{
    public enum NavMeshPathStatus { PathComplete = 0, PathPartial = 1, PathInvalid = 2 }

    public sealed class NavMeshPath
    {
        public Vector3[] corners { get; internal set; } = Array.Empty<Vector3>();
        public NavMeshPathStatus status { get; internal set; } = NavMeshPathStatus.PathInvalid;
        public void ClearCorners() { corners = Array.Empty<Vector3>(); status = NavMeshPathStatus.PathInvalid; }
        public int GetCornersNonAlloc(Vector3[] results)
        {
            int n = Math.Min(results.Length, corners.Length);
            Array.Copy(corners, results, n);
            return n;
        }

        internal static NavMeshPath Parse(string reply)
        {
            var p = new NavMeshPath();
            string[] parts = reply.Split(';');
            if (parts.Length == 0 || !int.TryParse(parts[0], out int st)) return p;
            p.status = (NavMeshPathStatus)st;
            var list = new List<Vector3>();
            for (int i = 1; i < parts.Length; i++) list.Add(NavMesh.ParseVec(parts[i], 0));
            p.corners = list.ToArray();
            return p;
        }
    }

    public struct NavMeshHit
    {
        public Vector3 position, normal;
        public float distance;
        public int mask;
        public bool hit;
    }

    public static class NavMesh
    {
        public const int AllAreas = -1;

        internal static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);
        internal static string V(Vector3 v) => F(v.x) + " " + F(v.y) + " " + F(v.z);
        internal static Vector3 ParseVec(string s, int at)
        {
            string[] f = s.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            float P(int i) => i < f.Length ? float.Parse(f[i], CultureInfo.InvariantCulture) : 0f;
            return new Vector3(P(at), P(at + 1), P(at + 2));
        }

        public static bool CalculatePath(Vector3 sourcePosition, Vector3 targetPosition, int areaMask, NavMeshPath path)
        {
            NavMeshPath r = NavMeshPath.Parse(Native.ServiceStringLarge("nav.calculatePath", V(sourcePosition) + " " + V(targetPosition),
                                                                       areaMask.ToString(CultureInfo.InvariantCulture)));
            path.corners = r.corners;
            path.status = r.status;
            return r.status != NavMeshPathStatus.PathInvalid && r.corners.Length > 0;
        }

        static bool Hit(string reply, out NavMeshHit hit)
        {
            string[] f = reply.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            hit = default;
            if (f.Length < 6) return false;
            float P(int i) => float.Parse(f[i], CultureInfo.InvariantCulture);
            hit.hit = f[0] == "1";
            hit.position = new Vector3(P(1), P(2), P(3));
            hit.distance = P(4);
            hit.mask = 1 << int.Parse(f[5], CultureInfo.InvariantCulture);
            hit.normal = Vector3.up;
            return hit.hit;
        }

        // Nearest point on the navmesh within maxDistance.
        public static bool SamplePosition(Vector3 sourcePosition, out NavMeshHit hit, float maxDistance, int areaMask)
            => Hit(Native.ServiceString("nav.samplePosition", V(sourcePosition) + " " + F(maxDistance), areaMask.ToString(CultureInfo.InvariantCulture)), out hit);

        // True when the straight line along the navmesh is blocked; hit.position is where it stops.
        public static bool Raycast(Vector3 sourcePosition, Vector3 targetPosition, out NavMeshHit hit, int areaMask)
            => Hit(Native.ServiceString("nav.raycast", V(sourcePosition) + " " + V(targetPosition), areaMask.ToString(CultureInfo.InvariantCulture)), out hit);

        public static int GetAreaFromName(string areaName) => (int)Native.ServiceValue("nav.areaFromName", areaName ?? "", "", -1f);
        public static float GetAreaCost(int areaIndex) => Native.ServiceValue("nav.getAreaCost", areaIndex.ToString(CultureInfo.InvariantCulture), "", 1f);
        public static void SetAreaCost(int areaIndex, float cost)
            => Native.ServiceValue("nav.setAreaCost", areaIndex.ToString(CultureInfo.InvariantCulture), F(cost));
    }

    public sealed unsafe class NavMeshAgent : Component
    {
        string Id => id.ToString(CultureInfo.InvariantCulture);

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
        public bool autoTraverseOffMeshLink { get => Native.GetBool(id, "autoTraverseOffMeshLink", true); set => Native.SetBool(id, "autoTraverseOffMeshLink", value); }
        public bool autoRepath { get => Native.GetBool(id, "autoRepath", true); set => Native.SetBool(id, "autoRepath", value); }

        string[] State() => Native.ServiceString("nav.agent", Id).Split(' ', StringSplitOptions.RemoveEmptyEntries);
        float S(string[] f, int i) => i < f.Length ? float.Parse(f[i], CultureInfo.InvariantCulture) : 0f;

        public bool hasPath { get { var f = State(); return f.Length > 0 && f[0] == "1"; } }
        public bool pathPending => false;   // paths are computed immediately
        public float remainingDistance { get { var f = State(); float r = S(f, 1); return r >= 1e29f ? float.PositiveInfinity : r; } }
        public bool isStopped
        {
            get { var f = State(); return f.Length > 2 && f[2] == "1"; }
            set => Native.ServiceValue("nav.setStopped", Id, value ? "1" : "0");
        }
        public NavMeshPathStatus pathStatus { get { var f = State(); return (NavMeshPathStatus)(int)S(f, 3); } }
        public Vector3 velocity { get { var f = State(); return new Vector3(S(f, 4), S(f, 5), S(f, 6)); } }
        public Vector3 desiredVelocity => velocity;
        public bool isOnOffMeshLink { get { var f = State(); return f.Length > 7 && f[7] == "1"; } }
        public bool isOnNavMesh { get { var f = State(); return f.Length > 8 && f[8] == "1"; } }
        public Vector3 destination
        {
            get { var f = State(); return new Vector3(S(f, 9), S(f, 10), S(f, 11)); }
            set => SetDestination(value);
        }
        public Vector3 nextPosition { get { var f = State(); return new Vector3(S(f, 12), S(f, 13), S(f, 14)); } }
        public Vector3 steeringTarget { get { var f = State(); return new Vector3(S(f, 15), S(f, 16), S(f, 17)); } }

        public NavMeshPath path => NavMeshPath.Parse(Native.ServiceStringLarge("nav.agentPath", Id));

        public bool SetDestination(Vector3 target) => Native.ServiceValue("nav.setDestination", Id, NavMesh.V(target)) != 0f;
        public bool CalculatePath(Vector3 targetPosition, NavMeshPath p) => NavMesh.CalculatePath(transform.position - new Vector3(0, baseOffset, 0), targetPosition, areaMask, p);
        public void ResetPath() => Native.ServiceValue("nav.resetPath", Id, "");
        public bool Warp(Vector3 newPosition) => Native.ServiceValue("nav.warp", Id, NavMesh.V(newPosition)) != 0f;
        public void Move(Vector3 offset) => Native.ServiceValue("nav.move", Id, NavMesh.V(offset));
        public void CompleteOffMeshLink() => Native.ServiceValue("nav.completeLink", Id, "");
        public void SetAreaCost(int areaIndex, float cost) => NavMesh.SetAreaCost(areaIndex, cost);
    }

    public enum NavMeshObstacleShape { Capsule = 0, Box = 1 }

    public sealed class NavMeshObstacle : Component
    {
        public NavMeshObstacleShape shape { get => (NavMeshObstacleShape)Native.GetInt(id, "shape", 1); set => Native.SetInt(id, "shape", (int)value); }
        public Vector3 center { get => Native.GetVec3(id, "center"); set => Native.SetVec3(id, "center", value); }
        public Vector3 size { get => Native.GetVec3(id, "size"); set => Native.SetVec3(id, "size", value); }
        public bool carving { get => Native.GetBool(id, "carve"); set => Native.SetBool(id, "carve", value); }
        public float carvingMoveThreshold { get => Native.GetFloat(id, "moveThreshold", 0.1f); set => Native.SetFloat(id, "moveThreshold", value); }
    }

    public sealed class NavMeshSurface : Component
    {
        public float agentRadius { get => Native.GetFloat(id, "agentRadius", 0.5f); set => Native.SetFloat(id, "agentRadius", value); }
        public float agentHeight { get => Native.GetFloat(id, "agentHeight", 2f); set => Native.SetFloat(id, "agentHeight", value); }
        public float maxSlope { get => Native.GetFloat(id, "maxSlope", 45f); set => Native.SetFloat(id, "maxSlope", value); }
        public float stepHeight { get => Native.GetFloat(id, "stepHeight", 0.4f); set => Native.SetFloat(id, "stepHeight", value); }
        public int defaultArea { get => Native.GetInt(id, "defaultArea"); set => Native.SetInt(id, "defaultArea", value); }
        public int layerMask { get => Native.GetInt(id, "layerMask", -1); set => Native.SetInt(id, "layerMask", value); }

        // Bakes the surface now (also while playing: dynamic rebuilds). Agents use the new data immediately.
        public bool BuildNavMesh() => Native.ServiceValue("nav.build", id.ToString(CultureInfo.InvariantCulture), "") != 0f;
        public void UpdateNavMesh() => BuildNavMesh();
        public void RemoveData() => Native.ServiceValue("nav.removeData", id.ToString(CultureInfo.InvariantCulture), "");
    }

    public sealed class OffMeshLink : Component
    {
        public bool activated { get => Native.GetBool(id, "activated", true); set => Native.SetBool(id, "activated", value); }
        public bool biDirectional { get => Native.GetBool(id, "biDirectional", true); set => Native.SetBool(id, "biDirectional", value); }
        public float costOverride { get => Native.GetFloat(id, "costOverride", -1f); set => Native.SetFloat(id, "costOverride", value); }
        public int area { get => Native.GetInt(id, "area", 2); set => Native.SetInt(id, "area", value); }
    }
}
