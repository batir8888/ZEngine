"""Compile every `example:` block of a description file against PrismEngine.dll.

usage: python -I check_examples.py desc/core.md
Each example must be a complete C# file fragment: `using` lines + one or more type declarations (no top-level statements).
Every example is wrapped into its own namespace, so class names may repeat between examples.
Prints build errors mapped to 'type / example #'.
"""
import os, re, subprocess, sys, shutil

S = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, S)
import descparse

path = sys.argv[1]
types = descparse.parse(path)
name = os.path.splitext(os.path.basename(path))[0]
work = os.path.join(S, 'excheck', name)
shutil.rmtree(work, ignore_errors=True)
os.makedirs(work)

dll = os.path.join(S, 'prismdll', 'PrismEngine.dll')
open(os.path.join(work, 'check.csproj'), 'w', encoding='utf-8').write(f'''<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <LangVersion>14.0</LangVersion>
    <OutputType>Library</OutputType>
    <Nullable>enable</Nullable>
    <ImplicitUsings>disable</ImplicitUsings>
    <AllowUnsafeBlocks>true</AllowUnsafeBlocks>
    <NoWarn>$(NoWarn);CS0169;CS0649;CS0414;CS0219;CS8618;CS1998;CS0067;CS0168;CS0612;CS0618;CS8321</NoWarn>
    <DefineConstants>$(DefineConstants);PRISM;PRISM_EDITOR;PRISM_STANDALONE</DefineConstants>
  </PropertyGroup>
  <ItemGroup>
    <Reference Include="PrismEngine"><HintPath>{dll}</HintPath></Reference>
  </ItemGroup>
</Project>
''')

index = {}
n = 0
for tname, t in types.items():
    for i, (title, code) in enumerate(t['examples']):
        n += 1
        lines = code.split('\n')
        usings = [l for l in lines if re.match(r'^\s*using\s+[\w.]+\s*;', l) or re.match(r'^\s*using\s+\w+\s*=', l)]
        rest = [l for l in lines if l not in usings]
        fn = f'ex{n:03d}.cs'
        ns = f'Ex{n:03d}'
        body = '\n'.join(usings) + f'\nnamespace {ns}\n{{\n' + '\n'.join(rest) + '\n}\n'
        open(os.path.join(work, fn), 'w', encoding='utf-8').write(body)
        index[fn] = (tname, i + 1, title, len(usings) + 3)

print(f'{n} examples')
if n == 0:
    sys.exit(0)
r = subprocess.run(['dotnet', 'build', os.path.join(work, 'check.csproj'), '-nologo', '-v', 'q', '-clp:NoSummary'],
                   capture_output=True, text=True, encoding='utf-8', errors='replace')
errs = set()
for ln in (r.stdout + r.stderr).split('\n'):
    m = re.search(r'(ex\d{3}\.cs)\((\d+),(\d+)\): (error|warning) (\w+): (.*?)(\[|$)', ln)
    if m and m.group(4) == 'error':
        fn, line, col, _, code, msg, _ = m.groups()
        tname, i, title, off = index[fn]
        key = (fn, line, code, msg)
        if key in errs: continue
        errs.add(key)
        print(f'ERROR {tname} example #{i} ({title}) line~{max(1, int(line) - off + 1)} of snippet: {code} {msg}')
if not errs:
    print('OK: all examples compile')
