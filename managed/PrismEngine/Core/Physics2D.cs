using System;
using System.Collections.Generic;
using System.Globalization;
using PrismEngine.Interop;

// 2D physics (FR-PHY-03): Rigidbody2D, 2D colliders, joints and effectors in the XY plane, Physics2D queries and
// OnCollisionEnter2D / OnTriggerEnter2D callbacks.
namespace PrismEngine
{
    public enum RigidbodyType2D { Dynamic = 0, Kinematic = 1, Static = 2 }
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

    public sealed class Rigidbody2D : Behaviour
    {
        string Go => P2D.Id(gameObject.id);
        public RigidbodyType2D bodyType { get => (RigidbodyType2D)Native.GetInt(id, "bodyType"); set => Native.SetInt(id, "bodyType", (int)value); }
        public bool isKinematic { get => bodyType == RigidbodyType2D.Kinematic; set => bodyType = value ? RigidbodyType2D.Kinematic : RigidbodyType2D.Dynamic; }
        public float mass { get => Native.ServiceFloat("p2d.mass", Go) is > 0 and var m ? m : Native.GetFloat(id, "mass", 1f); set => Native.SetFloat(id, "mass", value); }
        public float drag { get => Native.GetFloat(id, "linearDrag"); set => Native.SetFloat(id, "linearDrag", value); }
        public float angularDrag { get => Native.GetFloat(id, "angularDrag", 0.05f); set => Native.SetFloat(id, "angularDrag", value); }
        public float gravityScale { get => Native.GetFloat(id, "gravityScale", 1f); set => Native.SetFloat(id, "gravityScale", value); }
        public bool freezeRotation { get => Native.GetBool(id, "freezeRotation"); set => Native.SetBool(id, "freezeRotation", value); }
        public bool simulated { get => Native.GetBool(id, "simulated", true); set => Native.SetBool(id, "simulated", value); }
        public CollisionDetectionMode2D collisionDetectionMode
        {
            get => Native.GetBool(id, "continuous") ? CollisionDetectionMode2D.Continuous : CollisionDetectionMode2D.Discrete;
            set => Native.SetBool(id, "continuous", value == CollisionDetectionMode2D.Continuous);
        }

        public Vector2 velocity
        {
            get { var f = P2D.Floats(Native.ServiceString("p2d.velocity", Go)); return f.Length >= 2 ? new Vector2(f[0], f[1]) : Vector2.zero; }
            set => Native.Service("p2d.setVelocity", Go, P2D.F(value.x) + " " + P2D.F(value.y));
        }
        public float angularVelocity
        {
            get { var f = P2D.Floats(Native.ServiceString("p2d.velocity", Go)); return f.Length >= 3 ? f[2] : 0f; }
            set => Native.Service("p2d.setAngular", Go, P2D.F(value));
        }
        public Vector2 position => new(transform.position.x, transform.position.y);
        public float rotation => transform.eulerAngles.z;

        public void AddForce(Vector2 force, ForceMode2D mode = ForceMode2D.Force)
            => Native.Service("p2d.force", Go, P2D.F(force.x) + " " + P2D.F(force.y) + " " + (int)mode);
        public void AddForceAtPosition(Vector2 force, Vector2 position, ForceMode2D mode = ForceMode2D.Force)
            => Native.Service("p2d.forceAt", Go, $"{P2D.F(force.x)} {P2D.F(force.y)} {P2D.F(position.x)} {P2D.F(position.y)} {(int)mode}");
        public void AddTorque(float torque, ForceMode2D mode = ForceMode2D.Force) => Native.Service("p2d.torque", Go, P2D.F(torque) + " " + (int)mode);
        // Kinematic bodies: moves to the position over the next physics step (pushing dynamic bodies).
        public void MovePosition(Vector2 position) => Native.Service("p2d.move", Go, P2D.F(position.x) + " " + P2D.F(position.y));
        public void MoveRotation(float angle) => Native.Service("p2d.rotate", Go, P2D.F(angle));
        public bool IsAwake() => Native.ServiceFloat("p2d.isAwake", Go) != 0f;
        public void WakeUp() => Native.Service("p2d.setAwake", Go, "1");
        public void Sleep() => Native.Service("p2d.setAwake", Go, "0");
    }

    public class Collider2D : Behaviour
    {
        public Vector2 offset { get => Native.GetVec2(id, "offset"); set => Native.SetVec2(id, "offset", value); }
        public bool isTrigger { get => Native.GetBool(id, "isTrigger"); set => Native.SetBool(id, "isTrigger", value); }
        public bool usedByEffector { get => Native.GetBool(id, "usedByEffector"); set => Native.SetBool(id, "usedByEffector", value); }
        public bool usedByComposite { get => Native.GetBool(id, "usedByComposite"); set => Native.SetBool(id, "usedByComposite", value); }
        public float friction { get => Native.GetFloat(id, "friction", 0.4f); set => Native.SetFloat(id, "friction", value); }
        public float bounciness { get => Native.GetFloat(id, "bounciness"); set => Native.SetFloat(id, "bounciness", value); }
        public Rigidbody2D? attachedRigidbody
        {
            get
            {
                for (Transform? t = transform; t != null; t = t.parent)
                    if (t.gameObject.GetComponent<Rigidbody2D>() is { } rb) return rb;
                return null;
            }
        }
    }

    public sealed class BoxCollider2D : Collider2D
    {
        public Vector2 size { get => Native.GetVec2(id, "size"); set => Native.SetVec2(id, "size", value); }
        public float edgeRadius { get => Native.GetFloat(id, "edgeRadius"); set => Native.SetFloat(id, "edgeRadius", value); }
    }
    public sealed class CircleCollider2D : Collider2D
    {
        public float radius { get => Native.GetFloat(id, "radius", 0.5f); set => Native.SetFloat(id, "radius", value); }
    }
    public sealed class CapsuleCollider2D : Collider2D
    {
        public Vector2 size { get => Native.GetVec2(id, "size"); set => Native.SetVec2(id, "size", value); }
        public CapsuleDirection2D direction { get => (CapsuleDirection2D)Native.GetInt(id, "direction"); set => Native.SetInt(id, "direction", (int)value); }
    }

    public abstract class PointsCollider2D : Collider2D
    {
        public Vector2[] points
        {
            get
            {
                var list = new List<Vector2>();
                foreach (string p in Native.ServiceStringLarge("p2d.points", P2D.Id(id)).Split(';', StringSplitOptions.RemoveEmptyEntries))
                {
                    var f = P2D.Floats(p);
                    if (f.Length >= 2) list.Add(new Vector2(f[0], f[1]));
                }
                return list.ToArray();
            }
            set
            {
                var sb = new System.Text.StringBuilder();
                foreach (Vector2 p in value) sb.Append(P2D.F(p.x)).Append(' ').Append(P2D.F(p.y)).Append(';');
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
            get { uint go = (uint)Native.ServiceValue("p2d.connected", P2D.Id(id), ""); return go != 0 ? GameObject.FromId(go)?.GetComponent<Rigidbody2D>() : null; }
            set => Native.ServiceValue("p2d.connected", P2D.Id(id), value != null ? P2D.Id(value.gameObject.id) : "0");
        }
        public Vector2 anchor { get => Native.GetVec2(id, "anchor"); set => Native.SetVec2(id, "anchor", value); }
        public Vector2 connectedAnchor { get => Native.GetVec2(id, "connectedAnchor"); set => Native.SetVec2(id, "connectedAnchor", value); }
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
        internal static string? NameOf(Type t) => s_factories.ContainsKey(t.Name) && t.Namespace == "PrismEngine" ? t.Name : null;
        internal static Component? Create(string native) => s_factories.TryGetValue(native, out var f) ? f() : null;
    }

    // ------------------------------------------------------------------ queries and contacts
    public struct RaycastHit2D
    {
        public Vector2 point, normal;
        public float distance, fraction;
        internal uint goId, colliderId;
        public Collider2D? collider => colliderId != 0 && GameObject.FromId(goId) is { } go ? go.GetComponent<Collider2D>() : null;
        public Transform? transform => GameObject.FromId(goId)?.transform;
        public Rigidbody2D? rigidbody => collider?.attachedRigidbody;
        public static implicit operator bool(RaycastHit2D h) => h.colliderId != 0;

        internal static RaycastHit2D Parse(string s)
        {
            var f = P2D.Floats(s);
            if (f.Length < 9 || f[0] == 0) return default;
            return new RaycastHit2D
            {
                goId = (uint)f[1], colliderId = (uint)f[2], point = new Vector2(f[3], f[4]), normal = new Vector2(f[5], f[6]), distance = f[7], fraction = f[8],
            };
        }
    }

    public struct ContactPoint2D
    {
        public Vector2 point, normal;
    }

    public sealed class Collision2D
    {
        public GameObject gameObject { get; }
        public Transform transform => gameObject.transform;
        public Collider2D? collider => gameObject.GetComponent<Collider2D>();
        public Rigidbody2D? rigidbody => collider?.attachedRigidbody;
        public Vector2 relativeVelocity { get; }
        public ContactPoint2D[] contacts { get; }
        public int contactCount => contacts.Length;
        public ContactPoint2D GetContact(int index) => contacts[index];

        internal unsafe Collision2D(GameObject other, float* data)
        {
            gameObject = other;
            if (data != null)
            {
                relativeVelocity = new Vector2(data[6], data[7]);
                contacts = new[] { new ContactPoint2D { normal = new Vector2(data[0], data[1]), point = new Vector2(data[3], data[4]) } };
            }
            else contacts = Array.Empty<ContactPoint2D>();
        }
    }

    public static class Physics2D
    {
        public const int DefaultRaycastLayers = -5;   // everything but Ignore Raycast
        public const int AllLayers = -1;
        public static bool queriesHitTriggers { get; set; } = false;

        public static Vector2 gravity
        {
            get { var f = P2D.Floats(Native.ServiceString("p2d.gravity")); return f.Length >= 2 ? new Vector2(f[0], f[1]) : new Vector2(0, -9.81f); }
            set => Native.Service("p2d.setGravity", "", P2D.F(value.x) + " " + P2D.F(value.y));
        }

        static string Opt(int mask) => mask.ToString(CultureInfo.InvariantCulture) + (queriesHitTriggers ? " 1" : " 0");
        static string N(params float[] v) => string.Join(' ', Array.ConvertAll(v, P2D.F));

        public static RaycastHit2D Raycast(Vector2 origin, Vector2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
            => RaycastHit2D.Parse(Native.ServiceString("p2d.raycast", N(origin.x, origin.y, direction.x, direction.y, float.IsInfinity(distance) ? 1e6f : distance), Opt(layerMask)));
        public static RaycastHit2D[] RaycastAll(Vector2 origin, Vector2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
        {
            var list = new List<RaycastHit2D>();
            foreach (string h in Native.ServiceStringLarge("p2d.raycastAll", N(origin.x, origin.y, direction.x, direction.y, float.IsInfinity(distance) ? 1e6f : distance), Opt(layerMask))
                                     .Split(';', StringSplitOptions.RemoveEmptyEntries))
                if (RaycastHit2D.Parse(h) is { } hit && hit) list.Add(hit);
            return list.ToArray();
        }
        public static RaycastHit2D Linecast(Vector2 start, Vector2 end, int layerMask = DefaultRaycastLayers)
            => Raycast(start, end - start, (end - start).magnitude, layerMask);

        static Collider2D[] Colliders(string ids)
        {
            var list = new List<Collider2D>();
            foreach (string s in ids.Split(' ', StringSplitOptions.RemoveEmptyEntries))
                if (GameObject.FromId(uint.Parse(s, CultureInfo.InvariantCulture))?.GetComponent<Collider2D>() is { } c) list.Add(c);
            return list.ToArray();
        }
        public static Collider2D[] OverlapCircleAll(Vector2 point, float radius, int layerMask = AllLayers)
            => Colliders(Native.ServiceStringLarge("p2d.overlapCircle", N(point.x, point.y, radius), Opt(layerMask)));
        public static Collider2D? OverlapCircle(Vector2 point, float radius, int layerMask = AllLayers) => OverlapCircleAll(point, radius, layerMask) is { Length: > 0 } a ? a[0] : null;
        public static Collider2D[] OverlapBoxAll(Vector2 point, Vector2 size, float angle, int layerMask = AllLayers)
            => Colliders(Native.ServiceStringLarge("p2d.overlapBox", N(point.x, point.y, size.x, size.y, angle), Opt(layerMask)));
        public static Collider2D? OverlapBox(Vector2 point, Vector2 size, float angle, int layerMask = AllLayers) => OverlapBoxAll(point, size, angle, layerMask) is { Length: > 0 } a ? a[0] : null;
        public static Collider2D[] OverlapPointAll(Vector2 point, int layerMask = AllLayers)
            => Colliders(Native.ServiceStringLarge("p2d.overlapPoint", N(point.x, point.y), Opt(layerMask)));
        public static Collider2D? OverlapPoint(Vector2 point, int layerMask = AllLayers) => OverlapPointAll(point, layerMask) is { Length: > 0 } a ? a[0] : null;
        public static RaycastHit2D CircleCast(Vector2 origin, float radius, Vector2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
            => RaycastHit2D.Parse(Native.ServiceString("p2d.circleCast", N(origin.x, origin.y, radius, direction.x, direction.y, float.IsInfinity(distance) ? 1e6f : distance), Opt(layerMask)));
        public static RaycastHit2D BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers)
            => RaycastHit2D.Parse(Native.ServiceString("p2d.boxCast", N(origin.x, origin.y, size.x, size.y, angle, direction.x, direction.y, float.IsInfinity(distance) ? 1e6f : distance), Opt(layerMask)));
    }
}
