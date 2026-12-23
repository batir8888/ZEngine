using System;
using ZEngine.Interop;

namespace ZEngine
{
    public enum ForceMode { Force = 0, Impulse = 1, VelocityChange = 2, Acceleration = 3 }

    public unsafe class Collider : Component
    {
        // A disabled collider takes no part in the simulation or in queries.
        public bool enabled
        {
            get => Native.Api.CompGetEnabled(id) != 0;
            set => Native.Api.CompSetEnabled(id, value ? 1 : 0);
        }
        public bool isTrigger { get => Native.GetBool(id, "isTrigger"); set => Native.SetBool(id, "isTrigger", value); }
        public float friction { get => Native.GetFloat(id, "friction", 0.5f); set => Native.SetFloat(id, "friction", value); }
        public float bounciness { get => Native.GetFloat(id, "bounciness"); set => Native.SetFloat(id, "bounciness", value); }
    }

    public sealed unsafe class BoxCollider : Collider
    {
        public float3 center
        {
            get { float* v = stackalloc float[3]; fixed (byte* n = Native.Id("center")) Native.Api.PropGetVec3(id, n, v); return new float3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; fixed (byte* n = Native.Id("center")) Native.Api.PropSetVec3(id, n, v); }
        }
        public float3 size
        {
            get { float* v = stackalloc float[3]; fixed (byte* n = Native.Id("size")) Native.Api.PropGetVec3(id, n, v); return new float3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; fixed (byte* n = Native.Id("size")) Native.Api.PropSetVec3(id, n, v); }
        }
    }

    public sealed class SphereCollider : Collider
    {
        public float radius { get => Native.GetFloat(id, "radius", 0.5f); set => Native.SetFloat(id, "radius", value); }
    }

    public sealed class CapsuleCollider : Collider
    {
        public float radius { get => Native.GetFloat(id, "radius", 0.5f); set => Native.SetFloat(id, "radius", value); }
        public float height { get => Native.GetFloat(id, "height", 2f); set => Native.SetFloat(id, "height", value); }
    }

    [Flags]
    public enum RigidbodyConstraints
    {
        None = 0,
        FreezePositionX = 2, FreezePositionY = 4, FreezePositionZ = 8,
        FreezeRotationX = 16, FreezeRotationY = 32, FreezeRotationZ = 64,
        FreezePosition = 14, FreezeRotation = 112, FreezeAll = 126,
    }

    [Flags]
    public enum CollisionFlags { None = 0, Sides = 1, Above = 2, Below = 4 }

    public sealed class MeshCollider : Collider
    {
        // Mesh asset reference; empty uses the MeshRenderer's mesh.
        public string sharedMesh { get => Native.GetString(id, "mesh"); set => Native.SetString(id, "mesh", value); }
        public bool convex { get => Native.GetBool(id, "convex", true); set => Native.SetBool(id, "convex", value); }
    }

    // Capsule that is moved by script with collide-and-slide and stair stepping. A Collider, as in Unity: queries and
    // RaycastHit.collider report it; disabling it removes the capsule and Move does nothing until it is enabled.
    public sealed unsafe class CharacterController : Collider
    {
        public float height { get => Native.GetFloat(id, "height", 2f); set => Native.SetFloat(id, "height", value); }
        public float radius { get => Native.GetFloat(id, "radius", 0.5f); set => Native.SetFloat(id, "radius", value); }
        // Capsule centre in the object's local space.
        public float3 center { get => Native.GetVec3(id, "center"); set => Native.SetVec3(id, "center", value); }
        // What the last Move touched.
        public CollisionFlags collisionFlags { get; private set; }
        public float slopeLimit { get => Native.GetFloat(id, "slopeLimit", 45f); set => Native.SetFloat(id, "slopeLimit", value); }
        public float stepOffset { get => Native.GetFloat(id, "stepOffset", 0.3f); set => Native.SetFloat(id, "stepOffset", value); }
        public float skinWidth { get => Native.GetFloat(id, "skinWidth", 0.05f); set => Native.SetFloat(id, "skinWidth", value); }

        public bool isGrounded => Native.Api.CcIsGrounded(goId) != 0;

        public float3 velocity
        {
            get { float* v = stackalloc float[3]; Native.Api.CcGetVelocity(goId, v); return new float3(v[0], v[1], v[2]); }
        }

        // Moves by `motion` this frame. Returns what the character touched.
        public CollisionFlags Move(float3 motion)
        {
            float* m = stackalloc float[3] { motion.x, motion.y, motion.z };
            int flags = Native.Api.CcMove(goId, m);
            collisionFlags = flags < 0 ? CollisionFlags.None : (CollisionFlags)flags;
            return collisionFlags;
        }

        // Moves with a horizontal speed (units per second), applying gravity.
        public bool SimpleMove(float3 speed)
        {
            float3 m = (new float3(speed.x, 0f, speed.z) + Physics.gravity) * Time.deltaTime;
            Move(m);
            return isGrounded;
        }
    }

    public abstract unsafe class Joint : Component
    {
        // The rigidbody this joint is attached to; null connects to a fixed point in the world.
        public Rigidbody? connectedBody
        {
            get
            {
                int v = Native.GetInt(id, "connectedBody");
                return v == 0 ? null : GameObject.FromId((uint)v)?.GetComponent<Rigidbody>();
            }
            set => Native.SetInt(id, "connectedBody", value == null ? 0 : (int)value.goId);
        }
        public bool enableCollision { get => Native.GetBool(id, "enableCollision"); set => Native.SetBool(id, "enableCollision", value); }
    }

    public sealed class FixedJoint : Joint { }

    public sealed class HingeJoint : Joint
    {
        public bool useLimits { get => Native.GetBool(id, "useLimits"); set => Native.SetBool(id, "useLimits", value); }
        public float minAngle { get => Native.GetFloat(id, "minAngle", -45f); set => Native.SetFloat(id, "minAngle", value); }
        public float maxAngle { get => Native.GetFloat(id, "maxAngle", 45f); set => Native.SetFloat(id, "maxAngle", value); }
    }

    public sealed class SpringJoint : Joint
    {
        public float frequency { get => Native.GetFloat(id, "frequency", 2f); set => Native.SetFloat(id, "frequency", value); }
        public float damping { get => Native.GetFloat(id, "damping", 0.3f); set => Native.SetFloat(id, "damping", value); }
        public float minDistance { get => Native.GetFloat(id, "minDistance"); set => Native.SetFloat(id, "minDistance", value); }
        public float maxDistance { get => Native.GetFloat(id, "maxDistance"); set => Native.SetFloat(id, "maxDistance", value); }
    }

    public sealed unsafe class Rigidbody : Component
    {
        public float mass { get => Native.GetFloat(id, "mass", 1f); set => Native.SetFloat(id, "mass", value); }
        public float drag { get => Native.GetFloat(id, "drag", 0.05f); set => Native.SetFloat(id, "drag", value); }
        public float angularDrag { get => Native.GetFloat(id, "angularDrag", 0.05f); set => Native.SetFloat(id, "angularDrag", value); }
        public bool useGravity { get => Native.GetBool(id, "useGravity", true); set => Native.SetBool(id, "useGravity", value); }
        public bool isKinematic { get => Native.GetBool(id, "isKinematic"); set => Native.SetBool(id, "isKinematic", value); }
        public bool freezeRotation { get => Native.GetBool(id, "freezeRotation"); set => Native.SetBool(id, "freezeRotation", value); }
        // Continuous collision detection (prevents fast bodies from tunnelling through thin geometry).
        public bool continuous { get => Native.GetBool(id, "continuous"); set => Native.SetBool(id, "continuous", value); }

        public RigidbodyConstraints constraints
        {
            get
            {
                RigidbodyConstraints c = RigidbodyConstraints.None;
                if (Native.GetBool(id, "freezePosX")) c |= RigidbodyConstraints.FreezePositionX;
                if (Native.GetBool(id, "freezePosY")) c |= RigidbodyConstraints.FreezePositionY;
                if (Native.GetBool(id, "freezePosZ")) c |= RigidbodyConstraints.FreezePositionZ;
                if (Native.GetBool(id, "freezeRotX")) c |= RigidbodyConstraints.FreezeRotationX;
                if (Native.GetBool(id, "freezeRotY")) c |= RigidbodyConstraints.FreezeRotationY;
                if (Native.GetBool(id, "freezeRotZ")) c |= RigidbodyConstraints.FreezeRotationZ;
                return c;
            }
            set
            {
                Native.SetBool(id, "freezePosX", (value & RigidbodyConstraints.FreezePositionX) != 0);
                Native.SetBool(id, "freezePosY", (value & RigidbodyConstraints.FreezePositionY) != 0);
                Native.SetBool(id, "freezePosZ", (value & RigidbodyConstraints.FreezePositionZ) != 0);
                Native.SetBool(id, "freezeRotX", (value & RigidbodyConstraints.FreezeRotationX) != 0);
                Native.SetBool(id, "freezeRotY", (value & RigidbodyConstraints.FreezeRotationY) != 0);
                Native.SetBool(id, "freezeRotZ", (value & RigidbodyConstraints.FreezeRotationZ) != 0);
            }
        }

        public float3 velocity
        {
            get { float* v = stackalloc float[3]; return Native.Api.RbGetVelocity(goId, v) != 0 ? new float3(v[0], v[1], v[2]) : float3.zero; }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.RbSetVelocity(goId, v); }
        }

        public float3 angularVelocity
        {
            get { float* v = stackalloc float[3]; return Native.Api.RbGetAngularVelocity(goId, v) != 0 ? new float3(v[0], v[1], v[2]) : float3.zero; }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.RbSetAngularVelocity(goId, v); }
        }

        public void AddForce(float3 force, ForceMode mode = ForceMode.Force)
        {
            float* v = stackalloc float[3] { force.x, force.y, force.z };
            Native.Api.RbAddForce(goId, v, (int)mode);
        }

        public void AddTorque(float3 torque, ForceMode mode = ForceMode.Force)
        {
            float* v = stackalloc float[3] { torque.x, torque.y, torque.z };
            Native.Api.RbAddTorque(goId, v, (int)mode);
        }

        public float3 position { get => transform.position; set => transform.position = value; }
        public quaternion rotation { get => transform.rotation; set => transform.rotation = value; }
        public float3 worldCenterOfMass => transform.position;

        // Moves the body to the pose (for kinematic bodies this is the intended way of driving them).
        public void MovePosition(float3 position) { transform.position = position; }
        public void MoveRotation(quaternion rot) { transform.rotation = rot; }

        public void AddRelativeForce(float3 force, ForceMode mode = ForceMode.Force) => AddForce(math.mul(transform.rotation, force), mode);
        public void AddRelativeTorque(float3 torque, ForceMode mode = ForceMode.Force) => AddTorque(math.mul(transform.rotation, torque), mode);

        // Force applied at a world point: the push plus the torque it makes about the centre of mass.
        public void AddForceAtPosition(float3 force, float3 position, ForceMode mode = ForceMode.Force)
        {
            AddForce(force, mode);
            AddTorque(math.cross(position - worldCenterOfMass, force), mode);
        }

        // Pushes the body away from `explosionPosition`; the force falls off linearly to zero at the radius.
        public void AddExplosionForce(float explosionForce, float3 explosionPosition, float explosionRadius, float upwardsModifier = 0f,
                                      ForceMode mode = ForceMode.Force)
        {
            float3 dir = worldCenterOfMass - explosionPosition;
            float dist = math.length(dir);
            if (explosionRadius > 0f && dist > explosionRadius) return;
            float falloff = explosionRadius > 0f ? 1f - dist / explosionRadius : 1f;
            dir.y += upwardsModifier;
            if (math.lengthsq(dir) < 1e-10f) dir = math.up();
            AddForce(math.normalizesafe(dir) * (explosionForce * falloff), mode);
        }

        // Velocity of a world point of the body (linear + rotation about the centre of mass).
        public float3 GetPointVelocity(float3 worldPoint) => velocity + math.cross(angularVelocity, worldPoint - worldCenterOfMass);
        public float3 GetRelativePointVelocity(float3 relativePoint) => GetPointVelocity(transform.TransformPoint(relativePoint));
    }

    public struct ContactPoint
    {
        public float3 point;
        public float3 normal;
    }

    public sealed class Collision
    {
        uint _otherColliderId;
        bool _hasContact;
        ContactPoint _contact0;
        ContactPoint[]? _contacts;

        public GameObject gameObject { get; private set; } = null!;
        public Transform transform => gameObject.transform;
        public Collider? collider => (_otherColliderId != 0 ? Component.FromId(_otherColliderId) as Collider : null) ?? gameObject.GetComponent<Collider>();
        public Rigidbody? rigidbody => gameObject.GetComponent<Rigidbody>();
        public float3 relativeVelocity { get; private set; }
        public int contactCount => _hasContact ? 1 : 0;
        public ContactPoint GetContact(int index) => index == 0 && _hasContact ? _contact0 : throw new ArgumentOutOfRangeException(nameof(index));
        public ContactPoint[] contacts => _contacts ??= _hasContact ? new[] { _contact0 } : Array.Empty<ContactPoint>();

        internal unsafe Collision(GameObject other, float* data, uint otherColliderId = 0)
        {
            Reset(other, data, otherColliderId);
        }

        internal Collision() { }

        internal unsafe void Reset(GameObject other, float* data, uint otherColliderId)
        {
            gameObject = other;
            _otherColliderId = otherColliderId;
            _contacts = null;
            if (data != null)
            {
                relativeVelocity = new float3(data[6], data[7], data[8]);
                _contact0 = new ContactPoint { normal = new float3(data[0], data[1], data[2]), point = new float3(data[3], data[4], data[5]) };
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

    public struct RaycastHit
    {
        public float3 point;
        public float3 normal;
        public float distance;
        public GameObject? gameObject;
        public Transform? transform => gameObject?.transform;
        public Collider? collider => gameObject?.GetComponent<Collider>();
        public Rigidbody? rigidbody => gameObject?.GetComponent<Rigidbody>();
    }

    public enum QueryTriggerInteraction { UseGlobal = 0, Ignore = 1, Collide = 2 }

    public static unsafe class Physics
    {
        public static float3 gravity
        {
            get { float* v = stackalloc float[3]; Native.Api.PhysGetGravity(v); return new float3(v[0], v[1], v[2]); }
            set { float* v = stackalloc float[3] { value.x, value.y, value.z }; Native.Api.PhysSetGravity(v); }
        }

        public static bool Raycast(float3 origin, float3 direction, out RaycastHit hit, float maxDistance = float.PositiveInfinity)
        {
            float* o = stackalloc float[3] { origin.x, origin.y, origin.z };
            float* d = stackalloc float[3] { direction.x, direction.y, direction.z };
            float* r = stackalloc float[7];
            uint go = 0;
            float max = float.IsInfinity(maxDistance) ? 0f : maxDistance;
            if (Native.Api.PhysRaycast(o, d, max, r, &go) == 0)
            {
                hit = default;
                return false;
            }
            hit = new RaycastHit
            {
                distance = r[0],
                point = new float3(r[1], r[2], r[3]),
                normal = new float3(r[4], r[5], r[6]),
                gameObject = GameObject.FromId(go)
            };
            return true;
        }

        public static bool Raycast(float3 origin, float3 direction, float maxDistance = float.PositiveInfinity)
            => Raycast(origin, direction, out _, maxDistance);

        // Overloads that take no hit; the trigger mode is `queryTriggers`, or Collide for QueryTriggerInteraction.
        public static bool Raycast(float3 origin, float3 direction, float maxDistance, int layerMask, bool queryTriggers = false)
            => Query(0, origin, direction, 0f, maxDistance, layerMask, queryTriggers, out _);

        public static bool Raycast(Ray ray, float maxDistance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => Query(0, ray.origin, ray.direction, 0f, maxDistance, layerMask, queryTriggers, out _);

        public static bool Raycast(float3 origin, float3 direction, out RaycastHit hit, float maxDistance, int layerMask,
                                   QueryTriggerInteraction queryTriggerInteraction)
            => Query(0, origin, direction, 0f, maxDistance, layerMask, queryTriggerInteraction == QueryTriggerInteraction.Collide, out hit);

        public static bool Raycast(Ray ray, out RaycastHit hit, float maxDistance, int layerMask, QueryTriggerInteraction queryTriggerInteraction)
            => Query(0, ray.origin, ray.direction, 0f, maxDistance, layerMask, queryTriggerInteraction == QueryTriggerInteraction.Collide, out hit);

        public static RaycastHit[] RaycastAll(Ray ray, float maxDistance, int layerMask, QueryTriggerInteraction queryTriggerInteraction)
            => RaycastAll(ray.origin, ray.direction, maxDistance, layerMask, queryTriggerInteraction == QueryTriggerInteraction.Collide);

        public static bool SphereCast(Ray ray, float radius, out RaycastHit hit, float maxDistance = float.PositiveInfinity,
                                      int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => Query(1, ray.origin, ray.direction, radius, maxDistance, layerMask, queryTriggers, out hit);

        public static Collider[] OverlapSphere(float3 position, float radius, int layerMask, QueryTriggerInteraction queryTriggerInteraction)
            => OverlapSphere(position, radius, layerMask, queryTriggerInteraction == QueryTriggerInteraction.Collide);

        public const int DefaultRaycastLayers = ~0;

        public static bool Raycast(float3 origin, float3 direction, out RaycastHit hit, float maxDistance, int layerMask, bool queryTriggers = false)
            => Query(0, origin, direction, 0f, maxDistance, layerMask, queryTriggers, out hit);

        public static bool SphereCast(float3 origin, float radius, float3 direction, out RaycastHit hit,
                                      float maxDistance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => Query(1, origin, direction, radius, maxDistance, layerMask, queryTriggers, out hit);

        public static bool CheckSphere(float3 center, float radius, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => OverlapSphere(center, radius, layerMask, queryTriggers).Length > 0;

        // Colliders overlapping the sphere (the first collider of every object that touches it).
        public static Collider[] OverlapSphere(float3 center, float radius, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => Overlap(2, center, new float3(0, 0, 0), quaternion.identity, radius, layerMask, queryTriggers);

        public static Collider[] OverlapBox(float3 center, float3 halfExtents, quaternion? orientation = null,
                                            int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => Overlap(3, center, halfExtents, orientation ?? quaternion.identity, 0f, layerMask, queryTriggers);

        static bool Query(int kind, float3 origin, float3 direction, float radius, float maxDistance, int layerMask, bool triggers, out RaycastHit hit)
        {
            float* o = stackalloc float[3] { origin.x, origin.y, origin.z };
            float* d = stackalloc float[3] { direction.x, direction.y, direction.z };
            float* r = stackalloc float[7];
            uint go = 0;
            float max = float.IsInfinity(maxDistance) ? 0f : maxDistance;
            if (Native.Api.PhysQuery(kind, o, d, null, radius, max, layerMask, triggers ? 1 : 0, r, &go, 1) == 0)
            {
                hit = default;
                return false;
            }
            hit = new RaycastHit
            {
                distance = r[0],
                point = new float3(r[1], r[2], r[3]),
                normal = new float3(r[4], r[5], r[6]),
                gameObject = GameObject.FromId(go)
            };
            return true;
        }

        static Collider[] Overlap(int kind, float3 center, float3 half, quaternion rot, float radius, int layerMask, bool triggers)
        {
            float* c = stackalloc float[3] { center.x, center.y, center.z };
            float* h = stackalloc float[3] { half.x, half.y, half.z };
            float* q = stackalloc float[4] { rot.value.x, rot.value.y, rot.value.z, rot.value.w };
            float* hit = stackalloc float[7];
            uint* ids = stackalloc uint[64];
            int n = Native.Api.PhysQuery(kind, c, h, q, radius, 0f, layerMask, triggers ? 1 : 0, hit, ids, 64);
            var list = new System.Collections.Generic.List<Collider>();
            for (int i = 0; i < n && i < 64; i++)
            {
                Collider? col = GameObject.FromId(ids[i])?.GetComponent<Collider>();
                if (col != null) list.Add(col);
            }
            return list.ToArray();
        }

        public static bool Raycast(Ray ray, out RaycastHit hit, float maxDistance = float.PositiveInfinity)
            => Raycast(ray.origin, ray.direction, out hit, maxDistance);

        public static bool Raycast(Ray ray, out RaycastHit hit, float maxDistance, int layerMask, bool queryTriggers = false)
            => Query(0, ray.origin, ray.direction, 0f, maxDistance, layerMask, queryTriggers, out hit);

        // True when something lies on the segment start..end.
        public static bool Linecast(float3 start, float3 end, out RaycastHit hit, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
        {
            float3 d = end - start;
            float len = math.length(d);
            if (len < 1e-6f) { hit = default; return false; }
            return Query(0, start, d / len, 0f, len, layerMask, queryTriggers, out hit);
        }

        public static bool Linecast(float3 start, float3 end, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => Linecast(start, end, out _, layerMask, queryTriggers);

        // ---- sweeps of boxes and capsules ------------------------------------------------------------
        public static bool BoxCast(float3 center, float3 halfExtents, float3 direction, out RaycastHit hit, quaternion? orientation = null,
                                   float maxDistance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
        {
            quaternion q = orientation ?? quaternion.identity;
            float* c = stackalloc float[3] { center.x, center.y, center.z };
            float* p = stackalloc float[6] { direction.x, direction.y, direction.z, halfExtents.x, halfExtents.y, halfExtents.z };
            float* r = stackalloc float[4] { q.value.x, q.value.y, q.value.z, q.value.w };
            return Single(4, c, p, r, 0f, maxDistance, layerMask, queryTriggers, out hit);
        }

        public static bool CapsuleCast(float3 point1, float3 point2, float radius, float3 direction, out RaycastHit hit,
                                       float maxDistance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
        {
            float* pts = stackalloc float[6] { point1.x, point1.y, point1.z, point2.x, point2.y, point2.z };
            float* d = stackalloc float[3] { direction.x, direction.y, direction.z };
            return Single(5, pts, d, null, radius, maxDistance, layerMask, queryTriggers, out hit);
        }

        public static bool CheckBox(float3 center, float3 halfExtents, quaternion? orientation = null,
                                    int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => OverlapBox(center, halfExtents, orientation, layerMask, queryTriggers).Length > 0;

        public static bool CheckCapsule(float3 start, float3 end, float radius, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
            => OverlapCapsule(start, end, radius, layerMask, queryTriggers).Length > 0;

        public static Collider[] OverlapCapsule(float3 point0, float3 point1, float radius, int layerMask = DefaultRaycastLayers,
                                                bool queryTriggers = false)
        {
            float* pts = stackalloc float[6] { point0.x, point0.y, point0.z, point1.x, point1.y, point1.z };
            float* hit = stackalloc float[7];
            uint* ids = stackalloc uint[MaxQueryResults];
            int n = Native.Api.PhysQuery(6, pts, null, null, radius, 0f, layerMask, queryTriggers ? 1 : 0, hit, ids, MaxQueryResults);
            return ToColliders(ids, n);
        }

        // Fills `results` without allocating; returns the number of colliders written.
        public static int OverlapSphereNonAlloc(float3 position, float radius, Collider[] results, int layerMask = DefaultRaycastLayers,
                                                bool queryTriggers = false)
        {
            Collider[] all = OverlapSphere(position, radius, layerMask, queryTriggers);
            int n = Math.Min(all.Length, results.Length);
            Array.Copy(all, results, n);
            return n;
        }

        // ---- "all hits" queries: every object along the sweep, nearest first ----------------------------------------
        const int MaxQueryResults = 256;

        public static RaycastHit[] RaycastAll(float3 origin, float3 direction, float maxDistance = float.PositiveInfinity,
                                              int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
        {
            float* o = stackalloc float[3] { origin.x, origin.y, origin.z };
            float* d = stackalloc float[3] { direction.x, direction.y, direction.z };
            return Multi(0x100, o, d, null, 0f, maxDistance, layerMask, queryTriggers);
        }

        public static RaycastHit[] RaycastAll(Ray ray, float maxDistance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers,
                                              bool queryTriggers = false)
            => RaycastAll(ray.origin, ray.direction, maxDistance, layerMask, queryTriggers);

        public static int RaycastNonAlloc(Ray ray, RaycastHit[] results, float maxDistance = float.PositiveInfinity,
                                          int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
        {
            RaycastHit[] all = RaycastAll(ray, maxDistance, layerMask, queryTriggers);
            int n = Math.Min(all.Length, results.Length);
            Array.Copy(all, results, n);
            return n;
        }

        public static RaycastHit[] SphereCastAll(float3 origin, float radius, float3 direction, float maxDistance = float.PositiveInfinity,
                                                 int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
        {
            float* o = stackalloc float[3] { origin.x, origin.y, origin.z };
            float* d = stackalloc float[3] { direction.x, direction.y, direction.z };
            return Multi(0x101, o, d, null, radius, maxDistance, layerMask, queryTriggers);
        }

        public static RaycastHit[] BoxCastAll(float3 center, float3 halfExtents, float3 direction, quaternion? orientation = null,
                                              float maxDistance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
        {
            quaternion q = orientation ?? quaternion.identity;
            float* c = stackalloc float[3] { center.x, center.y, center.z };
            float* p = stackalloc float[6] { direction.x, direction.y, direction.z, halfExtents.x, halfExtents.y, halfExtents.z };
            float* r = stackalloc float[4] { q.value.x, q.value.y, q.value.z, q.value.w };
            return Multi(0x104, c, p, r, 0f, maxDistance, layerMask, queryTriggers);
        }

        public static RaycastHit[] CapsuleCastAll(float3 point1, float3 point2, float radius, float3 direction,
                                                  float maxDistance = float.PositiveInfinity, int layerMask = DefaultRaycastLayers, bool queryTriggers = false)
        {
            float* pts = stackalloc float[6] { point1.x, point1.y, point1.z, point2.x, point2.y, point2.z };
            float* d = stackalloc float[3] { direction.x, direction.y, direction.z };
            return Multi(0x105, pts, d, null, radius, maxDistance, layerMask, queryTriggers);
        }

        // ---- batches ---------------------------------------------------------------------------------------------
        // Runs every command and writes the closest hit of commands[i] to results[i] (default when nothing was hit).
        public static void RaycastBatch(ReadOnlySpan<RaycastCommand> commands, Span<RaycastHit> results)
        {
            int n = Math.Min(commands.Length, results.Length);
            for (int i = 0; i < n; i++)
            {
                ref readonly RaycastCommand c = ref commands[i];
                results[i] = Query(0, c.from, c.direction, 0f, c.distance, c.layerMask, c.queryTriggers, out RaycastHit h) ? h : default;
            }
        }

        static bool Single(int kind, float* p0, float* p1, float* rot, float radius, float maxDistance, int layerMask, bool triggers, out RaycastHit hit)
        {
            float* r = stackalloc float[7];
            uint go = 0;
            float max = float.IsInfinity(maxDistance) ? 0f : maxDistance;
            if (Native.Api.PhysQuery(kind, p0, p1, rot, radius, max, layerMask, triggers ? 1 : 0, r, &go, 1) == 0)
            {
                hit = default;
                return false;
            }
            hit = MakeHit(r, go);
            return true;
        }

        static RaycastHit[] Multi(int kind, float* p0, float* p1, float* rot, float radius, float maxDistance, int layerMask, bool triggers)
        {
            float* r = stackalloc float[7 * MaxQueryResults];
            uint* ids = stackalloc uint[MaxQueryResults];
            float max = float.IsInfinity(maxDistance) ? 0f : maxDistance;
            int n = Math.Min(Native.Api.PhysQuery(kind, p0, p1, rot, radius, max, layerMask, triggers ? 1 : 0, r, ids, MaxQueryResults), MaxQueryResults);
            var hits = new RaycastHit[Math.Max(n, 0)];
            for (int i = 0; i < hits.Length; i++) hits[i] = MakeHit(r + i * 7, ids[i]);
            return hits;
        }

        static RaycastHit MakeHit(float* r, uint go) => new RaycastHit
        {
            distance = r[0],
            point = new float3(r[1], r[2], r[3]),
            normal = new float3(r[4], r[5], r[6]),
            gameObject = GameObject.FromId(go)
        };

        static Collider[] ToColliders(uint* ids, int n)
        {
            var list = new System.Collections.Generic.List<Collider>();
            for (int i = 0; i < n && i < MaxQueryResults; i++)
            {
                Collider? col = GameObject.FromId(ids[i])?.GetComponent<Collider>();
                if (col != null) list.Add(col);
            }
            return list.ToArray();
        }
    }

    // One ray of a Physics.RaycastBatch call.
    public struct RaycastCommand
    {
        public float3 from;
        public float3 direction;
        public float distance;
        public int layerMask;
        public bool queryTriggers;

        public RaycastCommand(float3 from, float3 direction, float distance = float.PositiveInfinity, int layerMask = Physics.DefaultRaycastLayers)
        {
            this.from = from;
            this.direction = direction;
            this.distance = distance;
            this.layerMask = layerMask;
            queryTriggers = false;
        }
    }

    public struct Ray
    {
        public float3 origin;
        public float3 direction;
        public Ray(float3 origin, float3 direction) { this.origin = origin; this.direction = math.normalizesafe(direction); }
        public float3 GetPoint(float distance) => origin + direction * distance;
    }
}
