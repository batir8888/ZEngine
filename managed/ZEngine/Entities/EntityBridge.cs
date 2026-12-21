using System;
using ZEngine.Rendering;
using ZEngine.Transforms;

namespace ZEngine.Entities
{
    // Ergonomic bidirectional bridge between `Entity` and `GameObject`:
    //   - `entity.GetGameObject()`, `entity.TryGetGameObject(out go)`, `entity.HasGameObject()`
    //   - `entity.GetComponent<T>()` (read any MonoBehaviour / Rigidbody / Animator / MeshRenderer from an Entity)
    //   - `entity.AttachGameObject(go)` (link an existing Entity to an existing GameObject)
    //   - `entity.HydrateToGameObject(name)` (reverse of ConvertToEntity: spawns a linked GameObject with Transform & MeshRenderer)
    public static class EntityBridgeExtensions
    {
        static World ResolveWorld(World? world) =>
            world ?? World.DefaultGameObjectInjectionWorld
            ?? throw new InvalidOperationException("No active ECS World (pass a World explicitly or enter Play mode).");

        public static bool HasGameObject(this Entity entity, World? world = null)
        {
            World? w = world ?? World.DefaultGameObjectInjectionWorld;
            if (w is not { IsCreated: true } || !w.EntityManager.Exists(entity)) return false;
            return w.EntityManager.HasComponent<CompanionLink>(entity);
        }

        public static bool TryGetGameObject(this Entity entity, out GameObject? gameObject, World? world = null)
        {
            gameObject = null;
            World? w = world ?? World.DefaultGameObjectInjectionWorld;
            if (w is not { IsCreated: true } || !w.EntityManager.Exists(entity)) return false;
            EntityManager em = w.EntityManager;
            if (em.HasComponent<GameObject>(entity))
            {
                gameObject = em.GetComponentObject<GameObject>(entity);
                return gameObject != null;
            }
            if (em.HasComponent<CompanionLink>(entity))
            {
                uint id = em.GetComponentData<CompanionLink>(entity).GameObjectId;
                gameObject = GameObject.FromId(id);
                return gameObject != null;
            }
            return false;
        }

        public static GameObject? GetGameObject(this Entity entity, World? world = null) =>
            entity.TryGetGameObject(out GameObject? go, world) ? go : null;

        // Fetches any Unity-style Component or MonoBehaviour from the GameObject linked to `entity`.
        public static T? GetComponent<T>(this Entity entity, World? world = null) where T : Component =>
            entity.GetGameObject(world)?.GetComponent<T>();

        // Links an existing `entity` to an existing `gameObject` so transforms and lifecycle stay in sync.
        public static void AttachGameObject(this Entity entity, GameObject gameObject, World? world = null)
        {
            if (gameObject == null) throw new ArgumentNullException(nameof(gameObject));
            World w = ResolveWorld(world);
            EntityManager em = w.EntityManager;
            if (!em.Exists(entity)) throw new ArgumentException($"Entity {entity} does not exist", nameof(entity));
            Transform tf = gameObject.transform;
            var lt = LocalTransform.FromPositionRotationScale(tf.position, tf.rotation, tf.localScale.x);
            if (!em.HasComponent<LocalTransform>(entity)) em.AddComponentData(entity, lt);
            else em.SetComponentData(entity, lt);
            if (!em.HasComponent<LocalToWorld>(entity)) em.AddComponentData(entity, new LocalToWorld { Value = lt.ToMatrix() });
            var link = new CompanionLink { GameObjectId = gameObject.id, Synced = lt };
            if (!em.HasComponent<CompanionLink>(entity)) em.AddComponentData(entity, link);
            else em.SetComponentData(entity, link);
            if (!em.HasComponent<GameObject>(entity)) em.AddComponentObject(entity, gameObject);
        }

        // Reverse of `GameObject.ConvertToEntity`: creates a linked `GameObject` carrying the entity's
        // `LocalTransform` and (if present) `RenderMesh` -> `MeshRenderer`.
        public static GameObject HydrateToGameObject(this Entity entity, string? name = null, World? world = null)
        {
            World w = ResolveWorld(world);
            EntityManager em = w.EntityManager;
            if (!em.Exists(entity)) throw new ArgumentException($"Entity {entity} does not exist", nameof(entity));
            if (entity.TryGetGameObject(out GameObject? existing, w) && existing != null) return existing;

            string goName = !string.IsNullOrEmpty(name) ? name! : em.GetName(entity);
            if (string.IsNullOrEmpty(goName)) goName = $"Entity_{entity.Index}";
            var go = new GameObject(goName);
            if (em.HasComponent<LocalTransform>(entity))
            {
                LocalTransform lt = em.GetComponentData<LocalTransform>(entity);
                go.transform.position = lt.Position;
                go.transform.rotation = lt.Rotation;
                go.transform.localScale = new float3(lt.Scale, lt.Scale, lt.Scale);
            }
            if (em.HasComponent<RenderMesh>(entity))
            {
                RenderMesh rm = em.GetSharedComponentManaged<RenderMesh>(entity);
                var mr = go.AddComponent<MeshRenderer>();
                mr.mesh = rm.mesh;
                mr.material = rm.material;
                mr.castShadows = rm.castShadows;
                mr.receiveShadows = rm.receiveShadows;
                go.layer = rm.layer;
            }
            entity.AttachGameObject(go, w);
            return go;
        }
    }
}
