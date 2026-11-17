"""Generates managed/ZEngine/Collections/FixedString.g.cs: FixedString32Bytes ... FixedString4096Bytes.

    python -I tools/collectionsgen/gen_fixedstring.py

Each type is a UTF-8 string stored inline (2 bytes of length + N-2 bytes of text), so it is unmanaged and can live
in jobs, Burst code and native containers. The shared logic is in FixedStringMethods (FixedString.cs).
"""
import os

SIZES = [32, 64, 128, 512, 4096]
OUT = os.path.join(os.path.dirname(__file__), "..", "..", "managed", "ZEngine", "Collections", "FixedString.g.cs")

TEMPLATE = """
    // UTF-8 text of up to {cap} bytes stored inline ({size} bytes in all).
    [StructLayout(LayoutKind.Sequential, Size = {size})]
    [DebuggerDisplay("{{ToString()}}")]
    public unsafe struct {name} : IFixedString, IEquatable<{name}>, IComparable<{name}>, IEquatable<string>
    {{
        public const int UTF8MaxLengthInBytes = {cap};
        internal ushort utf8LengthInBytes;
        internal fixed byte bytes[{cap}];

        public {name}(string source) : this() {{ CopyFrom(source); }}
        public {name}(in ReadOnlySpan<char> source) : this() {{ fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) FixedStringMethods.Assign(b, l, {cap}, source); }}

        public static int UTF8MaxLengthInBytesStatic => {cap};
        public readonly int Capacity => {cap};
        public int Length
        {{
            readonly get => utf8LengthInBytes;
            set
            {{
                if ((uint)value > {cap}) throw new ArgumentOutOfRangeException(nameof(value), $"Length {{value}} exceeds the capacity {cap}");
                utf8LengthInBytes = (ushort)value;
            }}
        }}
        public readonly bool IsEmpty => utf8LengthInBytes == 0;

        // UTF-8 bytes of the text.
        public byte this[int index]
        {{
            readonly get
            {{
                if ((uint)index >= utf8LengthInBytes) throw new IndexOutOfRangeException($"Index {{index}} is out of range of '{{utf8LengthInBytes}}' Length.");
                fixed (byte* b = bytes) return b[index];
            }}
            set
            {{
                if ((uint)index >= utf8LengthInBytes) throw new IndexOutOfRangeException($"Index {{index}} is out of range of '{{utf8LengthInBytes}}' Length.");
                fixed (byte* b = bytes) b[index] = value;
            }}
        }}

        public byte* GetUnsafePtr() {{ fixed (byte* b = bytes) return b; }}
        public void Clear() => utf8LengthInBytes = 0;

        public void CopyFrom(string source) {{ fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) FixedStringMethods.Assign(b, l, {cap}, source.AsSpan()); }}
        public FormatError Append(string text) {{ fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) return FixedStringMethods.Append(b, l, {cap}, text.AsSpan()); }}
        public FormatError Append(char c) {{ fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) return FixedStringMethods.Append(b, l, {cap}, new ReadOnlySpan<char>(&c, 1)); }}
        public FormatError Append(int value) {{ fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) return FixedStringMethods.AppendInt(b, l, {cap}, value); }}
        public FormatError Append(long value) {{ fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) return FixedStringMethods.AppendLong(b, l, {cap}, value); }}
        public FormatError Append(uint value) {{ fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) return FixedStringMethods.AppendLong(b, l, {cap}, value); }}
        public FormatError Append(float value) {{ fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) return FixedStringMethods.AppendFloat(b, l, {cap}, value); }}
        public FormatError Append(bool value) => Append(value ? "True" : "False");
        public FormatError Append<T>(in T other) where T : unmanaged, IFixedString
        {{
            T copy = other;
            fixed (byte* b = bytes) fixed (ushort* l = &utf8LengthInBytes) return FixedStringMethods.AppendUtf8(b, l, {cap}, copy.GetUnsafePtr(), copy.Length);
        }}

        public override readonly string ToString() {{ fixed (byte* b = bytes) return Encoding.UTF8.GetString(b, utf8LengthInBytes); }}
        public override readonly int GetHashCode() {{ fixed (byte* b = bytes) return FixedStringMethods.Hash(b, utf8LengthInBytes); }}
        public readonly bool Equals({name} other) {{ fixed (byte* b = bytes) return FixedStringMethods.Compare(b, utf8LengthInBytes, other.bytes, other.utf8LengthInBytes) == 0; }}
        public readonly bool Equals(string? other) => other != null && ToString() == other;
        public override readonly bool Equals(object? obj) => obj is {name} f ? Equals(f) : obj is string s && Equals(s);
        public readonly int CompareTo({name} other) {{ fixed (byte* b = bytes) return FixedStringMethods.Compare(b, utf8LengthInBytes, other.bytes, other.utf8LengthInBytes); }}
        public readonly bool Contains(string value) => ToString().Contains(value, StringComparison.Ordinal);
        public readonly int IndexOf(string value) => ToString().IndexOf(value, StringComparison.Ordinal);

        public static bool operator ==(in {name} a, in {name} b) => a.Equals(b);
        public static bool operator !=(in {name} a, in {name} b) => !a.Equals(b);
        public static implicit operator {name}(string s) => new(s);
{conversions}    }}
"""


def name_of(size):
    return f"FixedString{size}Bytes"


def main():
    parts = []
    for size in SIZES:
        conv = ""
        for other in SIZES:
            if other == size:
                continue
            o = name_of(other)
            kind = "implicit" if other < size else "explicit"
            conv += (f"        public static {kind} operator {name_of(size)}(in {o} s)\n"
                     f"        {{\n            var r = new {name_of(size)}();\n            r.Append(s);\n            return r;\n        }}\n")
        parts.append(TEMPLATE.format(name=name_of(size), size=size, cap=size - 2, conversions=conv))
    text = ("// <auto-generated> by tools/collectionsgen/gen_fixedstring.py - edit the generator, not this file.\n"
            "#nullable enable\n"
            "using System;\nusing System.Diagnostics;\nusing System.Runtime.InteropServices;\nusing System.Text;\n\n"
            "namespace ZEngine.Collections\n{" + "".join(parts) + "}\n")
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    print("wrote", os.path.normpath(OUT))


if __name__ == "__main__":
    main()
