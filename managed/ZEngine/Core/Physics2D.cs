using System;
using System.Buffers;
using System.Collections.Generic;
using System.Globalization;
using ZEngine.Interop;

// 2D physics (FR-PHY-03): Rigidbody2D, 2D colliders, joints and effectors in the XY plane, Physics2D queries and
// OnCollisionEnter2D / OnTriggerEnter2D callbacks.
namespace ZEngine
{
    public enum RigidbodyType2D { Dynamic = 0, Kinematic = 1, Static = 2 }
    public enum RigidbodyInterpolation2D { None = 0, Interpolate = 1, Extrapolate = 2 }
    [Flags]
    public enum RigidbodyConstraints2D
    {
        None = 0,
        FreezePositionX = 1,
        FreezePositionY = 2,
        FreezePosition = FreezePositionX | FreezePositionY,
        FreezeRotation = 4,
        FreezeAll = FreezePosition | FreezeRotation,
    }
    public enum ForceMode2D { Force = 0, Impulse = 1 }
    public enum CollisionDetectionMode2D { Discrete = 0, Continuous = 1 }
    public enum CapsuleDirection2D { Vertical = 0, Horizontal = 1 }

    internal static class P2D
    {
        internal static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);
        internal static float[] Floats(string s)
        {
            string[] p = s.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            var r = new float[p.Length];
            for (int i = 0; i < p.Length; i++) r[i] = float.Parse(p[i], CultureInfo.InvariantCulture);
            return r;
        }
        internal static string Id(uint id) => id.ToString(CultureInfo.InvariantCulture);
    }

    public sealed unsafe class Rigidbody2D : Behaviour
    {
        public RigidbodyType2D bodyType { get => (RigidbodyType2D)Native.GetInt(id, "bodyType"); set => Native.SetInt(id, "bodyType", (int)value); }
        public bool isKinematic { get => bodyType == RigidbodyType2D.Kinematic; set => bodyType = value ? RigidbodyType2D.Kinematic : RigidbodyType2D.Dynamic; }
        public float mass
        {
            get { float m = 0f; return Native.Api.P2dOp(2, goId, 0, 0f, null, &m) != 0 && m > 0f ? m : Native.GetFloat(id, "mass", 1f); }
            set => Native.SetFloat(id, "mass", value);
        }
        public float drag { get => Native.GetFloat(id, "linearDrag"); set => Native.SetFloat(id, "linearDrag", value); }
        public float angularDrag { get => Native.GetFloat(id, "angularDrag", 0.05f); set => Native.SetFloat(id, "angularDrag", value); }
        public float gravityScale { get => Native.GetFloat(id, "gravityScale", 1f); set => Native.SetFloat(id, "gravityScale", value); }
        public bool freezeRotation { get => Native.GetBool(id, "freezeRotation"); set => Native.SetBool(id, "freezeRotation", value); }
        public RigidbodyConstraints2D constraints { get => (RigidbodyConstraints2D)Native.GetInt(id, "constraints"); set => Native.SetInt(id, "constraints", (int)value); }
        public RigidbodyInterpolation2D interpolation { get => (RigidbodyInterpolation2D)Native.GetInt(id, "interpolation"); set => Native.SetInt(id, "interpolation", (int)value); }
        public bool simulated { get => Native.GetBool(id, "simulated", true); set => Native.SetBool(id, "simulated", value); }
        public CollisionDetectionMode2D collisionDetectionMode
        {
            get => Native.GetBool(id, "continuous") ? CollisionDetectionMode2D.Continuous : CollisionDetectionMode2D.Discrete;
            set => Native.SetBool(id, "continuous", value == CollisionDetectionMode2D.Continuous);
        }

        public float2 velocity
        {
            get { float* v = stackalloc float[3]; Native.Api.Rb2dGetVelocity(goId, v); return new float2(v[0], v[1]); }
            set { float* v = stackalloc float[2] { value.x, value.y }; Native.Api.Rb2dSetVelocity(goId, v); }
        }
        public float angularVelocity
        {
            get { float* v = stackalloc float[3]; Native.Api.Rb2dGetVelocity(goId, v); return v[2]; }
            set => Native.Api.Rb2dSetAngularVelocity(goId, value);
        }
        public float2 position
        {
            get => new(transform.position.x, transform.position.y);
            set
            {
                float3 p = transform.position;
                transform.position = new float3(value.x, value.y, p.z);
                float* xy = stackalloc float[2] { value.x, value.y };
                Native.Api.P2dOp(3, goId, 0, 0f, xy, null);
            }
        }
        public float rotation
        {
            get => transform.eulerAngles.z;
            set
            {
                float3 e = transform.eulerAngles;
                transform.eulerAngles = new float3(e.x, e.y, value);
                Native.Api.P2dOp(4, goId, 0, value, null, null);
            }
        }

        public void AddForce(float2 force, ForceMode2D mode = ForceMode2D.Force)
        {
            float* f = stackalloc float[2] { force.x, force.y };
            Native.Api.Rb2dAddForce(goId, f, null, (int)mode);
        }
        public void AddForceAtPosition(float2 force, float2 position, ForceMode2D mode = ForceMode2D.Force)
        {
            float* f = stackalloc float[4] { force.x, force.y, position.x, position.y };
            Native.Api.Rb2dAddForce(goId, f, f + 2, (int)mode);
        }
        public void AddTorque(float torque, ForceMode2D mode = ForceMode2D.Force) => Native.Api.Rb2dAddTorque(goId, torque, (int)mode);
        // Kinematic bodies: moves to the position over the next physics step (pushing dynamic bodies).
        public void MovePosition(float2 position)
        {
            float* p = stackalloc float[2] { position.x, position.y };
            Native.Api.Rb2dMovePosition(goId, p);
        }
        public void MoveRotation(float angle) => Native.Api.Rb2dMoveRotation(goId, angle);
        public bool IsAwake() => Native.Api.P2dOp(0, goId, 0, 0f, null, null) != 0;
        public void WakeUp() => Native.Api.P2dOp(1, goId, 1, 0f, null, null);
        public void Sleep() => Native.Api.P2dOp(1, goId, 0, 0f, null, null);
    }

    public class Collider2D : Behaviour
    {
        public float2 offset { get => Native.GetVec2(id, "offset"); set => Native.SetVec2(id, "offset", value); }
        public bool isTrigger { get => Native.GetBool(id, "isTrigger"); set => Native.SetBool(id, "isTrigger", value); }
        public bool usedByEffector { get => Native.GetBool(id, "usedByEffector"); set => Native.SetBool(id, "usedByEffector", value); }
        public bool usedByComposite { get => Native.GetBool(id, "usedByComposite"); set => Native.SetBool(id, "usedByComposite", value); }
        public float friction { get => Native.GetFloat(id, "friction", 0.4f); set => Native.SetFloat(id, "friction", value); }
        public float bounciness { get => Native.GetFloat(id, "bounciness"); set => Native.SetFloat(id, "bounciness", value); }
        public LayerMask includeLayers { get => Native.GetInt(id, "includeLayers"); set => Native.SetInt(id, "includeLayers", value); }
        public LayerMask excludeLayers { get => Native.GetInt(id, "excludeLayers"); set => Native.SetInt(id, "excludeLayers", value); }
        public Rigidbody2D? attachedRigidbody
        {
            get
            {
                for (Transform? t = transform; t != null; t = t.parent)
                    if (t.gameObject.GetComponent<Rigidbody2D>() is { } rb) return rb;
                return null;
            }
        }

        public Bounds bounds
        {
            get
            {
                unsafe
                {
                    float* b = stackalloc float[6];
                    if (Native.Api.P2dOp(8, id, 0, 0f, null, b) == 0) return default;
                    return new Bounds(new float3(b[0], b[1], b[2]), new float3(b[3], b[4], b[5]));
                }
            }
        }

        public float2 ClosestPoint(float2 position)
        {
            unsafe
            {
                float* p = stackalloc float[4] { position.x, position.y, 0f, 0f };
                return Native.Api.P2dOp(9, id, 0, 0f, p, p + 2) != 0 ? new float2(p[2], p[3]) : position;
            }
        }

        public int Cast(float2 direction, RaycastHit2D[] results, float distance = float.PositiveInfinity, bool ignoreSiblingColliders = true)
            => Cast(direction, ContactFilter2D.NoFilter(), results, distance, ignoreSiblingColliders);

        public int Cast(float2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results, float distance = float.PositiveInfinity, bool ignoreSiblingColliders = true)
        {
            if (results == null || results.Length == 0) return 0;
            return Physics2D.ColliderCastInto(id, direction, contactFilter, distance, ignoreSiblingColliders, results, null);
        }

        public int Cast(float2 direction, ContactFilter2D contactFilter, List<RaycastHit2D> results, float distance = float.PositiveInfinity, bool ignoreSiblingColliders = true)
        {
            results.Clear();
            return Physics2D.ColliderCastInto(id, direction, contactFilter, distance, ignoreSiblingColliders, null, results);
        }
    }

    public sealed class BoxCollider2D : Collider2D
    {
        public float2 size { get => Native.GetVec2(id, "size"); set => Native.SetVec2(id, "size", value); }
        public float edgeRadius { get => Native.GetFloat(id, "edgeRadius"); set => Native.SetFloat(id, "edgeRadius", value); }
    }
    public sealed class CircleCollider2D : Collider2D
    {
        public float radius { get => Native.GetFloat(id, "radius", 0.5f); set => Native.SetFloat(id, "radius", value); }
    }
    public sealed class CapsuleCollider2D : Collider2D
    {
        public float2 size { get => Native.GetVec2(id, "size"); set => Native.SetVec2(id, "size", value); }
        public CapsuleDirection2D direction { get => (CapsuleDirection2D)Native.GetInt(id, "direction"); set => Native.SetInt(id, "direction", (int)value); }
    }

    public abstract class PointsCollider2D : Collider2D
    {
        public float2[] points
        {
            get
            {
                var list = new List<float2>();
                foreach (string p in Native.ServiceStringLarge("p2d.points", P2D.Id(id)).Split(';', StringSplitOptions.RemoveEmptyEntries))
                {
                    var f = P2D.Floats(p);
                    if (f.Length >= 2) list.Add(new float2(f[0], f[1]));
                }
                return list.ToArray();
            }
            set
            {
                var sb = new System.Text.StringBuilder();
                foreach (float2 p in value) sb.Append(P2D.F(p.x)).Append(' ').Append(P2D.F(p.y)).Append(';');
                Native.Service("p2d.points", P2D.Id(id), sb.ToString());
            }
        }
    }
    public sealed class PolygonCollider2D : PointsCollider2D { }
    public sealed class EdgeCollider2D : PointsCollider2D
    {
        public float edgeRadius { get => Native.GetFloat(id, "edgeRadius"); set => Native.SetFloat(id, "edgeRadius", value); }
    }
    public sealed class CompositeCollider2D : Behaviour { }

    public struct JointMotor2D { public float motorSpeed, maxMotorTorque; }
    public struct JointAngleLimits2D { public float min, max; }

    public abstract class Joint2D : Behaviour
    {
        public Rigidbody2D? connectedBody
        {
            get { unsafe { uint go = (uint)Native.Api.P2dOp(7, id, 0, 0f, null, null); return go != 0 ? GameObject.FromId(go)?.GetComponent<Rigidbody2D>() : null; } }
            set { unsafe { Native.Api.P2dOp(7, id, value != null ? value.gameObject.id : 0u, 1f, null, null); } }
        }
        public float2 anchor { get => Native.GetVec2(id, "anchor"); set => Native.SetVec2(id, "anchor", value); }
        public float2 connectedAnchor { get => Native.GetVec2(id, "connectedAnchor"); set => Native.SetVec2(id, "connectedAnchor", value); }
        public bool autoConfigureConnectedAnchor { get => Native.GetBool(id, "autoConfigureConnectedAnchor", true); set => Native.SetBool(id, "autoConfigureConnectedAnchor", value); }
        public bool enableCollision { get => Native.GetBool(id, "enableCollision"); set => Native.SetBool(id, "enableCollision", value); }
    }
    public sealed class HingeJoint2D : Joint2D
    {
        public bool useMotor { get => Native.GetBool(id, "useMotor"); set => Native.SetBool(id, "useMotor", value); }
        public bool useLimits { get => Native.GetBool(id, "useLimits"); set => Native.SetBool(id, "useLimits", value); }
        public JointMotor2D motor
        {
            get => new() { motorSpeed = Native.GetFloat(id, "motorSpeed"), maxMotorTorque = Native.GetFloat(id, "maxMotorTorque", 10000) };
            set { Native.SetFloat(id, "motorSpeed", value.motorSpeed); Native.SetFloat(id, "maxMotorTorque", value.maxMotorTorque); }
        }
        public JointAngleLimits2D limits
        {
            get => new() { min = Native.GetFloat(id, "lowerAngle", -45), max = Native.GetFloat(id, "upperAngle", 45) };
            set { Native.SetFloat(id, "lowerAngle", value.min); Native.SetFloat(id, "upperAngle", value.max); }
        }
    }
    public sealed class DistanceJoint2D : Joint2D
    {
        public float distance { get => Native.GetFloat(id, "distance", -1); set => Native.SetFloat(id, "distance", value); }
        public bool maxDistanceOnly { get => Native.GetBool(id, "maxDistanceOnly"); set => Native.SetBool(id, "maxDistanceOnly", value); }
    }
    public sealed class SpringJoint2D : Joint2D
    {
        public float distance { get => Native.GetFloat(id, "distance", -1); set => Native.SetFloat(id, "distance", value); }
        public float frequency { get => Native.GetFloat(id, "frequency", 1); set => Native.SetFloat(id, "frequency", value); }
        public float dampingRatio { get => Native.GetFloat(id, "dampingRatio", 0.3f); set => Native.SetFloat(id, "dampingRatio", value); }
    }
    public sealed class SliderJoint2D : Joint2D
    {
        public float angle { get => Native.GetFloat(id, "angle"); set => Native.SetFloat(id, "angle", value); }
        public bool useLimits { get => Native.GetBool(id, "useLimits"); set => Native.SetBool(id, "useLimits", value); }
        public bool useMotor { get => Native.GetBool(id, "useMotor"); set => Native.SetBool(id, "useMotor", value); }
    }
    public sealed class WheelJoint2D : Joint2D
    {
        public bool useMotor { get => Native.GetBool(id, "useMotor"); set => Native.SetBool(id, "useMotor", value); }
        public float motorSpeed { get => Native.GetFloat(id, "motorSpeed"); set => Native.SetFloat(id, "motorSpeed", value); }
    }
    public sealed class FixedJoint2D : Joint2D { }

    public sealed class AreaEffector2D : Behaviour
    {
        public float forceAngle { get => Native.GetFloat(id, "forceAngle"); set => Native.SetFloat(id, "forceAngle", value); }
        public float forceMagnitude { get => Native.GetFloat(id, "forceMagnitude", 10); set => Native.SetFloat(id, "forceMagnitude", value); }
    }
    public sealed class PointEffector2D : Behaviour
    {
        public float forceMagnitude { get => Native.GetFloat(id, "forceMagnitude", -10); set => Native.SetFloat(id, "forceMagnitude", value); }
    }
    public sealed class SurfaceEffector2D : Behaviour
    {
        public float speed { get => Native.GetFloat(id, "speed", 2); set => Native.SetFloat(id, "speed", value); }
    }
    public sealed class PlatformEffector2D : Behaviour
    {
        public bool useOneWay { get => Native.GetBool(id, "useOneWay", true); set => Native.SetBool(id, "useOneWay", value); }
        public float surfaceArc { get => Native.GetFloat(id, "surfaceArc", 180); set => Native.SetFloat(id, "surfaceArc", value); }
    }
    public sealed class BuoyancyEffector2D : Behaviour
    {
        public float surfaceLevel { get => Native.GetFloat(id, "surfaceLevel"); set => Native.SetFloat(id, "surfaceLevel", value); }
        public float density { get => Native.GetFloat(id, "density", 2); set => Native.SetFloat(id, "density", value); }
    }

    internal static class Physics2DTypes
    {
        static readonly Dictionary<string, Func<Component>> s_factories = new()
        {
            ["Rigidbody2D"] = () => new Rigidbody2D(), ["BoxCollider2D"] = () => new BoxCollider2D(), ["CircleCollider2D"] = () => new CircleCollider2D(),
            ["CapsuleCollider2D"] = () => new CapsuleCollider2D(), ["PolygonCollider2D"] = () => new PolygonCollider2D(), ["EdgeCollider2D"] = () => new EdgeCollider2D(),
            ["CompositeCollider2D"] = () => new CompositeCollider2D(), ["HingeJoint2D"] = () => new HingeJoint2D(), ["DistanceJoint2D"] = () => new DistanceJoint2D(),
            ["SpringJoint2D"] = () => new SpringJoint2D(), ["SliderJoint2D"] = () => new SliderJoint2D(), ["WheelJoint2D"] = () => new WheelJoint2D(),
            ["FixedJoint2D"] = () => new FixedJoint2D(), ["AreaEffector2D"] = () => new AreaEffector2D(), ["PointEffector2D"] = () => new PointEffector2D(),
            ["SurfaceEffector2D"] = () => new SurfaceEffector2D(), ["PlatformEffector2D"] = () => new PlatformEffector2D(), ["BuoyancyEffector2D"] = () => new BuoyancyEffector2D(),
        };
        internal static string? NameOf(Type t) => s_factories.ContainsKey(t.Name) && t.Namespace == "ZEngine" ? t.Name : null;
        internal static Component? Create(string native) => s_factories.TryGetValue(native, out var f) ? f() : null;
    }

    public struct ContactFilter2D
    {
        public bool useTriggers;
        public bool useLayerMask;
        public bool useDepth;
        public bool useOutsideDepth;
        public bool useNormalAngle;
        public bool useOutsideNormalAngle;
        public int layerMask;
        public float minDepth;
        public float maxDepth;
        public float minNormalAngle;
        public float maxNormalAngle;

        public static ContactFilter2D NoFilter() => new()
        {
            useTriggers = true,
            useLayerMask = false,
            layerMask = Physics2D.AllLayers,
            minDepth = float.NegativeInfinity,
            maxDepth = float.PositiveInfinity,
            minNormalAngle = 0f,
            maxNormalAngle = 360f,
        };

        public void SetLayerMask(int mask) { layerMask = mask; useLayerMask = true; }
        public void SetDepth(float min, float max) { minDepth = min; maxDepth = max; useDepth = true; }
        public void SetNormalAngle(float min, float max) { minNormalAngle = min; maxNormalAngle = max; useNormalAngle = true; }

        public bool IsFilteringNormalAngle(float2 normal)
        {
            if (!useNormalAngle) return false;
            float angle = MathF.Atan2(normal.y, normal.x) * (180f / MathF.PI);
            if (angle < 0f) angle += 360f;
            bool inside = angle >= minNormalAngle && angle <= maxNormalAngle;
            return useOutsideNormalAngle ? inside : !inside;
        }

        public bool IsFilteringDepth(GameObject? go)
        {
            if (!useDepth || go == null) return false;
            float z = go.transform.position.z;
            bool inside = z >= minDepth && z <= maxDepth;
            return useOutsideDepth ? inside : !inside;
        }

        internal bool Matches(RaycastHit2D hit)
        {
            if (useNormalAngle && IsFilteringNormalAngle(hit.normal)) return false;
            if (useDepth && IsFilteringDepth(GameObject.FromId(hit.goId))) return false;
            return true;
        }
    }

    // ------------------------------------------------------------------ queries and contacts
    public struct RaycastHit2D
    {
        public float2 point, normal;
        public float distance, fraction;
        internal uint goId, colliderId;
        public Collider2D? collider => colliderId != 0
            ? (Component.FromId(colliderId) as Collider2D ?? GameObject.FromId(goId)?.GetComponent<Collider2D>())
            : null;
        public Transform? transform => GameObject.FromId(goId)?.transform;
        public Rigidbody2D? rigidbody => collider?.attachedRigidbody;
        public static implicit operator bool(RaycastHit2D h) => h.colliderId != 0;

        // One hit of Phys2dQuery: point, normal, distance, fraction and game object, collider.
        internal static unsafe RaycastHit2D From(float* h, uint* ids) => new RaycastHit2D
        {
            goId = ids[0], colliderId = ids[1], point = new float2(h[0], h[1]), normal = new float2(h[2], h[3]), distance = h[4], fraction = h[5],
        };
    }

    public struct ContactPoint2D
    {
        public float2 point, normal;
    }

    public sealed class Collision2D
    {
        uint _otherColliderId;
        bool _hasContact;
        ContactPoint2D _contact0;
        ContactPoint2D[]? _contacts;

        public GameObject gameObject { get; private set; } = null!;
        public Transform transform => gameObject.transform;
        public Collider2D? collider => (_otherColliderId != 0 ? Component.FromId(_otherColliderId) as Collider2D : null) ?? gameObject.GetComponent<Collider2D>();
        public Rigidbody2D? rigidbody => collider?.attachedRigidbody;
        public float2 relativeVelocity { get; private set; }
        public ContactPoint2D[] contacts => _contacts ??= _hasContact ? new[] { _contact0 } : Array.Empty<ContactPoint2D>();
        public int contactCount => _hasContact ? 1 : 0;
        public ContactPoint2D GetContact(int index) => index == 0 && _hasContact ? _contact0 : throw new ArgumentOutOfRangeException(nameof(index));

        internal unsafe Collision2D(GameObject other, float* data, uint otherColliderId = 0)
        {
            Reset(other, data, otherColliderId);
        }

        internal Collision2D() { }

        internal unsafe void Reset(GameObject other, float* data, uint otherColliderId)
        {
            gameObject = other;
            _otherColliderId = otherColliderId;
            _contacts = null;
            if (data != null)
            {
                relativeVelocity = new float2(data[6], data[7]);
                _contact0 = new ContactPoint2D { normal = new float2(data[0], data[1]), point = new float2(data[3], data[4]) };
                _hasContact = true;
            }
            else
            {
                relativeVelocity = default;
                _contact0 = default;
                _hasContact = false;
            }
        }
    }

    public static class Physics2D
    {
        public const int DefaultRaycastLayers = -5;   // everything but Ignore Raycast
        public const int AllLayers = -1;
        public static bool queriesHitTriggers { get; set; } = false;

        public static float2 gravity
        {
            get { unsafe { float* g = stackalloc float[2]; return Native.Api.P2dOp(5, 0, 0, 0f, null, g) != 0 ? new float2(g[0], g[1]) : new float2(0, -9.81f); } }
            set { unsafe { float* g = stackalloc float[2] { value.x, value.y }; Native.Api.P2dOp(6, 0, 0, 0f, g, null); } }
        }

        // Phys2dQuery kinds: casts (one hit), every hit of a raycast/shape/collider cast, overlaps (game objects).
        const int RaycastKind = 0, CircleCastKind = 1, BoxCastKind = 2, RaycastAllKind = 3, CircleKind = 4, BoxKind = 5, PointKind = 6,
            CircleCastAllKind = 7, BoxCastAllKind = 8, ColliderCastKind = 9, DrainHits = 10;
        // Oversized cast results stay on the calling thread until copied into arrays.
        const int StackResults = 32;

        static float Far(float distance) => float.IsInfinity(distance) ? 1e6f : distance;
        static int Triggers => queriesHitTriggers ? 1 : 0;

        static unsafe RaycastHit2D Cast(int kind, float* args, int layerMask)
        {
            float* h = stackalloc float[6];
            uint* ids = stackalloc uint[2];
            return Native.Api.Phys2dQuery(kind, args, layerMask, Triggers, h, ids, 1) > 0 ? RaycastHit2D.From(h, ids) : default;
        }

        static unsafe RaycastHit2D[] Hits(int kind, float* args, int layerMask) => Hits(kind, args, layerMask, Triggers);

        static unsafe RaycastHit2D[] Hits(int kind, float* args, int layerMask, int triggers)
        {
            float* h = stackalloc float[6 * StackResults];
            uint* ids = stackalloc uint[2 * StackResults];
            int n = Native.Api.Phys2dQuery(kind, args, layerMask, triggers, h, ids, StackResults);
            if (n <= StackResults) return Hits(h, ids, n);
            var hb = new float[6 * n];
            var ib = new uint[2 * n];
            fixed (float* hp = hb)
            fixed (uint* ip = ib)
                return Hits(hp, ip, Math.Min(Native.Api.Phys2dQuery(DrainHits, null, 0, 0, hp, ip, n), n));
        }
        static unsafe RaycastHit2D[] Hits(float* h, uint* ids, int n)
        {
            var hits = new RaycastHit2D[n];
            for (int i = 0; i < n; i++) hits[i] = RaycastHit2D.From(h + i * 6, ids + i * 2);
            return hits;
        }

        static unsafe Collider2D[] Colliders(int kind, float* args, int layerMask)
        {
            uint* ids = stackalloc uint[StackResults];
            int n = Native.Api.Phys2dQuery(kind, args, layerMask, Triggers, null, ids, StackResults);
            if (n <= StackResults) return Colliders(ids, n);
            var all = new uint[n];
            fixed (uint* p = all) return Colliders(p, Math.Min(Native.Api.Phys2dQuery(kind, args, layerMask, Triggers, null, p, n), n));
        }
        static unsafe Collider2D[] Colliders(uint* ids, int n)
        {
            var list = new List<Collider2D>(n);
            for (int i = 0; i < n; i++)
                if (GameObject.FromId(ids[i])?.GetComponent<Collider2D>() is { } c) list.Add(c);
            return list.ToArray();
        }

        public static unsafe RaycastHit2D Raycast(float2 origin, float2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
        {
            float* a = stackalloc float[5] { origin.x, origin.y, direction.x, direction.y, Far(distance) };
            return Cast(RaycastKind, a, layerMask);
        }
        public static unsafe RaycastHit2D[] RaycastAll(float2 origin, float2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
        {
            float* a = stackalloc float[5] { origin.x, origin.y, direction.x, direction.y, Far(distance) };
            return Hits(RaycastAllKind, a, layerMask);
        }
        public static RaycastHit2D Linecast(float2 start, float2 end, int layerMask = DefaultRaycastLayers)
            => Raycast(start, end - start, math.length(end - start), layerMask);

        static unsafe Collider2D? FirstCollider(int kind, float* args, int layerMask)
        {
            const int SmallCap = 8;
            uint* ids = stackalloc uint[SmallCap];
            int n = Math.Min(Native.Api.Phys2dQuery(kind, args, layerMask, Triggers, null, ids, SmallCap), SmallCap);
            for (int i = 0; i < n; i++)
                if (GameObject.FromId(ids[i])?.GetComponent<Collider2D>() is { } c) return c;
            return null;
        }

        public static unsafe Collider2D[] OverlapCircleAll(float2 point, float radius, int layerMask = AllLayers)
        {
            float* a = stackalloc float[3] { point.x, point.y, radius };
            return Colliders(CircleKind, a, layerMask);
        }
        public static unsafe Collider2D? OverlapCircle(float2 point, float radius, int layerMask = AllLayers)
        {
            float* a = stackalloc float[3] { point.x, point.y, radius };
            return FirstCollider(CircleKind, a, layerMask);
        }
        public static unsafe Collider2D[] OverlapBoxAll(float2 point, float2 size, float angle, int layerMask = AllLayers)
        {
            float* a = stackalloc float[5] { point.x, point.y, size.x, size.y, angle };
            return Colliders(BoxKind, a, layerMask);
        }
        public static unsafe Collider2D? OverlapBox(float2 point, float2 size, float angle, int layerMask = AllLayers)
        {
            float* a = stackalloc float[5] { point.x, point.y, size.x, size.y, angle };
            return FirstCollider(BoxKind, a, layerMask);
        }
        public static unsafe Collider2D[] OverlapPointAll(float2 point, int layerMask = AllLayers)
        {
            float* a = stackalloc float[2] { point.x, point.y };
            return Colliders(PointKind, a, layerMask);
        }
        public static unsafe Collider2D? OverlapPoint(float2 point, int layerMask = AllLayers)
        {
            float* a = stackalloc float[2] { point.x, point.y };
            return FirstCollider(PointKind, a, layerMask);
        }
        public static unsafe RaycastHit2D CircleCast(float2 origin, float radius, float2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
        {
            float* a = stackalloc float[6] { origin.x, origin.y, radius, direction.x, direction.y, Far(distance) };
            return Cast(CircleCastKind, a, layerMask);
        }
        public static unsafe RaycastHit2D BoxCast(float2 origin, float2 size, float angle, float2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
        {
            float* a = stackalloc float[8] { origin.x, origin.y, size.x, size.y, angle, direction.x, direction.y, Far(distance) };
            return Cast(BoxCastKind, a, layerMask);
        }
        public static unsafe RaycastHit2D[] CircleCastAll(float2 origin, float radius, float2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
        {
            float* a = stackalloc float[6] { origin.x, origin.y, radius, direction.x, direction.y, Far(distance) };
            return Hits(CircleCastAllKind, a, layerMask);
        }
        public static unsafe RaycastHit2D[] BoxCastAll(float2 origin, float2 size, float angle, float2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
        {
            float* a = stackalloc float[8] { origin.x, origin.y, size.x, size.y, angle, direction.x, direction.y, Far(distance) };
            return Hits(BoxCastAllKind, a, layerMask);
        }

        internal static unsafe int ColliderCastInto(
            uint colliderId, float2 direction, ContactFilter2D filter, float distance, bool ignoreSiblings,
            RaycastHit2D[]? arrayOut, List<RaycastHit2D>? listOut)
        {
            float cidBits = BitConverter.Int32BitsToSingle(unchecked((int)colliderId));
            float* a = stackalloc float[5] { cidBits, direction.x, direction.y, Far(distance), ignoreSiblings ? 1f : 0f };
            int mask = filter.useLayerMask ? filter.layerMask : AllLayers;
            int trig = filter.useTriggers ? 1 : 0;
            bool needFilter = filter.useDepth || filter.useNormalAngle;
            float* h = stackalloc float[6 * StackResults];
            uint* ids = stackalloc uint[2 * StackResults];
            int total = Native.Api.Phys2dQuery(ColliderCastKind, a, mask, trig, h, ids, StackResults);
            if (total <= 0) return 0;
            if (total <= StackResults)
                return CollectCastHits(h, ids, total, needFilter, in filter, arrayOut, listOut);
            float[] hb = ArrayPool<float>.Shared.Rent(6 * total);
            uint[] ib = ArrayPool<uint>.Shared.Rent(2 * total);
            try
            {
                fixed (float* hp = hb)
                fixed (uint* ip = ib)
                {
                    int n = Math.Min(Native.Api.Phys2dQuery(DrainHits, null, 0, 0, hp, ip, total), total);
                    return CollectCastHits(hp, ip, n, needFilter, in filter, arrayOut, listOut);
                }
            }
            finally
            {
                ArrayPool<float>.Shared.Return(hb);
                ArrayPool<uint>.Shared.Return(ib);
            }
        }

        static unsafe int CollectCastHits(
            float* h, uint* ids, int n, bool needFilter, in ContactFilter2D filter,
            RaycastHit2D[]? arrayOut, List<RaycastHit2D>? listOut)
        {
            int written = 0;
            int maxArr = arrayOut != null ? arrayOut.Length : int.MaxValue;
            for (int i = 0; i < n; i++)
            {
                RaycastHit2D hit = RaycastHit2D.From(h + i * 6, ids + i * 2);
                if (needFilter && !filter.Matches(hit)) continue;
                if (arrayOut != null)
                {
                    if (written >= maxArr) break;
                    arrayOut[written++] = hit;
                }
                else
                {
                    listOut!.Add(hit);
                    written++;
                }
            }
            return written;
        }

        public static int GetLayerCollisionMask(int layer)
        {
            unsafe { return Native.Api.P2dOp(12, unchecked((uint)layer), 0, 0f, null, null); }
        }

        public static void IgnoreLayerCollision(int layer1, int layer2, bool ignore = true)
        {
            unsafe { Native.Api.P2dOp(10, unchecked((uint)layer1), unchecked((uint)layer2), ignore ? 1f : 0f, null, null); }
        }

        public static bool GetIgnoreLayerCollision(int layer1, int layer2)
        {
            unsafe { return Native.Api.P2dOp(11, unchecked((uint)layer1), unchecked((uint)layer2), 0f, null, null) != 0; }
        }

        public static void IgnoreCollision(Collider2D? collider1, Collider2D? collider2, bool ignore = true)
        {
            if (collider1 == null || collider2 == null) return;
            unsafe { Native.Api.P2dOp(13, collider1.id, collider2.id, ignore ? 1f : 0f, null, null); }
        }
    }
}
