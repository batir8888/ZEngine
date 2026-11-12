"""Compile ```csharp blocks of guides/*.md that contain a type declaration.
Blocks marked with a first line `// fragment` are skipped.
usage: python -I check_md.py [guides/File.md ...]
"""
import os, re, subprocess, sys, shutil, glob

S = os.path.dirname(os.path.abspath(__file__))
files = sys.argv[1:] or sorted(glob.glob(os.path.join(S, 'guides', '*.md')))
work = os.path.join(S, 'excheck', 'guides')
shutil.rmtree(work, ignore_errors=True)
os.makedirs(work)
dll = os.path.join(S, 'zenginedll', 'ZEngine.dll')
open(os.path.join(work, 'check.csproj'), 'w', encoding='utf-8').write(f'''<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net11.0</TargetFramework>
    <LangVersion>15.0</LangVersion>
    <OutputType>Library</OutputType>
    <Nullable>enable</Nullable>
    <ImplicitUsings>disable</ImplicitUsings>
    <AllowUnsafeBlocks>true</AllowUnsafeBlocks>
    <NoWarn>$(NoWarn);CS0169;CS0649;CS0414;CS0219;CS8618;CS1998;CS0067;CS0168;CS0612;CS0618;CS8321;CS0108;CS8601;CS8602;CS8600;CS8603;CS8604;CS8625</NoWarn>
    <DefineConstants>$(DefineConstants);ZENGINE;ZENGINE_EDITOR;ZENGINE_STANDALONE</DefineConstants>
  </PropertyGroup>
  <ItemGroup>
    <Reference Include="ZEngine"><HintPath>{dll}</HintPath></Reference>
  </ItemGroup>
</Project>
''')
index = {}
n = 0
for f in files:
    txt = open(f, encoding='utf-8').read()
    for i, m in enumerate(re.finditer(r'```csharp\n(.*?)```', txt, flags=re.S)):
        code = m.group(1)
        if code.lstrip().startswith('// fragment'):
            continue
        if not re.search(r'\b(class|struct|interface|enum)\s+\w+', code):
            continue
        n += 1
        lines = code.split('\n')
        usings = [l for l in lines if re.match(r'^\s*using\s+[\w.]+\s*;', l)]
        rest = [l for l in lines if l not in usings]
        fn = f'g{n:03d}.cs'
        body = '\n'.join(usings) + f'\nnamespace G{n:03d}\n{{\n' + '\n'.join(rest) + '\n}\n'
        open(os.path.join(work, fn), 'w', encoding='utf-8').write(body)
        index[fn] = (os.path.basename(f), i + 1, len(usings) + 3)
print(n, 'blocks')
r = subprocess.run(['dotnet', 'build', os.path.join(work, 'check.csproj'), '-nologo', '-v', 'q', '-clp:NoSummary'],
                   capture_output=True, text=True, encoding='utf-8', errors='replace')
seen = set(); bad = 0
for ln in (r.stdout + r.stderr).split('\n'):
    m = re.search(r'(g\d{3}\.cs)\((\d+),(\d+)\): error (\w+): (.*?)(\[|$)', ln)
    if m:
        fn, line, col, code, msg, _ = m.groups()
        if (fn, line, code) in seen: continue
        seen.add((fn, line, code)); bad += 1
        f, i, off = index[fn]
        print(f'ERROR {f} block #{i} line~{max(1, int(line) - off + 1)}: {code} {msg}')
if not bad:
    print('OK: all guide blocks compile')
