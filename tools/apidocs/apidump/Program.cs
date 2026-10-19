using System.Reflection;

// Writes api.json, the public API of ZEngine.dll, for the wiki generator: apidump <ZEngine.dll> <api.json>.
// The dump itself lives in ZEngine.dll (ZEngine.ApiDump, also behind `zengine schema api`), so both always agree.
var dllPath = args[0];
var outPath = args[1];
var dir = Path.GetDirectoryName(Path.GetFullPath(dllPath))!;
AppDomain.CurrentDomain.AssemblyResolve += (_, e) =>
{
    var p = Path.Combine(dir, new AssemblyName(e.Name).Name + ".dll");
    return File.Exists(p) ? Assembly.LoadFrom(p) : null;
};
var asm = Assembly.LoadFrom(dllPath);
var dump = asm.GetType("ZEngine.ApiDump")
    ?? throw new InvalidOperationException($"{dllPath} has no ZEngine.ApiDump: build ZEngine.dll from this repository");
const BindingFlags Static = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
var types = ((IEnumerable<Type>)dump.GetMethod("Types", Static)!.Invoke(null, new object[] { asm })!)
    .Where(t => t.Namespace != null && t.Namespace.StartsWith("ZEngine") && !t.Namespace.StartsWith("ZEngine.Interop"))
    .ToList();
var json = (string)dump.GetMethod("Serialize", Static)!.Invoke(null, new object[] { types, true })!;
File.WriteAllText(outPath, json);
Console.WriteLine($"types: {types.Count}");
