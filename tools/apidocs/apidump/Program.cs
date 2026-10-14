using System.Globalization;
using System.Reflection;
using System.Text;
using System.Text.Json;

var dllPath = args[0];
var outPath = args[1];
var dir = Path.GetDirectoryName(Path.GetFullPath(dllPath))!;
AppDomain.CurrentDomain.AssemblyResolve += (_, e) =>
{
    var p = Path.Combine(dir, new AssemblyName(e.Name).Name + ".dll");
    return File.Exists(p) ? Assembly.LoadFrom(p) : null;
};
var asm = Assembly.LoadFrom(dllPath);
Type[] types;
try { types = asm.GetTypes(); } catch (ReflectionTypeLoadException ex) { types = ex.Types.Where(t => t != null).ToArray()!; }

var result = new List<object>();
var nctx = new NullabilityInfoContext();
var inv = CultureInfo.InvariantCulture;

string Kw(Type t)
{
    if (t == typeof(void)) return "void";
    if (t == typeof(int)) return "int"; if (t == typeof(uint)) return "uint";
    if (t == typeof(long)) return "long"; if (t == typeof(ulong)) return "ulong";
    if (t == typeof(short)) return "short"; if (t == typeof(ushort)) return "ushort";
    if (t == typeof(byte)) return "byte"; if (t == typeof(sbyte)) return "sbyte";
    if (t == typeof(float)) return "float"; if (t == typeof(double)) return "double";
    if (t == typeof(bool)) return "bool"; if (t == typeof(string)) return "string";
    if (t == typeof(object)) return "object"; if (t == typeof(char)) return "char";
    if (t == typeof(decimal)) return "decimal";
    return null;
}

string TN(Type t)
{
    if (t.IsByRef) return TN(t.GetElementType());
    if (t.IsPointer) return TN(t.GetElementType()) + "*";
    if (t.IsArray) return TN(t.GetElementType()) + "[" + new string(',', t.GetArrayRank() - 1) + "]";
    var k = Kw(t); if (k != null) return k;
    if (t.IsGenericParameter) return t.Name;
    var u = Nullable.GetUnderlyingType(t);
    if (u != null) return TN(u) + "?";
    string name = t.Name;
    if (t.IsGenericType)
    {
        var tick = name.IndexOf('`'); if (tick >= 0) name = name[..tick];
        var ga = t.GetGenericArguments();
        if (t.FullName != null && t.FullName.StartsWith("System.ValueTuple`"))
            return "(" + string.Join(", ", ga.Select(a => TN(a))) + ")";
        var take = ga.Length;
        if (t.IsNested && t.DeclaringType.IsGenericType) take = ga.Length - t.DeclaringType.GetGenericArguments().Length;
        var targs = ga.Skip(ga.Length - take).Select(a => TN(a));
        name = name + (take > 0 ? "<" + string.Join(", ", targs) + ">" : "");
    }
    if (t.IsNested && !t.IsGenericParameter) name = TN(t.DeclaringType) + "." + name;
    return name;
}

bool Nullable_(NullabilityInfo ni) => ni != null && ni.ReadState == NullabilityState.Nullable;

string ParamStr(ParameterInfo p)
{
    var sb = new StringBuilder();
    if (p.GetCustomAttribute<ParamArrayAttribute>() != null) sb.Append("params ");
    var t = p.ParameterType;
    if (t.IsByRef)
    {
        if (p.IsOut) sb.Append("out ");
        else if (p.IsIn) sb.Append("in ");
        else sb.Append("ref ");
    }
    string tn = TN(t);
    try { var ni = nctx.Create(p); if (!t.GetElementTypeOrSelf().IsValueType && Nullable_(ni) && !tn.EndsWith("?")) tn += "?"; } catch { }
    sb.Append(tn).Append(' ').Append(p.Name);
    if (p.HasDefaultValue)
    {
        sb.Append(" = ");
        var d = p.DefaultValue;
        if (d == null || d == DBNull.Value) sb.Append(p.ParameterType.IsValueType ? "default" : "null");
        else if (d is string s) sb.Append('"').Append(s).Append('"');
        else if (d is bool b) sb.Append(b ? "true" : "false");
        else if (d is float f) sb.Append(f.ToString(inv)).Append('f');
        else if (d is double dd) sb.Append(dd.ToString(inv));
        else if (d is Enum e) sb.Append(TN(e.GetType())).Append('.').Append(e.ToString());
        else sb.Append(Convert.ToString(d, inv));
    }
    return sb.ToString();
}

bool Vis(MethodBase m) => m != null && (m.IsPublic || m.IsFamily || m.IsFamilyOrAssembly);

string Modifiers(MethodBase m)
{
    var l = new List<string>();
    l.Add(m.IsPublic ? "public" : "protected");
    if (m.IsStatic) l.Add("static");
    else if (m.IsAbstract) l.Add("abstract");
    else if (m is MethodInfo mi && mi.GetBaseDefinition().DeclaringType != mi.DeclaringType) l.Add("override");
    else if (m.IsVirtual && !m.IsFinal) l.Add("virtual");
    return string.Join(" ", l);
}

string MethodGenericSuffix(MethodInfo m) =>
    m.IsGenericMethod ? "<" + string.Join(", ", m.GetGenericArguments().Select(a => a.Name)) + ">" : "";

string ConstraintSuffix(MethodInfo m)
{
    if (!m.IsGenericMethod) return "";
    var parts = new List<string>();
    foreach (var a in m.GetGenericArguments())
    {
        var c = new List<string>();
        var attrs = a.GenericParameterAttributes;
        if ((attrs & GenericParameterAttributes.ReferenceTypeConstraint) != 0) c.Add("class");
        if ((attrs & GenericParameterAttributes.NotNullableValueTypeConstraint) != 0) c.Add("struct");
        foreach (var ct in a.GetGenericParameterConstraints()) if (ct != typeof(ValueType)) c.Add(TN(ct));
        if ((attrs & GenericParameterAttributes.DefaultConstructorConstraint) != 0 && (attrs & GenericParameterAttributes.NotNullableValueTypeConstraint) == 0) c.Add("new()");
        if (c.Count > 0) parts.Add("where " + a.Name + " : " + string.Join(", ", c));
    }
    return parts.Count == 0 ? "" : " " + string.Join(" ", parts);
}

string OpName(string n) => n switch
{
    "op_Addition" => "+", "op_Subtraction" => "-", "op_Multiply" => "*", "op_Division" => "/", "op_Modulus" => "%",
    "op_UnaryNegation" => "-", "op_UnaryPlus" => "+", "op_Equality" => "==", "op_Inequality" => "!=",
    "op_LessThan" => "<", "op_GreaterThan" => ">", "op_LessThanOrEqual" => "<=", "op_GreaterThanOrEqual" => ">=",
    "op_BitwiseAnd" => "&", "op_BitwiseOr" => "|", "op_ExclusiveOr" => "^", "op_LogicalNot" => "!", "op_OnesComplement" => "~",
    "op_LeftShift" => "<<", "op_RightShift" => ">>", "op_True" => "true", "op_False" => "false",
    "op_Increment" => "++", "op_Decrement" => "--", _ => null
};

object DescribeType(Type t)
{
    string kind =
        t.IsEnum ? "enum" :
        typeof(Delegate).IsAssignableFrom(t) ? "delegate" :
        t.IsInterface ? "interface" :
        t.IsValueType ? "struct" : "class";
    var mods = new List<string>();
    if (t.IsClass && t.IsAbstract && t.IsSealed) mods.Add("static");
    else
    {
        if (t.IsAbstract && !t.IsInterface) mods.Add("abstract");
        if (t.IsSealed && !t.IsValueType && !t.IsEnum && !typeof(Delegate).IsAssignableFrom(t)) mods.Add("sealed");
    }

    var d = new Dictionary<string, object>
    {
        ["name"] = TN(t),
        ["rawName"] = t.Name,
        ["fullName"] = t.FullName,
        ["namespace"] = t.Namespace,
        ["kind"] = kind,
        ["modifiers"] = mods,
    };
    if (t.BaseType != null && t.BaseType != typeof(object) && t.BaseType != typeof(ValueType) && t.BaseType != typeof(Enum) && t.BaseType != typeof(MulticastDelegate))
        d["base"] = TN(t.BaseType);
    var ifaces = t.GetInterfaces();
    var baseIf = t.BaseType?.GetInterfaces() ?? Array.Empty<Type>();
    d["interfaces"] = ifaces.Except(baseIf).Select(i => TN(i)).ToList();

    var attrs = new List<string>();
    foreach (var a in t.GetCustomAttributesData())
    {
        var n = a.AttributeType.Name;
        if (n.EndsWith("Attribute")) n = n[..^9];
        if (n is "Nullable" or "NullableContext" or "Embedded" or "CompilerGenerated" or "IsReadOnly" or "IsByRefLike" or "Extension" or "DefaultMember" or "IsUnmanaged" or "Obsolete" or "Flags") continue;
        if (n == "AttributeUsage")
        {
            var tgt = a.ConstructorArguments.Count > 0 ? ((AttributeTargets)(int)a.ConstructorArguments[0].Value).ToString() : "";
            attrs.Add("AttributeUsage(" + tgt + ")");
            continue;
        }
        attrs.Add(n);
    }
    d["attributes"] = attrs;
    var obs = t.GetCustomAttribute<ObsoleteAttribute>();
    if (obs != null) d["obsolete"] = obs.Message ?? "";

    if (kind == "enum")
    {
        d["flags"] = t.GetCustomAttribute<FlagsAttribute>() != null;
        d["underlying"] = TN(Enum.GetUnderlyingType(t));
        var vals = new List<object>();
        foreach (var f in t.GetFields(BindingFlags.Public | BindingFlags.Static))
            vals.Add(new { name = f.Name, value = Convert.ToInt64(f.GetRawConstantValue()) });
        d["values"] = vals;
        return d;
    }

    var flags = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly;
    var ctors = new List<object>();
    foreach (var c in t.GetConstructors(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.DeclaredOnly))
    {
        if (!Vis(c)) continue;
        var ps = string.Join(", ", c.GetParameters().Select(ParamStr));
        ctors.Add(new { sig = (c.IsPublic ? "public " : "protected ") + t.Name.Split('`')[0] + "(" + ps + ")", obsolete = c.GetCustomAttribute<ObsoleteAttribute>()?.Message });
    }
    d["ctors"] = ctors;

    var fields = new List<object>();
    foreach (var f in t.GetFields(flags))
    {
        if (!(f.IsPublic || f.IsFamily || f.IsFamilyOrAssembly)) continue;
        if (f.IsSpecialName) continue;
        var l = new List<string> { f.IsPublic ? "public" : "protected" };
        if (f.IsLiteral) l.Add("const"); else { if (f.IsStatic) l.Add("static"); if (f.IsInitOnly) l.Add("readonly"); }
        string tn = TN(f.FieldType);
        try { var ni = nctx.Create(f); if (!f.FieldType.IsValueType && Nullable_(ni) && !tn.EndsWith("?")) tn += "?"; } catch { }
        string val = null;
        if (f.IsLiteral)
        {
            try
            {
                var v = f.GetRawConstantValue();
                val = v is string s ? "\"" + s + "\"" : v is float ff ? ff.ToString(inv) + "f" : v is bool bb ? (bb ? "true" : "false") : Convert.ToString(v, inv);
            }
            catch { }
        }
        fields.Add(new
        {
            name = f.Name, type = tn, mods = string.Join(" ", l), isStatic = f.IsStatic, value = val,
            obsolete = f.GetCustomAttribute<ObsoleteAttribute>()?.Message
        });
    }
    d["fields"] = fields;

    var props = new List<object>();
    foreach (var p in t.GetProperties(flags))
    {
        var g = p.GetMethod; var s = p.SetMethod;
        var vis = (g != null && Vis(g)) || (s != null && Vis(s));
        if (!vis) continue;
        var idx = p.GetIndexParameters();
        var accessor = new List<string>();
        if (g != null && Vis(g)) accessor.Add("get;");
        if (s != null && Vis(s))
        {
            bool init = s.ReturnParameter.GetRequiredCustomModifiers().Any(m => m.Name == "IsExternalInit");
            accessor.Add(init ? "init;" : "set;");
        }
        string typeStr = TN(p.PropertyType);
        try { var ni = nctx.Create(p); if (!p.PropertyType.IsValueType && Nullable_(ni) && !typeStr.EndsWith("?")) typeStr += "?"; } catch { }
        var main = (g != null && Vis(g)) ? g : s;
        var m = Modifiers(main);
        string display = idx.Length > 0 ? "this[" + string.Join(", ", idx.Select(ParamStr)) + "]" : p.Name;
        props.Add(new
        {
            name = idx.Length > 0 ? "this[]" : p.Name, display, type = typeStr, mods = m,
            accessors = string.Join(" ", accessor), isStatic = main.IsStatic,
            obsolete = p.GetCustomAttribute<ObsoleteAttribute>()?.Message
        });
    }
    d["properties"] = props;

    var events = new List<object>();
    foreach (var e in t.GetEvents(flags))
    {
        var a = e.AddMethod;
        if (!Vis(a)) continue;
        events.Add(new { name = e.Name, type = TN(e.EventHandlerType), mods = Modifiers(a), isStatic = a.IsStatic });
    }
    d["events"] = events;

    var methods = new List<object>();
    foreach (var m in t.GetMethods(flags))
    {
        if (!Vis(m)) continue;
        if (m.IsSpecialName && !m.Name.StartsWith("op_")) continue;
        if (m.Name == "Finalize") continue;
        string ret = TN(m.ReturnType);
        try { var ni = nctx.Create(m.ReturnParameter); if (!m.ReturnType.IsValueType && m.ReturnType != typeof(void) && Nullable_(ni) && !ret.EndsWith("?")) ret += "?"; } catch { }
        bool ext = m.GetCustomAttribute<System.Runtime.CompilerServices.ExtensionAttribute>() != null;
        var ps = string.Join(", ", m.GetParameters().Select((p, i) => (i == 0 && ext ? "this " : "") + ParamStr(p)));
        string sig;
        if (m.Name.StartsWith("op_"))
        {
            string op = OpName(m.Name);
            if (m.Name is "op_Implicit" or "op_Explicit")
                sig = $"public static {(m.Name == "op_Implicit" ? "implicit" : "explicit")} operator {ret}({ps})";
            else if (op != null) sig = $"public static {ret} operator {op}({ps})";
            else continue;
        }
        else
            sig = $"{Modifiers(m)} {ret} {m.Name}{MethodGenericSuffix(m)}({ps}){ConstraintSuffix(m)}";
        methods.Add(new
        {
            name = m.Name, sig, isStatic = m.IsStatic, isOperator = m.Name.StartsWith("op_"), isExtension = ext,
            returnType = ret, paramCount = m.GetParameters().Length,
            obsolete = m.GetCustomAttribute<ObsoleteAttribute>()?.Message
        });
    }
    d["methods"] = methods;

    var nested = new List<object>();
    foreach (var n in t.GetNestedTypes(BindingFlags.Public)) nested.Add(DescribeType(n));
    d["nested"] = nested;

    if (kind == "delegate")
    {
        var im = t.GetMethod("Invoke");
        d["delegateSig"] = $"delegate {TN(im.ReturnType)} {TN(t)}({string.Join(", ", im.GetParameters().Select(ParamStr))})";
    }
    return d;
}

foreach (var t in types.OrderBy(t => t.FullName))
{
    if (!(t.IsPublic)) continue;
    if (t.Namespace == null || !t.Namespace.StartsWith("Prism")) continue;
    if (t.Name.StartsWith("<")) continue;
    if (t.Namespace.StartsWith("PrismEngine.Interop")) continue;
    result.Add(DescribeType(t));
}

File.WriteAllText(outPath, JsonSerializer.Serialize(result, new JsonSerializerOptions { WriteIndented = true, Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping }));
Console.WriteLine($"types: {result.Count}");

static class Ext
{
    public static Type GetElementTypeOrSelf(this Type t) => t.IsByRef ? t.GetElementType() : t;
}
