"""Generates managed/ZEngine/Entities/Query.g.cs: SystemAPI.Query<T1..Tn>() and IJobEntity<T1..Tn> for n = 1..4.

Run from the repository root: python tools/entitiesgen/gen_query.py
"""

from pathlib import Path

MAX = 4
OUT = Path(__file__).resolve().parents[2] / "managed" / "ZEngine" / "Entities" / "Query.g.cs"


def arity(n: int) -> str:
    ts = [f"T{i + 1}" for i in range(n)]
    targs = ", ".join(ts)
    tuple_t = ts[0] if n == 1 else f"({targs})"
    cols = "".join(f"            ElementColumn m_C{i};\n" for i in range(n))
    resolve = "".join(f"                m_C{i} = QueryElement<{t}>.Resolve(m_Manager, c);\n" for i, t in enumerate(ts))
    gets = ", ".join(f"QueryElement<{t}>.Get(m_C{i}, m_Index)" for i, t in enumerate(ts))
    current = gets if n == 1 else f"({gets})"
    clear = "".join(f"                m_C{i} = default;\n" for i in range(n))
    describe = "".join(f"            QueryElement<{t}>.Describe(ref m_State);\n" for t in ts)
    check_job = "".join(f"            QueryElement<{t}>.CheckJob();\n" for t in ts)
    fill = "".join(
        f"                ElementColumn c{i} = QueryElement<{t}>.Resolve(m_Manager, ch->Chunk);\n"
        f"                ch->P{i} = c{i}.Ptr;\n"
        f"                ch->S{i} = c{i}.Size;\n"
        for i, t in enumerate(ts)
    )
    execute_args = ", ".join(f"{t} item{i + 1}" for i, t in enumerate(ts))
    at = ", ".join(f"QueryElement<{t}>.At(ch.P{i}, ch.S{i}, i)" for i, t in enumerate(ts))
    names = ", ".join(f"v{i + 1}" for i in range(n))
    deconstruct = f"var {names}" if n == 1 else f"var ({names})"
    tuple_e = f"({targs}, Entity)"
    current_e = f"({gets}, Chunk.Entities(m_Chunk)[m_Index])"
    jd = f"EntityJobData<TJob, {targs}>"
    runner_loop = f"""            var chunks = (EntityJobChunk*)data.Chunks.m_Buffer;
            if (data.Enabled.Active)
            {{
                RunMasked(ref data, begin, end);
                return;
            }}
            for (int c = begin; c < end; c++)
            {{
                EntityJobChunk ch = chunks[c];
                for (int i = 0; i < ch.Count; i++) data.Job.Execute({at});
            }}"""
    masked_loop = f"""        // Queries with enableable components: the rows that match are tested when the job runs.
        static unsafe void RunMasked(ref {jd} data, int begin, int end)
        {{
            var chunks = (EntityJobChunk*)data.Chunks.m_Buffer;
            ulong* mask = stackalloc ulong[32];
            for (int c = begin; c < end; c++)
            {{
                EntityJobChunk ch = chunks[c];
                int rows = data.Enabled.Compute(ch.Chunk, mask);
                for (int i = 0; i < ch.Count; i++)
                    if (rows == 1 || (rows == 2 && (mask[i >> 6] & (1UL << i)) != 0)) data.Job.Execute({at});
            }}
        }}
"""

    def with_methods(name: str) -> str:
        return f"""        public {name}<{targs}> WithAll<TC>() {{ var r = this; r.m_State.AddAll(TypeManager.GetTypeIndex<TC>(), true); return r; }}
        public {name}<{targs}> WithAll<TC1, TC2>() => WithAll<TC1>().WithAll<TC2>();
        public {name}<{targs}> WithAny<TC>() {{ var r = this; r.m_State.AddAny(TypeManager.GetTypeIndex<TC>()); return r; }}
        public {name}<{targs}> WithAny<TC1, TC2>() => WithAny<TC1>().WithAny<TC2>();
        public {name}<{targs}> WithNone<TC>() {{ var r = this; r.m_State.AddNone(TypeManager.GetTypeIndex<TC>()); return r; }}
        public {name}<{targs}> WithNone<TC1, TC2>() => WithNone<TC1>().WithNone<TC2>();
        public {name}<{targs}> WithAbsent<TC>() {{ var r = this; r.m_State.AddAbsent(TypeManager.GetTypeIndex<TC>()); return r; }}
        // Enableable components: the entities that have it, enabled or not / only disabled.
        public {name}<{targs}> WithPresent<TC>() {{ var r = this; r.m_State.AddPresent(TypeManager.GetTypeIndex<TC>(), true); return r; }}
        public {name}<{targs}> WithDisabled<TC>() {{ var r = this; r.m_State.AddDisabled(TypeManager.GetTypeIndex<TC>(), true); return r; }}
        public {name}<{targs}> WithOptions(EntityQueryOptions options) {{ var r = this; r.m_State.Options |= options; return r; }}
        // Only chunks where the component changed since the system last ran (it joins the query, read-only).
        public {name}<{targs}> WithChangeFilter<TC>()
        {{
            var r = this;
            int t = TypeManager.GetTypeIndex<TC>();
            r.m_State.AddAll(t, true);
            r.m_State.Filter.Add(t);
            return r;
        }}
        // Only the entities whose shared component has this value (it joins the query).
        public {name}<{targs}> WithSharedComponentFilter<TS>(TS value) where TS : struct, ISharedComponentData
        {{
            var r = this;
            int t = TypeManager.GetTypeIndex<TS>();
            r.m_State.AddAll(t, true);
            r.m_State.Filter.AddShared(t, m_Manager.m_Shared.Of<TS>().IndexOf(value, false));
            return r;
        }}
        public {name}<{targs}> WithSharedComponentFilterManaged<TS>(TS value) where TS : struct, ISharedComponentData => WithSharedComponentFilter(value);
"""

    return f"""    // ---- {n} element{"s" if n > 1 else ""} {"-" * (100 - len(str(n)) - 18)}

    // A job over the entities of SystemAPI.Query<{targs}>(): Execute runs once per entity, with the query's elements.
    public interface IJobEntity<{targs}>
    {{
        void Execute({execute_args});
    }}

    // foreach over the entities that have the elements' components (main thread). Structural changes are not allowed
    // while iterating: record them in an EntityCommandBuffer.
    public unsafe struct QueryEnumerable<{targs}>
    {{
        readonly EntityManager m_Manager;
        QueryBuilderState m_State;

        internal QueryEnumerable(EntityManager manager, uint lastSystemVersion)
        {{
            m_Manager = manager;
            m_State = default;
            m_State.Filter.Version = lastSystemVersion;
{describe}        }}

{with_methods("QueryEnumerable")}        public QueryEnumerableWithEntity<{targs}> WithEntityAccess() => new(m_Manager, m_State);

        public EntityQuery ToEntityQuery() => new(m_Manager, m_State.Resolve(m_Manager), SystemState.Current) {{ m_Filter = m_State.Filter }};

        public Enumerator GetEnumerator() => new(m_Manager, m_State);

        public struct Enumerator
        {{
            readonly EntityManager m_Manager;
            ChunkIterator m_Chunks;
            readonly int m_Structural;
            int m_Index, m_Count;
{cols}
            internal Enumerator(EntityManager manager, QueryBuilderState state)
            {{
                EntityQueryData data = state.Resolve(manager);
                manager.CompleteForMainThread(data);
                m_Manager = manager;
                m_Chunks = new ChunkIterator(data, state.Filter);
                m_Structural = manager.StructuralVersion;
                m_Index = m_Count = 0;
{clear}            }}

            // Rows of chunks where only some entities match (enableable components) are skipped one by one.
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            public bool MoveNext() => ++m_Index < m_Count && !m_Chunks.Masked || NextMatch();

            bool NextMatch()
            {{
                for (; m_Index < m_Count; m_Index++)
                    if (m_Chunks.Passes(m_Index)) return true;
                return NextChunk();
            }}

            bool NextChunk()
            {{
                if (m_Manager.StructuralVersion != m_Structural) throw EntityJobs.StructuralChangeWhileIterating();
                if (!m_Chunks.Next(out Chunk* c))
                {{
                    m_Count = 0;
                    return false;
                }}
{resolve}                m_Index = 0;
                m_Count = c->Count;
                while (!m_Chunks.Passes(m_Index)) m_Index++;
                return true;
            }}

            public {tuple_t} Current
            {{
                [MethodImpl(MethodImplOptions.AggressiveInlining)]
                get => {current};
            }}
        }}

        public JobHandle ScheduleParallel<TJob>(TJob job, JobHandle dependency = default) where TJob : struct, IJobEntity<{targs}>
            => Schedule(ref job, dependency, true);

        public JobHandle Schedule<TJob>(TJob job, JobHandle dependency = default) where TJob : struct, IJobEntity<{targs}>
            => Schedule(ref job, dependency, false);

        public void Run<TJob>(TJob job) where TJob : struct, IJobEntity<{targs}>
        {{
            QueryBuilderState access = m_State;
            JobComponentAccess<TJob>.Collect(ref job, ref access);
            EntityJobs.BeforeRun(m_Manager, access);
            foreach ({deconstruct} in this) job.Execute({names});
        }}

        JobHandle Schedule<TJob>(ref TJob job, JobHandle dependency, bool parallel) where TJob : struct, IJobEntity<{targs}>
        {{
{check_job}            QueryBuilderState access = m_State;
            JobComponentAccess<TJob>.Collect(ref job, ref access);
            EntityQueryData q = m_State.Resolve(m_Manager);
            var data = new {jd} {{ Job = job, Chunks = JobChunkExtensions.CollectChunks(q, m_State.Filter), Enabled = q.Enabled }};
            var chunks = (EntityJobChunk*)data.Chunks.m_Buffer;
            for (int k = 0; k < data.Chunks.Length; k++)
            {{
                EntityJobChunk* ch = chunks + k;
{fill}            }}
            int count = data.Chunks.Length;
            return EntityJobs.Track(m_Manager, access, dependency,
                after => JobScheduler.Schedule<{jd}, EntityJobRunner<TJob, {targs}>>(ref data, count, 1, parallel, after));
        }}
    }}

    // SystemAPI.Query(...).WithEntityAccess(): the entity comes last.
    public unsafe struct QueryEnumerableWithEntity<{targs}>
    {{
        readonly EntityManager m_Manager;
        QueryBuilderState m_State;

        internal QueryEnumerableWithEntity(EntityManager manager, QueryBuilderState state)
        {{
            m_Manager = manager;
            m_State = state;
        }}

{with_methods("QueryEnumerableWithEntity")}
        public Enumerator GetEnumerator() => new(m_Manager, m_State);

        public struct Enumerator
        {{
            readonly EntityManager m_Manager;
            ChunkIterator m_Chunks;
            readonly int m_Structural;
            int m_Index, m_Count;
            Chunk* m_Chunk;
{cols}
            internal Enumerator(EntityManager manager, QueryBuilderState state)
            {{
                EntityQueryData data = state.Resolve(manager);
                manager.CompleteForMainThread(data);
                m_Manager = manager;
                m_Chunks = new ChunkIterator(data, state.Filter);
                m_Structural = manager.StructuralVersion;
                m_Index = m_Count = 0;
                m_Chunk = null;
{clear}            }}

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            public bool MoveNext() => ++m_Index < m_Count && !m_Chunks.Masked || NextMatch();

            bool NextMatch()
            {{
                for (; m_Index < m_Count; m_Index++)
                    if (m_Chunks.Passes(m_Index)) return true;
                return NextChunk();
            }}

            bool NextChunk()
            {{
                if (m_Manager.StructuralVersion != m_Structural) throw EntityJobs.StructuralChangeWhileIterating();
                if (!m_Chunks.Next(out Chunk* c))
                {{
                    m_Count = 0;
                    return false;
                }}
                m_Chunk = c;
{resolve}                m_Index = 0;
                m_Count = c->Count;
                while (!m_Chunks.Passes(m_Index)) m_Index++;
                return true;
            }}

            public {tuple_e} Current
            {{
                [MethodImpl(MethodImplOptions.AggressiveInlining)]
                get => {current_e};
            }}
        }}
    }}

    internal struct {jd} where TJob : struct, IJobEntity<{targs}>
    {{
        public TJob Job;
        [ReadOnly, DeallocateOnJobCompletion] public NativeArray<EntityJobChunk> Chunks;
        public EnabledFilter Enabled;
    }}

    internal struct EntityJobRunner<TJob, {targs}> : IRangeRunner<{jd}> where TJob : struct, IJobEntity<{targs}>
    {{
        public static unsafe void Run(ref {jd} data, int begin, int end)
        {{
{runner_loop}
        }}

        [MethodImpl(MethodImplOptions.AggressiveOptimization)]
        public static unsafe void RunBurst(ref {jd} data, int begin, int end)
        {{
{runner_loop}
        }}

{masked_loop}    }}

"""


def system_api() -> str:
    lines = []
    for n in range(1, MAX + 1):
        targs = ", ".join(f"T{i + 1}" for i in range(n))
        lines.append(f"        public static QueryEnumerable<{targs}> Query<{targs}>() => new(CurrentManager, LastSystemVersion);")
    return "\n".join(lines)


def main() -> None:
    body = "".join(arity(n) for n in range(1, MAX + 1))
    text = f"""// <auto-generated> by tools/entitiesgen/gen_query.py: do not edit. </auto-generated>
using System;
using System.Runtime.CompilerServices;
using ZEngine.Collections;
using ZEngine.Jobs;

namespace ZEngine.Entities
{{
{body}    public static partial class SystemAPI
    {{
        // foreach (var (a, b) in SystemAPI.Query<RefRW<A>, RefRO<B>>()) ...: the entities of the current system's
        // world (outside systems: the default world) that have the elements' components.
{system_api()}
    }}
}}
"""
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
