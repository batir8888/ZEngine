"""Summarize or compare benchmark runs written by scripts/bench.cmd.

    python tools/bench/compare.py <run-dir>                 # one run: table of the key metrics
    python tools/bench/compare.py <base-dir> <new-dir>      # two runs: base, new and change in percent

Lower is better for every metric except fps. Changes beyond the noise threshold (5 %) are marked.
"""
import json
import os
import sys

NOISE = 5.0


def load(run_dir):
    runs = {}
    for name in sorted(os.listdir(run_dir)):
        if name.endswith('.json'):
            with open(os.path.join(run_dir, name), encoding='utf-8') as f:
                runs[name[:-5]] = json.load(f)
    return runs


def metrics(doc):
    """Flattens one result file into {metric: value}."""
    out = {}
    if doc.get('app') == 'micro':
        for k, v in doc.get('results', {}).items():
            out[k + ' (' + v.get('unit', '') + ')'] = v.get('value')
        return out
    frame = doc.get('frame', {})
    for k in ('avg', 'p95', 'p99', 'max'):
        if k in frame:
            out['frame.' + k + ' ms'] = frame[k]
    if 'fps' in frame:
        out['fps'] = frame['fps']
    if 'longFrames' in doc:
        out['frames > 50 ms'] = doc['longFrames']
    slow = doc.get('slowestFrame', {}).get('tracks', {})
    if slow:
        # Where the slowest frame went: its biggest profiler track (e.g. Present for a compositor stall).
        top = max(slow, key=slow.get)
        out['slowest frame in'] = '%s %.0f ms' % (top, slow[top])
    for k in ('startupMs', 'sceneLoadMs', 'firstFrameMs', 'projectOpenMs', 'memoryMB', 'gpuMemoryMB', 'cpuPercent', 'cpuMsPerFrame'):
        if k in doc:
            out[k] = doc[k]
    managed = doc.get('managed', {})
    if 'allocatedPerFrame' in managed:
        out['managed bytes/frame'] = managed['allocatedPerFrame']
    if 'gen0' in managed:
        out['managed gen0'] = managed['gen0']
    if 'focused' in doc:
        out['focused'] = 'yes' if doc['focused'] else 'NO (throttled)'
    if doc.get('displayOff'):
        out['display went off'] = 'yes (not representative)'
    if 'renderer' in doc:
        out['drawCalls'] = doc['renderer'].get('drawCalls')
    for name, t in sorted(doc.get('tracks', {}).items()):
        out['  ' + name + ' ms'] = t.get('avg')
    return out


def fmt(v):
    if v is None:
        return '-'
    if isinstance(v, float):
        return '%.3f' % v if abs(v) < 100 else '%.1f' % v
    return str(v)


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    base = load(sys.argv[1])
    new = load(sys.argv[2]) if len(sys.argv) > 2 else None
    for name in sorted(set(base) | set(new or {})):
        print('\n== ' + name)
        a = metrics(base.get(name, {}))
        if new is None:
            for k, v in a.items():
                print('  %-40s %12s' % (k, fmt(v)))
            continue
        b = metrics(new.get(name, {}))
        print('  %-40s %12s %12s %9s' % ('metric', 'base', 'new', 'change'))
        for k in list(a) + [k for k in b if k not in a]:
            va, vb = a.get(k), b.get(k)
            change, mark = '', ''
            if isinstance(va, (int, float)) and isinstance(vb, (int, float)) and va:
                pct = (vb - va) * 100.0 / abs(va)
                change = '%+.1f%%' % pct
                better = pct > 0 if k == 'fps' else pct < 0
                if abs(pct) >= NOISE:
                    mark = '  better' if better else '  WORSE'
            print('  %-40s %12s %12s %9s%s' % (k, fmt(va), fmt(vb), change, mark))
    return 0


if __name__ == '__main__':
    sys.exit(main())
