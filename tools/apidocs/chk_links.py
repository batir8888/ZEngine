import os, re, sys
d = sys.argv[1]
prefix = os.environ.get('ZENGINE_WIKI_PREFIX', 'https://gitflic.ru/project/batir2006/zengine/wiki/page?file=')
ext = os.environ.get('ZENGINE_WIKI_EXT', '.md')
names = {f[:-3] for f in os.listdir(d) if f.endswith('.md')}
bad = 0
for f in sorted(os.listdir(d)):
    if not f.endswith('.md'): continue
    txt = open(os.path.join(d, f), encoding='utf-8').read()
    txt = re.sub(r'```.*?```', '', txt, flags=re.S)
    for m in re.finditer(r'\]\(([^)#\s]+)(#[^)]*)?\)', txt):
        t = m.group(1)
        if prefix and t.startswith(prefix):
            t = t[len(prefix):]
        elif t.startswith('http'):
            continue
        elif prefix:
            bad += 1
            if bad < 30: print('NO_PREFIX', f, '->', t)
            continue
        if ext:
            if not t.endswith(ext):
                bad += 1
                if bad < 30: print('NO_EXT', f, '->', t)
                continue
            t = t[:-len(ext)]
        if t not in names:
            bad += 1
            if bad < 30: print('BROKEN', f, '->', t)
    no_inline = re.sub(r'`[^`]*`', '', txt)
    for m in re.finditer(r'\[\[((?:(?!\]\]).)+)\]\]', no_inline):
        bad += 1
        if bad < 30: print('UNEXPANDED', f, '->', m.group(0))
print('files', len(names), 'broken', bad)
if bad: sys.exit(1)
