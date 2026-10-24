using System;

// Read-only access is declared with ZEngine.ReadOnlyAttribute (the same [ReadOnly] the Inspector uses), so scripts
// that import both ZEngine and ZEngine.Collections have one attribute and no ambiguity.
namespace ZEngine.Collections
{
    // The job only writes the container (reads throw).
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Parameter)]
    public sealed class WriteOnlyAttribute : Attribute { }

    // The container is disposed when the job completes.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class DeallocateOnJobCompletionAttribute : Attribute { }

    // A parallel job may write any element of this container, not just the indices of its own batch.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class NativeDisableParallelForRestrictionAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Field)]
    public sealed class NativeFixedLengthAttribute : Attribute
    {
        public int FixedLength;
        public NativeFixedLengthAttribute(int fixedLength) { FixedLength = fixedLength; }
    }

    // Marks code that may run in Burst jobs (documentation only).
    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct | AttributeTargets.Method | AttributeTargets.Property | AttributeTargets.Constructor)]
    public sealed class GenerateTestsForBurstCompatibilityAttribute : Attribute
    {
        public Type[]? GenericTypeArguments;
        public string? RequiredUnityDefine;
    }

    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct | AttributeTargets.Method | AttributeTargets.Property | AttributeTargets.Constructor)]
    public sealed class ExcludeFromBurstCompatTestingAttribute : Attribute
    {
        public string Reason;
        public ExcludeFromBurstCompatTestingAttribute(string reason) { Reason = reason; }
    }
}

namespace ZEngine.Collections.LowLevel.Unsafe
{
    // A struct the job system treats as a native container: its AtomicSafetyHandle fields (named m_Safety) are
    // checked and patched when a job that holds it is scheduled.
    [AttributeUsage(AttributeTargets.Struct)]
    public sealed class NativeContainerAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Struct)]
    public sealed class NativeContainerIsReadOnlyAttribute : Attribute { }

    // Parallel writers: safe to use from every batch of a parallel job.
    [AttributeUsage(AttributeTargets.Struct)]
    public sealed class NativeContainerIsAtomicWriteOnlyAttribute : Attribute { }

    // Parallel jobs restrict the container's writes to the batch's index range (fields m_MinIndex, m_MaxIndex,
    // m_Length).
    [AttributeUsage(AttributeTargets.Struct)]
    public sealed class NativeContainerSupportsMinMaxWriteRestrictionAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Struct)]
    public sealed class NativeContainerSupportsDeallocateOnJobCompletionAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Struct)]
    public sealed class NativeContainerSupportsDeferredConvertListToArray : Attribute { }

    [AttributeUsage(AttributeTargets.Struct)]
    public sealed class NativeContainerNeedsThreadIndexAttribute : Attribute { }

    // A raw pointer field allowed in a job.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class NativeDisableUnsafePtrRestrictionAttribute : Attribute { }

    // The container is not checked or patched by the job system at all.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class NativeDisableContainerSafetyRestrictionAttribute : Attribute { }

    // An int field of a job that receives the index of the worker thread executing it (0 = main thread).
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class NativeSetThreadIndexAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Field)]
    public sealed class NativeSetClassTypeToNullOnScheduleAttribute : Attribute { }
}
