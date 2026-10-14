"""Parser for description files (desc/*.md).

Format:
  @@ Namespace.TypeName
  # comment lines are ignored
  summary: one or more lines
  remarks: one or more lines (markdown)
  example: optional title
  ```csharp
  code
  ```
  members:
  Name: single-line description
"""
import re, os


def parse(path):
    types = {}
    cur = None
    mode = None  # 'summary' | 'remarks' | 'members' | 'code'
    code = None
    ex_title = ''
    with open(path, encoding='utf-8') as f:
        lines = f.read().split('\n')
    for ln in lines:
        if mode == 'code':
            if ln.strip().startswith('```'):
                cur['examples'].append((ex_title, '\n'.join(code)))
                mode = None
            else:
                code.append(ln)
            continue
        if ln.startswith('@@ '):
            name = ln[3:].strip()
            cur = types.setdefault(name, {'summary': '', 'remarks': '', 'examples': [], 'members': {}})
            mode = None
            continue
        if cur is None:
            continue
        if ln.startswith('#'):
            continue
        m = re.match(r'^(summary|remarks|example|members):\s*(.*)$', ln)
        if m and mode != 'members':
            key, val = m.group(1), m.group(2)
            if key == 'summary':
                cur['summary'] = val; mode = 'summary'
            elif key == 'remarks':
                cur['remarks'] = val; mode = 'remarks'
            elif key == 'example':
                ex_title = val.strip(); mode = 'await_code'
            else:
                mode = 'members'
            continue
        if mode == 'await_code':
            if ln.strip().startswith('```'):
                mode = 'code'; code = []
            continue
        if mode == 'members':
            mm = re.match(r'^([^\s:][^:]*?):\s+(.*)$', ln)
            if mm:
                cur['members'][mm.group(1).strip()] = mm.group(2).strip()
            elif ln.strip() and cur['members']:
                # continuation of previous member
                k = list(cur['members'])[-1]
                cur['members'][k] += ' ' + ln.strip()
            continue
        if mode in ('summary', 'remarks') and ln.strip():
            cur[mode] += (' ' if cur[mode] else '') + ln.strip()
    return types
