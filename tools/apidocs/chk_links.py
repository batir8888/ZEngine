import os, re, sys
d = sys.argv[1]
names = {f[:-3] for f in os.listdir(d) if f.endswith('.md')}
bad = 0
for f in sorted(os.listdir(d)):
    if not f.endswith('.md'): continue
    txt = open(os.path.join(d, f), encoding='utf-8').read()
    txt = re.sub(r'```.*?```', '', txt, flags=re.S)
    for m in re.finditer(r'\]\(([^)#\s]+)(#[^)]*)?\)', txt):
        t = m.group(1)
        if t.startswith('http') : continue
        if t not in names:
            bad += 1
            if bad < 30: print('BROKEN', f, '->', t)
print('files', len(names), 'broken', bad)
