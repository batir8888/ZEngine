//! C# scripts through the bridge (part of the port of tests/smoke_scripting.cpp, see `bridge_scripting`): Jobs,
//! native containers and Burst, Entities (systems, queries, baking, rendering, enableable components, the Unity 6.6
//! API) and code optimization.

mod bridge;
mod common;

use std::path::Path;

use bridge::{DT, find, host, near, rebuild};
use common::{has, log_count, names, tick, write};
use zengine_engine::Engine;

#[test]
fn scripts_through_the_bridge() {
    let Some((engine, _tmp, root)) = bridge::start() else { return };
    jobs_and_burst(&engine, &root);
    entities(&engine, &root);
    code_optimization(&engine, &root);
    entity_rendering(&engine, &root);
    enableable_components(&engine, &root);
    entities_unity66(&engine, &root);

    engine.shutdown();
}

const JOBS_PROBE_CS: &str = r#"using System;
using ZEngine;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Jobs;
using ZEngine.Jobs.LowLevel.Unsafe;

[BurstCompile]
public struct ScaleJob : IJobParallelFor
{
    [ReadOnly] public NativeArray<float3> Input;
    public NativeArray<float3> Output;
    public NativeArray<int> Threads;
    public float Scale;
    public void Execute(int i)
    {
        Output[i] = Input[i] * Scale;
        Threads[i] = JobsUtility.ThreadIndex;
    }
}

[BurstCompile]
public struct SumJob : IJob
{
    [ReadOnly] public NativeArray<float3> Values;
    public NativeReference<float> Result;
    public void Execute()
    {
        float s = 0f;
        for (int i = 0; i < Values.Length; i++) s += Values[i].y;
        Result.Value = s;
    }
}

// The unified math inside Burst code: math on vectors, swizzles, noise and a per-job Random instance.
[BurstCompile]
public struct NoiseJob : IJobFor
{
    public NativeArray<float> Out;
    public uint Seed;
    public void Execute(int i)
    {
        var rng = ZEngine.Random.CreateFromIndex(Seed + (uint)i);   // System.Random is imported too
        float3 v = math.normalizesafe(new float3(i + 1, rng.NextFloat(1f, 2f), 0f));
        Out[i] = noise.snoise(v.xy * 4f) + math.saturate(v).x;
    }
}

public class JobsProbe : MonoBehaviour
{
    NativeArray<int> leaked;   // never disposed: reported when Play mode ends

    void Start()
    {
        const int n = 100000;
        var input = new NativeArray<float3>(n, Allocator.TempJob);
        var output = new NativeArray<float3>(n, Allocator.TempJob);
        var threads = new NativeArray<int>(n, Allocator.TempJob);
        var sum = new NativeReference<float>(Allocator.TempJob);
        for (int i = 0; i < n; i++) input[i] = new float3(i, 1f, 0f);
        JobHandle scale = new ScaleJob { Input = input, Output = output, Threads = threads, Scale = 2f }.Schedule(n, 256);
        bool mainAccess = false, conflict = false;
        try { float3 v = output[0]; } catch (InvalidOperationException) { mainAccess = true; }
        try { new SumJob { Values = output, Result = sum }.Schedule(); } catch (InvalidOperationException) { conflict = true; }
        JobHandle total = new SumJob { Values = output, Result = sum }.Schedule(scale);
        total.Complete();
        bool right = math.all(output[777] == new float3(1554f, 2f, 0f)) && sum.Value == 2f * n;
        var seen = new NativeHashSet<int>(16, Allocator.Temp);
        for (int i = 0; i < n; i++) seen.Add(threads[i]);
        // On a busy CPU (all the test processes of a nextest run) one worker can take every batch: schedule again.
        for (int tries = 0; seen.Count < 2 && tries < 20; tries++)
        {
            new ScaleJob { Input = input, Output = output, Threads = threads, Scale = 2f }.Schedule(n, 256).Complete();
            for (int i = 0; i < n; i++) seen.Add(threads[i]);
        }
        new GameObject("Jobs1:" + right + ":" + (seen.Count > 1) + ":" + mainAccess + ":" + conflict + ":" + scale.IsCompleted);
        input.Dispose();
        output.Dispose();
        threads.Dispose();
        sum.Dispose();
        var noise = new NativeArray<float>(64, Allocator.TempJob);
        new NoiseJob { Out = noise, Seed = 7 }.ScheduleParallel(noise.Length, 8, default).Complete();
        var again = new NativeArray<float>(64, Allocator.TempJob);
        new NoiseJob { Out = again, Seed = 7 }.Run(again.Length);
        bool deterministic = noise.ArraysEqual(again) && noise[5] != noise[6];
        noise.Dispose();
        again.Dispose();
        bool rules = math.sign(0f) == 0f && math.lerp(0f, 10f, 2f) == 20f && math.smoothstep(0f, 2f, 1f) == 0.5f
                     && math.all(new float3(1f, 2f, 3f).zyx == new float3(3f, 2f, 1f))
                     && math.all(new float3(1f, 2f, 3f) < new float3(2f, 3f, 4f)) && math.all(math.sin(new int3(0, 0, 0)) == float3.zero)
                     && math.all(math.float3(1f, 2f, 3f) == new float3(1f, 2f, 3f));
        new GameObject("Jobs3:" + deterministic + ":" + rules);
        leaked = new NativeArray<int>(8, Allocator.Persistent);
        new GameObject("Jobs2:" + BurstCompiler.IsEnabled + ":" + (BurstCompiler.CompiledMethodCount > 0) + ":" + (JobsUtility.JobWorkerCount > 0)
                       + ":" + JobsUtility.JobDebuggerEnabled);
    }
}
"#;

/// Jobs, native containers and Burst through the engine: a parallel-for over worker threads with a dependent job,
/// the scheduling and main-thread safety checks, Burst precompilation at load, the play-end leak report and a
/// Burst compile error (BC) that fails the script build.
fn jobs_and_burst(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/JobsProbe.cs"), JOBS_PROBE_CS);
    rebuild(e);
    e.new_scene("Jobs");
    host(e, "Jobs", "JobsProbe");
    assert!(e.enter_play());
    tick(e, 2, DT);
    assert!(has(e, "Jobs1:True:True:True:True:True"), "{:?}", names(e));
    assert!(has(e, "Jobs2:True:True:True:True"), "{:?}", names(e));
    assert!(has(e, "Jobs3:True:True"), "{:?}", names(e));
    let leaks = log_count("were not disposed when Play mode ended");
    e.exit_play();
    assert_eq!(log_count("were not disposed when Play mode ended"), leaks + 1);

    write(
        &root.join("Assets/Scripts/BurstBroken.cs"),
        r#"using ZEngine.Burst;
using ZEngine.Jobs;

[BurstCompile]
public struct BurstBroken : IJob
{
    public void Execute() { var list = new System.Collections.Generic.List<int>(); }
}
"#,
    );
    assert!(!e.rebuild_scripts());
    let diags = e.script_diagnostics();
    assert!(diags.contains("BC1001") && diags.contains("BurstBroken.Execute"), "{diags}");
    std::fs::remove_file(root.join("Assets/Scripts/BurstBroken.cs")).unwrap();
    std::fs::remove_file(root.join("Assets/Scripts/JobsProbe.cs")).unwrap();
    rebuild(e);
}

const ECS_PROBE_CS: &str = r#"using System;
using System.Collections.Generic;
using ZEngine;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Jobs;
using ZEngine.Transforms;
using ZEngine.Burst;

public struct Velocity : IComponentData { public float3 Value; }
public struct Lifetime : IComponentData { public int Frames; }
public struct EcsTeam : ISharedComponentData { public int Id; }
public struct Rise : IComponentData { public float Speed; }
public struct Range : IComponentData { public float Value; }
public struct Hit : IBufferElementData { public int Value; }

[BurstCompile]
public struct DriftJob : IJobEntity<RefRW<LocalTransform>, RefRO<Velocity>>
{
    public float Dt;
    public void Execute(RefRW<LocalTransform> t, RefRO<Velocity> v) => t.ValueRW.Position += v.ValueRO.Value * Dt;
}

public struct DriftSystem : ISystem
{
    public void OnUpdate(ref SystemState state)
    {
        state.Dependency = SystemAPI.Query<RefRW<LocalTransform>, RefRO<Velocity>>()
            .ScheduleParallel(new DriftJob { Dt = SystemAPI.Time.DeltaTime }, state.Dependency);
    }
}

[BurstCompile]
public struct ExpireJob : IJobEntity<Entity, RefRW<Lifetime>>
{
    public EntityCommandBuffer.ParallelWriter Ecb;
    public void Execute(Entity e, RefRW<Lifetime> life)
    {
        if (--life.ValueRW.Frames <= 0) Ecb.DestroyEntity(e.Index, e);
    }
}

// Entities whose time is up are destroyed by the end-of-simulation command buffer, recorded from a parallel job.
[UpdateAfter(typeof(DriftSystem))]
public struct LifetimeSystem : ISystem
{
    public void OnUpdate(ref SystemState state)
    {
        var ecb = SystemAPI.GetSingleton<EndSimulationEntityCommandBufferSystem.Singleton>().CreateCommandBuffer(state.WorldUnmanaged);
        state.Dependency = SystemAPI.Query<Entity, RefRW<Lifetime>>().ScheduleParallel(new ExpireJob { Ecb = ecb.AsParallelWriter() }, state.Dependency);
    }
}

public struct FixedMarker : IComponentData { }

// Runs once per fixed step and leaves an entity there through the fixed step command buffer.
[UpdateInGroup(typeof(FixedStepSimulationSystemGroup))]
public struct FixedCountSystem : ISystem
{
    public static int Count;
    public void OnCreate(ref SystemState state) => Count = 0;
    public void OnUpdate(ref SystemState state)
    {
        Count++;
        var ecb = SystemAPI.GetSingleton<EndFixedStepSimulationEntityCommandBufferSystem.Singleton>().CreateCommandBuffer(state.WorldUnmanaged);
        ecb.AddComponent<FixedMarker>(ecb.CreateEntity());
    }
}

[UpdateInGroup(typeof(PresentationSystemGroup))]
public class PresentCountSystem : SystemBase
{
    public static int Count;
    protected override void OnCreate() => Count = 0;
    protected override void OnUpdate() => Count++;
}

// Moves GameObjects through their entities.
public class RiseSystem : SystemBase
{
    protected override void OnUpdate()
    {
        float dt = SystemAPI.Time.DeltaTime;
        foreach (var (t, r) in SystemAPI.Query<RefRW<LocalTransform>, RefRO<Rise>>())
            t.ValueRW.Position.y += r.ValueRO.Speed * dt;
    }
}

// A MonoBehaviour that is a component of its GameObject's entity.
public class Health : MonoBehaviour, IComponentData
{
    public int hp = 10;
}

public class DamageSystem : SystemBase
{
    protected override void OnUpdate()
    {
        foreach (Health h in SystemAPI.Query<Health>()) h.hp--;
    }
}

public class Turret : MonoBehaviour
{
    public float range = 7f;
}

public class TurretBaker : Baker<Turret>
{
    public override void Bake(Turret authoring)
    {
        Entity e = GetEntity(TransformUsageFlags.Dynamic);
        AddComponent(e, new Range { Value = authoring.range });
        AddBuffer<Hit>(e).Add(new Hit { Value = 3 });
    }
}

public struct CountJob : IJobChunk
{
    [ReadOnly] public ComponentTypeHandle<Velocity> Velocities;
    public NativeArray<float> Sums;
    public void Execute(in ArchetypeChunk chunk, int unfilteredChunkIndex)
    {
        NativeArray<Velocity> v = chunk.GetNativeArray(ref Velocities);
        float s = 0f;
        for (int i = 0; i < chunk.Count; i++) s += v[i].Value.x;
        Sums[unfilteredChunkIndex] = s;
    }
}

public class EcsProbe : MonoBehaviour
{
    int frame, fixedSteps;
    EntityManager em;
    Entity pushed, sleeper, doomed, doomed2, tree, small;
    GameObject mover, pushedGo, sleeperGo, doomed2Go;

    static string F(float v) => MathF.Round(v, 3).ToString(System.Globalization.CultureInfo.InvariantCulture);

    void Start()
    {
        em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var archetype = em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld), typeof(Velocity));
        var batch = new NativeArray<Entity>(1000, Allocator.Temp);
        em.CreateEntity(archetype, batch);
        foreach (Entity e in batch)
        {
            em.SetComponentData(e, LocalTransform.Identity);
            em.SetComponentData(e, new Velocity { Value = new float3(1f, 0f, 0f) });
        }
        for (int i = 0; i < 10; i++) em.AddComponentData(batch[i], new Lifetime { Frames = 3 });
        batch.Dispose();

        mover = new GameObject("Mover");
        mover.AddComponentData(new Rise { Speed = 60f });
        pushedGo = new GameObject("Pushed");
        pushed = pushedGo.entity;
        sleeperGo = new GameObject("Sleeper");
        sleeper = sleeperGo.entity;
        doomed = new GameObject("Doomed").entity;
        doomed2Go = new GameObject("Doomed2");
        doomed2 = doomed2Go.entity;
        new GameObject("Patient").AddComponent<Health>();
        new GameObject("Turret").AddComponent<Turret>();
        var big = new GameObject("Big");
        big.transform.localScale = new float3(2f, 2f, 2f);
        var smallGo = new GameObject("Small");
        smallGo.transform.SetParent(big.transform, false);
        small = smallGo.entity;

        var root = new GameObject("Tree");
        root.transform.position = new float3(1f, 2f, 3f);
        var leaf = new GameObject("Leaf");
        leaf.transform.SetParent(root.transform, false);
        leaf.transform.localPosition = new float3(0f, 1f, 0f);
        tree = root.ConvertToEntity();
        new GameObject("Ecs0:" + (tree != Entity.Null) + ":" + em.HasComponent<CompanionLink>(tree) + ":" + mover.hasEntity);
    }

    void FixedUpdate() => fixedSteps++;

    void Update()
    {
        frame++;
        if (frame == 2)
        {
            pushedGo.transform.position = new float3(5f, 0f, 0f);
            sleeperGo.SetActive(false);
            em.DestroyEntity(doomed);
            Destroy(doomed2Go);
        }
        else if (frame == 3)
        {
            bool pulled = em.GetComponentData<LocalTransform>(pushed).Position.x == 5f;
            bool disabled = em.HasComponent<Disabled>(sleeper);
            bool doomedGone = GameObject.Find("Doomed") == null && !em.Exists(doomed);
            int converted = 0;
            float3 leafPos = default;
            foreach (var (l2w, parent) in SystemAPI.Query<RefRO<LocalToWorld>, RefRO<Parent>>())
            {
                converted++;
                leafPos = l2w.ValueRO.Position;
                if (parent.ValueRO.Value != tree) converted = -100;
            }
            int linked = SystemAPI.QueryBuilder().WithAll<CompanionLink>().Build().CalculateEntityCount();
            int linkedAll = SystemAPI.QueryBuilder().WithAll<CompanionLink>().WithOptions(EntityQueryOptions.IncludeDisabledEntities).Build().CalculateEntityCount();
            bool sawSleeper = false;
            foreach (var (t, e) in SystemAPI.Query<RefRO<LocalTransform>>().WithAll<CompanionLink>().WithEntityAccess()) sawSleeper |= e == sleeper;
            new GameObject("Ecs3:" + pulled + ":" + disabled + ":" + doomedGone + ":" + (GameObject.Find("Tree") == null) + ":"
                           + converted + ":" + F(leafPos.x) + "," + F(leafPos.y) + "," + F(leafPos.z) + ":"
                           + F(em.GetComponentData<LocalTransform>(small).Scale) + ":" + (linkedAll - linked) + ":" + sawSleeper);
        }
        else if (frame == 4)
        {
            bool doomed2Gone = !em.Exists(doomed2);
            sleeperGo.SetActive(true);
            new GameObject("Ecs4:" + doomed2Gone);
        }
        else if (frame == 5)
        {
            // Shared components: equal values share chunks, queries filter by value, a command buffer sets values.
            var team = em.CreateArchetype(typeof(LocalTransform), typeof(EcsTeam));
            Entity a = em.CreateEntity(team), b = em.CreateEntity(team), c = em.CreateEntity(team);
            em.SetSharedComponent(a, new EcsTeam { Id = 1 });
            em.SetSharedComponent(b, new EcsTeam { Id = 1 });
            em.AddSharedComponent(c, new EcsTeam { Id = 2 });
            bool sameArchetype = em.GetArchetype(a) == em.GetArchetype(c) && em.GetArchetype(a) == team;
            EntityQuery q = em.CreateEntityQuery(typeof(EcsTeam));
            q.SetSharedComponentFilter(new EcsTeam { Id = 1 });
            int ones = q.CalculateEntityCount();
            int twos = 0, threes = 0;
            foreach (var t in SystemAPI.Query<RefRO<LocalTransform>>().WithSharedComponentFilter(new EcsTeam { Id = 2 })) twos++;
            foreach (var t in SystemAPI.Query<RefRO<LocalTransform>>().WithSharedComponentFilter(new EcsTeam { Id = 3 })) threes++;
            var ecb = new EntityCommandBuffer(Allocator.Temp);
            ecb.SetSharedComponent(a, new EcsTeam { Id = 3 });
            Entity d = ecb.CreateEntity();
            ecb.AddSharedComponent(d, new EcsTeam { Id = 3 });
            ecb.Playback(em);
            ecb.Dispose();
            q.SetSharedComponentFilter(new EcsTeam { Id = 3 });
            int threesAfter = q.CalculateEntityCount();
            Entity copy = em.Instantiate(c);
            int sum = 0;
            q.ResetFilter();
            var chunks = q.ToArchetypeChunkArray(Allocator.Temp);
            foreach (ArchetypeChunk ch in chunks) sum += ch.GetSharedComponent(em.GetSharedComponentTypeHandle<EcsTeam>()).Id * ch.Count;
            chunks.Dispose();
            var values = new List<EcsTeam>();
            em.GetAllUniqueSharedComponents(values);
            em.RemoveComponent<EcsTeam>(b);
            new GameObject("Ecs5:" + sameArchetype + ":" + ones + ":" + twos + ":" + threes + ":" + threesAfter + ":"
                           + em.GetSharedComponent<EcsTeam>(copy).Id + ":" + sum + ":" + values.Count + ":" + !em.HasComponent<EcsTeam>(b));
            foreach (Entity e in new[] { a, b, c, copy }) em.DestroyEntity(e);
            em.DestroyEntity(q);
        }
        else if (frame == 6)
        {
            EntityQuery moving = SystemAPI.QueryBuilder().WithAll<Velocity>().Build();
            int count = moving.CalculateEntityCount();
            float x = 0f;
            bool same = true;
            foreach (var t in SystemAPI.Query<RefRO<LocalTransform>>().WithAll<Velocity>())
            {
                if (x == 0f) x = t.ValueRO.Position.x;
                same &= t.ValueRO.Position.x == x;
            }
            var sums = new NativeArray<float>(moving.CalculateChunkCount(), Allocator.TempJob);
            new CountJob { Velocities = SystemAPI.GetComponentTypeHandle<Velocity>(true), Sums = sums }.ScheduleParallel(moving).Complete();
            float total = 0f;
            foreach (float s in sums) total += s;
            sums.Dispose();
            bool threw = false;
            try
            {
                foreach (var v in SystemAPI.Query<RefRO<Velocity>>()) em.CreateEntity();
            }
            catch (InvalidOperationException) { threw = true; }
            Entity moverEntity = mover.entity;
            Health h = GameObject.Find("Patient").GetComponent<Health>();
            Entity turret = GameObject.Find("Turret").entity;
            new GameObject("Ecs6:" + count + ":" + MathF.Round(x / Time.deltaTime) + ":" + same + ":" + total + ":" + threw + ":"
                           + F(mover.transform.position.y) + ":" + F(em.GetComponentData<LocalTransform>(moverEntity).Position.y) + ":" + h.hp + ":"
                           + em.GetComponentData<Range>(turret).Value + ":" + em.GetBuffer<Hit>(turret)[0].Value + ":"
                           + em.HasComponent<Disabled>(sleeper) + ":" + (em.GetComponentObject<GameObject>(moverEntity) == mover));
            int markers = SystemAPI.QueryBuilder().WithAll<FixedMarker>().Build().CalculateEntityCount();
            new GameObject("Ecs7:" + (fixedSteps > 0) + ":" + (FixedCountSystem.Count == fixedSteps) + ":" + (markers == fixedSteps) + ":"
                           + PresentCountSystem.Count + (FixedCountSystem.Count == fixedSteps ? "" : " fixed " + FixedCountSystem.Count + "/" + fixedSteps + " markers " + markers));
        }
    }
}
"#;

/// The ECS through the engine: systems of the default world with IJobEntity / IJobChunk jobs and a command buffer,
/// GameObjects as entities (component data on GameObjects, MonoBehaviours as components, bakers, transforms synced
/// both ways, Disabled for inactive objects, destroying either side) and GameObject.ConvertToEntity.
fn entities(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/EcsProbe.cs"), ECS_PROBE_CS);
    rebuild(e);
    e.new_scene("Entities");
    host(e, "Ecs", "EcsProbe");
    // Twice: the default world and the links of the first Play session must not leak into the second.
    for _ in 0..2 {
        assert!(e.enter_play());
        tick(e, 6, DT);
        for n in [
            "Ecs0:True:False:True",
            "Ecs3:True:True:True:True:1:1,3,3:2:1:False",
            "Ecs4:True",
            "Ecs5:True:2:1:0:2:2:11:4:True",
            "Ecs6:990:5:True:990:True:5:5:5:7:3:False:True",
            "Ecs7:True:True:True:5",
        ] {
            assert!(has(e, n), "{n} missing: {:?}", names(e));
        }
        let mover = find(e, "Mover");
        assert!(near(e.scene().borrow().position(mover).y, 6.0, 1e-3));
        e.exit_play();
    }
    std::fs::remove_file(root.join("Assets/Scripts/EcsProbe.cs")).unwrap();

    // The first sample of the ECS section of docs/SCRIPTING.md compiles as written and moves its GameObject.
    let doc =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/SCRIPTING.md")).unwrap();
    let section = &doc[doc.find("## ECS (`ZEngine.Entities`)").unwrap()..];
    let start = section.find("```csharp\n").unwrap() + "```csharp\n".len();
    let sample = &section[start..start + section[start..].find("```").unwrap()];
    write(&root.join("Assets/Scripts/DocEcsSample.cs"), sample);
    rebuild(e);
    e.new_scene("DocEcs");
    let spawner = host(e, "Spawner", "Spawner");
    assert!(e.enter_play());
    tick(e, 3, DT);
    assert!(e.scene().borrow().position(spawner).y > 0.02);
    e.exit_play();
    std::fs::remove_file(root.join("Assets/Scripts/DocEcsSample.cs")).unwrap();

    // Burst checks entity jobs like other jobs.
    write(
        &root.join("Assets/Scripts/BurstEntityBroken.cs"),
        r#"using ZEngine.Burst;
using ZEngine.Entities;
using ZEngine.Transforms;

[BurstCompile]
public struct BurstEntityBroken : IJobEntity<RefRW<LocalTransform>>
{
    public void Execute(RefRW<LocalTransform> t) { var list = new System.Collections.Generic.List<int>(); }
}
"#,
    );
    assert!(!e.rebuild_scripts());
    let diags = e.script_diagnostics();
    assert!(diags.contains("BC1001") && diags.contains("BurstEntityBroken.Execute"), "{diags}");
    std::fs::remove_file(root.join("Assets/Scripts/BurstEntityBroken.cs")).unwrap();
    rebuild(e);
}

const RENDER_PROBE_CS: &str = r#"using ZEngine;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Rendering;
using ZEngine.Transforms;

public class RenderProbe : MonoBehaviour
{
    int frame;
    EntityManager em;
    Entity first;

    void Start()
    {
        em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var archetype = em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld));
        var all = em.CreateEntity(archetype, 30, Allocator.Temp);
        for (int i = 0; i < all.Length; i++)
        {
            em.SetComponentData(all[i], LocalTransform.FromPosition(new float3(i, 0f, 0f)));
            RenderMeshUtility.AddComponents(all[i], em, new RenderMesh("builtin:Cube", i < 20 ? "builtin:Red" : "builtin:Green") { layer = 3 });
        }
        first = all[0];
        all.Dispose();
        var ball = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        ball.transform.position = new float3(0f, 5f, 0f);
        ball.ConvertToEntity();
    }

    void Update()
    {
        if (++frame == 4) em.SetComponentData(first, LocalTransform.FromPosition(new float3(0f, 7f, 0f)));
    }
}
"#;

/// ECS rendering: entities with RenderMesh become the scene's instance batches (one per RenderMesh value), handed
/// over again only when they change (moved entities: only the matrices of their chunks), GameObject.ConvertToEntity
/// keeps MeshRenderers visible, and exit Play clears them.
fn entity_rendering(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/RenderProbe.cs"), RENDER_PROBE_CS);
    rebuild(e);
    e.new_scene("Render");
    host(e, "RenderHost", "RenderProbe");
    assert!(e.enter_play());
    tick(e, 2, DT);
    let batches = |e: &Engine| {
        let s = e.scene().borrow();
        let mut v: Vec<(String, String, usize, i32, f32)> = s
            .instances()
            .iter()
            .map(|b| {
                let top = b.matrices.iter().map(|m| m.translation().y).fold(f32::MIN, f32::max);
                (b.mesh.clone(), b.material.clone(), b.matrices.len(), b.layer, top)
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        (v, s.instances_version(), s.instances_moved())
    };
    let (v, version, still) = batches(e);
    assert_eq!(v.len(), 3, "{v:?}");
    assert_eq!((v[0].2, v[0].3, v[0].4), (10, 3, 0.0), "{v:?}");
    assert_eq!((v[1].1.as_str(), v[1].2), ("builtin:Red", 20), "{v:?}");
    assert_eq!((v[2].0.as_str(), v[2].2, v[2].4), ("builtin:Sphere", 1, 5.0), "{v:?}");
    assert!(e.scene().borrow().find_by_name("Sphere").is_none(), "converted and destroyed");
    tick(e, 1, DT);
    let (_, same, moved) = batches(e);
    assert_eq!((same, moved), (version, still), "nothing changed: the batches stay");
    tick(e, 2, DT);
    // A moved entity: the same batches, its chunk moved.
    let (v, same, moved) = batches(e);
    assert!(same == version && moved != still && v[1].4 == 7.0, "{v:?}");
    e.exit_play();
    assert!(e.scene().borrow().instances().is_empty());
    std::fs::remove_file(root.join("Assets/Scripts/RenderProbe.cs")).unwrap();
    rebuild(e);
}

const ENABLE_PROBE_CS: &str = r#"using System;
using ZEngine;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Jobs;

public struct Stunned : IComponentData, IEnableableComponent { public float Time; }
public struct Alive : IComponentData, IEnableableComponent { }
public struct Speed : IComponentData { public float Value; }
public struct Moved : IComponentData { }

[BurstCompile]
public struct HaltJob : IJobEntity<RefRW<Speed>, RefRO<Stunned>>
{
    public void Execute(RefRW<Speed> s, RefRO<Stunned> st) => s.ValueRW.Value = 0f;
}

// Enables Stunned through a lookup from a parallel job; CountJob, scheduled after it, sees the result.
public struct StunJob : IJobEntity<Entity, RefRO<Speed>>
{
    public ComponentLookup<Stunned> Stunned;

    public void Execute(Entity e, RefRO<Speed> s)
    {
        if (Stunned.HasComponent(e)) Stunned.SetComponentEnabled(e, true);
    }
}

public struct CountJob : IJobEntity<RefRO<Stunned>>
{
    public NativeArray<int> Count;
    public void Execute(RefRO<Stunned> s) => Count[0]++;
}

public struct WakeJob : IJobChunk
{
    public ComponentTypeHandle<Stunned> Stunned;
    public NativeArray<int> Seen;

    public void Execute(in ArchetypeChunk chunk, int unfilteredChunkIndex)
    {
        var rows = new ChunkEntityEnumerator(chunk);
        while (rows.NextEntityIndex(out int i))
        {
            Seen[0]++;
            chunk.SetComponentEnabled(ref Stunned, i, false);
        }
    }
}

public class EnableProbe : MonoBehaviour
{
    int frame;

    void Update()
    {
        if (++frame != 2) return;
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var all = em.CreateEntity(em.CreateArchetype(typeof(Speed), typeof(Stunned), typeof(Alive)), 200, Allocator.Temp);
        for (int i = 0; i < all.Length; i++)
        {
            em.SetComponentData(all[i], new Speed { Value = 1f });
            if (i % 3 == 0) em.SetComponentEnabled<Stunned>(all[i], false);
        }
        Entity plain = em.CreateEntity(typeof(Speed));
        em.SetComponentData(plain, new Speed { Value = 1f });

        EntityQuery stunned = SystemAPI.QueryBuilder().WithAll<Stunned>().Build();
        int s1 = stunned.CalculateEntityCount();
        int none = SystemAPI.QueryBuilder().WithAll<Speed>().WithNone<Stunned>().Build().CalculateEntityCount();
        int disabled = SystemAPI.QueryBuilder().WithAll<Speed>().WithDisabled<Stunned>().Build().CalculateEntityCount();
        int present = SystemAPI.QueryBuilder().WithPresent<Stunned>().Build().CalculateEntityCount();
        int absent = SystemAPI.QueryBuilder().WithAll<Speed>().WithAbsent<Stunned>().Build().CalculateEntityCount();
        int any = SystemAPI.QueryBuilder().WithAny<Stunned, Moved>().Build().CalculateEntityCount();
        int iterated = 0;
        foreach (var (sp, st) in SystemAPI.Query<RefRO<Speed>, RefRO<Stunned>>()) iterated++;
        var ids = stunned.ToEntityArray(Allocator.Temp);
        bool idsOk = ids.Length == 133;
        foreach (Entity e in ids) idsOk &= em.IsComponentEnabled<Stunned>(e);
        ids.Dispose();

        SystemAPI.Query<RefRW<Speed>, RefRO<Stunned>>().ScheduleParallel(new HaltJob()).Complete();
        float sum = 0f;
        foreach (var sp in SystemAPI.Query<RefRO<Speed>>()) sum += sp.ValueRO.Value;

        int toggled = 0;
        foreach (var (sp, en) in SystemAPI.Query<RefRO<Speed>, EnabledRefRW<Stunned>>())
        {
            toggled++;
            en.ValueRW = !en.ValueRO;
        }
        int s2 = stunned.CalculateEntityCount();
        var seen = new NativeArray<int>(1, Allocator.TempJob);
        new WakeJob { Stunned = SystemAPI.GetComponentTypeHandle<Stunned>(), Seen = seen }.Schedule(stunned).Complete();
        int woke = seen[0];
        seen.Dispose();
        int s3 = stunned.CalculateEntityCount();

        var ecb = new EntityCommandBuffer(Allocator.Temp);
        ecb.SetComponentEnabled<Stunned>(all[5], true);
        ecb.Playback(em);
        ecb.Dispose();
        int s4 = stunned.CalculateEntityCount();
        Entity single = stunned.GetSingletonEntity();
        var lookup = SystemAPI.GetComponentLookup<Stunned>();
        bool viaLookup = lookup.IsComponentEnabled(all[5]);
        lookup.SetComponentEnabled(all[5], false);
        int s5 = stunned.CalculateEntityCount();

        // Structural changes keep the bits: moving to another archetype, the last row filling a removed one, copies.
        em.SetComponentEnabled<Alive>(all[10], false);
        em.AddComponent<Moved>(all[10]);
        em.DestroyEntity(all[0]);
        Entity copy = em.Instantiate(all[10]);
        bool kept = !em.IsComponentEnabled<Alive>(all[10]) && !em.IsComponentEnabled<Alive>(copy)
                    && em.IsComponentEnabled<Alive>(all[199]) && em.IsComponentEnabled<Alive>(all[198]) && em.IsComponentEnabled<Alive>(all[11]);
        int alive = SystemAPI.QueryBuilder().WithAll<Alive>().Build().CalculateEntityCount();

        em.SetComponentData(all[1], new Stunned { Time = 4f });
        em.SetComponentData(all[2], new Stunned { Time = 5f });
        em.SetComponentEnabled<Stunned>(all[1], true);
        em.SetComponentEnabled<Stunned>(all[2], true);
        var times = stunned.ToComponentDataArray<Stunned>(Allocator.Temp);
        float timeSum = 0f;
        foreach (Stunned t in times) timeSum += t.Time;
        bool matches = stunned.Matches(all[1]) && !stunned.Matches(all[3]);
        bool threw = false;
        try { em.SetComponentEnabled<Speed>(plain, false); }
        catch (ArgumentException) { threw = true; }

        // Jobs test the bits when they run, main-thread queries wait for the jobs that write them (the chunk of
        // all[10] and its copy is all disabled when both jobs are scheduled).
        var counter = new NativeArray<int>(1, Allocator.TempJob);
        SystemAPI.Query<Entity, RefRO<Speed>>().ScheduleParallel(new StunJob { Stunned = SystemAPI.GetComponentLookup<Stunned>() });
        JobHandle counted = SystemAPI.Query<RefRO<Stunned>>().Schedule(new CountJob { Count = counter });
        int afterJobs = stunned.CalculateEntityCount();
        counted.Complete();
        int jobSaw = counter[0];
        counter.Dispose();
        new GameObject("Enable:" + s1 + ":" + none + ":" + disabled + ":" + present + ":" + absent + ":" + any + ":" + iterated + ":" + idsOk + ":"
                       + sum + ":" + toggled + ":" + s2 + ":" + woke + ":" + s3 + ":" + s4 + ":" + (single == all[5]) + ":" + viaLookup + ":" + s5 + ":"
                       + kept + ":" + alive + ":" + times.Length + ":" + timeSum + ":" + matches + ":" + threw + ":" + afterJobs + ":" + jobSaw);
        times.Dispose();
        all.Dispose();
    }
}
"#;

/// Enableable components: toggled per entity without structural changes, honored by entity counts and arrays,
/// foreach, IJobEntity, IJobChunk (ChunkEntityEnumerator), WithNone / WithDisabled / WithPresent / WithAbsent /
/// WithAny, EnabledRefRW, command buffers and lookups, and kept through archetype moves, removals and copies.
fn enableable_components(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/EnableProbe.cs"), ENABLE_PROBE_CS);
    rebuild(e);
    e.new_scene("Enable");
    host(e, "EnableHost", "EnableProbe");
    assert!(e.enter_play());
    tick(e, 3, DT);
    let n = "Enable:133:68:67:200:1:133:133:True:68:200:67:67:0:1:True:True:0:True:198:2:9:True:True:200:200";
    assert!(has(e, n), "{n} missing: {:?}", names(e));
    e.exit_play();
    std::fs::remove_file(root.join("Assets/Scripts/EnableProbe.cs")).unwrap();
    rebuild(e);
}

const ENTITIES66_PROBE_CS: &str = r#"using System;
using ZEngine;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Entities;
using ZEngine.Jobs;
using ZEngine.Transforms;

public struct Pace : IComponentData { public float Value; }
public struct Target : IComponentData { public Entity Value; }
public struct Spawned : IComponentData { public Entity From; }
public struct Refs : IComponentData { public ObjectRef<Material> Mat; public ObjectRef<GameObject> Go; }
public class ProbeAsset : ScriptableObject { }

public struct Watched : IComponentData, IDebugOnAdded, IDebugOnRemoved
{
    public int V;
    public static int Added, Removed, Last;
    public static void OnAdded(Entity entity, in Watched component) { Added++; Last = component.V; }
    public static void OnRemoved(Entity entity, in Watched component) { Removed++; Last = -component.V; }
}

public struct WatchedTag : IComponentData, IDebugOnRemoved
{
    public static int Removed;
    public static void OnRemoved(Entity entity, in WatchedTag component) => Removed++;
}

public struct BadWatch : IComponentData, IDebugOnAdded
{
    public int V;
    public static void OnAdded(Entity entity, ref BadWatch component) { }
}

// One entity per Pace entity, from worker threads: the reserved entities are real at once.
public struct SpawnJob : IJobEntity<Entity, RefRO<Pace>>
{
    public EntityCommandBuffer.ParallelWriter Ecb;
    public void Execute(Entity e, RefRO<Pace> p)
    {
        Entity n = Ecb.CreateEntity(e.Index);
        Ecb.AddComponent(e.Index, n, new Spawned { From = e });
    }
}

public class Unity66Probe : MonoBehaviour
{
    int frame;
    GameObject lamp;
    Entity refsHolder;
    EntityId lampId, audioId;

    static Material MakeMaterial() => new Material { name = "Probe" };

    void Update()
    {
        frame++;
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        if (frame == 2)
        {
            // ---- command buffers: reserved entities -----------------------------------------------------------
            var ecb = new EntityCommandBuffer(Allocator.Temp);
            Entity a = ecb.CreateEntity();
            ecb.AddComponent(a, new Pace { Value = 2f });
            Entity holder = em.CreateEntity(typeof(Target));
            em.SetComponentData(holder, new Target { Value = a });
            bool before = a.Index >= 0 && a.Version > 0 && !em.Exists(a);
            Entity prefab = em.CreateEntity(typeof(Pace));
            em.SetComponentData(prefab, new Pace { Value = 3f });
            Entity copy = ecb.Instantiate(prefab);
            ecb.Playback(em);
            ecb.Dispose();
            Entity stored = em.GetComponentData<Target>(holder).Value;
            bool after = em.Exists(a) && stored == a && em.GetComponentData<Pace>(a).Value == 2f && em.Exists(copy)
                         && em.GetComponentData<Pace>(copy).Value == 3f;

            var dropped = new EntityCommandBuffer(Allocator.Temp);
            Entity r = dropped.CreateEntity();
            dropped.Dispose();
            Entity reuse = em.CreateEntity();
            bool released = !em.Exists(r) && reuse.Index == r.Index && reuse.Version == r.Version + 1;

            var par = new EntityCommandBuffer(Allocator.TempJob);
            SystemAPI.Query<Entity, RefRO<Pace>>().ScheduleParallel(new SpawnJob { Ecb = par.AsParallelWriter() }).Complete();
            par.Playback(em);
            par.Dispose();
            int spawned = 0, spawnedOk = 0;
            foreach (var (s, e) in SystemAPI.Query<RefRO<Spawned>>().WithEntityAccess())
            {
                spawned++;
                if (em.Exists(s.ValueRO.From) && em.HasComponent<Pace>(s.ValueRO.From) && e.Index >= 0) spawnedOk++;
            }

            var other = new World("Other");
            var cross = new EntityCommandBuffer(Allocator.Temp);
            Entity p = cross.CreateEntity();
            cross.AddComponent(p, new Pace { Value = 7f });
            cross.Playback(other.EntityManager);
            cross.Dispose();
            var otherPace = other.EntityManager.CreateEntityQuery(typeof(Pace)).ToComponentDataArray<Pace>(Allocator.Temp);
            bool crossOk = otherPace.Length == 1 && otherPace[0].Value == 7f && !em.Exists(p);
            otherPace.Dispose();
            other.Dispose();
            Entity reuse2 = em.CreateEntity();
            crossOk &= reuse2.Index == p.Index && reuse2.Version == p.Version + 1;
            new GameObject("Ecb66:" + before + ":" + after + ":" + released + ":" + spawned + ":" + spawnedOk + ":" + crossOk);

            // ---- companions ----------------------------------------------------------------------------------
            lamp = new GameObject("Lamp");
            Light light = lamp.AddComponent<Light>();
            lamp.AddComponent<BoxCollider>();
            Entity le = lamp.entity;
            bool hasLight = em.HasComponent<CompanionComponent<Light>>(le) && em.HasComponent<CompanionComponent<BoxCollider>>(le)
                            && !em.HasComponent<CompanionComponent<Transform>>(le);
            bool same = em.GetComponentData<CompanionComponent<Light>>(le).Value == light && em.GetCompanion<Light>(le) == light;
            bool viaGo = em.GetCompanion<Transform>(le) == lamp.transform && !em.TryGetCompanion<AudioSource>(le, out _);
            int lights = SystemAPI.QueryBuilder().WithAll<CompanionComponent<Light>>().Build().CalculateEntityCount();
            AudioSource audio = lamp.AddComponent<AudioSource>();
            bool added = em.HasComponent<CompanionComponent<AudioSource>>(le) && em.GetCompanion<AudioSource>(le) == audio;
            Entity lampCopy = em.Instantiate(le);
            bool copyPlain = !em.HasComponent<CompanionComponent<Light>>(lampCopy) && em.HasComponent<LocalTransform>(lampCopy);
            Destroy(light);
            bool removed = !em.HasComponent<CompanionComponent<Light>>(le) && em.HasComponent<CompanionComponent<BoxCollider>>(le);
            new GameObject("Comp66:" + hasLight + ":" + same + ":" + viaGo + ":" + lights + ":" + added + ":" + copyPlain + ":" + removed);

            // ---- ObjectRef and EntityId ------------------------------------------------------------------------
            refsHolder = em.CreateEntity(typeof(Refs));
            em.SetComponentData(refsHolder, new Refs { Mat = MakeMaterial(), Go = lamp });
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
            Refs refs = em.GetComponentData<Refs>(refsHolder);
            bool refsOk = refs.Mat.Value?.name == "Probe" && refs.Go.Value == lamp && refs.Go.IsValid() && (GameObject)refs.Go == lamp;
            lampId = lamp.GetEntityId();
            audioId = audio.GetEntityId();
            var asset = ScriptableObject.CreateInstance<ProbeAsset>();
            bool ids = lampId.IsValid() && !EntityId.None.IsValid() && lampId != audioId
                       && Resources.EntityIdToObject(lampId) == lamp && Resources.EntityIdToObject<AudioSource>(audioId) == audio
                       && Resources.EntityIdToObject(asset.GetEntityId()) == asset
                       && EntityId.FromULong(lampId.ToULong()) == lampId && Resources.EntityIdIsValid(lampId)
                       && new Material() != new Material();
            new GameObject("Ids66:" + refsOk + ":" + ids);

            // ---- debug callbacks -----------------------------------------------------------------------------
            Entity w1 = em.CreateEntity(typeof(Watched));
            int afterCreate = Watched.Added;
            Entity w2 = em.CreateEntity();
            em.AddComponentData(w2, new Watched { V = 5 });
            int last1 = Watched.Last;
            em.AddComponentData(w2, new Watched { V = 6 });
            int afterReAdd = Watched.Added;
            Entity w3 = em.Instantiate(w2);
            int last2 = Watched.Last;
            var wecb = new EntityCommandBuffer(Allocator.Temp);
            Entity w4 = wecb.CreateEntity();
            wecb.AddComponent(w4, new Watched { V = 9 });
            wecb.Playback(em);
            wecb.Dispose();
            int last3 = Watched.Last;
            var batch = em.CreateEntity(em.CreateArchetype(typeof(Watched)), 10, Allocator.Temp);
            int afterBatch = Watched.Added;
            em.SetComponentData(w1, new Watched { V = 4 });
            em.RemoveComponent<Watched>(w1);
            int last4 = Watched.Last;
            em.DestroyEntity(w2);
            int removedCount = Watched.Removed;
            Entity t = em.CreateEntity(typeof(WatchedTag));
            em.DestroyEntity(t);
            bool threw = false;
            try { em.AddComponent<BadWatch>(em.CreateEntity()); }
            catch (Exception) { threw = true; }
            new GameObject("Debug66:" + AtomicSafetyHandle.SafetyChecksEnabled + ":" + afterCreate + ":" + last1 + ":" + afterReAdd + ":" + last2 + ":"
                           + last3 + ":" + afterBatch + ":" + last4 + ":" + removedCount + ":" + WatchedTag.Removed + ":" + threw);
            batch.Dispose();
            em.DestroyEntity(w3);
            em.DestroyEntity(w4);
        }
        else if (frame == 3)
        {
            Destroy(lamp);
        }
        else if (frame == 4)
        {
            Refs refs = em.GetComponentData<Refs>(refsHolder);
            new GameObject("Gone66:" + (Resources.EntityIdToObject(lampId) == null) + ":" + (Resources.EntityIdToObject(audioId) == null) + ":"
                           + !refs.Go.IsValid() + ":" + (refs.Mat.Value != null));
        }
    }
}
"#;

/// Entities 6.6 features: command buffers hand out real entities at once (usable in component data, given back by an
/// unplayed buffer, remapped into another world, from parallel jobs), companion components of GameObject entities
/// (CompanionComponent<T>, GetCompanion, kept up to date as components come and go), ObjectRef<T> in component data,
/// EntityId / Resources.EntityIdToObject, and the IDebugOnAdded / IDebugOnRemoved callbacks.
fn entities_unity66(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/Unity66Probe.cs"), ENTITIES66_PROBE_CS);
    rebuild(e);
    e.new_scene("Unity66");
    host(e, "Unity66Host", "Unity66Probe");
    assert!(e.enter_play());
    tick(e, 5, DT);
    for n in [
        "Ecb66:True:True:True:3:3:True",
        "Comp66:True:True:True:1:True:True:True",
        "Ids66:True:True",
        "Debug66:True:1:5:2:6:9:14:-4:2:1:True",
        "Gone66:True:True:True:True",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
    std::fs::remove_file(root.join("Assets/Scripts/Unity66Probe.cs")).unwrap();
    rebuild(e);
}

/// Code optimization of the editor's scripts: Debug assemblies by default, Release after the switch (a changed
/// script hash, so the editor recompiles), Debug again.
fn code_optimization(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/OptProbe.cs"),
        r#"using System.Diagnostics;
using System.Reflection;
using ZEngine;

public class OptProbe : MonoBehaviour
{
    void Start()
    {
        var d = typeof(OptProbe).Assembly.GetCustomAttribute<DebuggableAttribute>();
        new GameObject("Opt:" + (d != null && d.IsJITOptimizerDisabled));
    }
}
"#,
    );
    rebuild(e);
    for release in [false, true, false] {
        if release != e.scripts().release_code() {
            e.scripts().set_release_code(release);
            assert!(e.script_sources_changed());
            rebuild(e);
        }
        e.new_scene("Opt");
        host(e, "Opt", "OptProbe");
        assert!(e.enter_play());
        tick(e, 1, DT);
        let n = format!("Opt:{}", if release { "False" } else { "True" });
        assert!(has(e, &n), "{n} missing: {:?}", names(e));
        e.exit_play();
    }
    std::fs::remove_file(root.join("Assets/Scripts/OptProbe.cs")).unwrap();
    rebuild(e);
}
