using System;
using System.Collections;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Xml;

namespace ZEngine.Testing
{
    // Discovers and runs tests of the loaded script assemblies. The host drives a run frame by frame through
    // Command("step"): synchronous tests run back to back (within a time budget), coroutine and async tests advance
    // once per step, so Play Mode tests see real frames of the running game.
    internal static class TestRunner
    {
        enum Kind { Sync, Coroutine, Async }

        sealed class TestInfo
        {
            public string Id = "", Name = "", FullName = "", ClassName = "", MethodName = "", Assembly = "";
            public bool PlayMode;
            public Type Fixture = null!;
            public MethodInfo Method = null!;
            public object?[]? Args;
            public bool HasExpected;
            public object? Expected;
            public string? IgnoreReason;
            public List<string> Categories = new();
            public int TimeoutMs = 30000;
            public Kind Kind;
        }

        sealed class Result
        {
            public TestInfo Test = null!;
            public string Status = "Passed";   // Passed, Failed, Skipped, Inconclusive
            public string Message = "", Stack = "", Output = "";
            public double Seconds;
            public DateTime Start, End;
            public List<SampleGroup> Performance = new();
        }

        // Continuations of async tests run on the main thread, pumped once per step.
        sealed class FrameContext : SynchronizationContext
        {
            readonly ConcurrentQueue<(SendOrPostCallback, object?)> _queue = new();
            public override void Post(SendOrPostCallback d, object? state) => _queue.Enqueue((d, state));
            public override void Send(SendOrPostCallback d, object? state) => d(state);
            public void Pump()
            {
                int n = _queue.Count;
                while (n-- > 0 && _queue.TryDequeue(out var item)) item.Item1(item.Item2);
            }
        }

        // ------------------------------------------------------------------ run state
        static List<TestInfo> s_queue = new();
        static int s_next;
        static readonly List<Result> s_results = new();
        static readonly List<Result> s_unreported = new();
        static readonly Dictionary<Type, object?> s_fixtures = new();
        static readonly HashSet<Type> s_fixtureFailed = new();
        static readonly Dictionary<Type, string> s_fixtureError = new();
        static bool s_running, s_cancel;
        static string s_mode = "edit";
        static DateTime s_runStart, s_runEnd;
        static readonly FrameContext s_context = new();
        static string s_lastResponse = "";

        // Current test.
        static TestInfo? s_current;
        static Result? s_currentResult;
        static Stopwatch s_watch = new();
        static Stack<IEnumerator>? s_routine;
        static object? s_wait;
        static Task? s_task;
        static readonly StringBuilder s_output = new();
        static readonly List<(LogType type, Func<string, bool> match, string text)> s_expected = new();
        static readonly List<string> s_unexpected = new();
        static HashSet<uint>? s_objectsBefore;   // Play Mode: objects that existed when the test began

        static HashSet<uint> RootObjects()
        {
            var set = new HashSet<uint>();
            foreach (Transform t in Object.FindObjectsByType<Transform>())
                if (t.parent == null) set.Add(t.goId);
            return set;
        }

        internal static bool Active => s_current != null;

        // ------------------------------------------------------------------ discovery
        static List<TestInfo> Discover()
        {
            var tests = new List<TestInfo>();
            HashSet<string> editorOnly = ScriptHost.EditorOnlyAssemblies();
            foreach (Assembly asm in ScriptHost.Assemblies)
            {
                string asmName = asm.GetName().Name ?? "";
                Type[] types;
                try { types = asm.GetTypes(); }
                catch (ReflectionTypeLoadException e) { types = e.Types.Where(t => t != null).ToArray()!; }
                foreach (Type t in types.OrderBy(t => t.FullName, StringComparer.Ordinal))
                {
                    if (!t.IsClass || t.IsGenericTypeDefinition || (t.IsAbstract && !t.IsSealed)) continue;
                    string? classIgnore = t.GetCustomAttribute<IgnoreAttribute>()?.Reason;
                    var classCats = t.GetCustomAttributes<CategoryAttribute>().Select(c => c.Name).ToList();
                    int? classTimeout = t.GetCustomAttribute<TimeoutAttribute>()?.Milliseconds;
                    foreach (MethodInfo m in t.GetMethods(BindingFlags.Public | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly)
                                              .OrderBy(m => m.MetadataToken))
                    {
                        bool test = m.IsDefined(typeof(TestAttribute)), zengine = m.IsDefined(typeof(ZEngineTestAttribute));
                        var cases = m.GetCustomAttributes<TestCaseAttribute>().ToList();
                        var sources = m.GetCustomAttributes<TestCaseSourceAttribute>().ToList();
                        if (!test && !zengine && cases.Count == 0 && sources.Count == 0) continue;

                        TestInfo Make(object?[]? args, string? caseName)
                        {
                            var ti = new TestInfo
                            {
                                Assembly = asmName,
                                PlayMode = !editorOnly.Contains(asmName),
                                Fixture = t,
                                Method = m,
                                Args = args,
                                ClassName = t.FullName ?? t.Name,
                                MethodName = m.Name,
                                IgnoreReason = m.GetCustomAttribute<IgnoreAttribute>()?.Reason ?? classIgnore,
                                TimeoutMs = m.GetCustomAttribute<TimeoutAttribute>()?.Milliseconds ?? classTimeout ?? 30000,
                            };
                            ti.Categories.AddRange(classCats);
                            ti.Categories.AddRange(m.GetCustomAttributes<CategoryAttribute>().Select(c => c.Name));
                            if (m.IsDefined(typeof(PerformanceAttribute)) && !ti.Categories.Contains("Performance")) ti.Categories.Add("Performance");
                            ti.Kind = typeof(IEnumerator).IsAssignableFrom(m.ReturnType) ? Kind.Coroutine
                                    : typeof(Task).IsAssignableFrom(m.ReturnType) ? Kind.Async : Kind.Sync;
                            string argText = args == null ? "" : "(" + string.Join(",", args.Select(FormatArg)) + ")";
                            ti.Name = caseName ?? m.Name + argText;
                            ti.FullName = ti.ClassName + "." + ti.Name;
                            ti.Id = asmName + "::" + ti.FullName;
                            return ti;
                        }

                        if (test || zengine)
                        {
                            var ta = m.GetCustomAttribute<TestAttribute>();
                            TestInfo ti = Make(null, null);
                            if (ta != null && ta.ExpectedResult != null) { ti.HasExpected = true; ti.Expected = ta.ExpectedResult; }
                            tests.Add(ti);
                        }
                        foreach (TestCaseAttribute c in cases)
                        {
                            TestInfo ti = Make(c.Arguments, c.TestName);
                            if (c.ExpectedResult != null) { ti.HasExpected = true; ti.Expected = c.ExpectedResult; }
                            tests.Add(ti);
                        }
                        foreach (TestCaseSourceAttribute s in sources)
                            foreach (object?[] args in CaseSource(t, s.SourceName, m))
                                tests.Add(Make(args, null));
                    }
                }
            }
            return tests;
        }

        static IEnumerable<object?[]> CaseSource(Type t, string name, MethodInfo test)
        {
            const BindingFlags flags = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.FlattenHierarchy;
            object? src = null;
            try
            {
                src = t.GetField(name, flags)?.GetValue(null) ?? t.GetProperty(name, flags)?.GetValue(null)
                      ?? t.GetMethod(name, flags, Type.EmptyTypes)?.Invoke(null, null);
            }
            catch (Exception) { }
            if (src is not IEnumerable items) yield break;
            int arity = test.GetParameters().Length;
            foreach (object? item in items)
                yield return item is object?[] arr && (arity != 1 || arr.Length == 1) ? arr : new[] { item };
        }

        static string FormatArg(object? a) => a switch
        {
            null => "null",
            string s => "\"" + s + "\"",
            float f => f.ToString("R", CultureInfo.InvariantCulture) + "f",
            double d => d.ToString("R", CultureInfo.InvariantCulture),
            IFormattable fm => fm.ToString(null, CultureInfo.InvariantCulture),
            _ => a.ToString() ?? ""
        };

        // ------------------------------------------------------------------ commands
        // {"cmd":"list"} | {"cmd":"start","mode":"edit"|"play","ids":[...],"categories":[...],"filter":"text"}
        // {"cmd":"step","dt":0.016} | {"cmd":"cancel"} | {"cmd":"report","path":"..."} | {"cmd":"fetch"}
        internal static string Command(string json)
        {
            using JsonDocument doc = JsonDocument.Parse(json);
            JsonElement root = doc.RootElement;
            string cmd = root.TryGetProperty("cmd", out JsonElement c) ? c.GetString() ?? "" : "";
            if (cmd == "fetch") return s_lastResponse;
            string response = cmd switch
            {
                "list" => ListJson(),
                "start" => Start(root),
                "step" => Step(root.TryGetProperty("dt", out JsonElement dt) ? (float)dt.GetDouble() : 1f / 60f),
                "cancel" => Cancel(),
                "report" => Report(root.TryGetProperty("path", out JsonElement p) ? p.GetString() ?? "" : ""),
                _ => "{\"error\":\"unknown command\"}"
            };
            s_lastResponse = response;
            return response;
        }

        static string Json(Action<Utf8JsonWriter> write)
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms)) write(w);
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        static string ListJson() => Json(w =>
        {
            w.WriteStartObject();
            w.WriteStartArray("tests");
            foreach (TestInfo t in Discover())
            {
                w.WriteStartObject();
                w.WriteString("id", t.Id);
                w.WriteString("name", t.Name);
                w.WriteString("fullName", t.FullName);
                w.WriteString("className", t.ClassName);
                w.WriteString("assembly", t.Assembly);
                w.WriteString("mode", t.PlayMode ? "play" : "edit");
                w.WriteString("kind", t.Kind.ToString());
                if (t.IgnoreReason != null) w.WriteString("ignored", t.IgnoreReason);
                w.WriteStartArray("categories");
                foreach (string cat in t.Categories) w.WriteStringValue(cat);
                w.WriteEndArray();
                w.WriteEndObject();
            }
            w.WriteEndArray();
            w.WriteEndObject();
        });

        static string Start(JsonElement root)
        {
            if (s_current != null) FinishCurrent("Skipped", "Run restarted", "");
            s_mode = root.TryGetProperty("mode", out JsonElement m) ? m.GetString() ?? "edit" : "edit";
            bool play = s_mode == "play";
            var ids = new HashSet<string>(StringComparer.Ordinal);
            if (root.TryGetProperty("ids", out JsonElement idArr) && idArr.ValueKind == JsonValueKind.Array)
                foreach (JsonElement e in idArr.EnumerateArray()) ids.Add(e.GetString() ?? "");
            var cats = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            if (root.TryGetProperty("categories", out JsonElement catArr) && catArr.ValueKind == JsonValueKind.Array)
                foreach (JsonElement e in catArr.EnumerateArray()) cats.Add(e.GetString() ?? "");
            string filter = root.TryGetProperty("filter", out JsonElement f) ? f.GetString() ?? "" : "";

            s_queue = Discover().Where(t => t.PlayMode == play)
                                .Where(t => ids.Count == 0 || ids.Contains(t.Id) || ids.Contains(t.FullName))
                                .Where(t => cats.Count == 0 || t.Categories.Any(cats.Contains))
                                .Where(t => filter.Length == 0 || t.FullName.Contains(filter, StringComparison.OrdinalIgnoreCase))
                                .ToList();
            s_next = 0;
            s_results.Clear();
            s_unreported.Clear();
            s_fixtures.Clear();
            s_fixtureFailed.Clear();
            s_fixtureError.Clear();
            s_cancel = false;
            s_running = true;
            s_runStart = DateTime.Now;
            return Json(w => { w.WriteStartObject(); w.WriteNumber("count", s_queue.Count); w.WriteEndObject(); });
        }

        static string Cancel()
        {
            s_cancel = true;
            return "{\"ok\":true}";
        }

        static string Step(float dt)
        {
            if (s_running)
            {
                var budget = Stopwatch.StartNew();
                SynchronizationContext? previous = SynchronizationContext.Current;
                SynchronizationContext.SetSynchronizationContext(s_context);
                try
                {
                    while (s_running)
                    {
                        if (s_current == null)
                        {
                            if (s_cancel || s_next >= s_queue.Count) { EndRun(); break; }
                            Begin(s_queue[s_next++]);
                            if (s_current == null) continue;   // finished immediately (ignored or failed set-up)
                        }
                        Kind kind = s_current.Kind;
                        Advance(dt);
                        if (s_cancel && s_current != null) FinishCurrent("Skipped", "Run cancelled", "");
                        // Frame-based tests get one advance per step; synchronous ones run back to back.
                        if (kind != Kind.Sync || budget.ElapsedMilliseconds > 30) break;
                    }
                }
                finally { SynchronizationContext.SetSynchronizationContext(previous); }
            }

            var fresh = s_unreported.ToList();
            s_unreported.Clear();
            return Json(w =>
            {
                w.WriteStartObject();
                w.WriteBoolean("running", s_running);
                w.WriteString("current", s_current?.Id ?? "");
                w.WriteNumber("done", s_results.Count);
                w.WriteNumber("total", s_queue.Count);
                w.WriteStartArray("results");
                foreach (Result r in fresh) WriteResult(w, r);
                w.WriteEndArray();
                w.WriteEndObject();
            });
        }

        static void WriteResult(Utf8JsonWriter w, Result r)
        {
            w.WriteStartObject();
            w.WriteString("id", r.Test.Id);
            w.WriteString("status", r.Status);
            w.WriteNumber("duration", Math.Round(r.Seconds, 6));
            w.WriteString("message", r.Message);
            w.WriteString("stack", r.Stack);
            w.WriteString("output", r.Output);
            w.WriteStartArray("performance");
            foreach (SampleGroup g in r.Performance)
            {
                w.WriteStartObject();
                w.WriteString("name", g.Name);
                w.WriteString("unit", g.Unit);
                w.WriteNumber("median", g.Median);
                w.WriteNumber("min", g.Min);
                w.WriteNumber("max", g.Max);
                w.WriteNumber("average", g.Average);
                w.WriteNumber("samples", g.Samples.Count);
                w.WriteEndObject();
            }
            w.WriteEndArray();
            w.WriteEndObject();
        }

        static void EndRun()
        {
            // One-time tear-down for fixtures whose last test was cancelled away.
            foreach (Type t in s_fixtures.Keys.ToList()) OneTimeTearDown(t);
            s_running = false;
            s_runEnd = DateTime.Now;
        }

        // ------------------------------------------------------------------ executing one test
        static void Begin(TestInfo t)
        {
            s_current = t;
            s_currentResult = new Result { Test = t, Start = DateTime.Now };
            s_output.Clear();
            s_expected.Clear();
            s_unexpected.Clear();
            LogAssert.ignoreFailingMessages = false;
            s_routine = null;
            s_wait = null;
            s_task = null;
            s_watch.Restart();
            s_objectsBefore = s_mode == "play" ? RootObjects() : null;

            if (t.IgnoreReason != null) { FinishCurrent("Skipped", t.IgnoreReason, ""); return; }
            if (s_fixtureFailed.Contains(t.Fixture)) { FinishCurrent("Failed", "OneTimeSetUp: " + s_fixtureError[t.Fixture], ""); return; }
            bool fixtureStage = false;
            try
            {
                if (!s_fixtures.TryGetValue(t.Fixture, out object? fixture))
                {
                    fixtureStage = true;
                    fixture = t.Fixture.IsAbstract ? null : Activator.CreateInstance(t.Fixture, nonPublic: true);
                    s_fixtures[t.Fixture] = fixture;
                    foreach (MethodInfo m in Hooks<OneTimeSetUpAttribute>(t.Fixture)) m.Invoke(m.IsStatic ? null : fixture, null);
                    fixtureStage = false;
                }
                foreach (MethodInfo m in Hooks<SetUpAttribute>(t.Fixture)) m.Invoke(m.IsStatic ? null : fixture, null);

                object?[]? args = ConvertArgs(t.Method, t.Args);
                object? ret = t.Method.Invoke(t.Method.IsStatic ? null : fixture, args);
                switch (t.Kind)
                {
                    case Kind.Coroutine:
                        s_routine = new Stack<IEnumerator>();
                        if (ret is IEnumerator e) s_routine.Push(e);
                        break;
                    case Kind.Async:
                        s_task = ret as Task;
                        break;
                    default:
                        CheckExpected(t, ret);
                        Complete();
                        break;
                }
            }
            catch (Exception e)
            {
                if (fixtureStage)
                {
                    // Creating the fixture or OneTimeSetUp failed: every test of the fixture fails with this error.
                    s_fixtureFailed.Add(t.Fixture);
                    s_fixtureError[t.Fixture] = Unwrap(e).Message;
                }
                Fail(e);
            }
        }

        static IEnumerable<MethodInfo> Hooks<T>(Type fixture) where T : Attribute
        {
            var chain = new List<Type>();
            for (Type? t = fixture; t != null && t != typeof(object); t = t.BaseType) chain.Add(t);
            chain.Reverse();   // base class hooks first
            foreach (Type t in chain)
                foreach (MethodInfo m in t.GetMethods(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly))
                    if (m.IsDefined(typeof(T)) && m.GetParameters().Length == 0) yield return m;
        }

        static object?[]? ConvertArgs(MethodInfo m, object?[]? args)
        {
            ParameterInfo[] ps = m.GetParameters();
            if (args == null) return ps.Length == 0 ? null : throw new ArgumentException($"{m.Name} needs {ps.Length} argument(s); use [TestCase]");
            if (args.Length != ps.Length) throw new ArgumentException($"{m.Name} takes {ps.Length} argument(s) but the test case has {args.Length}");
            var outArgs = new object?[args.Length];
            for (int i = 0; i < args.Length; i++)
            {
                Type pt = ps[i].ParameterType;
                object? a = args[i];
                outArgs[i] = a == null || pt.IsInstanceOfType(a) ? a
                           : pt.IsEnum ? Enum.ToObject(pt, a)
                           : Convert.ChangeType(a, Nullable.GetUnderlyingType(pt) ?? pt, CultureInfo.InvariantCulture);
            }
            return outArgs;
        }

        static void CheckExpected(TestInfo t, object? ret)
        {
            if (!t.HasExpected) return;
            Assert.AreEqual(t.Expected, ret);
        }

        // One frame of a coroutine test / one pump of an async test.
        static void Advance(float dt)
        {
            if (s_current == null) return;
            if (s_watch.ElapsedMilliseconds > s_current.TimeoutMs)
            {
                FinishCurrent("Failed", $"Test exceeded the time limit of {s_current.TimeoutMs} ms", "");
                return;
            }
            try
            {
                if (s_routine != null)
                {
                    switch (s_wait)
                    {
                        case WaitForSeconds ws:
                            ws.remaining -= dt;
                            if (ws.remaining > 0f) return;
                            break;
                        case WaitUntil wu:
                            if (!wu.predicate()) return;
                            break;
                        case WaitWhile ww:
                            if (ww.predicate()) return;
                            break;
                    }
                    s_wait = null;
                    while (s_routine.Count > 0)
                    {
                        IEnumerator top = s_routine.Peek();
                        if (!top.MoveNext()) { s_routine.Pop(); continue; }
                        if (top.Current is IEnumerator nested) { s_routine.Push(nested); continue; }   // yield return SubRoutine()
                        s_wait = top.Current;
                        return;   // next frame
                    }
                    Complete();
                }
                else if (s_task != null)
                {
                    s_context.Pump();
                    if (!s_task.IsCompleted) return;
                    if (s_task.IsFaulted) throw s_task.Exception!.InnerExceptions.Count == 1 ? s_task.Exception.InnerException! : s_task.Exception;
                    if (s_task.IsCanceled) throw new InconclusiveException("The test task was cancelled");
                    if (s_current.HasExpected)
                    {
                        PropertyInfo? result = s_task.GetType().GetProperty("Result");
                        CheckExpected(s_current, result?.GetValue(s_task));
                    }
                    Complete();
                }
            }
            catch (Exception e) { Fail(e); }
        }

        static void Complete()
        {
            if (s_current == null) return;
            // Unexpected errors / unmet log expectations decide a test that otherwise passed.
            if (!LogAssert.ignoreFailingMessages && s_unexpected.Count > 0)
            {
                FinishCurrent("Failed", "Unhandled log message: " + s_unexpected[0], "");
                return;
            }
            if (s_expected.Count > 0)
            {
                FinishCurrent("Failed", $"Expected log message was not received: [{s_expected[0].type}] {s_expected[0].text}", "");
                return;
            }
            FinishCurrent("Passed", "", "");
        }

        static Exception Unwrap(Exception e)
        {
            while ((e is TargetInvocationException || e is AggregateException) && e.InnerException != null) e = e.InnerException;
            return e;
        }

        static void Fail(Exception e)
        {
            Exception ex = Unwrap(e);
            string stack = Debug.FormatStack(new StackTrace(ex, true));
            switch (ex)
            {
                case SuccessException s: Complete(); break;
                case IgnoreException ig: FinishCurrent("Skipped", ig.Message, ""); break;
                case InconclusiveException inc: FinishCurrent("Inconclusive", inc.Message, stack); break;
                case AssertionException a: FinishCurrent("Failed", a.Message, stack); break;
                default: FinishCurrent("Failed", $"{ex.GetType().Name} : {ex.Message}", stack); break;
            }
        }

        static void FinishCurrent(string status, string message, string stack)
        {
            TestInfo? t = s_current;
            Result? r = s_currentResult;
            if (t == null || r == null) return;
            s_current = null;   // logs from tear-down are no longer attributed to the test's verdict
            try
            {
                if (s_fixtures.TryGetValue(t.Fixture, out object? fixture) && !s_fixtureFailed.Contains(t.Fixture))
                    foreach (MethodInfo m in Hooks<TearDownAttribute>(t.Fixture)) m.Invoke(m.IsStatic ? null : fixture, null);
            }
            catch (Exception e)
            {
                if (status == "Passed") { status = "Failed"; message = "TearDown: " + Unwrap(e).Message; }
            }
            (r.Status, r.Message, r.Stack) = (status, message, stack);
            r.End = DateTime.Now;
            r.Seconds = s_watch.Elapsed.TotalSeconds;
            r.Output = s_output.ToString().TrimEnd();
            s_results.Add(r);
            s_unreported.Add(r);
            s_currentResult = null;
            s_routine = null;
            s_task = null;
            // Play Mode tests start from the same scene: whatever a test created is destroyed after it.
            if (s_objectsBefore != null)
            {
                foreach (Transform tr in Object.FindObjectsByType<Transform>())
                    if (tr.parent == null && !s_objectsBefore.Contains(tr.goId)) Object.Destroy(tr.gameObject);
                s_objectsBefore = null;
            }
            // Last test of its fixture in this run: one-time tear-down.
            bool more = false;
            for (int i = s_next; i < s_queue.Count && !more; i++) more = s_queue[i].Fixture == t.Fixture;
            if (!more || s_cancel) OneTimeTearDown(t.Fixture);
        }

        static void OneTimeTearDown(Type t)
        {
            if (!s_fixtures.TryGetValue(t, out object? fixture)) return;
            s_fixtures.Remove(t);
            if (s_fixtureFailed.Contains(t)) return;
            try
            {
                foreach (MethodInfo m in Hooks<OneTimeTearDownAttribute>(t)) m.Invoke(m.IsStatic ? null : fixture, null);
                if (fixture is IDisposable d) d.Dispose();
            }
            catch (Exception e) { Debug.LogWarning($"OneTimeTearDown of {t.Name} failed: {Unwrap(e).Message}"); }
        }

        // ------------------------------------------------------------------ hooks from Debug / LogAssert / Measure
        internal static void OnLog(int level, string message)
        {
            if (s_current == null) return;
            string first = message;
            int nl = first.IndexOf('\n');
            if (nl >= 0) first = first[..nl];
            s_output.Append(level switch { 1 => "[Warning] ", 2 => "[Error] ", 3 => "[Exception] ", _ => "" }).AppendLine(message);
            LogType type = (LogType)Math.Clamp(level, 0, 3);
            for (int i = 0; i < s_expected.Count; i++)
            {
                var (et, match, _) = s_expected[i];
                LogType want = et == LogType.Assert ? LogType.Error : et;
                if (want == type && match(first)) { s_expected.RemoveAt(i); return; }
            }
            if (level >= 2) s_unexpected.Add($"[{type}] {first}");
        }

        internal static void ExpectLog(LogType type, Func<string, bool> match, string text) => s_expected.Add((type, match, text));

        internal static void CheckLogExpectations()
        {
            if (s_expected.Count > 0) throw new AssertionException($"Expected log message was not received: [{s_expected[0].type}] {s_expected[0].text}");
        }

        internal static void RecordSampleGroup(SampleGroup g) => s_currentResult?.Performance.Add(g);

        // ------------------------------------------------------------------ NUnit 3 XML report
        static string Report(string path)
        {
            try
            {
                if (path.Length == 0) return "{\"ok\":false,\"error\":\"no path\"}";
                Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(path))!);
                var settings = new XmlWriterSettings { Indent = true, Encoding = new UTF8Encoding(false) };
                using (XmlWriter x = XmlWriter.Create(path, settings)) WriteXml(x);
                return "{\"ok\":true}";
            }
            catch (Exception e)
            {
                return Json(w => { w.WriteStartObject(); w.WriteBoolean("ok", false); w.WriteString("error", e.Message); w.WriteEndObject(); });
            }
        }

        static string Time(DateTime t) => t.ToUniversalTime().ToString("yyyy-MM-dd HH:mm:ss'Z'", CultureInfo.InvariantCulture);
        static string Secs(double s) => s.ToString("0.000000", CultureInfo.InvariantCulture);

        static void Counts(XmlWriter x, IReadOnlyCollection<Result> rs, bool times = true)
        {
            int passed = rs.Count(r => r.Status == "Passed"), failed = rs.Count(r => r.Status == "Failed");
            int skipped = rs.Count(r => r.Status == "Skipped"), inconclusive = rs.Count(r => r.Status == "Inconclusive");
            x.WriteAttributeString("testcasecount", rs.Count.ToString(CultureInfo.InvariantCulture));
            x.WriteAttributeString("result", failed > 0 ? "Failed" : passed > 0 || rs.Count == 0 ? "Passed" : skipped > 0 ? "Skipped" : "Inconclusive");
            x.WriteAttributeString("total", rs.Count.ToString(CultureInfo.InvariantCulture));
            x.WriteAttributeString("passed", passed.ToString(CultureInfo.InvariantCulture));
            x.WriteAttributeString("failed", failed.ToString(CultureInfo.InvariantCulture));
            x.WriteAttributeString("inconclusive", inconclusive.ToString(CultureInfo.InvariantCulture));
            x.WriteAttributeString("skipped", skipped.ToString(CultureInfo.InvariantCulture));
            x.WriteAttributeString("asserts", "0");
            if (times && rs.Count > 0)
            {
                x.WriteAttributeString("start-time", Time(rs.Min(r => r.Start)));
                x.WriteAttributeString("end-time", Time(rs.Max(r => r.End)));
                x.WriteAttributeString("duration", Secs(rs.Sum(r => r.Seconds)));
            }
        }

        static void WriteXml(XmlWriter x)
        {
            int id = 1;
            x.WriteStartDocument();
            x.WriteStartElement("test-run");
            x.WriteAttributeString("id", "0");
            x.WriteAttributeString("engine-version", "ZEngine " + AssemblyLayout.EngineVersion);
            x.WriteAttributeString("clr-version", Environment.Version.ToString());
            Counts(x, s_results, times: false);
            x.WriteAttributeString("duration", Secs(s_results.Sum(r => r.Seconds)));
            x.WriteAttributeString("start-time", Time(s_runStart));
            x.WriteAttributeString("end-time", Time(s_runEnd == default ? DateTime.Now : s_runEnd));
            foreach (var asm in s_results.GroupBy(r => r.Test.Assembly))
            {
                x.WriteStartElement("test-suite");
                x.WriteAttributeString("type", "Assembly");
                x.WriteAttributeString("id", (id++).ToString(CultureInfo.InvariantCulture));
                x.WriteAttributeString("name", asm.Key + ".dll");
                x.WriteAttributeString("fullname", asm.Key);
                Counts(x, asm.ToList());
                x.WriteStartElement("properties");
                x.WriteStartElement("property");
                x.WriteAttributeString("name", "platform");
                x.WriteAttributeString("value", s_mode == "play" ? "PlayMode" : "EditMode");
                x.WriteEndElement();
                x.WriteEndElement();
                foreach (var fixture in asm.GroupBy(r => r.Test.ClassName))
                {
                    x.WriteStartElement("test-suite");
                    x.WriteAttributeString("type", "TestFixture");
                    x.WriteAttributeString("id", (id++).ToString(CultureInfo.InvariantCulture));
                    x.WriteAttributeString("name", fixture.Key[(fixture.Key.LastIndexOf('.') + 1)..]);
                    x.WriteAttributeString("fullname", fixture.Key);
                    x.WriteAttributeString("classname", fixture.Key);
                    Counts(x, fixture.ToList());
                    foreach (Result r in fixture)
                    {
                        x.WriteStartElement("test-case");
                        x.WriteAttributeString("id", (id++).ToString(CultureInfo.InvariantCulture));
                        x.WriteAttributeString("name", r.Test.Name);
                        x.WriteAttributeString("fullname", r.Test.FullName);
                        x.WriteAttributeString("methodname", r.Test.MethodName);
                        x.WriteAttributeString("classname", r.Test.ClassName);
                        x.WriteAttributeString("runstate", r.Test.IgnoreReason != null ? "Ignored" : "Runnable");
                        x.WriteAttributeString("result", r.Status);
                        x.WriteAttributeString("start-time", Time(r.Start));
                        x.WriteAttributeString("end-time", Time(r.End));
                        x.WriteAttributeString("duration", Secs(r.Seconds));
                        x.WriteAttributeString("asserts", "0");
                        if (r.Test.Categories.Count > 0 || r.Performance.Count > 0)
                        {
                            x.WriteStartElement("properties");
                            foreach (string c in r.Test.Categories)
                            {
                                x.WriteStartElement("property");
                                x.WriteAttributeString("name", "Category");
                                x.WriteAttributeString("value", c);
                                x.WriteEndElement();
                            }
                            foreach (SampleGroup g in r.Performance)
                            {
                                x.WriteStartElement("property");
                                x.WriteAttributeString("name", "Performance." + g.Name);
                                x.WriteAttributeString("value", string.Format(CultureInfo.InvariantCulture,
                                    "median={0:0.######} min={1:0.######} max={2:0.######} avg={3:0.######} samples={4} unit={5}",
                                    g.Median, g.Min, g.Max, g.Average, g.Samples.Count, g.Unit));
                                x.WriteEndElement();
                            }
                            x.WriteEndElement();
                        }
                        if (r.Status == "Failed" || r.Status == "Inconclusive")
                        {
                            x.WriteStartElement("failure");
                            x.WriteStartElement("message");
                            x.WriteCData(r.Message);
                            x.WriteEndElement();
                            if (r.Stack.Length > 0)
                            {
                                x.WriteStartElement("stack-trace");
                                x.WriteCData(r.Stack);
                                x.WriteEndElement();
                            }
                            x.WriteEndElement();
                        }
                        else if (r.Status == "Skipped")
                        {
                            x.WriteStartElement("reason");
                            x.WriteStartElement("message");
                            x.WriteCData(r.Message);
                            x.WriteEndElement();
                            x.WriteEndElement();
                        }
                        if (r.Output.Length > 0)
                        {
                            x.WriteStartElement("output");
                            x.WriteCData(r.Output);
                            x.WriteEndElement();
                        }
                        x.WriteEndElement();
                    }
                    x.WriteEndElement();
                }
                x.WriteEndElement();
            }
            x.WriteEndElement();
            x.WriteEndDocument();
        }
    }
}
