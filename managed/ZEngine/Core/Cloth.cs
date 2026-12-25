using System;
using System.Globalization;
using ZEngine.Interop;

namespace ZEngine
{
    public enum ClothType
    {
        // Chains of bones that hang from fixed roots: hair, tails, skirts, accessories.
        BoneCloth,
        // Bones held to their animated pose by springs: jiggling soft parts.
        BoneSpring,
        // The vertices of a skinned mesh.
        MeshCloth,
    }

    public enum ClothConnection
    {
        // Each chain on its own.
        Lines,
        // Neighbouring chains tied in list order.
        Sequence,
        // Tied in list order into a ring (skirts).
        Loop,
    }

    public enum ClothCollisionMode { None, Point, Edge }

    // What a teleport does: restart from the animated pose, or carry the shape and its motion along.
    public enum ClothTeleportMode { Reset, Keep }

    public enum ClothVelocityMode
    {
        // Added to the moving particles: tips take all of it, particles by the roots less.
        Add,
        // Every moving particle takes exactly it.
        Change,
    }

    public enum ClothPreset { Hair, LongHair, Tail, Skirt, Cape, Accessory, SoftBody }

    // Cloth, hair and jiggle bones. Strengths run from 0 to 1 and distances are in world units. Settings apply at
    // once; changing what is simulated (type, bones, renderer, pinning) restarts from the animated pose.
    public sealed class Cloth : Behaviour
    {
        public ClothType clothType { get => (ClothType)Native.GetInt(id, "clothType"); set => Native.SetInt(id, "clothType", (int)value); }
        // 0: the animated pose, 1: the simulation.
        public float blendWeight { get => Native.GetFloat(id, "blendWeight", 1f); set => Native.SetFloat(id, "blendWeight", value); }
        // Simulation steps per second.
        public float frequency { get => Native.GetFloat(id, "frequency", 90f); set => Native.SetFloat(id, "frequency", value); }
        // No steps: the cloth keeps its shape over the animated pose and goes along with its object rigidly, however
        // far that moves. ResetCloth still works; AddVelocity waits for the next step.
        public bool paused { get => Native.GetBool(id, "paused"); set => Native.SetBool(id, "paused", value); }

        // ---- bones
        // The first bone of each chain; its children follow. For a skirt, in order around it.
        public Transform?[] rootBones { get => Transforms("rootBones"); set => SetTransforms("rootBones", value); }
        public ClothConnection connection { get => (ClothConnection)Native.GetInt(id, "connection"); set => Native.SetInt(id, "connection", (int)value); }
        // Length of the virtual particle past the last bone of a chain (0: that of the segment above).
        public float tipLength { get => Native.GetFloat(id, "tipLength"); set => Native.SetFloat(id, "tipLength", value); }
        public float3 tipAxis { get => Native.GetVec3(id, "tipAxis"); set => Native.SetVec3(id, "tipAxis", value); }

        // ---- mesh
        public SkinnedMeshRenderer? targetRenderer
        {
            get => ByObject(Native.GetInt(id, "renderer"))?.GetComponent<SkinnedMeshRenderer>();
            set => Native.SetInt(id, "renderer", value is null ? 0 : (int)value.goId);
        }
        // Further renderers of the same garment (collar, cuffs, buttons). Together with the main one they are one
        // welded surface, so they move as one. The main one is targetRenderer, without it the renderer on this object,
        // and without that the first of these.
        public SkinnedMeshRenderer?[] additionalRenderers
        {
            get => Array.ConvertAll(Refs("additionalRenderers"), o => ByObject((int)o)?.GetComponent<SkinnedMeshRenderer>());
            set => SetRefs("additionalRenderers", Array.ConvertAll(value ?? Array.Empty<SkinnedMeshRenderer?>(), r => r is null ? 0u : r.goId));
        }
        // Asset reference of a texture: red pins a vertex, green simulates it, other colours leave it to the bones.
        public string paintMap { get => Native.GetString(id, "paintMap"); set => Native.SetString(id, "paintMap", value); }
        public Transform?[] fixedBones { get => Transforms("fixedBones"); set => SetTransforms("fixedBones", value); }
        public float pinHeight { get => Native.GetFloat(id, "pinHeight", 0.1f); set => Native.SetFloat(id, "pinHeight", value); }
        public float reduction { get => Native.GetFloat(id, "reduction"); set => Native.SetFloat(id, "reduction", value); }
        public float bendStiffness { get => Native.GetFloat(id, "bendStiffness", 0.2f); set => Native.SetFloat(id, "bendStiffness", value); }
        // Keeps each closed mesh shell near its animated volume. Open surfaces are ignored.
        public float volumeStiffness { get => Native.GetFloat(id, "volumeStiffness"); set => Native.SetFloat(id, "volumeStiffness", value); }
        public float backstopRadius { get => Native.GetFloat(id, "backstopRadius"); set => Native.SetFloat(id, "backstopRadius", value); }
        public float backstopDistance { get => Native.GetFloat(id, "backstopDistance"); set => Native.SetFloat(id, "backstopDistance", value); }

        // ---- motion
        // Times Physics.gravity.
        public float gravity { get => Native.GetFloat(id, "gravity", 1f); set => Native.SetFloat(id, "gravity", value); }
        public float damping { get => Native.GetFloat(id, "damping", 0.1f); set => Native.SetFloat(id, "damping", value); }
        public float stiffness { get => Native.GetFloat(id, "stiffness", 1f); set => Native.SetFloat(id, "stiffness", value); }
        public float lateralStiffness { get => Native.GetFloat(id, "lateralStiffness", 0.5f); set => Native.SetFloat(id, "lateralStiffness", value); }
        // How strongly bones return to their animated angle.
        public float restoration { get => Native.GetFloat(id, "restoration", 0.1f); set => Native.SetFloat(id, "restoration", value); }
        public float restorationTip { get => Native.GetFloat(id, "restorationTip", 0.5f); set => Native.SetFloat(id, "restorationTip", value); }
        public float restorationDamping { get => Native.GetFloat(id, "restorationDamping", 0.8f); set => Native.SetFloat(id, "restorationDamping", value); }
        // Degrees; 180: no limit.
        public float angleLimit { get => Native.GetFloat(id, "angleLimit", 180f); set => Native.SetFloat(id, "angleLimit", value); }
        public float tetherStretch { get => Native.GetFloat(id, "tetherStretch", 0.05f); set => Native.SetFloat(id, "tetherStretch", value); }
        public float tetherCompression { get => Native.GetFloat(id, "tetherCompression", 0.5f); set => Native.SetFloat(id, "tetherCompression", value); }
        public float maxDistance { get => Native.GetFloat(id, "maxDistance"); set => Native.SetFloat(id, "maxDistance", value); }

        // ---- spring bones
        public float springStiffness { get => Native.GetFloat(id, "springStiffness", 0.05f); set => Native.SetFloat(id, "springStiffness", value); }
        public float springLimit { get => Native.GetFloat(id, "springLimit", 0.05f); set => Native.SetFloat(id, "springLimit", value); }
        public float springNormalRatio { get => Native.GetFloat(id, "springNormalRatio", 1f); set => Native.SetFloat(id, "springNormalRatio", value); }
        public float3 springAxis { get => Native.GetVec3(id, "springAxis"); set => Native.SetVec3(id, "springAxis", value); }

        // ---- collisions
        public ClothCollisionMode collisionMode { get => (ClothCollisionMode)Native.GetInt(id, "collisionMode"); set => Native.SetInt(id, "collisionMode", (int)value); }
        public float radius { get => Native.GetFloat(id, "radius", 0.02f); set => Native.SetFloat(id, "radius", value); }
        public float radiusTip { get => Native.GetFloat(id, "radiusTip", 1f); set => Native.SetFloat(id, "radiusTip", value); }
        public float friction { get => Native.GetFloat(id, "friction", 0.1f); set => Native.SetFloat(id, "friction", value); }
        // Objects with cloth colliders; one without any stands for all the colliders below it. The cloths on a listed
        // object are collided with too: this one gives way to them.
        public GameObject?[] colliders
        {
            get => Array.ConvertAll(Refs("colliders"), o => ByObject((int)o));
            set => SetRefs("colliders", Array.ConvertAll(value ?? Array.Empty<GameObject?>(), g => g is null ? 0u : g.transform.goId));
        }
        // Keeps the cloth from passing through itself.
        public bool selfCollision { get => Native.GetBool(id, "selfCollision"); set => Native.SetBool(id, "selfCollision", value); }
        // The distance kept between cloth surfaces: its own with selfCollision, and those of listed cloths.
        public float thickness { get => Native.GetFloat(id, "thickness", 0.01f); set => Native.SetFloat(id, "thickness", value); }
        public int contactIterations { get => Native.GetInt(id, "contactIterations", 3); set => Native.SetInt(id, "contactIterations", value); }
        public float contactRelaxation { get => Native.GetFloat(id, "contactRelaxation", 0.8f); set => Native.SetFloat(id, "contactRelaxation", value); }

        // ---- inertia and wind
        public float inertia { get => Native.GetFloat(id, "inertia", 1f); set => Native.SetFloat(id, "inertia", value); }
        public float depthInertia { get => Native.GetFloat(id, "depthInertia"); set => Native.SetFloat(id, "depthInertia", value); }
        public float movementSpeedLimit { get => Native.GetFloat(id, "movementSpeedLimit", 5f); set => Native.SetFloat(id, "movementSpeedLimit", value); }
        public float rotationSpeedLimit { get => Native.GetFloat(id, "rotationSpeedLimit", 720f); set => Native.SetFloat(id, "rotationSpeedLimit", value); }
        public float particleSpeedLimit { get => Native.GetFloat(id, "particleSpeedLimit", 6f); set => Native.SetFloat(id, "particleSpeedLimit", value); }
        public float teleportDistance { get => Native.GetFloat(id, "teleportDistance", 0.5f); set => Native.SetFloat(id, "teleportDistance", value); }
        public float teleportAngle { get => Native.GetFloat(id, "teleportAngle", 90f); set => Native.SetFloat(id, "teleportAngle", value); }
        public ClothTeleportMode teleportMode { get => (ClothTeleportMode)Native.GetInt(id, "teleportMode"); set => Native.SetInt(id, "teleportMode", (int)value); }
        public float wind { get => Native.GetFloat(id, "wind", 1f); set => Native.SetFloat(id, "wind", value); }

        // Particles of the running simulation (0 until it runs).
        public int particleCount => (int)Native.CallFloat(id, "ParticleCount");
        // World positions of the particles from `start` on into `into`, as the last cloth update showed them
        // (blendWeight applied); how many were written (0 until it runs). The cloth runs after LateUpdate, so Update
        // and LateUpdate read the frame before. The order holds until the simulation is built again.
        public int GetParticlePositions(Span<float3> into, int start = 0) => Particles(5, into, start);
        // Where the animated pose had the same particles in that update: how far they are from those positions is
        // what the cloth did to them (pinned particles: nothing).
        public int GetPosePositions(Span<float3> into, int start = 0) => Particles(6, into, start);

        unsafe int Particles(int what, Span<float3> into, int start)
        {
            fixed (float3* p = into) return Math.Max(0, Native.Api.MeshData(id, what, start, p, into.Length));
        }

        // Restarts from the animated pose.
        public void ResetCloth() => Native.Call(id, "Reset");
        // A push in world units per second, applied by the next simulation step.
        public void AddVelocity(float3 velocity, ClothVelocityMode mode = ClothVelocityMode.Add)
        {
            string text = string.Format(CultureInfo.InvariantCulture, "{0:R} {1:R} {2:R}", velocity.x, velocity.y, velocity.z);
            Native.Call(id, "AddVelocity", text, mode == ClothVelocityMode.Change ? 1f : 0f);
        }
        // Replaces the motion settings with a preset's; what is simulated stays.
        public bool ApplyPreset(ClothPreset preset) => Native.Call(id, "ApplyPreset", preset switch
        {
            ClothPreset.Hair => "Hair",
            ClothPreset.LongHair => "Long Hair",
            ClothPreset.Tail => "Tail",
            ClothPreset.Skirt => "Skirt",
            ClothPreset.Cape => "Cape",
            ClothPreset.Accessory => "Accessory",
            _ => "Soft Body",
        });

        static GameObject? ByObject(int goId) => goId == 0 ? null : GameObject.FromId((uint)goId);

        uint[] Refs(string list)
        {
            string text = Native.ServiceStringLarge("cloth.getRefs", id.ToString(CultureInfo.InvariantCulture), list);
            return text.Length == 0 ? Array.Empty<uint>() : Array.ConvertAll(text.Split(' '), t => uint.Parse(t, CultureInfo.InvariantCulture));
        }
        void SetRefs(string list, uint[] ids)
            => Native.Service("cloth.setRefs", id.ToString(CultureInfo.InvariantCulture), list + "|" + string.Join(' ', ids));
        Transform?[] Transforms(string list) => Array.ConvertAll(Refs(list), o => ByObject((int)o)?.transform);
        void SetTransforms(string list, Transform?[]? value)
            => SetRefs(list, Array.ConvertAll(value ?? Array.Empty<Transform?>(), t => t is null ? 0u : t.goId));
    }

    // A ball the cloth cannot enter.
    public sealed class ClothSphereCollider : Behaviour
    {
        public float3 center { get => Native.GetVec3(id, "center"); set => Native.SetVec3(id, "center", value); }
        public float radius { get => Native.GetFloat(id, "radius", 0.1f); set => Native.SetFloat(id, "radius", value); }
    }

    // A capsule along one local axis whose ends may differ in radius.
    public sealed class ClothCapsuleCollider : Behaviour
    {
        public float3 center { get => Native.GetVec3(id, "center"); set => Native.SetVec3(id, "center", value); }
        // 0 X, 1 Y, 2 Z.
        public int direction { get => Native.GetInt(id, "direction", 1); set => Native.SetInt(id, "direction", value); }
        public float radius { get => Native.GetFloat(id, "radius", 0.1f); set => Native.SetFloat(id, "radius", value); }
        // The radius at the positive end (0: the same as radius).
        public float endRadius { get => Native.GetFloat(id, "endRadius"); set => Native.SetFloat(id, "endRadius", value); }
        // From tip to tip, caps included.
        public float height { get => Native.GetFloat(id, "height", 0.4f); set => Native.SetFloat(id, "height", value); }
    }

    // An endless plane through the object facing its up axis: cloth stays on that side.
    public sealed class ClothPlaneCollider : Behaviour
    {
        public float3 center { get => Native.GetVec3(id, "center"); set => Native.SetVec3(id, "center", value); }
    }
}
