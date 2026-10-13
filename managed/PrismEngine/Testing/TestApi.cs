using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Linq;
using System.Text.RegularExpressions;

// Test framework for project scripts (FR-PLY-06). Tests live in script assemblies; assemblies that are editor-only
// (asmdef "includePlatforms": ["Editor"]) hold Edit Mode tests, all other assemblies hold Play Mode tests.
// Put test assemblies behind "defineConstraints": ["PRISM_INCLUDE_TESTS"] to keep them out of player builds.
namespace PrismEngine.Testing
{
    // ------------------------------------------------------------------ attributes
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class TestAttribute : Attribute
    {
        public string? Description { get; set; }
        public object? ExpectedResult { get; set; }
    }

    // Parameterized test: one case per attribute.
    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public sealed class TestCaseAttribute : Attribute
    {
        public readonly object?[] Arguments;
        public object? ExpectedResult { get; set; }
        public string? TestName { get; set; }
        public TestCaseAttribute(params object?[] arguments) { Arguments = arguments ?? new object?[] { null }; }
    }

    // Cases from a static field, property or method of the fixture returning IEnumerable (object[] per case, or a single value).
    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public sealed class TestCaseSourceAttribute : Attribute
    {
        public readonly string SourceName;
        public TestCaseSourceAttribute(string sourceName) { SourceName = sourceName; }
    }

    // Test that runs across frames: `IEnumerator` method; `yield return null` waits one frame.
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class PrismTestAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Method)] public sealed class SetUpAttribute : Attribute { }
    [AttributeUsage(AttributeTargets.Method)] public sealed class TearDownAttribute : Attribute { }
    [AttributeUsage(AttributeTargets.Method)] public sealed class OneTimeSetUpAttribute : Attribute { }
    [AttributeUsage(AttributeTargets.Method)] public sealed class OneTimeTearDownAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Method | AttributeTargets.Class)]
    public sealed class IgnoreAttribute : Attribute
    {
        public readonly string Reason;
        public IgnoreAttribute(string reason) { Reason = reason; }
    }

    [AttributeUsage(AttributeTargets.Method | AttributeTargets.Class, AllowMultiple = true)]
    public sealed class CategoryAttribute : Attribute
    {
        public readonly string Name;
        public CategoryAttribute(string name) { Name = name; }
    }

    // Milliseconds of real time a test may take (default 30 000).
    [AttributeUsage(AttributeTargets.Method | AttributeTargets.Class)]
    public sealed class TimeoutAttribute : Attribute
    {
        public readonly int Milliseconds;
        public TimeoutAttribute(int milliseconds) { Milliseconds = milliseconds; }
    }

    // Marks a performance test (category "Performance"); use Measure inside it.
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class PerformanceAttribute : Attribute { }

    // ------------------------------------------------------------------ outcomes
    public class AssertionException : Exception { public AssertionException(string message) : base(message) { } }
    public sealed class IgnoreException : Exception { public IgnoreException(string message) : base(message) { } }
    public sealed class InconclusiveException : Exception { public InconclusiveException(string message) : base(message) { } }
    internal sealed class SuccessException : Exception { public SuccessException(string message) : base(message) { } }

    // ------------------------------------------------------------------ Assert
    public static class Assert
    {
        static string Msg(string? user, string what) => string.IsNullOrEmpty(user) ? what : user + "\n" + what;
        static string Show(object? v) => v switch { null => "null", string s => "\"" + s + "\"", float f => f.ToString("R"), _ => v.ToString() ?? "" };

        public static void Fail(string message = "") => throw new AssertionException(message);
        public static void Pass(string message = "") => throw new SuccessException(message);
        public static void Ignore(string message = "") => throw new IgnoreException(message);
        public static void Inconclusive(string message = "") => throw new InconclusiveException(message);

        public static void IsTrue(bool condition, string? message = null) { if (!condition) Fail(Msg(message, "  Expected: True\n  But was:  False")); }
        public static void True(bool condition, string? message = null) => IsTrue(condition, message);
        public static void IsFalse(bool condition, string? message = null) { if (condition) Fail(Msg(message, "  Expected: False\n  But was:  True")); }
        public static void False(bool condition, string? message = null) => IsFalse(condition, message);
        public static void IsNull(object? value, string? message = null) { if (!IsNullLike(value)) Fail(Msg(message, $"  Expected: null\n  But was:  {Show(value)}")); }
        public static void IsNotNull(object? value, string? message = null) { if (IsNullLike(value)) Fail(Msg(message, "  Expected: not null\n  But was:  null")); }

        // Engine objects that were destroyed compare equal to null, as in scripts.
        static bool IsNullLike(object? value) => value == null || value is Object o && o == null;

        public static void AreEqual(object? expected, object? actual, string? message = null)
        {
            if (Equal(expected, actual)) return;
            Fail(Msg(message, $"  Expected: {Show(expected)}\n  But was:  {Show(actual)}"));
        }

        public static void AreNotEqual(object? expected, object? actual, string? message = null)
        {
            if (!Equal(expected, actual)) return;
            Fail(Msg(message, $"  Expected: not {Show(expected)}\n  But was:  {Show(actual)}"));
        }

        public static void AreEqual(double expected, double actual, double delta, string? message = null)
        {
            if (Math.Abs(expected - actual) <= delta || expected.Equals(actual)) return;
            Fail(Msg(message, $"  Expected: {expected:R} +/- {delta:R}\n  But was:  {actual:R}"));
        }

        public static void AreApproximatelyEqual(float expected, float actual, float tolerance = 1e-5f, string? message = null)
            => AreEqual(expected, actual, tolerance, message);

        public static void AreSame(object? expected, object? actual, string? message = null)
        {
            if (!ReferenceEquals(expected, actual)) Fail(Msg(message, $"  Expected same object as {Show(expected)}\n  But was:  {Show(actual)}"));
        }

        public static void Greater(IComparable a, IComparable b, string? message = null) { if (a.CompareTo(b) <= 0) Fail(Msg(message, $"  Expected: greater than {Show(b)}\n  But was:  {Show(a)}")); }
        public static void Less(IComparable a, IComparable b, string? message = null) { if (a.CompareTo(b) >= 0) Fail(Msg(message, $"  Expected: less than {Show(b)}\n  But was:  {Show(a)}")); }

        public static void Contains(object? expected, IEnumerable collection, string? message = null)
        {
            foreach (object? x in collection) if (Equal(expected, x)) return;
            Fail(Msg(message, $"  Expected: collection containing {Show(expected)}"));
        }

        public static void IsEmpty(IEnumerable collection, string? message = null)
        {
            foreach (object? _ in collection) { Fail(Msg(message, "  Expected: empty collection")); return; }
        }

        public static void IsNotEmpty(IEnumerable collection, string? message = null)
        {
            foreach (object? _ in collection) return;
            Fail(Msg(message, "  Expected: non-empty collection"));
        }

        public static T Throws<T>(Action code, string? message = null) where T : Exception
        {
            try { code(); }
            catch (T e) when (e.GetType() == typeof(T)) { return e; }
            catch (Exception e) { Fail(Msg(message, $"  Expected: {typeof(T).Name}\n  But was:  {e.GetType().Name}: {e.Message}")); }
            Fail(Msg(message, $"  Expected: {typeof(T).Name}\n  But was:  no exception"));
            return null!;
        }

        public static T Catch<T>(Action code, string? message = null) where T : Exception
        {
            try { code(); }
            catch (T e) { return e; }
            catch (Exception e) { Fail(Msg(message, $"  Expected: {typeof(T).Name} or derived\n  But was:  {e.GetType().Name}: {e.Message}")); }
            Fail(Msg(message, $"  Expected: {typeof(T).Name} or derived\n  But was:  no exception"));
            return null!;
        }

        public static void DoesNotThrow(Action code, string? message = null)
        {
            try { code(); }
            catch (Exception e) { Fail(Msg(message, $"  Expected: no exception\n  But was:  {e.GetType().Name}: {e.Message}")); }
        }

        static bool Equal(object? a, object? b)
        {
            if (a == null || b == null) return IsNullLike(a) && IsNullLike(b);
            if (IsNumeric(a) && IsNumeric(b)) return Convert.ToDecimal(a) == Convert.ToDecimal(b) || Convert.ToDouble(a).Equals(Convert.ToDouble(b));
            if (a is IEnumerable ea && b is IEnumerable eb && a is not string && b is not string)
            {
                IEnumerator x = ea.GetEnumerator(), y = eb.GetEnumerator();
                while (true)
                {
                    bool mx = x.MoveNext(), my = y.MoveNext();
                    if (mx != my) return false;
                    if (!mx) return true;
                    if (!Equal(x.Current, y.Current)) return false;
                }
            }
            return a.Equals(b);
        }

        static bool IsNumeric(object o) => o is byte or sbyte or short or ushort or int or uint or long or ulong or float or double or decimal;
    }

    // ------------------------------------------------------------------ LogAssert
    // Errors and exceptions logged while a test runs fail it, unless they were expected here.
    public enum LogType { Log = 0, Warning = 1, Error = 2, Exception = 3, Assert = 4 }

    public static class LogAssert
    {
        public static bool ignoreFailingMessages { get; set; }

        public static void Expect(LogType type, string message) => TestRunner.ExpectLog(type, m => m == message, message);
        public static void Expect(LogType type, Regex message) => TestRunner.ExpectLog(type, m => message.IsMatch(m), message.ToString());
        // Fails the test if some expected message has not been logged yet.
        public static void NoUnexpectedReceived() => TestRunner.CheckLogExpectations();
    }

    // ------------------------------------------------------------------ performance
    public sealed class SampleGroup
    {
        public string Name = "Time";
        public string Unit = "Millisecond";
        public readonly List<double> Samples = new();
        public double Min => Samples.Count > 0 ? Samples.Min() : 0;
        public double Max => Samples.Count > 0 ? Samples.Max() : 0;
        public double Average => Samples.Count > 0 ? Samples.Average() : 0;
        public double Median
        {
            get
            {
                if (Samples.Count == 0) return 0;
                var s = Samples.OrderBy(x => x).ToList();
                int n = s.Count;
                return n % 2 == 1 ? s[n / 2] : (s[n / 2 - 1] + s[n / 2]) * 0.5;
            }
        }
    }

    public static class Measure
    {
        // Times `action` (warm-up runs are not recorded); every measurement runs it `iterationsPerMeasurement` times.
        public static SampleGroup Method(Action action, int warmupCount = 3, int measurementCount = 10, int iterationsPerMeasurement = 1,
                                         string name = "Time")
        {
            for (int i = 0; i < warmupCount; i++) action();
            var group = new SampleGroup { Name = name };
            var sw = new Stopwatch();
            for (int m = 0; m < measurementCount; m++)
            {
                sw.Restart();
                for (int i = 0; i < iterationsPerMeasurement; i++) action();
                sw.Stop();
                group.Samples.Add(sw.Elapsed.TotalMilliseconds / Math.Max(1, iterationsPerMeasurement));
            }
            TestRunner.RecordSampleGroup(group);
            return group;
        }

        // Records an arbitrary value (e.g. memory, counts) for the report.
        public static void Custom(string name, double value, string unit = "Undefined")
        {
            var group = new SampleGroup { Name = name, Unit = unit };
            group.Samples.Add(value);
            TestRunner.RecordSampleGroup(group);
        }
    }
}
